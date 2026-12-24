//! Looks for secrets typed into scripts and environment values. It reports a line, a kind and
//! a masked preview of at most four characters, never the value. Hand-written, because the
//! few formats worth finding do not need a regular-expression engine.

/// One finding: `line` counts from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub line: u32,
    pub kind: &'static str,
    pub preview: String,
}

/// Four characters at most: two of a long value, then stars. Short values show none.
pub fn mask(value: &str) -> String {
    let shown: String = if value.chars().count() >= 12 {
        value.chars().take(2).collect()
    } else {
        String::new()
    };
    let stars = 4 - shown.chars().count();
    format!("{shown}{}", "*".repeat(stars))
}

pub fn scan(text: &str) -> Vec<Hit> {
    let mut hits: Vec<Hit> = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let number = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let line = capped(line);
        // One finding a line is enough to find it, and the most specific kind comes first.
        if let Some((kind, value)) = line_findings(line).into_iter().next() {
            hits.push(Hit {
                line: number,
                kind,
                preview: mask(&value),
            });
        }
    }
    hits
}

/// Very long lines are minified blobs, not scripts: look at the start only. A draft in the
/// quoted style is one long line, so the cap is generous.
fn capped(line: &str) -> &str {
    match line.char_indices().nth(100_000) {
        Some((end, _)) => &line[..end],
        None => line,
    }
}

/// What stands in the place of a secret that was taken out of a script.
pub const REDACTED: &str = "__REDACTED_SECRET__";

/// A private key, one [`REDACTED`] for each of its lines, so that what is around it keeps its
/// line numbers: a finding says "line 12", and line 12 is still where the key was.
fn mask_lines(key: &str) -> String {
    let lines: Vec<String> = key
        .split('\n')
        .enumerate()
        .map(|(i, line)| {
            let indent = if i == 0 {
                ""
            } else {
                &line[..line.len() - line.trim_start().len()]
            };
            format!("{indent}{REDACTED}")
        })
        .collect();
    lines.join("\n")
}

const MANY_VALUES: usize = 64;

/// The text with everything `scan` finds replaced by [`REDACTED`], the whole of a private key
/// included. It keeps the number of lines. Used when a draft is made, so that no secret is stored
/// or shown, and when a job that had one is imported on purpose: the project's pipeline is
/// readable by more people than the admin.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // Private keys, from header to footer. A header with no footer is taken out alone: what
    // follows it may be anything, and a script is not cut short for a line that says "BEGIN".
    let (mut copied, mut from) = (0, 0);
    // Where the last footer looked for begins and ends. Kept, so that many headers before one
    // footer, or before none, do not each search the rest of the text.
    let mut footer: Option<(usize, Option<usize>)> = None;
    while let Some(at) = text[from..].find("-----BEGIN ") {
        let begin = from + at;
        let header_end = text[begin + 11..].find("-----").map(|e| begin + 11 + e + 5);
        let Some(header_end) = header_end else { break };
        from = header_end;
        if !text[begin..header_end].contains("PRIVATE KEY") {
            continue;
        }
        if footer.is_none_or(|(start, _)| start < header_end) {
            let start = text[header_end..].find("-----END ");
            let start = start.map_or(text.len(), |e| header_end + e);
            let end = text.get(start + 9..).and_then(|rest| rest.find("-----"));
            footer = Some((start, end.map(|e| start + 9 + e + 5)));
        }
        let end = footer.and_then(|(_, end)| end).unwrap_or(header_end);
        out.push_str(&text[copied..begin]);
        out.push_str(&mask_lines(&text[begin..end]));
        (copied, from) = (end, end);
    }
    out.push_str(&text[copied..]);
    let mut result = String::with_capacity(out.len());
    for line in out.split_inclusive('\n') {
        let body = line.strip_suffix('\n').unwrap_or(line);
        let mut changed = body.to_owned();
        // `assignment` names one value of a line, so a second is found when the first is gone.
        for _ in 0..16 {
            let mut values: Vec<String> = line_findings(capped(&changed))
                .into_iter()
                .filter(|(kind, value)| *kind != "private_key" && !value.is_empty())
                .map(|(_, value)| value)
                .collect();
            if values.is_empty() {
                break;
            }
            values.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
            values.dedup();
            // Each value is a pass over the line. A line with this many is a dump and not a
            // script: it goes whole.
            if values.len() > MANY_VALUES {
                changed = REDACTED.to_owned();
                break;
            }
            for value in values {
                changed = changed.replace(&value, REDACTED);
            }
        }
        result.push_str(&changed);
        if body.len() != line.len() {
            result.push('\n');
        }
    }
    result
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "_-+/.".contains(c)
}

