//! A person's picture: the one request to an address the provider, or the person through it,
//! chose. `https` only (plain `http` when the issuer itself is loopback), no redirect, little
//! time, little size, and only an address on the public internet unless the host is the
//! issuer's own, which the admin chose.

use super::{Http, R, Why, check_issuer, url_ok};
use crate::net::is_public;
use reqwest::Url;
use std::net::SocketAddr;
use std::time::Duration;

const MAX: usize = 1 << 20;
/// For the whole of it: the name lookup, the connection and the bytes.
const TIME: Duration = Duration::from_secs(5);

pub struct Picture {
    /// From the bytes, never from what the server says they are.
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// The raster formats a browser shows. No SVG: it is a document that can hold script.
fn kind(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if b.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

pub async fn fetch(http: &Http, issuer: &str, address: &str) -> R<Picture> {
    tokio::time::timeout(TIME, get(http, issuer, address))
        .await
        .map_err(|_| Why::new("the picture: timed out"))?
}

async fn get(http: &Http, issuer: &str, address: &str) -> R<Picture> {
    let loopback = check_issuer(issuer)?;
    let url = url_ok(address, loopback, "the picture address")?;
    // The scheme and port too: the issuer's own trust does not extend to another port on its
    // host, which can be a different, unrelated service.
    let own = Url::parse(issuer).is_ok_and(|i| i.origin() == url.origin());
    let client = if own {
        http.client.clone()
    } else {
        pinned(&url).await?
    };
    let bytes = http.send(client.get(url), MAX, "the picture").await?;
    let mime =
        kind(&bytes).ok_or_else(|| Why::new("the picture is not a PNG, JPEG, GIF or WebP"))?;
    Ok(Picture { mime, bytes })
}

/// A client that reaches the host at the addresses checked here and nowhere else, so that the
/// name cannot answer differently the second time. No proxy, which would look it up itself.
async fn pinned(url: &Url) -> R<reqwest::Client> {
    let host = url.host_str().unwrap_or_default();
    let port = url.port_or_known_default().unwrap_or(443);
    let found: Vec<SocketAddr> = tokio::net::lookup_host((host.trim_matches(['[', ']']), port))
        .await
        .map_err(|_| Why::new("the picture's host is not known"))?
        .collect();
    if found.is_empty() || !found.iter().all(|a| is_public(a.ip())) {
        return Err(Why::new("the picture's host is not on the public internet"));
    }
    reqwest::Client::builder()
        .user_agent(concat!("flowgrid/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .resolve_to_addrs(host, &found)
        .build()
        .map_err(|_| Why::new("no HTTP client for the picture"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bytes_say_what_a_picture_is() {
        assert_eq!(kind(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(kind(&[0xff, 0xd8, 0xff, 0xe0]), Some("image/jpeg"));
        assert_eq!(kind(b"GIF89a.."), Some("image/gif"));
        assert_eq!(kind(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        for not in [
            &b""[..],
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
            b"<?xml version=\"1.0\"?><svg/>",
            b"<html></html>",
            b"RIFF\0\0\0\0WAVE",
            b"\x89PNG",
        ] {
            assert_eq!(kind(not), None, "{not:?}");
        }
    }

    #[tokio::test]
    async fn an_address_near_us_is_refused_before_it_is_called() {
        let http = Http::new().unwrap();
        for address in [
            "https://10.0.0.1/p.png",
            "https://127.0.0.1/p.png",
            "https://[::1]/p.png",
            "https://[::ffff:169.254.169.254]/p.png",
            "https://2130706433/p.png",
            "https://localhost/p.png",
        ] {
            let why = fetch(&http, "https://idp.example.com", address).await;
            let why = why.err().map(|w| w.0).unwrap_or_default();
            assert!(why.contains("public internet"), "{address}: {why}");
        }
        for address in [
            "http://idp.example.com/p.png",
            "http://127.0.0.1/p.png",
            "data:image/png;base64,iVBORw0KGgo=",
            "file:///etc/passwd",
            "https://u:p@example.com/p.png",
            "nonsense",
        ] {
            let why = fetch(&http, "https://idp.example.com", address).await;
            assert!(why.is_err(), "{address}");
        }
    }
}
