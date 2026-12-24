//! What sits between the network and the routes: who the client is behind a reverse proxy, and
//! how much time and how many requests one client may take.

use axum::body::Body;
use axum::http::HeaderMap;
use futures_util::StreamExt;
use std::net::IpAddr;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// A network, such as `10.0.0.0/8` or `::1/128`: the proxies whose `X-Forwarded-For` is believed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cidr {
    network: IpAddr,
    bits: u8,
}

impl FromStr for Cidr {
    type Err = String;

    /// `address/prefix`, or an address alone for just that one.
    fn from_str(text: &str) -> Result<Self, String> {
        let (address, bits) = match text.split_once('/') {
            Some((address, bits)) => (address, Some(bits)),
            None => (text, None),
        };
        let network = IpAddr::from_str(address.trim())
            .map_err(|_| format!("{text:?} is not an address or a network such as 10.0.0.0/8"))?
            .to_canonical();
        let widest = if network.is_ipv4() { 32 } else { 128 };
        let bits = match bits {
            None => widest,
            Some(bits) => bits
                .trim()
                .parse::<u8>()
                .ok()
                .filter(|bits| *bits <= widest)
                .ok_or_else(|| format!("{text:?}: the prefix is 0 to {widest}"))?,
        };
        Ok(Cidr { network, bits })
    }
}

impl Cidr {
    pub fn contains(&self, ip: IpAddr) -> bool {
        // The same address, written as IPv4 or as IPv4 mapped into IPv6, is one address.
        match (self.network, ip.to_canonical()) {
            (IpAddr::V4(net), IpAddr::V4(ip)) => {
                let mask = u32::MAX.checked_shl(32 - u32::from(self.bits)).unwrap_or(0);
                u32::from(net) & mask == u32::from(ip) & mask
            }
            (IpAddr::V6(net), IpAddr::V6(ip)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.bits))
                    .unwrap_or(0);
                u128::from(net) & mask == u128::from(ip) & mask
            }
            _ => false,
        }
    }
}

/// Who the client is. The peer of the connection, unless the peer is one of our `proxies`: then
/// the right-most address of `X-Forwarded-For` that is not a proxy itself. Everything to the left
/// of it is what the client wrote and is never read, so a forged header changes nothing; and a
/// header that arrives from anyone else is not read at all.
pub fn client_address(peer: IpAddr, proxies: &[Cidr], headers: &HeaderMap) -> IpAddr {
    let trusted = |ip: IpAddr| proxies.iter().any(|net| net.contains(ip));
    if !trusted(peer) {
        return peer;
    }
    let forwarded: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .collect();
    let mut client = peer;
    for entry in forwarded.into_iter().rev() {
        // Not an address: stop at the last hop that was one, never guess past it.
        let Ok(ip) = IpAddr::from_str(entry.trim()) else {
            break;
        };
        client = ip;
        if !trusted(ip) {
            break;
        }
    }
    client
}

/// The time and the room one client may take.
#[derive(Clone)]
pub struct Limits {
    /// All of a request's body, from the moment the request is taken up. A body that is slow to
    /// arrive holds a task and its buffer until it is done or this is over.
    pub body: Duration,
    /// The same for a runner's upload of kept files, which is much larger than any other body.
    pub upload: Duration,
    /// Requests being served at once. A request over it is answered 503 at once, not queued.
    pub in_flight: Arc<Semaphore>,
    /// Of those, the ones whose body is still on its way from a caller not yet known: anyone can
    /// make the server wait for one, so they may not take every place. Over it: 503.
    // ponytail: one pool for all addresses, so one address can still fill it and hold up other
    // writes and webhooks. A count per client address if that happens; a proxy that buffers
    // bodies, as nginx does, stops it today.
    pub arriving: Arc<Semaphore>,
    /// Open log streams (server-sent events). They last, so they are counted apart.
    pub streams: Arc<Semaphore>,
    /// Whole logs being redacted for an agent. Each costs a core and several times its size in
    /// memory, so the rest wait their turn.
    pub redacting: Arc<Semaphore>,
}

