//! A `.millgate.yml` made from steps. Text from Jenkins never reaches the file by pasting:
//! every value is written as a quoted string or a block scalar, and the result is read back
//! by the real strict parser and compared with what went in. A draft that does not read back
//! identical is not produced.

use crate::pipeline;

/// Not an image anyone has. A run with it fails at the pull, loudly.
pub const PLACEHOLDER_IMAGE: &str = "replace-with-your-build-image";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub name: String,
    pub image: Option<String>,
    pub run: String,
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Rendered {
    pub yaml: String,
    pub placeholder_image: bool,
}

/// A YAML double-quoted string. Everything that is not plain printable text is escaped, so
/// no character of the value can end the string or the line.
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if odd(c) => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Characters YAML treats as line breaks or does not allow, and the ones that confuse people.
fn odd(c: char) -> bool {
    let n = c as u32;
    n < 0x20
        || (0x7f..=0x9f).contains(&n)
        || matches!(n, 0x2028 | 0x2029 | 0xfeff | 0xfffe | 0xffff)
        || (0xd800..=0xdfff).contains(&n)
}

/// A comment is for people: ASCII only, one line, short.
pub fn comment(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c
            } else {
                '?'
            }
        })
        .take(100)
        .collect()
}

fn block_ok(script: &str) -> bool {
    !script
        .chars()
        .any(|c| (odd(c) && c != '\n' && c != '\t') || c == '\r')
}

/// `shell` quoting for a value in an `export` line. Never ends the quote early.
pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn run_field(script: &str, block: bool) -> String {
    if !(block && block_ok(script) && !script.trim().is_empty()) {
        return format!("    run: {}\n", quote(script));
    }
    let core = script.trim_end_matches('\n');
    let trailing = script.len() - core.len();
    let chomp = match trailing {
        0 => "-",
        1 => "",
        _ => "+",
    };
    let first = core.lines().find(|l| !l.is_empty()).unwrap_or("");
    let indent = if first.starts_with(' ') { "2" } else { "" };
    let mut out = format!("    run: |{indent}{chomp}\n");
    for line in core.split('\n') {
        if !line.is_empty() {
            out.push_str("      ");
            out.push_str(line);
        }
        out.push('\n');
    }
    for _ in 1..trailing {
        out.push('\n');
    }
    out
}

