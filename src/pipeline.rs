//! `.millgate.yml` into a typed [`Pipeline`]. The file is hostile input: strict schema, no
//! anchors, aliases, tags, merge keys or duplicate keys, size-capped, errors with a line.
//!
//! Self-contained (also compiled into the fuzz target).

use serde::{Deserialize, Serialize};
use serde_saphyr::{MergeKeyPolicy, Spanned};

pub const FILE: &str = ".millgate.yml";
pub const MAX_BYTES: usize = 64 * 1024;
/// The longest step a server allows unless configured otherwise.
pub const DEFAULT_MAX_TIMEOUT: u64 = 3600;
pub const MAX_STEPS: usize = 32;
const MAX_CACHE: usize = 8;

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Pipeline {
    /// Commits to fetch. `0` is the full history.
    pub depth: u32,
    /// Directories, relative to the workspace, kept between runs of the project.
    pub cache: Vec<String>,
    pub steps: Vec<Step>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Step {
    pub name: String,
    pub image: String,
    pub run: String,
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, PartialEq)]
pub struct Error {
    pub line: u64,
    pub message: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{FILE}:{}: {}", self.line, self.message)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPipeline {
    #[serde(default)]
    clone: Option<RawClone>,
    #[serde(default)]
    cache: Vec<Spanned<String>>,
    steps: Spanned<Vec<RawStep>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawClone {
    depth: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStep {
    name: Spanned<String>,
    image: Spanned<String>,
    run: Spanned<String>,
    #[serde(default)]
    timeout: Option<Spanned<String>>,
}

pub fn valid_image(image: &str) -> bool {
    image.len() <= 256
        && image.starts_with(|c: char| c.is_ascii_alphanumeric())
        && image
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"./:_-@".contains(&b))
}

fn valid_cache_path(path: &str) -> bool {
    path.len() <= 128
        && path.split('/').all(|part| {
            !matches!(part, "" | "." | ".." | ".git")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

/// `30s`, `10m` or `2h`.
fn seconds(text: &str) -> Option<u64> {
    let unit = match text.chars().last()? {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        _ => return None,
    };
    let number = &text[..text.len() - 1];
    if !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number
        .parse::<u64>()
        .ok()?
        .checked_mul(unit)
        .filter(|&s| s > 0)
}

fn at<T>(node: &Spanned<T>, message: impl Into<String>) -> Error {
    Error {
        line: node.referenced.line(),
        message: message.into(),
    }
}

/// What the parser says, on one line and without control characters.
fn clean(message: &str) -> String {
    message
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(300)
        .collect()
}

pub fn parse(source: &[u8], max_timeout: u64) -> Result<Pipeline, Error> {
    let whole = |line, message: &str| Error {
        line,
        message: message.to_owned(),
    };
    if source.len() > MAX_BYTES {
        let line = source[..MAX_BYTES].iter().filter(|&&b| b == b'\n').count() as u64 + 1;
        return Err(whole(line, "the file is larger than 64 KiB"));
    }
    let text = std::str::from_utf8(source).map_err(|e| {
        let line = source[..e.valid_up_to()]
            .iter()
            .filter(|&&b| b == b'\n')
            .count() as u64
            + 1;
        whole(line, "the file is not UTF-8")
    })?;
    strict(text)?;
    let options = serde_saphyr::options! {
        with_snippet: false,
        merge_keys: MergeKeyPolicy::Error,
    };
    let raw: RawPipeline =
        serde_saphyr::from_str_with_options(text, options).map_err(|e| Error {
            line: e.location().map_or(1, |l| l.line()),
            message: clean(&e.to_string()),
        })?;

    if raw.steps.value.is_empty() || raw.steps.value.len() > MAX_STEPS {
        return Err(at(&raw.steps, "steps: 1 to 32 of them"));
    }
    let mut steps = Vec::new();
    for step in raw.steps.value {
        let name = &step.name.value;
        if name.is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
            return Err(at(&step.name, "name: 1 to 64 bytes, one line"));
        }
        if !valid_image(&step.image.value) {
            return Err(at(&step.image, "image: not a valid image reference"));
        }
        let run = &step.run.value;
        if run.trim().is_empty() || run.len() > 16 * 1024 || run.contains('\0') {
            return Err(at(&step.run, "run: 1 byte to 16 KiB"));
        }
        let timeout_secs = match &step.timeout {
            None => None,
            Some(t) => match seconds(&t.value) {
                None => return Err(at(t, "timeout: a number with s, m or h, such as 10m")),
                Some(s) if s > max_timeout => {
                    return Err(at(
                        t,
                        format!("timeout: the server allows at most {max_timeout}s"),
                    ));
                }
                some => some,
            },
        };
        steps.push(Step {
            name: step.name.value,
            image: step.image.value,
            run: step.run.value,
            timeout_secs,
        });
    }
    if let Some(path) = raw.cache.get(MAX_CACHE) {
        return Err(at(path, "cache: at most 8 directories"));
    }
    let mut cache: Vec<String> = Vec::new();
    for path in raw.cache {
        if !valid_cache_path(&path.value) || cache.contains(&path.value) {
            return Err(at(
                &path,
                "cache: distinct directories below the workspace, of A-Z a-z 0-9 . _ -",
            ));
        }
        cache.push(path.value);
    }
    Ok(Pipeline {
        depth: raw.clone.map_or(1, |c| c.depth),
        cache,
        steps,
    })
}

/// Refuses anchors, aliases, tags and a second document, whatever the schema says.
fn strict(text: &str) -> Result<(), Error> {
    use granit_parser::{Event, Parser};
    let mut depth = 0u32;
    let mut documents = 0u32;
    for item in Parser::new_from_str(text) {
        let (event, span) = item.map_err(|e| Error {
            line: e.marker().line() as u64,
            message: clean(&e.info()),
        })?;
        let refuse = |what: &str| {
            Err(Error {
                line: span.start.line() as u64,
                message: format!("{what} are not allowed"),
            })
        };
        let (anchored, tagged) = match &event {
            Event::Alias { .. } | Event::UnresolvedAlias { .. } => return refuse("aliases"),
            Event::Anchor { .. } => return refuse("anchors"),
            Event::Scalar { anchor_id, tag, .. }
            | Event::SequenceStart { anchor_id, tag, .. }
            | Event::MappingStart { anchor_id, tag, .. } => (*anchor_id != 0, tag.is_some()),
            _ => (false, false),
        };
        if anchored {
            return refuse("anchors");
        }
        if tagged {
            return refuse("tags");
        }
        match event {
            Event::SequenceStart { .. } | Event::MappingStart { .. } => {
                depth += 1;
                if depth > 8 {
                    return refuse("structures nested this deep");
                }
            }
            Event::SequenceEnd { .. } | Event::MappingEnd { .. } => {
                depth = depth.saturating_sub(1);
            }
            Event::DocumentStart { .. } => {
                documents += 1;
                if documents > 1 {
                    return refuse("several documents");
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "clone: { depth: 0 }\ncache: [target, .cargo/registry]\nsteps:\n  - name: test\n    image: alpine:3\n    run: |\n      cargo test\n    timeout: 10m\n";

    #[test]
    fn a_valid_file() {
        let p = parse(GOOD.as_bytes(), 3600).unwrap();
        assert_eq!((p.depth, p.cache.len(), p.steps.len()), (0, 2, 1));
        assert_eq!(p.steps[0].timeout_secs, Some(600));
        assert_eq!(p.steps[0].run, "cargo test\n");
        let min = "steps: [{name: a, image: alpine, run: 'true'}]";
        assert_eq!(parse(min.as_bytes(), 1).unwrap().depth, 1);
    }

    #[test]
    fn refusals_name_the_line() {
        let step = "steps:\n  - name: a\n    image: alpine\n    run: x\n";
        for (file, line, text) in [
            (format!("{step}privileged: true\n"), 5, "privileged"),
            (format!("{step}    privileged: true\n"), 5, "privileged"),
            (format!("{step}deploy: []\n"), 5, "deploy"),
            (
                "steps:\n  - name: &n a\n    image: alpine\n    run: x\n".into(),
                2,
                "anchors",
            ),
            (format!("{step}  - name: *n\n"), 5, "anchor"),
            (
                "steps: &s\n  - {name: a, image: alpine, run: x}\n".into(),
                2,
                "anchors",
            ),
            (
                "steps:\n  - name: !!str a\n    image: alpine\n    run: x\n".into(),
                2,
                "tags",
            ),
            (format!("{step}    run: y\n"), 5, "duplicate"),
            (format!("{step}    <<: {{timeout: 1s}}\n"), 5, ""),
            (format!("{step}---\n{step}"), 5, "documents"),
            (format!("{step}    timeout: 2h\n"), 5, "at most 3600s"),
            (format!("{step}    timeout: '+5s'\n"), 5, "timeout"),
            (format!("cache: [../x]\n{step}"), 1, "cache"),
            (format!("cache: [/root]\n{step}"), 1, "cache"),
            (format!("cache: [.git/hooks]\n{step}"), 1, "cache"),
            ("steps: []\n".into(), 1, "steps"),
            (
                "steps:\n  - name: a\n    image: -v\n    run: x\n".into(),
                3,
                "image",
            ),
            (format!("{step}#{}", "x".repeat(MAX_BYTES)), 5, "larger"),
        ] {
            let error = parse(file.as_bytes(), 3600).unwrap_err();
            assert_eq!(error.line, line, "{file:.200}: {error}");
            assert!(
                error.message.to_lowercase().contains(text),
                "{file:.200}: {error}"
            );
        }
        assert_eq!(parse(b"steps:\n\xff", 1).unwrap_err().line, 2);
        assert!(parse(&[b'['; 60000], 1).is_err());
    }
}
