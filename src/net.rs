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

/// Never a service of ours, whatever an admin types: the cloud metadata services (link-local, and
/// the few that are not), the unspecified address and the broadcast address. An IPv4 address mapped
/// into IPv6 is its IPv4 address.
pub fn never_dialled(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.octets() == [100, 100, 100, 200]
        }
        IpAddr::V6(v6) => {
            v6.is_unspecified()
                || (v6.segments()[0] & 0xffc0) == 0xfe80
                || v6.segments() == [0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254]
        }
    }
}

/// An address on the public internet: what a request whose address somebody else chose may
/// reach. IPv4: none of the private, loopback, link-local, CGNAT, multicast or reserved blocks.
/// IPv6: global unicast (`2000::/3`) only, which leaves out loopback, unique-local, link-local,
/// multicast and every form that carries an IPv4 address (mapped, NAT64), and of that not the
/// tunnels (6to4, Teredo) or the documentation blocks.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_documentation()
                || a == 0
                || a >= 224
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 192 && b == 88 && c == 99)
                || (a == 198 && (b == 18 || b == 19)))
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            (s[0] & 0xe000) == 0x2000
                && s[0] != 0x2002
                && !(s[0] == 0x2001 && (s[1] < 0x0200 || s[1] == 0x0db8))
                && !(s[0] == 0x3fff && s[1] < 0x1000)
        }
    }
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

    #[test]
    fn public_is_the_internet_and_nothing_near_us() {
        let public = |text: &str| is_public(text.parse().unwrap());
        for yes in [
            "8.8.8.8",
            "1.1.1.1",
            "100.63.255.255",
            "100.128.0.1",
            "172.32.0.1",
            "2606:4700:4700::1111",
            "2a00:1450:4009::2001",
        ] {
            assert!(public(yes), "{yes}");
        }
        for no in [
            "0.0.0.0",
            "0.1.2.3",
            "10.1.2.3",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.8",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.1.1",
            "198.18.0.1",
            "224.0.0.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:8.8.8.8",
            "64:ff9b::a00:1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "fec0::1",
            "ff02::1",
            "2001::1",
            "2001:db8::1",
            "2002:a00:1::1",
            "3fff::1",
        ] {
            assert!(!public(no), "{no}");
        }
    }
}