/// A 30 s body is a log chunk of 256 KiB at 70 kbit/s, or a webhook of 1 MiB at 280 kbit/s.
const BODY_SECS: u64 = 30;
/// 100 MiB, the largest upload by default, at 1.4 Mbit/s.
const UPLOAD_SECS: u64 = 600;
/// A Flowgrid for a team answers a few requests a second; this is what a mistake or an attack
/// takes before the server says "busy" instead of running out of memory or file descriptors.
const IN_FLIGHT: usize = 512;
/// Half: the other half stays for reads and for runners, whatever arrives.
const ARRIVING: usize = IN_FLIGHT / 2;
const STREAMS: usize = 256;
const REDACTING: usize = 2;

impl Default for Limits {
    fn default() -> Self {
        Limits {
            body: Duration::from_secs(BODY_SECS),
            upload: Duration::from_secs(UPLOAD_SECS),
            in_flight: Arc::new(Semaphore::new(IN_FLIGHT)),
            arriving: Arc::new(Semaphore::new(ARRIVING)),
            streams: Arc::new(Semaphore::new(STREAMS)),
            redacting: Arc::new(Semaphore::new(REDACTING)),
        }
    }
}

/// `body`, ending in a `TimedOut` error if it has not arrived within `within` of now. `hold`
/// is let go when all of it has arrived, or when it is dropped.
pub fn bounded(body: Body, within: Duration, hold: Option<OwnedSemaphorePermit>) -> Body {
    let deadline = tokio::time::Instant::now() + within;
    // `true`: the error was given, and that is the end.
    let source = (body.into_data_stream(), false, hold);
    Body::from_stream(futures_util::stream::unfold(
        source,
        move |(mut data, over, hold)| async move {
            if over {
                return None;
            }
            match tokio::time::timeout_at(deadline, data.next()).await {
                Ok(Some(chunk)) => Some((chunk, (data, false, hold))),
                Ok(None) => None,
                Err(_) => {
                    let late = std::io::Error::from(std::io::ErrorKind::TimedOut);
                    Some((Err(axum::Error::new(late)), (data, true, hold)))
                }
            }
        },
    ))
}

