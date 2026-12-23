//! The checkout step. It is fixed here and nothing in a repository or a project changes it.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// git in a container of its own, pinned by digest.
pub const IMAGE: &str =
    "alpine/git@sha256:9715cfe170c5ace9f686bf65e325bca30296b8ad7ba20a910e4db2df17a224d5";

/// The URL, commit and depth arrive as `$1` to `$3`, never as part of the script. The
/// `chmod` lets a step image that runs as another user write to the workspace and caches.
const SCRIPT: &str = r#"set -e
g() { git -c core.hooksPath=/dev/null -c core.fsmonitor=false \
  -c protocol.file.allow=never -c protocol.ext.allow=never "$@"; }
g init -q .
g remote add -- origin "$1"
if [ "$3" = 0 ]; then
  g fetch -q --no-recurse-submodules origin '+refs/heads/*:refs/remotes/origin/*' '+refs/tags/*:refs/tags/*'
  g fetch -q --no-recurse-submodules -- origin "$2"
else
  g fetch -q --no-recurse-submodules --no-tags --depth "$3" -- origin "$2"
fi
g checkout -q --detach FETCH_HEAD
chmod -R a+rwX .
if [ -d /cache ]; then chmod a+rwX /cache/*; fi"#;

pub fn command(repo_url: &str, commit: &str, depth: u32) -> Vec<String> {
    let commit = if commit.is_empty() { "HEAD" } else { commit };
    ["/bin/sh", "-c", SCRIPT, "sh", repo_url, commit]
        .map(String::from)
        .into_iter()
        .chain([depth.to_string()])
        .collect()
}

/// The token goes into git's configuration through the environment: it is in no argument,
/// no URL and not in `.git/config`.
pub fn credential(repo_url: &str, token: &str) -> Vec<String> {
    if token.is_empty() {
        return Vec::new();
    }
    // Bitbucket takes its access tokens as the password of this user name, GitHub's as that one.
    let user = if repo_url.starts_with("https://bitbucket.org/") {
        "x-token-auth"
    } else {
        "x-access-token"
    };
    let basic = STANDARD.encode(format!("{user}:{token}"));
    vec![
        "GIT_CONFIG_COUNT=1".to_owned(),
        format!("GIT_CONFIG_KEY_0=http.{repo_url}.extraheader"),
        format!("GIT_CONFIG_VALUE_0=Authorization: Basic {basic}"),
    ]
}

pub fn env() -> Vec<String> {
    let mut env = vec![
        "GIT_TERMINAL_PROMPT=0".to_owned(),
        "GIT_ALLOW_PROTOCOL=https".to_owned(),
        "HOME=/tmp".to_owned(),
    ];
    // The clone goes through the same proxy as the runner.
    for name in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "NO_PROXY",
        "http_proxy",
        "https_proxy",
        "no_proxy",
    ] {
        if let Ok(value) = std::env::var(name) {
            env.push(format!("{name}={value}"));
        }
    }
    env
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::process::Command;

    #[test]
    fn bitbucket_takes_its_own_user_name() {
        let header = |url: &str| super::credential(url, "tok").pop().unwrap_or_default();
        // base64 of x-token-auth:tok, and of x-access-token:tok
        assert!(header("https://bitbucket.org/a/b.git").ends_with("eC10b2tlbi1hdXRoOnRvaw=="));
        assert!(header("https://github.com/a/b").ends_with("eC1hY2Nlc3MtdG9rZW46dG9r"));
        assert!(super::credential("https://bitbucket.org/a/b.git", "").is_empty());
    }

    /// Runs the real script with the host's git against a server that records the request.
    #[test]
    fn the_token_is_sent_and_not_stored() -> anyhow::Result<()> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/o/r.git", listener.local_addr()?);
        let server = std::thread::spawn(move || -> std::io::Result<String> {
            let (mut stream, _) = listener.accept()?;
            let mut head = [0u8; 4096];
            let n = stream.read(&mut head)?;
            stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )?;
            Ok(String::from_utf8_lossy(&head[..n]).into_owned())
        });
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("target/test-data/clone-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let args = super::command(&url, "", 1);
        let env = super::credential(&url, "ghs_sekrit");
        let out = Command::new(&args[0])
            .args(&args[1..])
            .current_dir(&dir)
            .env("GIT_ALLOW_PROTOCOL", "http")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("HOME", &dir)
            .env("NO_PROXY", "127.0.0.1")
            .envs(env.iter().filter_map(|e| e.split_once('=')))
            .output()?;
        assert!(!out.status.success());
        let request = server.join().map_err(|_| anyhow::anyhow!("server"))??;
        // base64 of x-access-token:ghs_sekrit
        assert!(
            request.contains("Authorization: Basic eC1hY2Nlc3MtdG9rZW46Z2hzX3Nla3JpdA=="),
            "{request}"
        );
        let config = std::fs::read_to_string(dir.join(".git/config"))?;
        assert!(
            !config.contains("sekrit") && !config.contains("eC1h"),
            "{config}"
        );
        assert!(!String::from_utf8_lossy(&out.stderr).contains("eC1h"));
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
