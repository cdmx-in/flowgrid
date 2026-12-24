//! The files a step named under `artifacts:`. A container of the runner's own reads the
//! workspace and writes a `.tar.gz` to its output; the runner counts and hashes it on the way
//! to a file of its own, and uploads that. The container is in `docker.rs`, this is the rest.

use super::Server;
use anyhow::ensure;
use aws_lc_rs::digest::{Context, SHA256};
use reqwest::{StatusCode, header};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// Longest the packing and the upload of one step's files may take together, and the longest one
/// upload request may. The client's own 30 s is for small requests.
pub const TRANSFER: Duration = Duration::from_secs(900);

/// Runs in the workspace. `$1` is the most files, `$2` the most bytes of them, the rest are the
/// paths, each with the shell's `*` and `?`. With nothing to keep it writes nothing.
///
/// Fixed: a path from the pipeline is only ever one argument, and the unquoted `$pattern` with
/// an empty `IFS` expands its wildcards and nothing else. A symbolic link is never followed:
/// a match that is one, or is reached through one, is left out, and below a matched directory
/// only regular files are taken, and nothing under a `.git`. The list `tar` reads has one file
/// a line, so a line break anywhere in a name fails the step, and every line starts with `./`,
/// so none is taken for an option.
///
/// A file the container cannot read, such as one of mode 600 that another user wrote, is left
/// out and named: the container has no capabilities, and is not to get the one that reads
/// anything, which would also open any file of the host by its handle.
const SCRIPT: &str = r#"max_files=$1 max_bytes=$2
shift 2
say() { printf 'flowgrid: %s\n' "$1" >&2; }
list=$(mktemp) || exit 1
root=$(pwd -P)
nl='
'
IFS=
for pattern in "$@"; do
  found=
  for match in $pattern; do
    [ -e "$match" ] || [ -L "$match" ] || continue
    case "$match" in *"$nl"*) say "a file name holds a line break"; exit 1 ;; esac
    case "/$match/" in */./*|*/../*|*/.git/*) continue ;; esac
    if [ "$(readlink -f -- "$match")" != "$root/$match" ]; then
      say "$match: a symbolic link, or reached through one: not kept"
      continue
    fi
    if [ -n "$(find "./$match" -name "*$nl*" | head -c 1)" ]; then
      say "$match: a file name holds a line break"
      exit 1
    fi
    find "./$match" -name .git -prune -o -type f -print >> "$list" ||
      say "$match: part of it cannot be read: left out"
    odd=$(find "./$match" -name .git -prune -o ! -type f ! -type d -print | wc -l)
    [ "$odd" -eq 0 ] || say "$match: $odd symbolic links or special files left out"
    found=1
  done
  [ -n "$found" ] || say "$pattern: nothing to keep"
done
sort -u -o "$list" "$list" || exit 1
readable=$(mktemp) || exit 1
while read -r file; do
  if { true < "$file"; } 2>/dev/null; then
    printf '%s\n' "$file"
  else
    say "$file: cannot be read by the packing container: left out"
  fi
done < "$list" > "$readable"
list=$readable
count=$(wc -l < "$list")
[ "$count" -gt 0 ] || exit 0
if [ "$count" -gt "$max_files" ]; then
  say "more than $max_files files"
  exit 1
fi
total=$(tr '\n' '\0' < "$list" | xargs -0 stat -c %s -- | awk '{ n += $1 } END { printf "%.0f", n }')
if [ "$total" -gt "$max_bytes" ]; then
  say "the files are $total bytes, more than the $max_bytes the server takes"
  exit 1
fi
say "keeping $count files, $total bytes"
tar -czf - -T "$list""#;

pub fn command(max_files: u64, max_bytes: u64, paths: &[String]) -> Vec<String> {
    let limits = [max_files.to_string(), max_bytes.to_string()];
    shell(SCRIPT, limits.into_iter().chain(paths.iter().cloned()))
}

/// Succeeds if each argument is a directory below the working one, reached through no link.
///
/// A cache's path is a name in the workspace, which a link there turns into any directory of
/// the container that mounts the cache: `/bin`, and the packing container's own `sh` is the
/// build's. So this looks first, in a container that mounts no cache.
const PLAIN_DIRS: &str = r#"root=$(pwd -P)
for dir in "$@"; do
  [ -d "$dir" ] && [ "$(readlink -f -- "$dir")" = "$root/$dir" ] || exit 1
done"#;

pub fn plain_dirs(dirs: impl Iterator<Item = String>) -> Vec<String> {
    shell(PLAIN_DIRS, dirs)
}

fn shell(script: &str, args: impl Iterator<Item = String>) -> Vec<String> {
    ["/bin/sh", "-c", script, "sh"]
        .map(String::from)
        .into_iter()
        .chain(args)
        .collect()
}

/// The archive as it arrives, in a file only the runner reads, counted and hashed. The file
/// goes when this does.
pub struct Sink {
    file: tokio::fs::File,
    path: PathBuf,
    size: u64,
    max: u64,
    digest: Context,
}

/// What names the runner's temporary files, so that a start can remove those a crash left.
const SUFFIX: &str = ".artifact.tmp";

impl Sink {
    pub async fn create(dir: &Path, name: &str, max: u64) -> std::io::Result<Self> {
        let path = dir.join(format!("{name}{SUFFIX}"));
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .await?;
        Ok(Self {
            file,
            path,
            size: 0,
            max,
            digest: Context::new(&SHA256),
        })
    }

    pub async fn write(&mut self, data: &[u8]) -> anyhow::Result<()> {
        self.size += data.len() as u64;
        ensure!(
            self.size <= self.max,
            "the archive is larger than the {} bytes the server takes",
            self.max
        );
        self.digest.update(data);
        self.file.write_all(data).await?;
        Ok(())
    }

    /// All of it is written: where it is, how long, and its SHA-256.
    pub async fn close(&mut self) -> std::io::Result<(&Path, u64, String)> {
        self.file.flush().await?;
        let digest = self.digest.clone().finish();
        Ok((&self.path, self.size, crate::hash::hex(digest.as_ref())))
    }
}

impl Drop for Sink {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Removes what a runner that was killed left behind.
pub fn remove_stale(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().ends_with(SUFFIX) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// What became of an upload.
pub enum Sent {
    Kept,
    /// The server will not have it, and says why.
    Not(String),
    /// The server has no room for it: nothing the step did.
    Full(String),
    /// The run is no longer ours, or the server will not talk to this runner.
    Gone,
}

/// Sends the archive of the step at `step_path`, again and again while the server cannot be
/// reached.
pub async fn upload(
    server: &Server,
    step_path: &str,
    file: &Path,
    size: u64,
    sha256: &str,
) -> std::io::Result<Sent> {
    loop {
        let request = server
            .post(&format!("{step_path}/artifact?sha256={sha256}"))
            .timeout(TRANSFER)
            .header(header::CONTENT_LENGTH, size)
            .body(tokio::fs::File::open(file).await?);
        match request.send().await {
            Ok(r) if r.status().is_success() => return Ok(Sent::Kept),
            Ok(r) => match r.status() {
                StatusCode::UNAUTHORIZED | StatusCode::UPGRADE_REQUIRED | StatusCode::CONFLICT => {
                    return Ok(Sent::Gone);
                }
                status
                    if status.is_client_error() || status == StatusCode::INSUFFICIENT_STORAGE =>
                {
                    let why = r.json::<serde_json::Value>().await.ok();
                    let why = why.and_then(|v| v["error"]["message"].as_str().map(str::to_owned));
                    let why = why.unwrap_or_else(|| status.to_string());
                    return Ok(if status == StatusCode::INSUFFICIENT_STORAGE {
                        Sent::Full(why)
                    } else {
                        Sent::Not(why)
                    });
                }
                status => tracing::warn!(%status, "server error, will retry the upload"),
            },
            Err(error) => tracing::warn!(%error, "upload failed, will retry"),
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::super::archive::{self, Limits};
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};

    /// Runs a command of ours with the host's shell and tools in `dir`. As root, without the
    /// right to read what a file's mode forbids, which the container does not have either.
    fn run(dir: &Path, args: &[String]) -> Output {
        let root = std::fs::metadata("/proc/self").is_ok_and(|m| m.uid() == 0);
        let mut command = if root {
            let mut command = Command::new("setpriv");
            command.args(["--bounding-set=-dac_override,-dac_read_search", "--"]);
            command.arg(&args[0]);
            command
        } else {
            Command::new(&args[0])
        };
        command
            .args(&args[1..])
            .current_dir(dir)
            .output()
            .expect("sh")
    }

    /// Runs the real packing script.
    fn pack(dir: &Path, files: u64, bytes: u64, paths: &[&str]) -> (bool, Vec<u8>, String) {
        let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
        let out = run(dir, &super::command(files, bytes, &paths));
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        (out.status.success(), out.stdout, said)
    }

    fn names(archive: &[u8]) -> Vec<String> {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
        let mut names: Vec<String> = tar
            .entries()
            .expect("entries")
            .map(|e| {
                e.expect("entry")
                    .path()
                    .expect("path")
                    .display()
                    .to_string()
            })
            .map(|p| p.trim_start_matches("./").to_owned())
            .collect();
        names.sort();
        names
    }

    fn workspace(name: &str) -> anyhow::Result<PathBuf> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("target/test-data/{name}-{}", std::process::id()));
        let dir = root.join("ws");
        for (file, content) in [
            ("dist/app", "app"),
            ("dist/sub/lib", "lib"),
            ("a.log", "a"),
            ("b.log", "bb"),
            ("my reports/r 1.txt", "r"),
            (".git/config", "secret-ish"),
            (".env.sample", "x"),
            ("$(touch pwned)", "x"),
            ("dist/vendor/.git/config", "secret-ish"),
        ] {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap_or(&dir))?;
            std::fs::write(path, content)?;
        }
        std::fs::write(root.join("outside"), "host file")?;
        symlink("..", dir.join("up"))?;
        symlink(root.join("outside"), dir.join("dist/leak"))?;
        symlink("dist", dir.join("latest"))?;
        Ok(dir)
    }

    fn remove(dir: &Path) -> anyhow::Result<()> {
        std::fs::remove_dir_all(dir.parent().unwrap_or(dir))?;
        Ok(())
    }

    #[test]
    fn it_keeps_files_and_directories_and_expands_wildcards() -> anyhow::Result<()> {
        let dir = workspace("pack")?;
        let (ok, archive, said) = pack(
            &dir,
            100,
            1000,
            &["dist", "*.log", "a.log", "my reports", "nothing/here"],
        );
        assert!(ok, "{said}");
        assert_eq!(
            names(&archive),
            [
                "a.log",
                "b.log",
                "dist/app",
                "dist/sub/lib",
                "my reports/r 1.txt"
            ]
        );
        assert!(said.contains("keeping 5 files, 10 bytes"), "{said}");
        assert!(said.contains("nothing/here: nothing to keep"), "{said}");
        assert!(said.contains("dist: 1 symbolic links"), "{said}");
        archive::check(
            &archive[..],
            Limits {
                bytes: 1000,
                entries: 100,
            },
        )?;
        // A name that looks like a command is a name.
        let (ok, archive, said) = pack(&dir, 100, 1000, &["$(touch pwned)"]);
        assert!(ok, "{said}");
        assert_eq!(names(&archive), ["$(touch pwned)"]);
        assert!(!dir.join("pwned").exists());
        // Nothing matched: no archive, and no failure.
        let (ok, archive, said) = pack(&dir, 100, 1000, &["target/*"]);
        assert!(ok && archive.is_empty(), "{said}");
        remove(&dir)
    }

    #[test]
    fn a_link_is_never_followed_and_git_is_never_kept() -> anyhow::Result<()> {
        let dir = workspace("links")?;
        for path in [
            "up",
            "up/outside",
            "up/ws/a.log",
            "latest",
            "latest/app",
            "dist/leak",
            ".git",
            "..",
        ] {
            let (ok, archive, said) = pack(&dir, 100, 1000, &[path]);
            assert!(ok && archive.is_empty(), "{path}: {said}");
        }
        // Wildcards that reach the links, the parent and `.git`.
        let (ok, archive, said) = pack(&dir, 100, 1000, &["*/outside", ".*", "l*/*"]);
        assert!(ok, "{said}");
        assert_eq!(names(&archive), [".env.sample"], "{said}");
        remove(&dir)
    }

    #[test]
    fn the_counts_and_sizes_are_limits() -> anyhow::Result<()> {
        let dir = workspace("limits")?;
        let (ok, archive, said) = pack(&dir, 1, 1000, &["dist"]);
        assert!(!ok && archive.is_empty(), "{said}");
        assert!(said.contains("more than 1 files"), "{said}");
        let (ok, archive, said) = pack(&dir, 100, 5, &["dist"]);
        assert!(!ok && archive.is_empty(), "{said}");
        assert!(said.contains("6 bytes, more than the 5"), "{said}");
        std::fs::write(dir.join("dist/a\nb"), "x")?;
        let (ok, archive, said) = pack(&dir, 100, 1000, &["dist"]);
        assert!(!ok && archive.is_empty(), "{said}");
        assert!(said.contains("line break"), "{said}");
        remove(&dir)
    }

    #[test]
    fn a_name_cannot_add_lines_to_the_list_or_options_to_tar() -> anyhow::Result<()> {
        let dir = workspace("names")?;
        // A directory whose name ends a line of the list and starts one of its own.
        let parent = dir.join("x\n.git");
        std::fs::create_dir_all(&parent)?;
        std::fs::write(parent.join("config"), "x")?;
        for path in ["*/config", "x*/*"] {
            let (ok, archive, said) = pack(&dir, 100, 1000, &[path]);
            assert!(!ok && archive.is_empty(), "{path}: {said}");
            assert!(said.contains("line break"), "{said}");
        }
        std::fs::remove_dir_all(parent)?;
        for name in ["-C", "--checkpoint-action=exec=touch pwned"] {
            std::fs::write(dir.join(name), "o")?;
        }
        let (ok, archive, said) = pack(&dir, 100, 1000, &["-*"]);
        assert!(ok, "{said}");
        assert_eq!(
            names(&archive),
            ["--checkpoint-action=exec=touch pwned", "-C"]
        );
        assert!(!dir.join("pwned").exists());
        remove(&dir)
    }

    #[test]
    fn what_cannot_be_read_is_left_out_and_named() -> anyhow::Result<()> {
        let dir = workspace("modes")?;
        let mode = |file: &str, mode| {
            std::fs::set_permissions(dir.join(file), std::fs::Permissions::from_mode(mode))
        };
        std::fs::create_dir_all(dir.join("dist/private"))?;
        std::fs::write(dir.join("dist/private/key"), "k")?;
        mode("dist/app", 0)?;
        mode("dist/private", 0)?;
        let (ok, archive, said) = pack(&dir, 100, 1000, &["dist"]);
        mode("dist/private", 0o700)?;
        assert!(ok, "{said}");
        assert_eq!(names(&archive), ["dist/sub/lib"], "{said}");
        assert!(said.contains("./dist/app: cannot be read"), "{said}");
        assert!(said.contains("dist: part of it cannot be read"), "{said}");
        remove(&dir)
    }

    #[test]
    fn long_names_are_one_file_to_the_script_and_the_check_alike() -> anyhow::Result<()> {
        let dir = workspace("longnames")?;
        let deep = dir.join("long").join("d".repeat(150));
        std::fs::create_dir_all(&deep)?;
        for i in 0..5 {
            std::fs::write(deep.join(i.to_string()), "x")?;
        }
        // The same files twice over are counted once.
        let (ok, archive, said) = pack(&dir, 5, 1000, &["long", "long"]);
        assert!(ok, "{said}");
        let limits = Limits {
            bytes: 1000,
            entries: 5,
        };
        assert_eq!(archive::check(&archive[..], limits)?, 5);
        remove(&dir)
    }

    #[test]
    fn a_cache_is_mounted_only_on_a_plain_directory() -> anyhow::Result<()> {
        let dir = workspace("caches")?;
        symlink("/bin", dir.join("bin"))?;
        let plain = |dirs: &[&str]| {
            let dirs = dirs.iter().map(|d| (*d).to_owned());
            run(&dir, &super::plain_dirs(dirs)).status.success()
        };
        assert!(plain(&["dist", "dist/sub"]));
        // A link, a way through one, a file, and nothing at all.
        for bad in ["bin", "latest", "latest/sub", "up/ws", "a.log", "absent"] {
            assert!(!plain(&["dist", bad]), "{bad}");
        }
        remove(&dir)
    }

    #[tokio::test]
    async fn the_file_stops_at_the_limit_and_goes_when_done() -> anyhow::Result<()> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("target/test-data/sink-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let mut sink = super::Sink::create(&dir, "s", 4).await?;
        sink.write(b"abcd").await?;
        let (path, size, sha256) = sink.close().await?;
        assert_eq!(std::fs::read(path)?, b"abcd");
        assert_eq!((size, sha256), (4, crate::hash::sha256_hex(b"abcd")));
        assert!(sink.write(b"e").await.is_err());
        drop(sink);
        assert_eq!(std::fs::read_dir(&dir)?.count(), 0);
        std::fs::write(dir.join("x.artifact.tmp"), "left")?;
        std::fs::write(dir.join("runner.json"), "{}")?;
        super::remove_stale(&dir);
        assert_eq!(std::fs::read_dir(&dir)?.count(), 1);
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }

    #[tokio::test]
    async fn a_server_with_no_room_is_told_apart_from_a_refusal() -> anyhow::Result<()> {
        use super::{Sent, StatusCode};
        let file = workspace("noroom")?.join("archive");
        std::fs::write(&file, b"a")?;
        for (code, full) in [
            (StatusCode::INSUFFICIENT_STORAGE, true),
            (StatusCode::UNPROCESSABLE_ENTITY, false),
        ] {
            let app = axum::Router::new()
                .fallback(move || async move { (code, r#"{"error":{"message":"why"}}"#) });
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let base = format!("http://{}", listener.local_addr()?);
            tokio::spawn(async move { axum::serve(listener, app).await });
            let server = super::Server {
                client: super::super::client(&base, None)?,
                base,
                credential: String::new(),
            };
            match super::upload(&server, "runs/1/steps/1", &file, 1, "0").await? {
                Sent::Full(why) => assert!(full && why == "why", "{code}: {why}"),
                Sent::Not(why) => assert!(!full && why == "why", "{code}: {why}"),
                Sent::Kept | Sent::Gone => panic!("{code}"),
            }
        }
        Ok(())
    }
}