fn line_findings(line: &str) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    if let Some(at) = line.find("-----BEGIN ") {
        let rest = &line[at + 11..];
        if rest.contains("PRIVATE KEY") {
            out.push(("private_key", "-----BEGIN".to_owned()));
        }
    }
    for token in line.split(|c: char| !is_token_char(c)) {
        if let Some(kind) = known_format(token) {
            out.push((kind, token.to_owned()));
        } else if high_entropy(
            token,
            &line[..token.as_ptr() as usize - line.as_ptr() as usize],
        ) {
            out.push(("high_entropy_string", token.to_owned()));
        }
    }
    if let Some(value) = url_password(line) {
        out.push(("password_in_url", value));
    }
    if let Some(value) = assignment(line) {
        out.push(("hardcoded_credential", value));
    }
    if let Some(value) = bearer(line) {
        out.push(("authorization_header", value));
    }
    out
}

fn known_format(token: &str) -> Option<&'static str> {
    let alnum = |s: &str, min: usize| {
        s.len() >= min
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    for prefix in [
        "AKIA", "ASIA", "AGPA", "AIDA", "AROA", "ANPA", "ANVA", "AIPA",
    ] {
        if let Some(rest) = token.strip_prefix(prefix)
            && rest.len() == 16
            && rest
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return Some("aws_access_key");
        }
    }
    for prefix in ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"] {
        if token.strip_prefix(prefix).is_some_and(|r| alnum(r, 36)) {
            return Some("github_token");
        }
    }
    if token
        .strip_prefix("github_pat_")
        .is_some_and(|r| alnum(r, 22))
    {
        return Some("github_token");
    }
    if token.strip_prefix("glpat-").is_some_and(|r| alnum(r, 20)) {
        return Some("gitlab_token");
    }
    for prefix in ["xoxb-", "xoxa-", "xoxp-", "xoxr-", "xoxs-"] {
        if token.strip_prefix(prefix).is_some_and(|r| alnum(r, 10)) {
            return Some("slack_token");
        }
    }
    if token.strip_prefix("AIza").is_some_and(|r| alnum(r, 35)) {
        return Some("google_api_key");
    }
    for prefix in ["sk_live_", "rk_live_", "sk_test_"] {
        if token.strip_prefix(prefix).is_some_and(|r| alnum(r, 16)) {
            return Some("stripe_key");
        }
    }
    if token.starts_with("eyJ") {
        let parts: Vec<&str> = token.split('.').collect();
        if parts.len() == 3 && parts.iter().all(|p| p.len() >= 10) && parts[1].starts_with("eyJ") {
            return Some("jwt");
        }
    }
    // OpenAI and the proxies that speak like it (LiteLLM), npm, Docker Hub.
    for (prefix, min) in [("sk-", 16), ("npm_", 36), ("dckr_pat_", 20)] {
        if token
            .strip_prefix(prefix)
            .is_some_and(|r| alnum(r, min) && r.bytes().any(|b| b.is_ascii_digit()))
        {
            return Some("api_key");
        }
    }
    if token.starts_with("hooks.slack.com") {
        return Some("slack_webhook");
    }
    None
}

fn shannon(text: &str) -> f64 {
    let mut counts = std::collections::HashMap::new();
    for c in text.chars() {
        *counts.entry(c).or_insert(0u32) += 1;
    }
    let total = f64::from(u32::try_from(text.chars().count()).unwrap_or(u32::MAX));
    counts
        .values()
        .map(|&n| {
            let p = f64::from(n) / total;
            -p * p.log2()
        })
        .sum()
}