fn timeout_text(secs: u64) -> String {
    if secs.is_multiple_of(3600) {
        format!("{}h", secs / 3600)
    } else if secs.is_multiple_of(60) {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

fn document(header: &str, depth: u32, image: Option<&str>, steps: &[Step], block: bool) -> String {
    let mut out = format!(
        "# Draft made by millgate migrate jenkins from the Jenkins job {}.\n",
        quote(&comment(header))
    );
    out.push_str(
        "# Read it, choose what is marked, then run it. Nothing in it was run or guessed.\n",
    );
    out.push_str(&format!("clone: {{ depth: {depth} }}\nsteps:\n"));
    for step in steps {
        out.push_str(&format!("  - name: {}\n", quote(&step.name)));
        match step.image.as_deref().or(image) {
            Some(image) => out.push_str(&format!("    image: {}\n", quote(image))),
            None => {
                out.push_str("    # Choose the image: it needs the tools this script uses.\n");
                out.push_str(&format!("    image: {}\n", quote(PLACEHOLDER_IMAGE)));
            }
        }
        out.push_str(&run_field(&step.run, block));
        if let Some(secs) = step.timeout_secs {
            out.push_str(&format!("    timeout: {}\n", quote(&timeout_text(secs))));
        }
    }
    out
}

/// What the parser makes of `yaml` must be exactly `steps`.
fn reads_back(yaml: &str, depth: u32, image: Option<&str>, steps: &[Step]) -> bool {
    let Ok(parsed) = pipeline::parse(yaml.as_bytes(), pipeline::DEFAULT_MAX_TIMEOUT) else {
        return false;
    };
    parsed.depth == depth
        && parsed.cache.is_empty()
        && parsed.steps.len() == steps.len()
        && parsed.steps.iter().zip(steps).all(|(got, want)| {
            got.name == want.name
                && got.run == want.run
                && got.timeout_secs == want.timeout_secs
                && got.image == want.image.as_deref().or(image).unwrap_or(PLACEHOLDER_IMAGE)
        })
}

pub fn render(
    header: &str,
    depth: u32,
    image: Option<&str>,
    steps: &[Step],
) -> Result<Rendered, String> {
    let placeholder = steps.iter().any(|s| s.image.is_none() && image.is_none());
    for block in [true, false] {
        let yaml = document(header, depth, image, steps, block);
        if reads_back(&yaml, depth, image, steps) {
            return Ok(Rendered {
                yaml,
                placeholder_image: placeholder,
            });
        }
    }
    Err("the draft does not read back as the job says".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(name: &str, run: &str) -> Step {
        Step {
            name: name.into(),
            image: None,
            run: run.into(),
            timeout_secs: None,
        }
    }

    /// The same text must come back from the strict parser, for any text.
    fn round_trip(name: &str, run: &str) {
        let steps = [step(name, run)];
        let rendered = render("a job", 1, Some("alpine:3"), &steps);
        let rendered = rendered.unwrap_or_else(|e| panic!("{e}: {name:?} {run:?}"));
        let parsed = pipeline::parse(rendered.yaml.as_bytes(), 3600).unwrap();
        assert_eq!(parsed.steps[0].run, run, "{}", rendered.yaml);
        assert_eq!(parsed.steps[0].name, name);
    }

    #[test]
    fn any_script_survives_the_round_trip() {
        for run in [
            "make test",
            "make test\n",
            "a\n\nb\n\n\n",
            "  leading spaces\nnext",
            "\n\nstarts with blanks\n",
            "tab\tinside\n\tleading tab\n",
            "key: value # comment\n- item\n--- \n... \n",
            "echo 'single' \"double\" `tick` $(sub) ${var} \\ \\n \\\\",
            "line with trailing spaces   \n   \n",
            "|\n>\n!tag\n&anchor\n*alias\n%DIRECTIVE\n@at\n`tick\n",
            "unicode: \u{e9}\u{4e2d}\u{1f600} \u{2028} \u{85} \u{feff} end",
            "crlf\r\nline\r\n",
            "nul-free but \u{1b}[31mred\u{1b}[0m \u{7f}",
            "- name: smuggled\n  image: evil\n",
            "x\n---\nsteps: []\n",
            "null",
            "true",
            "123",
            "yes",
            "~",
            "'",
            "\"",
            "#",
            "# only a comment",
        ] {
            round_trip("step", run);
        }
        let long = "echo x\n".repeat(2000);
        round_trip("long", &long);
    }

    #[test]
    fn hostile_names_and_headers_stay_in_their_place() {
        for name in [
            "a: b",
            "a #c",
            "---",
            "- x",
            "\"q\"",
            "it's",
            "yes",
            "~",
            "1e3",
            "back\\slash",
            "emoji \u{1f600}",
            "{flow}",
            "[seq]",
            "&a",
            "*a",
            "!t",
            "a\u{2028}b",
            "%x",
        ] {
            round_trip(name, "true");
        }
        let header = "evil\njob\r\nsteps: [{name: x}]\n---\u{2028}# x";
        let rendered = render(header, 0, None, &[step("a", "true")]).unwrap();
        // The header is a comment on one line: it adds no line of YAML.
        assert_eq!(
            rendered
                .yaml
                .lines()
                .filter(|l| l.starts_with("steps:"))
                .count(),
            1
        );
        assert!(rendered.yaml.lines().take(2).all(|l| l.starts_with('#')));
        let parsed = pipeline::parse(rendered.yaml.as_bytes(), 3600).unwrap();
        assert_eq!(parsed.steps.len(), 1);
        assert!(rendered.placeholder_image);
        assert!(rendered.yaml.contains(PLACEHOLDER_IMAGE));
    }

    #[test]
    fn what_the_parser_will_not_take_is_not_produced() {
        // An empty script, an image that is not an image, a name that is a control character.
        assert!(render("j", 1, Some("alpine"), &[step("a", "  \n")]).is_err());
        assert!(render("j", 1, Some("-v"), &[step("a", "x")]).is_err());
        assert!(render("j", 1, None, &[step("", "x")]).is_err());
        assert!(render("j", 1, None, &[step("a\nb", "x")]).is_err());
        assert!(render("j", 1, None, &[step("a", &"x".repeat(20_000))]).is_err());
        assert!(render("j", 1, None, &[]).is_err());
        let timeouts = Step {
            timeout_secs: Some(5400),
            ..step("a", "x")
        };
        assert!(render("j", 1, Some("alpine"), &[timeouts]).is_err());
    }

    #[test]
    fn timeouts_and_shell_quoting() {
        let mut s = step("a", "x");
        for (secs, text) in [(30, "30s"), (600, "10m"), (3600, "1h"), (90, "90s")] {
            s.timeout_secs = Some(secs);
            let r = render("j", 1, Some("alpine"), &[s.clone()]).unwrap();
            assert!(
                r.yaml.contains(&format!("timeout: \"{text}\"")),
                "{}",
                r.yaml
            );
        }
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(quote("a\"b\\c\n\u{7f}"), "\"a\\\"b\\\\c\\n\\u007f\"");
    }
}
