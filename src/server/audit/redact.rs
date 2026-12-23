//! What of a long text may enter the audit log. A pipeline is the one long text there is, and
//! people paste credentials into scripts. The log is kept for ever and is not rewritten, so
//! such a text never goes in whole: only its SHA-256, and a line diff in which what looks like
//! a secret has been replaced. The mask is a heuristic, and says so in the docs: the rule is
//! still that a secret does not belong in a pipeline.

pub const MASK: &str = "[redacted]";

/// Words that make a field's value a secret, wherever they stand in its name.
const SENSITIVE_NAMES: [&str; 9] = [
    "password",
    "token",
    "secret",
    "private_key",
    "client_secret",
    "session",
    "cookie",
    "smtp",
    "webhook",
];

/// A field with such a name is recorded as having changed, and its value is dropped, whatever
/// the caller said its type was. The registry test holds every declared field to the same rule.
pub fn is_sensitive_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    SENSITIVE_NAMES.iter().any(|w| name.contains(w))
}

/// Words after which a `:` or `=` introduces a value to hide.
const KEYS: [&str; 9] = [
    "token",
    "secret",
    "password",
    "passwd",
    "api_key",
    "api-key",
    "apikey",
    "authorization",
    "private_key",
];
const KEYS_MORE: [&str; 2] = ["private-key", "bearer"];

/// What a token that starts so is: a credential of a service we know of.
const PREFIXES: [&str; 10] = [
    "ghp_",
    "gho_",
    "github_pat_",
    "glpat-",
    "AKIA",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "mgr_",
    "mgt_",
];

fn word_end(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ',' | ';' | ')' | '(' | '<' | '>')
}

/// The line, with the value of a `key: value` or `key=value` pair of a sensitive key hidden to
/// its end, then every known credential, then every long run of base64 or hex.
pub fn redact_line(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    // 1. A sensitive word, then optional blanks, then `:` or `=`: the rest of the line is the value.
    let mut cut: Option<usize> = None;
    for key in KEYS.iter().chain(KEYS_MORE.iter()) {
        let mut from = 0;
        while let Some(at) = lower[from..].find(key) {
            let end = from + at + key.len();
            // The rest of the name (`SECRET_ACCESS_KEY`), a closing quote (`"password": …`) and
            // blanks may stand between the word and the `:` or `=`.
            let name_end = line[end..]
                .trim_start_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
            let after = name_end
                .trim_start_matches(['"', '\''])
                .trim_start_matches([' ', '\t']);
            if after.starts_with([':', '=']) {
                let value_at = line.len() - after.len() + 1;
                cut = Some(cut.map_or(value_at, |c| c.min(value_at)));
            }
            from = end;
        }
    }
    if let Some(at) = cut {
        return format!("{} {MASK}", line[..at].trim_end());
    }
    // 2. `Bearer abc`: the word after it.
    let mut out = String::with_capacity(line.len());
    let mut hide_next = false;
    for word in line.split_inclusive(word_end) {
        let (body, tail) = match word.char_indices().find(|(_, c)| word_end(*c)) {
            Some((i, _)) => word.split_at(i),
            None => (word, ""),
        };
        if body.is_empty() {
            out.push_str(word);
            continue;
        }
        let known = PREFIXES.iter().any(|p| body.starts_with(p));
        if hide_next || known {
            out.push_str(MASK);
        } else if let Some(hidden) = url_password(body) {
            out.push_str(&runs(&hidden));
        } else {
            out.push_str(&runs(body));
        }
        hide_next = body.eq_ignore_ascii_case("bearer");
        out.push_str(tail);
    }
    out
}

/// `https://user:password@host/path` with the password hidden. `None` for a word that is not a URL
/// with one: the `@` must come before the first `/`, so `https://h/x?mail=a@b` is not.
fn url_password(word: &str) -> Option<String> {
    let (scheme, rest) = word.split_once("://")?;
    let at = rest.find('@')?;
    if rest.find('/').is_some_and(|slash| slash < at) {
        return None;
    }
    let (user, _password) = rest[..at].split_once(':')?;
    Some(format!("{scheme}://{user}:{MASK}@{}", &rest[at + 1..]))
}