/// Long, random-looking, and not something that only looks like it: a hash, a path, a digest.
fn high_entropy(token: &str, before: &str) -> bool {
    if token.len() < 32 || token.len() > 512 {
        return false;
    }
    let all_hex = token.bytes().all(|b| b.is_ascii_hexdigit());
    if all_hex && matches!(token.len(), 32 | 40 | 64 | 128) {
        return false;
    }
    let letters = token.bytes().any(|b| b.is_ascii_alphabetic());
    let digits = token.bytes().any(|b| b.is_ascii_digit());
    if !(letters && digits) || token.starts_with('/') || token.starts_with('.') {
        return false;
    }
    // `sha256:abc…` and `image@sha256:abc…` are public by construction.
    if before.ends_with("sha256:") {
        return false;
    }
    // Paths and dotted names have separators in them; keys and tokens mostly do not.
    let separators = token.bytes().filter(|b| b"/.-".contains(b)).count();
    separators * 6 < token.len() && shannon(token) >= 4.2
}

/// `user:password@host` inside a URL.
fn url_password(line: &str) -> Option<String> {
    let at = line.find("://")?;
    let rest = &line[at + 3..];
    let end = rest
        .find(|c: char| c == '/' || c.is_whitespace() || c == '\'' || c == '"')
        .unwrap_or(rest.len());
    let authority = &rest[..end];
    let (userinfo, _) = authority.rsplit_once('@')?;
    let (_, password) = userinfo.split_once(':')?;
    literal(password).then(|| password.to_owned())
}

/// A value that is spelled out, not looked up: not `$VAR`, `${…}`, `%VAR%`, `<placeholder>`.
fn literal(value: &str) -> bool {
    let value = value.trim_matches(|c| c == '\'' || c == '"');
    if value.len() < 6 || value.len() > 512 {
        return false;
    }
    let lower = value.to_ascii_lowercase();
    let placeholder = [
        "changeme",
        "example",
        "password",
        "secret",
        "xxxx",
        "****",
        "your",
        "placeholder",
        "dummy",
    ];
    if placeholder
        .iter()
        .any(|p| lower.starts_with(p) || lower.starts_with(&format!("<{p}")))
    {
        return false;
    }
    !(value.starts_with(REDACTED)
        || value.starts_with('$')
        || value.starts_with('%')
        || value.starts_with('<')
        || value.starts_with('{')
        || value.starts_with('`')
        || value.starts_with("@")
        || value.starts_with('(')
        || value.starts_with('/')
        || value.contains("$(")
        || value.contains("${")
        || value.contains("{{"))
}

const NAMES: &[&str] = &[
    "password",
    "passwd",
    "passphrase",
    "secret",
    "token",
    "apikey",
    "api_key",
    "api-key",
    "access_key",
    "accesskey",
    "private_key",
    "client_secret",
    "auth_key",
];

