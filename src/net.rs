//! What "loopback" means, once: plain http and a server without TLS are allowed there and
//! nowhere else.

use std::net::IpAddr;

/// `localhost`, or an address of this machine, written as a URL writes it (IPv6 in brackets). An
/// IPv4 address mapped into IPv6 is its IPv4 address: `::ffff:127.0.0.1` is loopback, and
/// `::ffff:169.254.169.254` is the cloud metadata address, however it is written.
pub fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback())
}

pub fn is_loopback(url: &reqwest::Url) -> bool {
    url.host_str().is_some_and(is_loopback_host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_is_this_machine_and_nothing_else() {
        for yes in [
            "localhost",
            "LOCALHOST",
            "127.0.0.1",
            "127.9.9.9",
            "::1",
            "[::1]",
            "::ffff:127.0.0.1",
        ] {
            assert!(is_loopback_host(yes), "{yes}");
        }
        for no in [
            "example.com",
            "10.0.0.1",
            "0.0.0.0",
            "192.168.1.1",
            "::ffff:10.0.0.1",
            "localhost.example.com",
            "169.254.169.254",
            "",
        ] {
            assert!(!is_loopback_host(no), "{no}");
        }
        let url = |text: &str| reqwest::Url::parse(text).unwrap();
        assert!(is_loopback(&url("http://localhost:8080/x")));
        assert!(is_loopback(&url("http://[::1]:8080")));
        assert!(!is_loopback(&url("http://example.com")));
    }
}