/// Whether reading a body failed because `bounded` ran out of time. The error is wrapped more
/// than once on its way out, so the whole chain of causes is looked at.
pub fn timed_out(error: &axum::Error) -> bool {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(e) = cause {
        if e.downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::TimedOut)
        {
            return true;
        }
        cause = e.source();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn cidr(text: &str) -> Cidr {
        text.parse().unwrap()
    }

    fn forwarded(values: &[&str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for value in values {
            headers.append("x-forwarded-for", value.parse().unwrap());
        }
        headers
    }

    #[test]
    fn a_network_contains_what_its_prefix_says() {
        assert!(cidr("10.0.0.0/8").contains(ip("10.255.0.1")));
        assert!(!cidr("10.0.0.0/8").contains(ip("11.0.0.1")));
        assert!(cidr("192.168.1.7").contains(ip("192.168.1.7")));
        assert!(!cidr("192.168.1.7").contains(ip("192.168.1.8")));
        assert!(cidr("0.0.0.0/0").contains(ip("203.0.113.9")));
        assert!(cidr("fd00::/8").contains(ip("fd12::1")));
        assert!(!cidr("fd00::/8").contains(ip("fe80::1")));
        // IPv4 mapped into IPv6 is the IPv4 address, whichever way either side is written.
        assert!(cidr("10.0.0.0/8").contains(ip("::ffff:10.1.2.3")));
        // Different families never match.
        assert!(!cidr("10.0.0.0/8").contains(ip("fd00::1")));
        for bad in [
            "10.0.0.0/33",
            "::1/129",
            "10.0.0/8",
            "proxy",
            "10.0.0.0/x",
            "",
        ] {
            assert!(bad.parse::<Cidr>().is_err(), "{bad}");
        }
    }

    /// The case of the review: behind a reverse proxy every client was the proxy.
    #[test]
    fn the_forwarded_address_is_read_only_from_a_trusted_proxy() {
        let proxies = [cidr("10.0.0.0/8")];
        let header = forwarded(&["203.0.113.9"]);
        // The proxy says who called.
        assert_eq!(
            client_address(ip("10.0.0.2"), &proxies, &header),
            ip("203.0.113.9")
        );
        // Anyone else saying the same is not believed: the peer is the client.
        assert_eq!(
            client_address(ip("198.51.100.4"), &proxies, &header),
            ip("198.51.100.4")
        );
        // With no proxy trusted at all, as before: the header is not read.
        assert_eq!(client_address(ip("10.0.0.2"), &[], &header), ip("10.0.0.2"));
        // A trusted proxy that sends no header is the client of its own request.
        assert_eq!(
            client_address(ip("10.0.0.2"), &proxies, &HeaderMap::new()),
            ip("10.0.0.2")
        );
    }

    #[test]
    fn a_chain_of_proxies_ends_at_the_right_most_address_that_is_not_one() {
        let proxies = [cidr("10.0.0.0/8"), cidr("fd00::/8")];
        // The client wrote the left part. The two proxies added what they saw, on the right.
        let chain = forwarded(&["1.1.1.1, 66.66.66.66", "203.0.113.9, 10.0.0.7"]);
        assert_eq!(
            client_address(ip("10.0.0.2"), &proxies, &chain),
            ip("203.0.113.9")
        );
        // Several header lines are one list, in order.
        let lines = forwarded(&["66.66.66.66", "203.0.113.9", "fd00::7"]);
        assert_eq!(
            client_address(ip("10.0.0.2"), &proxies, &lines),
            ip("203.0.113.9")
        );
        // Spoofed entries on the left of the real client change nothing, even a trusted one.
        let forged = forwarded(&["10.9.9.9, 203.0.113.9"]);
        assert_eq!(
            client_address(ip("10.0.0.2"), &proxies, &forged),
            ip("203.0.113.9")
        );
        // Every hop is a proxy: the first of them is as far as the chain goes.
        let inside = forwarded(&["10.0.0.9, 10.0.0.8"]);
        assert_eq!(
            client_address(ip("10.0.0.2"), &proxies, &inside),
            ip("10.0.0.9")
        );
        // Not an address: stop at the hop before it, never guess.
        let junk = forwarded(&["203.0.113.9, unknown, 10.0.0.7"]);
        assert_eq!(
            client_address(ip("10.0.0.2"), &proxies, &junk),
            ip("10.0.0.7")
        );
        let all_junk = forwarded(&["unknown"]);
        assert_eq!(
            client_address(ip("10.0.0.2"), &proxies, &all_junk),
            ip("10.0.0.2")
        );
        // The peer may be written IPv4-mapped.
        assert_eq!(
            client_address(ip("::ffff:10.0.0.2"), &proxies, &chain),
            ip("203.0.113.9")
        );
    }

    #[tokio::test]
    async fn a_body_that_stops_coming_ends_in_an_error_not_a_hang() {
        let stalled = Body::from_stream(futures_util::stream::unfold(0, |n| async move {
            if n == 0 {
                Some((Ok::<_, std::io::Error>(axum::body::Bytes::from("a")), 1))
            } else {
                std::future::pending().await
            }
        }));
        let body = bounded(stalled, Duration::from_millis(200), None);
        let began = tokio::time::Instant::now();
        let error = axum::body::to_bytes(body, 1024).await.unwrap_err();
        assert!(timed_out(&error), "{error}");
        assert!(began.elapsed() < Duration::from_secs(5));
        // A body that arrives in time is untouched.
        let body = bounded(Body::from("hello"), Duration::from_secs(5), None);
        let bytes = axum::body::to_bytes(body, 1024).await.unwrap();
        assert_eq!(bytes.as_ref(), b"hello");
    }
}
