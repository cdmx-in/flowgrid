//! The checkout step. It is fixed here and nothing in a repository or a project changes it.

/// git in a container of its own, pinned by digest.
pub const IMAGE: &str =
    "alpine/git@sha256:c0280cf9572316299b08544065d3bf35db65043d5e3963982ec50647d2746e26";

/// The URL arrives as `$1`, never as part of the script. The `chmod` lets a step image that
/// runs as another user write to the workspace.
const SCRIPT: &str = r#"git -c core.hooksPath=/dev/null -c core.fsmonitor=false \
  -c protocol.file.allow=never -c protocol.ext.allow=never \
  clone --depth 1 --no-recurse-submodules -- "$1" . && chmod -R a+rwX ."#;

pub fn command(repo_url: &str) -> Vec<String> {
    ["/bin/sh", "-c", SCRIPT, "sh", repo_url]
        .map(String::from)
        .to_vec()
}

pub fn env() -> Vec<String> {
    let mut env = vec![
        "GIT_TERMINAL_PROMPT=0".to_owned(),
        "GIT_ALLOW_PROTOCOL=http:https".to_owned(),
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
