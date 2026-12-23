//! The binary on real sockets: readiness, `healthcheck`, and the metrics token, with plain HTTP
//! and with TLS. Needs neither Docker nor the network.

use anyhow::{Context, ensure};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_millgate");
const TOKEN: &str = "z7Qw-this-is-a-metrics-token-of-40-chars";

struct Server {
    child: Child,
    output: Arc<Mutex<String>>,
    dir: PathBuf,
    port: u16,
    tls: bool,
}

fn free_port() -> anyhow::Result<u16> {
    Ok(std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port())
}

/// A client that takes any certificate: only the tests' own servers are asked.
fn client() -> anyhow::Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .no_proxy()
        .tls_danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(5))
        .build()?)
}

impl Server {
    /// Starts `millgate server`. With `tls`, a certificate that is for another name.
    fn start(tls: bool, env: &[(&str, &str)]) -> anyhow::Result<Self> {
        let port = free_port()?;
        let dir =
            std::env::temp_dir().join(format!("millgate-health-{}-{port}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let mut args = vec![
            "server".to_owned(),
            "--data-dir".into(),
            dir.join("data").display().to_string(),
            "--listen".into(),
            format!("127.0.0.1:{port}"),
        ];
        if tls {
            let made =
                rcgen::generate_simple_self_signed(vec!["millgate.example.internal".to_owned()])?;
            std::fs::write(dir.join("cert.pem"), made.cert.pem())?;
            std::fs::write(dir.join("key.pem"), made.signing_key.serialize_pem())?;
            for (flag, file) in [("--tls-cert", "cert.pem"), ("--tls-key", "key.pem")] {
                args.extend([flag.to_owned(), dir.join(file).display().to_string()]);
            }
        }
        let mut command = Command::new(BIN);
        command
            .args(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in [
            "MILLGATE_LISTEN",
            "MILLGATE_TLS_CERT",
            "MILLGATE_METRICS_TOKEN",
            "MILLGATE_METRICS_TOKEN_FILE",
        ] {
            command.env_remove(name);
        }
        command.envs(env.iter().copied());
        let mut child = command.spawn()?;
        let output = Arc::new(Mutex::new(String::new()));
        let out: Box<dyn std::io::Read + Send> = Box::new(child.stdout.take().context("stdout")?);
        let err: Box<dyn std::io::Read + Send> = Box::new(child.stderr.take().context("stderr")?);
        for pipe in [out, err] {
            let output = output.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    if let Ok(mut all) = output.lock() {
                        all.push_str(&line);
                        all.push('\n');
                    }
                }
            });
        }
        Ok(Self {
            child,
            output,
            dir,
            port,
            tls,
        })
    }

    fn url(&self, path: &str) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        format!("{scheme}://127.0.0.1:{}{path}", self.port)
    }

    fn output(&self) -> String {
        self.output.lock().map(|o| o.clone()).unwrap_or_default()
    }

    fn listen(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    async fn wait(&mut self) -> anyhow::Result<()> {
        let http = client()?;
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            ensure!(
                self.child.try_wait()?.is_none(),
                "the server exited: {}",
                self.output()
            );
            if http
                .get(self.url("/healthz"))
                .send()
                .await
                .is_ok_and(|r| r.status() == 200)
            {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        anyhow::bail!("the server did not come up: {}", self.output())
    }

    async fn status(&self, path: &str, bearer: Option<&str>) -> anyhow::Result<(u16, String)> {
        let mut request = client()?.get(self.url(path));
        if let Some(token) = bearer {
            request = request.bearer_auth(token);
        }
        let response = request.send().await?;
        Ok((response.status().as_u16(), response.text().await?))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Check {
    ok: bool,
    stdout: String,
    stderr: String,
    took: Duration,
}

/// `millgate healthcheck`, as a container's HEALTHCHECK would run it.
fn healthcheck(args: &[&str], env: &[(&str, &str)]) -> anyhow::Result<Check> {
    let mut command = Command::new(BIN);
    command.arg("healthcheck").args(args);
    for name in [
        "MILLGATE_LISTEN",
        "MILLGATE_TLS_CERT",
        "HTTPS_PROXY",
        "HTTP_PROXY",
    ] {
        command.env_remove(name);
    }
    let began = Instant::now();
    let out = command.envs(env.iter().copied()).output()?;
    Ok(Check {
        ok: out.status.success(),
        stdout: String::from_utf8(out.stdout)?,
        stderr: String::from_utf8(out.stderr)?,
        took: began.elapsed(),
    })
}

#[tokio::test]
async fn the_healthcheck_says_ready_for_a_server_that_is() -> anyhow::Result<()> {
    let mut server = Server::start(false, &[])?;
    server.wait().await?;
    let flag = healthcheck(&["--listen", &server.listen()], &[])?;
    assert!(flag.ok, "{}", flag.stderr);
    assert_eq!(
        (flag.stdout.as_str(), flag.stderr.as_str()),
        ("ready\n", "")
    );
    // The address the way the image sets it: from the environment, and for every address.
    let env = healthcheck(&[], &[("MILLGATE_LISTEN", &server.listen())])?;
    assert!(env.ok, "{}", env.stderr);
    let all = healthcheck(
        &[],
        &[("MILLGATE_LISTEN", &format!("0.0.0.0:{}", server.port))],
    )?;
    assert!(all.ok, "{}", all.stderr);
    // Not through a proxy, whatever the environment says.
    let proxied = healthcheck(
        &["--listen", &server.listen()],
        &[("HTTP_PROXY", "http://127.0.0.1:9")],
    )?;
    assert!(proxied.ok, "{}", proxied.stderr);
    // A server with no certificate is not asked with TLS.
    let wrong = healthcheck(&["--listen", &server.listen(), "--tls"], &[])?;
    assert!(!wrong.ok && wrong.took < Duration::from_secs(4));
    Ok(())
}

#[tokio::test]
async fn the_healthcheck_fails_when_nothing_answers() -> anyhow::Result<()> {
    let mut server = Server::start(false, &[])?;
    server.wait().await?;
    let listen = server.listen();
    drop(server);
    let check = healthcheck(&["--listen", &listen], &[])?;
    assert!(!check.ok);
    assert_eq!(check.stdout, "");
    assert_eq!(check.stderr.lines().count(), 1, "{}", check.stderr);
    assert!(check.took < Duration::from_secs(4), "{:?}", check.took);
    Ok(())
}

#[tokio::test]
async fn the_healthcheck_gives_up_after_three_seconds() -> anyhow::Result<()> {
    // Accepts the connection and says nothing, as a stuck server would.
    let silent = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = silent.local_addr()?.to_string();
    let held = std::thread::spawn(move || {
        let kept: Vec<_> = silent.incoming().take(1).flatten().collect();
        std::thread::sleep(Duration::from_secs(6));
        drop(kept);
    });
    let check = healthcheck(&["--listen", &address], &[])?;
    assert!(!check.ok);
    assert!(check.stderr.contains("within 3 s"), "{}", check.stderr);
    assert!(
        (Duration::from_millis(2800)..Duration::from_millis(4500)).contains(&check.took),
        "{:?}",
        check.took
    );
    held.join()
        .map_err(|_| anyhow::anyhow!("listener thread"))?;
    Ok(())
}

#[tokio::test]
async fn the_healthcheck_asks_only_this_host() -> anyhow::Result<()> {
    // Another machine's address, with TLS (no certificate check) and without: refused before
    // anything is sent. Asking it would take the whole 3 seconds, so being quick shows it.
    for args in [
        ["--listen", "192.0.2.1:8443", "--tls"],
        ["--listen", "[2001:db8::1]:8080", ""],
    ] {
        let args: Vec<&str> = args.into_iter().filter(|a| !a.is_empty()).collect();
        let check = healthcheck(&args, &[])?;
        assert!(!check.ok);
        assert_eq!(check.stdout, "");
        assert!(
            check.stderr.contains("not an address of this host"),
            "{}",
            check.stderr
        );
        assert!(check.took < Duration::from_secs(1), "{:?}", check.took);
    }
    // Also when the address comes from the environment, as in the image.
    let check = healthcheck(
        &[],
        &[
            ("MILLGATE_LISTEN", "198.51.100.9:8080"),
            ("MILLGATE_TLS_CERT", "x"),
        ],
    )?;
    assert!(!check.ok && check.stderr.contains("not an address of this host"));
    Ok(())
}

#[tokio::test]
async fn the_healthcheck_reads_at_most_a_kilobyte() -> anyhow::Result<()> {
    // A server that refuses with a kilobyte and a bit, promises a megabyte, and then stalls. If
    // the whole body were waited for, the check would end at its 3 second limit instead.
    let fake = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = fake.local_addr()?.to_string();
    let held = std::thread::spawn(move || -> std::io::Result<()> {
        use std::io::{Read, Write};
        let (mut stream, _) = fake.accept()?;
        let mut request = [0u8; 1024];
        let _ = stream.read(&mut request)?;
        stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\ncontent-type: application/json\r\ncontent-length: 1000000\r\n\r\n")?;
        stream.write_all(&[b'x'; 1100])?;
        std::thread::sleep(Duration::from_secs(5));
        Ok(())
    });
    let check = healthcheck(&["--listen", &address], &[])?;
    assert!(!check.ok);
    assert_eq!(check.stderr, "millgate: not ready: unknown\n");
    assert!(check.took < Duration::from_millis(2000), "{:?}", check.took);
    held.join()
        .map_err(|_| anyhow::anyhow!("listener thread"))??;
    Ok(())
}

#[tokio::test]
async fn the_healthcheck_says_which_check_fails_and_nothing_else() -> anyhow::Result<()> {
    let mut server = Server::start(false, &[])?;
    server.wait().await?;
    // The data directory goes away under the running server.
    std::fs::remove_dir_all(server.dir.join("data"))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (code, body) = server.status("/readyz", None).await?;
        if code == 503 {
            assert_eq!(body, r#"{"status":"not_ready","failing":"data_dir"}"#);
            break;
        }
        ensure!(Instant::now() < deadline, "still ready");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    // Alive all the while.
    assert_eq!(server.status("/healthz", None).await?.0, 200);
    let check = healthcheck(&["--listen", &server.listen()], &[])?;
    assert!(!check.ok);
    assert_eq!(check.stderr, "millgate: not ready: data_dir\n");
    assert!(!check.stderr.contains(&server.dir.display().to_string()));
    Ok(())
}

#[tokio::test]
async fn health_works_over_tls_and_so_does_the_healthcheck() -> anyhow::Result<()> {
    let mut server = Server::start(true, &[])?;
    server.wait().await?;
    // No session, no token, and a certificate for another name.
    assert_eq!(
        server.status("/readyz", None).await?,
        (200, r#"{"status":"ready"}"#.into())
    );
    assert_eq!(server.status("/healthz", None).await?.0, 200);
    let listen = server.listen();
    let flag = healthcheck(&["--listen", &listen, "--tls"], &[])?;
    assert!(flag.ok, "{}", flag.stderr);
    assert_eq!(flag.stdout, "ready\n");
    // The image's server has MILLGATE_TLS_CERT in its environment, and so has its check.
    let env = healthcheck(
        &["--listen", &listen],
        &[("MILLGATE_TLS_CERT", "/tls/cert.pem")],
    )?;
    assert!(env.ok, "{}", env.stderr);
    // Plain HTTP to a TLS port is no answer, and it ends at once, not at the limit.
    let plain = healthcheck(&["--listen", &listen], &[])?;
    assert!(!plain.ok);
    assert!(plain.stderr.contains("--tls"), "{}", plain.stderr);
    assert!(plain.took < Duration::from_secs(4), "{:?}", plain.took);
    Ok(())
}

#[test]
fn a_short_metrics_token_stops_the_server_and_is_not_repeated() -> anyhow::Result<()> {
    let short = "kR3-short-but-secret";
    // One character short of 32, and one that is long but has a space in it.
    let spaced = "kR3 long but with spaces in it, secret";
    for token in [short, "k2345678901234567890123456789ab", spaced] {
        let mut server = Server::start(false, &[("MILLGATE_METRICS_TOKEN", token)])?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let code = loop {
            if let Some(status) = server.child.try_wait()? {
                break status;
            }
            ensure!(Instant::now() < deadline, "the server kept running");
            std::thread::sleep(Duration::from_millis(50));
        };
        assert!(!code.success());
        std::thread::sleep(Duration::from_millis(200));
        let output = server.output();
        assert!(output.contains("metrics token must be"), "{output}");
        assert!(!output.contains(token), "{output}");
    }
    Ok(())
}

#[tokio::test]
async fn metrics_ask_for_the_token_and_the_token_stays_out_of_the_logs() -> anyhow::Result<()> {
    // Off by default.
    let mut off = Server::start(false, &[])?;
    off.wait().await?;
    assert_eq!(off.status("/metrics", None).await?.0, 404);
    assert_eq!(off.status("/metrics", Some(TOKEN)).await?.0, 404);
    drop(off);

    // From the environment.
    let mut on = Server::start(false, &[("MILLGATE_METRICS_TOKEN", TOKEN)])?;
    on.wait().await?;
    assert_eq!(on.status("/metrics", None).await?.0, 401);
    assert_eq!(
        on.status("/metrics", Some("wrong-token-wrong-token-wrong-token-1"))
            .await?
            .0,
        401
    );
    let (code, text) = on.status("/metrics", Some(TOKEN)).await?;
    assert_eq!(code, 200);
    assert!(text.contains("# TYPE millgate_runs gauge"));
    assert!(!text.contains(TOKEN));
    assert!(!on.output().contains(TOKEN), "{}", on.output());
    // `--help` names the variable, and never shows what is in it.
    let help = Command::new(BIN)
        .args(["server", "--help"])
        .env("MILLGATE_METRICS_TOKEN", TOKEN)
        .output()?;
    assert!(!String::from_utf8_lossy(&help.stdout).contains(TOKEN));
    drop(on);

    // From a file, with the newline that an editor adds.
    let file = std::env::temp_dir().join(format!("millgate-token-{}", std::process::id()));
    std::fs::write(&file, format!("{TOKEN}\n"))?;
    let path = file.display().to_string();
    // Readable by others, as an editor leaves it: it works, and the log says to close it.
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644))?;
    }
    let mut from_file = Server::start(false, &[("MILLGATE_METRICS_TOKEN_FILE", &path)])?;
    from_file.wait().await?;
    assert_eq!(from_file.status("/metrics", Some(TOKEN)).await?.0, 200);
    assert!(
        from_file.output().contains("readable by group or others"),
        "{}",
        from_file.output()
    );
    assert!(!from_file.output().contains(TOKEN));
    drop(from_file);
    // Closed to others: nothing to say.
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600))?;
    }
    let mut closed = Server::start(false, &[("MILLGATE_METRICS_TOKEN_FILE", &path)])?;
    closed.wait().await?;
    assert_eq!(closed.status("/metrics", Some(TOKEN)).await?.0, 200);
    assert!(
        !closed.output().contains("readable by"),
        "{}",
        closed.output()
    );
    std::fs::remove_file(file)?;
    Ok(())
}