/// `NAME=value`, `NAME: value`, `--password value`, `-pVALUE` where NAME says "secret".
fn assignment(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    for name in NAMES {
        let mut from = 0;
        // Where the identifier last walked ends, and what follows it. A line of one name over
        // and over is walked once.
        let (mut end, mut after) = (0, line);
        while let Some(found) = lower[from..].find(name) {
            let at = from + found;
            from = at + name.len();
            // The rest of the identifier (`_ID`, `_FILE`, `s`) belongs to the name.
            if from > end {
                let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
                end = from
                    + lower[from..]
                        .find(|c| !word(c))
                        .unwrap_or(lower.len() - from);
                after = line[end..].trim_start_matches([' ', '\t']);
            }
            let suffix = &lower[from..end];
            // Where the secret is in a file or a store, the name says so.
            if [
                "_file", "_path", "_id", "_name", "_url", "_arn", "file", "path", "name", "_env",
            ]
            .iter()
            .any(|s| suffix.ends_with(s))
            {
                continue;
            }
            let value = if let Some(v) = after.strip_prefix('=').or_else(|| after.strip_prefix(':'))
            {
                v.trim_start_matches([' ', '\t', '=']) // `==` and `:=` too
            } else if lower[..at].ends_with("--")
                && (after.starts_with(['\'', '"']) || line.as_bytes().get(end) == Some(&b' '))
            {
                after // `--password hunter2`
            } else {
                continue;
            };
            // Every name left in this identifier ends here too, and so has this value.
            from = end;
            let value = value.trim_start();
            let taken: String = match value.chars().next() {
                Some(q @ ('\'' | '"')) => value[1..]
                    .chars()
                    .take(520)
                    .take_while(|&c| c != q)
                    .collect(),
                _ => value
                    .chars()
                    .take(520)
                    .take_while(|c| !c.is_whitespace() && !";),\\'\"".contains(*c))
                    .collect(),
            };
            if literal(&taken) {
                return Some(taken);
            }
        }
    }
    // `mysql -pSECRET`, `-p'SECRET'`: only the forms that are unmistakable.
    for tool in ["mysql ", "mysqldump ", "mysqladmin "] {
        if let Some(at) = line.find(tool) {
            for word in line[at..].split_whitespace().skip(1) {
                if let Some(v) = word.strip_prefix("-p")
                    && literal(v)
                {
                    return Some(v.to_owned());
                }
            }
        }
    }
    if let Some(at) = line.find("curl ") {
        let words: Vec<&str> = line[at..].split_whitespace().collect();
        for pair in words.windows(2) {
            if (pair[0] == "-u" || pair[0] == "--user")
                && let Some((_, p)) = pair[1].trim_matches(['\'', '"']).split_once(':')
                // Not the quotes round it, nor the backslashes that escape them in a draft that
                // is one quoted line: what is taken out leaves the quotes balanced.
                && let p = p.trim_matches(['\'', '"', '\\'])
                && literal(p)
            {
                return Some(p.to_owned());
            }
        }
    }
    None
}

fn bearer(line: &str) -> Option<String> {
    let lower = line.to_ascii_lowercase();
    let at = lower.find("authorization")?;
    let rest = &line[at..];
    let token = rest
        .split_once("Bearer ")
        .or_else(|| rest.split_once("bearer "))
        .or_else(|| rest.split_once("Basic "))?
        .1;
    let token: String = token
        .chars()
        .take(520)
        .take_while(|c| c.is_ascii_alphanumeric() || "-._~+/=".contains(*c))
        .collect();
    literal(&token).then_some(token)
}

/// What Jenkins sets for every build, and the closest thing Flowgrid sets.
pub(crate) const JENKINS_VARIABLES: &[(&str, &str)] = &[
    ("BUILD_NUMBER", "FLOWGRID_RUN_NUMBER"),
    ("BUILD_ID", "FLOWGRID_RUN_NUMBER"),
    ("BUILD_URL", "FLOWGRID_RUN_URL"),
    ("BUILD_TAG", ""),
    ("JOB_NAME", ""),
    ("JOB_BASE_NAME", ""),
    ("JOB_URL", ""),
    ("GIT_COMMIT", "FLOWGRID_COMMIT"),
    ("GIT_BRANCH", "FLOWGRID_BRANCH"),
    ("GIT_URL", ""),
    ("GIT_PREVIOUS_COMMIT", ""),
    ("GIT_PREVIOUS_SUCCESSFUL_COMMIT", ""),
    ("BRANCH_NAME", "FLOWGRID_BRANCH"),
    ("TAG_NAME", "FLOWGRID_TAG"),
    ("CHANGE_ID", ""),
    ("CHANGE_TARGET", ""),
    ("CHANGE_BRANCH", ""),
    ("WORKSPACE", ""),
    ("NODE_NAME", ""),
    ("NODE_LABELS", ""),
    ("EXECUTOR_NUMBER", ""),
    ("JENKINS_URL", ""),
    ("JENKINS_HOME", ""),
    ("BUILD_USER", ""),
    ("BUILD_USER_ID", ""),
    ("BUILD_USER_EMAIL", ""),
];

fn ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Whether the line decides something: an `if`, a test, a `case`, a loop condition.
fn decides(line: &str) -> bool {
    let t = line.trim_start();
    [
        "if ", "elif ", "while ", "until ", "case ", "test ", "[ ", "[[ ",
    ]
    .iter()
    .any(|k| t.starts_with(k))
        || t.contains("[ ")
        || t.contains("[[ ")
}

