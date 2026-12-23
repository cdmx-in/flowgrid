//! `flowgrid healthcheck`: for the container's HEALTHCHECK, because the image has no shell,
//! curl or wget. Asks this host's server for `/readyz`, prints one line, exits 0 or 1.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

/// Hard limit for the whole check, connecting included.
const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(clap::Args)]
pub struct Options {
    /// The address the server listens on, as for `server`
    #[arg(long, env = "FLOWGRID_LISTEN", default_value = "127.0.0.1:8080")]
    listen: SocketAddr,
    /// The server has a certificate. Also assumed when FLOWGRID_TLS_CERT is set
    #[arg(long)]
    tls: bool,
}

/// Most of an answer that is read. Ours is about 45 bytes.
const MAX_BODY: usize = 1024;

/// Whether this host has the address. A UDP socket "connected" to an address sends nothing, but
/// the kernel picks the source address for it, and that is the address itself only when it is
/// one of this host's own.
fn is_local(ip: IpAddr) -> bool {
    let any: IpAddr = if ip.is_ipv4() {
        Ipv4Addr::UNSPECIFIED.into()
    } else {
        Ipv6Addr::UNSPECIFIED.into()
    };
    std::net::UdpSocket::bind((any, 0))
        .and_then(|socket| socket.connect((ip, 9)).map(|()| socket))
        .and_then(|socket| socket.local_addr())
        .is_ok_and(|local| local.ip() == ip)
}

/// The address to ask. "Every address" means the loopback of that kind. Any other address must
/// be one of this host's: this asks the server that runs here, and with TLS it does not check
/// the certificate, so it must never be talked into asking another machine.
fn target(listen: SocketAddr) -> anyhow::Result<SocketAddr> {
    let ip = match listen.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(ip) if ip.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
        ip => ip,
    };
    anyhow::ensure!(
        ip.is_loopback() || is_local(ip),
        "{ip} is not an address of this host, and only the server on this host is asked"
    );
    Ok(SocketAddr::new(ip, listen.port()))
}

pub async fn run(options: Options) -> anyhow::Result<()> {
    let tls = options.tls || std::env::var_os("FLOWGRID_TLS_CERT").is_some_and(|v| !v.is_empty());
    let address = target(options.listen)?;
    let scheme = if tls { "https" } else { "http" };
    // The certificate is not checked, and that is all right here. It is made for a name, and
    // this asks an address on this host. The only thing sent is `GET /readyz`: no cookie, no
    // credential, nothing that a listener impersonating the server could use. A check that
    // needs the CA file or the name in the certificate would fail for the wrong reasons.
    // `no_proxy`: HTTPS_PROXY must never carry a check of this host.
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .tls_danger_accept_invalid_certs(tls)
        .build()?;
    let ask = async {
        let mut response = client
            .get(format!("{scheme}://{address}/readyz"))
            .send()
            .await?;
        let ready = response.status().is_success();
        // Only a refusal has anything to read, and not more than a kilobyte of it.
        let mut body = Vec::new();
        while !ready && body.len() < MAX_BODY {
            let Some(chunk) = response.chunk().await? else {
                break;
            };
            body.extend_from_slice(&chunk[..chunk.len().min(MAX_BODY - body.len())]);
        }
        anyhow::Ok((
            ready,
            serde_json::from_slice::<serde_json::Value>(&body).ok(),
        ))
    };
    // One limit for all of it: connecting, the handshake, the answer and reading it.
    let answer = tokio::time::timeout(TIMEOUT, ask).await;
    match answer {
        Ok(Ok((true, _))) => {
            println!("ready");
            Ok(())
        }
        Ok(Ok((false, body))) => {
            let check = body
                .as_ref()
                .and_then(|b| b["failing"].as_str())
                .filter(|c| c.len() < 32 && c.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
            anyhow::bail!("not ready: {}", check.unwrap_or("unknown"))
        }
        Ok(Err(_)) => anyhow::bail!(
            "no answer on {address} (a server with a certificate needs --tls or FLOWGRID_TLS_CERT)"
        ),
        Err(_) => anyhow::bail!("no answer from {address} within {} s", TIMEOUT.as_secs()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> anyhow::Result<String> {
        Ok(target(s.parse()?)?.to_string())
    }

    #[test]
    fn every_address_becomes_the_loopback() -> anyhow::Result<()> {
        assert_eq!(t("0.0.0.0:8080")?, "127.0.0.1:8080");
        assert_eq!(t("[::]:8443")?, "[::1]:8443");
        assert_eq!(t("127.0.0.1:1")?, "127.0.0.1:1");
        assert_eq!(t("[::1]:2")?, "[::1]:2");
        Ok(())
    }

    #[test]
    fn only_this_hosts_own_addresses_are_asked() -> anyhow::Result<()> {
        // Documentation addresses: nobody has them, so they stand for another machine.
        for other in [
            "192.0.2.1:9",
            "203.0.113.7:8080",
            "[2001:db8::1]:8080",
            "8.8.8.8:443",
        ] {
            let error = t(other).err().map(|e| e.to_string()).unwrap_or_default();
            assert!(
                error.contains("not an address of this host"),
                "{other}: {error}"
            );
        }
        // An address of this host that is not the loopback: the one a route to elsewhere uses.
        let own = std::net::UdpSocket::bind("0.0.0.0:0")
            .and_then(|s| s.connect("192.0.2.1:9").map(|()| s))
            .and_then(|s| s.local_addr())
            .map(|a| a.ip());
        if let Ok(ip) = own {
            assert_eq!(t(&format!("{ip}:8443"))?, format!("{ip}:8443"));
        }
        Ok(())
    }
}