/// A run of 32 or more of base64 or hex characters, of at least two kinds (letters, capitals,
/// digits), is a key or a digest. A digest of an image (`sha256:`) is not secret, and is how
/// the docs tell people to pin them, so it stays.
fn runs(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let mut j = i;
        while j < chars.len()
            && (chars[j].is_ascii_alphanumeric() || matches!(chars[j], '+' | '/' | '='))
        {
            j += 1;
        }
        if j - i >= 32 {
            let run: String = chars[i..j].iter().collect();
            let kinds = [
                run.chars().any(|c| c.is_ascii_lowercase()),
                run.chars().any(|c| c.is_ascii_uppercase()),
                run.chars().any(|c| c.is_ascii_digit()),
            ];
            let before: String = chars[..i].iter().collect();
            if kinds.iter().filter(|k| **k).count() >= 2 && !before.ends_with("sha256:") {
                out.push_str(MASK);
            } else {
                out.push_str(&run);
            }
            i = j;
        } else if j > i {
            out.extend(&chars[i..j]);
            i = j;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// A whole text, line by line. A private key spans lines, so everything from its `-----BEGIN`
/// line to its `-----END` line is hidden.
pub fn redact(text: &str) -> String {
    let mut inside_key = false;
    text.lines()
        .map(|line| {
            if line.contains("-----BEGIN") {
                inside_key = !line.contains("-----END");
                return MASK.to_owned();
            }
            if inside_key {
                inside_key = !line.contains("-----END");
                return MASK.to_owned();
            }
            redact_line(line)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Most lines of either side that are compared, and so most cells of the table that does it
/// (a third of a million). Beyond that the middle is shown as replaced.
// ponytail: LCS on what the common start and end leave. Myers' O(ND) if pipelines get long.
const COMPARED: usize = 600;
/// Output is not made past this: the log keeps 8 KiB of it.
const MAX_OUT: usize = 16 * 1024;
const CONTEXT: usize = 3;

/// The redacted difference between two texts as a unified diff with three lines of context.
/// Lines are redacted before they are compared, so a secret that changed shows as no change on
/// its line: the two SHA-256 say that the text did.
pub fn line_diff(before: &str, after: &str) -> String {
    let (before, after) = (redact(before), redact(after));
    let a: Vec<&str> = before.lines().collect();
    let b: Vec<&str> = after.lines().collect();
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (am, bm) = (&a[prefix..a.len() - suffix], &b[prefix..b.len() - suffix]);
    // The middle as edits: ' ' kept, '-' removed, '+' added.
    let mut edits: Vec<(char, &str)> = a[..prefix].iter().map(|l| (' ', *l)).collect();
    if am.len() > COMPARED || bm.len() > COMPARED {
        edits.extend(am.iter().map(|l| ('-', *l)));
        edits.extend(bm.iter().map(|l| ('+', *l)));
    } else {
        // The longest common subsequence of what is left.
        let width = bm.len() + 1;
        let mut table = vec![0u16; (am.len() + 1) * width];
        for i in (0..am.len()).rev() {
            for j in (0..bm.len()).rev() {
                table[i * width + j] = if am[i] == bm[j] {
                    table[(i + 1) * width + j + 1] + 1
                } else {
                    table[(i + 1) * width + j].max(table[i * width + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < am.len() && j < bm.len() {
            if am[i] == bm[j] {
                edits.push((' ', am[i]));
                i += 1;
                j += 1;
            } else if table[(i + 1) * width + j] >= table[i * width + j + 1] {
                edits.push(('-', am[i]));
                i += 1;
            } else {
                edits.push(('+', bm[j]));
                j += 1;
            }
        }
        edits.extend(am[i..].iter().map(|l| ('-', *l)));
        edits.extend(bm[j..].iter().map(|l| ('+', *l)));
    }
    edits.extend(a[a.len() - suffix..].iter().map(|l| (' ', *l)));
    hunks(&edits)
}

fn hunks(edits: &[(char, &str)]) -> String {
    // Where each edit stands in the old text and in the new one, counted once.
    let (mut old_at, mut new_at) = (
        Vec::with_capacity(edits.len() + 1),
        Vec::with_capacity(edits.len() + 1),
    );
    let (mut o, mut n) = (1usize, 1usize);
    for (c, _) in edits {
        old_at.push(o);
        new_at.push(n);
        o += usize::from(*c != '+');
        n += usize::from(*c != '-');
    }
    let changed: Vec<usize> = edits
        .iter()
        .enumerate()
        .filter(|(_, (c, _))| *c != ' ')
        .map(|(i, _)| i)
        .collect();
    let mut out = String::new();
    let mut k = 0;
    while k < changed.len() && out.len() < MAX_OUT {
        // One hunk takes every change that is within twice the context of the one before it.
        let start = changed[k].saturating_sub(CONTEXT);
        let mut last = changed[k];
        while k + 1 < changed.len() && changed[k + 1] - last <= 2 * CONTEXT + 1 {
            k += 1;
            last = changed[k];
        }
        let end = (last + CONTEXT + 1).min(edits.len());
        let slice = &edits[start..end];
        let old_len = slice.iter().filter(|(c, _)| *c != '+').count();
        let new_len = slice.iter().filter(|(c, _)| *c != '-').count();
        out.push_str(&format!(
            "@@ -{},{old_len} +{},{new_len} @@\n",
            old_at[start], new_at[start]
        ));
        for (c, line) in slice {
            out.push(*c);
            out.push_str(line);
            out.push('\n');
        }
        k += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_value_of_a_sensitive_key_is_hidden_and_the_key_is_not() {
        for (line, kept) in [
            ("API_TOKEN=abc123", "API_TOKEN="),
            ("  token: hunter2", "token:"),
            ("password = 'x y z'", "password ="),
            (
                "curl -H \"Authorization: Bearer abcdef\" https://h",
                "Authorization:",
            ),
            ("export CLIENT_SECRET=\"s3cr3t\" && run", "CLIENT_SECRET="),
            ("--api-key=zzz", "api-key="),
            ("PRIVATE_KEY: |", "PRIVATE_KEY:"),
        ] {
            let out = redact_line(line);
            assert!(out.contains(kept), "{out}");
            assert!(out.ends_with(MASK), "{out}");
            assert!(
                !out.contains("hunter2") && !out.contains("abc123") && !out.contains("s3cr3t"),
                "{out}"
            );
        }
    }

    /// A key can be quoted (`"password": "x"`, a YAML flow map or JSON in a script), longer than the
    /// word that marks it (`AWS_SECRET_ACCESS_KEY`), and a URL can carry its password.
    #[test]
    fn quoted_keys_longer_names_and_the_password_of_a_url_are_hidden() {
        for line in [
            r#"run: curl -d '{"password": "hunter2"}' https://h/login"#,
            r#"env: {"DB_PASSWORD": "hunter2"}"#,
            "env: { 'token' : 'hunter2' }",
            "AWS_SECRET_ACCESS_KEY=hunter2",
            "export SECRET_ACCESS_KEY: hunter2",
            "run: git clone https://deploy:hunter2@git.example/team/app.git",
            "run: curl --url=https://u:hunter2@h/x -o out",
        ] {
            let out = redact_line(line);
            assert!(!out.contains("hunter2"), "{line} -> {out}");
            assert!(out.contains(MASK), "{line} -> {out}");
        }
        // The rest of the URL stays readable, and a URL without a password is left alone.
        assert_eq!(
            redact_line("run: git clone https://deploy:hunter2@git.example/a.git"),
            "run: git clone https://deploy:[redacted]@git.example/a.git"
        );
        for plain in [
            "run: git clone https://git.example/team/app.git",
            "run: curl https://h/x?mail=a@b.example",
            "run: ssh user@host ls",
        ] {
            assert_eq!(redact_line(plain), plain);
        }
    }

    #[test]
    fn credentials_of_services_we_know_and_long_random_runs_are_hidden() {
        for secret in [
            "ghp_SENTINELpastedintoapipeline0009",
            "github_pat_11ABCDEFG0abcdefghij",
            "glpat-xxxxxxxxxxxxxxxxxxxx",
            "AKIAIOSFODNN7EXAMPLE",
            "xoxb-1234-5678-abcd",
            "mgr_0123abcd",
            "mgt_0123abcd",
            "dGhpcyBpcyBhIHZlcnkgbG9uZyBiYXNlNjQgc2VjcmV0IHZhbHVl",
            "0123456789abcdef0123456789abcdef01234567",
        ] {
            let out = redact_line(&format!("run: echo {secret} | tee x"));
            assert!(!out.contains(secret), "{out}");
            assert!(out.contains(MASK), "{out}");
        }
        // Ordinary text, paths, words with dashes and an image pinned by digest are left alone.
        for plain in [
            "run: cargo test --locked --all-targets",
            "image: alpine@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "run: ./scripts/build-and-test-everything-in-the-repository.sh",
            "name: a-very-long-name-with-many-words-in-it-and-more",
            "run: cd src/server/audit/store/and/more/deep/directories",
        ] {
            assert_eq!(redact_line(plain), plain);
        }
    }

    #[test]
    fn a_private_key_is_hidden_over_all_its_lines() {
        let text = "run: |\n  echo hi\n  -----BEGIN PRIVATE KEY-----\n  MIIEvQIBADANBgkq\n  -----END PRIVATE KEY-----\n  echo done";
        let out = redact(text);
        assert!(
            !out.contains("MIIEv") && !out.contains("PRIVATE KEY"),
            "{out}"
        );
        assert!(out.contains("echo hi") && out.contains("echo done"));
    }

    #[test]
    fn a_diff_shows_the_lines_that_changed_with_their_neighbours() {
        let before = (1..=20)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let after = before
            .replace("line 10", "line ten")
            .replace("line 18", "line 18, edited");
        let diff = line_diff(&before, &after);
        assert_eq!(
            diff,
            "@@ -7,7 +7,7 @@\n line 7\n line 8\n line 9\n-line 10\n+line ten\n line 11\n line 12\n line 13\n\
             @@ -15,6 +15,6 @@\n line 15\n line 16\n line 17\n-line 18\n+line 18, edited\n line 19\n line 20\n"
        );
        assert_eq!(line_diff("a\nb", "a\nb"), "");
        // From nothing: every line is added.
        assert_eq!(line_diff("", "x\ny"), "@@ -1,0 +1,2 @@\n+x\n+y\n");
    }

    #[test]
    fn a_secret_that_changed_is_no_change_on_its_line_and_never_in_the_diff() {
        let diff = line_diff(
            "steps:\n  - run: x\n    env: TOKEN=old-secret-value-1\n",
            "steps:\n  - run: y\n    env: TOKEN=new-secret-value-2\n",
        );
        assert!(diff.contains("-  - run: x") && diff.contains("+  - run: y"));
        assert!(!diff.contains("secret-value"), "{diff}");
    }

    #[test]
    fn a_huge_text_is_still_diffed_in_bounded_time() {
        let before = "a\n".repeat(60_000);
        let after = "b\n".repeat(60_000);
        let began = std::time::Instant::now();
        let diff = line_diff(&before, &after);
        assert!(diff.contains("-a") && diff.contains("+b"));
        assert!(began.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn names_that_hold_a_secret_are_found() {
        for name in [
            "password",
            "api_token",
            "client_secret",
            "private_key",
            "session_id",
            "Cookie",
            "smtp_pass",
            "webhook_url",
        ] {
            assert!(is_sensitive_name(name), "{name}");
        }
        for name in [
            "name",
            "pipeline",
            "pipeline_sha256",
            "labels",
            "role",
            "repo_url",
            "scope",
        ] {
            assert!(!is_sensitive_name(name), "{name}");
        }
    }
}