/// Whether `text` sets `name` itself, so that reading it is not reading Jenkins' value.
fn sets(text: &str, name: &str) -> bool {
    let bytes = text.as_bytes();
    let mut from = 0;
    while let Some(at) = text[from..].find(name) {
        let start = from + at;
        let end = start + name.len();
        let before_ok = start == 0 || !ident_byte(bytes[start - 1]);
        if before_ok && bytes.get(end) == Some(&b'=') {
            return true;
        }
        from = end;
    }
    false
}

/// The Jenkins variables a script reads (`$NAME`, `${NAME}`, `${NAME:-x}`), with the closest
/// Flowgrid name, and whether a test or condition reads them. Variables the script sets
/// itself, as the environment lines at the top of a draft do, are not counted.
pub fn jenkins_variables(text: &str) -> Vec<(&'static str, &'static str, bool)> {
    let mut found: Vec<(&'static str, &'static str, bool)> = Vec::new();
    for line in text.lines() {
        let bytes = line.as_bytes();
        let mut i = 0;
        while let Some(at) = line[i..].find('$') {
            let mut j = i + at + 1;
            if bytes.get(j) == Some(&b'{') {
                j += 1;
            }
            let start = j;
            while bytes.get(j).is_some_and(|b| ident_byte(*b)) {
                j += 1;
            }
            let name = &line[start..j];
            i = j.max(i + at + 1);
            let Some((known, mapped)) = JENKINS_VARIABLES.iter().find(|(n, _)| *n == name) else {
                continue;
            };
            if sets(text, name) {
                continue;
            }
            let conditional = decides(line);
            match found.iter_mut().find(|(n, _, _)| n == known) {
                Some(entry) => entry.2 |= conditional,
                None => found.push((known, mapped, conditional)),
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(u32, &'static str)> {
        scan(text).into_iter().map(|h| (h.line, h.kind)).collect()
    }

    /// Each of these took from seconds to minutes: a search to the end for every header, name or
    /// token, and a pass over the line for every value found.
    #[test]
    fn hostile_text_is_scanned_in_time_that_grows_with_its_length() {
        let began = std::time::Instant::now();
        for unit in [
            // Split, so that the secret scan does not read a key in this file.
            concat!("-----BEGIN PRIVATE", " KEY-----\n"),
            concat!("-----BEGIN PRIVATE", " KEY----- -----END "),
            "token",
            "token=",
            "password=hunter22 ",
            "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q ",
        ] {
            redact(&unit.repeat((1 << 20) / unit.len()));
        }
        let took = began.elapsed();
        assert!(took < std::time::Duration::from_secs(60), "{took:?}");
    }

    #[test]
    fn a_line_with_very_many_secrets_goes_whole() {
        let line: String = (0..100)
            .map(|i| format!("password=hunter{i:03} "))
            .collect();
        let line: String = line + &(0..100).map(|i| format!("sk-{i:020} ")).collect::<String>();
        assert_eq!(redact(&line), REDACTED);
    }

    #[test]
    fn finds_what_is_unmistakable() {
        let cases: &[(&str, &str)] = &[
            ("-----BEGIN RSA PRIVATE KEY-----", "private_key"),
            ("-----BEGIN OPENSSH PRIVATE KEY-----", "private_key"),
            ("export K=AKIAIOSFODNN7EXAMPLE", "aws_access_key"),
            (
                "token ghp_abcdefghijklmnopqrstuvwxyz0123456789",
                "github_token",
            ),
            ("x xoxb-1234567890-abcdefghij y", "slack_token"),
            (
                "key=AIzaSyA1234567890abcdefghijklmnopqrstuv",
                "google_api_key",
            ),
            ("sk_live_abcdefghijklmnop1234", "stripe_key"),
            (
                "a eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcdefghijkl b",
                "jwt",
            ),
            (
                "git clone https://bot:s3cr3tvalue@host/r.git",
                "password_in_url",
            ),
            ("DB_PASSWORD=hunter2hunter2", "hardcoded_credential"),
            ("password: 'correct-horse-battery'", "hardcoded_credential"),
            ("mysql -u root -pS3cretPass db", "hardcoded_credential"),
            ("curl -u admin:S3cretPass https://h", "hardcoded_credential"),
            ("deploy --password hunter2hunter2", "hardcoded_credential"),
            (
                "curl -H 'Authorization: Bearer abcdef123456abcdef' h",
                "authorization_header",
            ),
            (
                "aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYzzzzzz1",
                "high_entropy_string",
            ),
            (
                "aws_secret_access_key = wJalrXUtnFEMI",
                "hardcoded_credential",
            ),
            (
                "A=Zm9vYmFyYmF6cXV4MTIzNDU2Nzg5MGFiY2RlZmdoaWprbG1ub3Bx",
                "high_entropy_string",
            ),
        ];
        for (text, kind) in cases {
            let found = scan(text);
            assert!(found.iter().any(|h| h.kind == *kind), "{text}: {found:?}");
        }
    }

    #[test]
    fn ignores_what_only_looks_like_one() {
        for text in [
            "echo \"password: $PASSWORD\"",
            "PASSWORD=${DB_PASSWORD}",
            "TOKEN=$(cat /run/secrets/token)",
            "token_file=/run/secrets/token",
            "--password=<your password>",
            "password=changeme",
            "export PASSWORD_ID=credentials-id-in-jenkins",
            "git checkout 0123456789abcdef0123456789abcdef01234567",
            "docker pull alpine@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f",
            "cd /usr/local/lib/python3.12/site-packages/some_package_name_that_is_long",
            "make test TARGET=release-candidate-for-the-next-version-of-everything",
            "curl -u \"$USER:$PASS\" https://h",
            "mysql -u root -p db",
            "echo done",
            "",
            "http://example.com/a:b@c/d",
        ] {
            assert_eq!(kinds(text), vec![], "{text}");
        }
    }

    #[test]
    fn jenkins_variables_are_found_and_the_deciding_ones_are_marked() {
        let found = jenkins_variables(
            "echo $BUILD_NUMBER ${WORKSPACE}/out\nif [ \"$BRANCH_NAME\" = release ]; then ./go; fi\necho $BUILD_NUMBERS $OTHER ${GIT_COMMIT:-x}\n",
        );
        let names: Vec<_> = found.iter().map(|(n, _, c)| (*n, *c)).collect();
        assert_eq!(
            names,
            vec![
                ("BUILD_NUMBER", false),
                ("WORKSPACE", false),
                ("BRANCH_NAME", true),
                ("GIT_COMMIT", false)
            ]
        );
        assert_eq!(found[0].1, "FLOWGRID_RUN_NUMBER");
        // Set by the script itself: not Jenkins' value.
        assert!(jenkins_variables("export BUILD_NUMBER='7'\necho $BUILD_NUMBER").is_empty());
        assert!(jenkins_variables("BUILD_ID=3; echo $BUILD_ID").is_empty());
        assert!(jenkins_variables("echo $MY_BUILD_NUMBER $PATH $$ ${").is_empty());
        let case = jenkins_variables("case $JOB_NAME in a) x;; esac");
        assert!(case[0].2);
    }

    #[test]
    fn redaction_takes_the_secret_out_and_nothing_else() {
        let text = "echo start\nexport K=AKIAIOSFODNN7EXAMPLE\nPASSWORD='correct-horse-battery'\ncurl -u admin:S3cretPassw0rd https://h\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEAxyz\nabcdefgh\n-----END RSA PRIVATE KEY-----\necho done\n";
        let out = redact(text);
        for gone in [
            "AKIAIOSFODNN7EXAMPLE",
            "correct-horse-battery",
            "S3cretPassw0rd",
            "MIIEowIBAAKCAQEAxyz",
            "abcdefgh",
            "BEGIN RSA",
        ] {
            assert!(!out.contains(gone), "{gone} is still there: {out}");
        }
        assert!(out.starts_with("echo start\n") && out.ends_with("echo done\n"));
        assert!(out.contains("PASSWORD='__REDACTED_SECRET__'"));
        assert!(scan(&out).is_empty(), "{:?}", scan(&out));
        // The same in the quoted style of a draft: one line, escaped newlines.
        let quoted =
            "run: \"export K=AKIAIOSFODNN7EXAMPLE\\nPASSWORD=hunter2hunter2\\necho after\"";
        let out = redact(quoted);
        assert!(!out.contains("AKIA") && !out.contains("hunter2"), "{out}");
        assert!(
            out.contains("\\necho after\""),
            "the text after a value must stay: {out}"
        );
        assert_eq!(redact("nothing to hide\n"), "nothing to hide\n");
        assert_eq!(redact("no newline at the end"), "no newline at the end");
    }

    #[test]
    fn redaction_keeps_every_line_where_it_was() {
        // Built from parts: the text of this file is scanned for secrets too.
        let key = format!(
            "-----BEGIN {0} PRIVATE KEY-----\n  MIIEowIBAAKCAQEAxyz\n  abcdefgh\n  -----END {0} PRIVATE KEY-----",
            "RSA"
        );
        let text = format!("a\n  {key}\nb\nexport K=AKIAIOSFODNN7EXAMPLE\nc\n");
        let before = scan(&text);
        let out = redact(&text);
        assert_eq!(out.lines().count(), text.lines().count(), "{out}");
        // Each finding names a line of the text it was found in, and that line holds the
        // placeholder in the redacted one.
        let lines: Vec<&str> = out.lines().collect();
        assert!(before.len() >= 2);
        for hit in &before {
            assert!(lines[hit.line as usize - 1].contains(REDACTED), "{hit:?}");
        }
        assert_eq!(lines[0], "a");
        for line in &lines[1..5] {
            assert_eq!(*line, format!("  {REDACTED}"));
        }
        assert_eq!(lines[5], "b");
        // A header with no footer is taken out alone: the rest of the text is not.
        let open = "echo '-----BEGIN RSA PRIVATE KEY-----'\nstep two\nstep three\n";
        assert_eq!(
            redact(open),
            format!("echo '{REDACTED}'\nstep two\nstep three\n")
        );
        // A bearer token with an underscore in it is taken out whole.
        let bearer = "curl -H 'Authorization: Bearer abcdef_ghijklmnop' h";
        let out = redact(bearer);
        assert!(!out.contains("ghijkl") && !out.contains("abcdef"), "{out}");
    }

    #[test]
    fn redaction_takes_out_every_value_of_a_line_and_leaves_the_quotes_balanced() {
        // `assignment` names one value of a line: the second is found once the first is gone.
        let line = "curl -u admin:\"S3cretPassw0rd\" -d 'password=hunter2hunter2' h";
        let out = redact(line);
        assert!(scan(&out).is_empty(), "{out}");
        assert!(!out.contains("S3cret") && !out.contains("hunter2"), "{out}");
        assert_eq!(out.matches('"').count(), 2, "{out}");
        assert_eq!(out.matches('\'').count(), 2, "{out}");
        // A draft that is one quoted line escapes its quotes with a backslash.
        let quoted = "run: \"curl -u admin:\\\"S3cretPassw0rd\\\" h\\n\"";
        let out = redact(quoted);
        assert_eq!(
            out,
            format!("run: \"curl -u admin:\\\"{REDACTED}\\\" h\\n\"")
        );
    }

    #[test]
    fn lines_and_masking() {
        let hits =
            scan("echo a\n\nexport K=AKIAIOSFODNN7EXAMPLE\nPASSWORD='correct-horse-battery'\n");
        assert_eq!(
            hits.iter().map(|h| (h.line, h.kind)).collect::<Vec<_>>(),
            vec![(3, "aws_access_key"), (4, "hardcoded_credential")]
        );
        for h in &hits {
            assert!(h.preview.chars().count() <= 4, "{h:?}");
            assert!(
                !"AKIAIOSFODNN7EXAMPLEcorrect-horse-battery".contains(&h.preview)
                    || h.preview.contains('*')
            );
        }
        assert_eq!(mask("abc"), "****");
        assert_eq!(mask("abcdefghijklmnop"), "ab**");
        assert_eq!(mask(""), "****");
        // A hostile line does not slow it down or crash.
        let long = format!("{} password={}", "a".repeat(100_000), "b".repeat(100_000));
        let _ = scan(&long);
        let many = "token=".repeat(50_000);
        let _ = scan(&many);
        let _ = redact(&many);
    }
}
