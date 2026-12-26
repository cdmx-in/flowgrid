//! Where an IP address is, from a GeoLite2-City database the operator downloads: read from local
//! disk, never over the network. It is looked up when a page is read, so nothing of it is stored.

use maxminddb::{Reader, geoip2};
use std::net::IpAddr;
use std::sync::Arc;

/// The database, if there is one. Without it no address has a location.
#[derive(Clone, Default)]
pub struct GeoIp(Option<Arc<Reader<Vec<u8>>>>);

impl GeoIp {
    /// A database that cannot be read is said once and does not stop the server.
    // ponytail: read once, whole, into memory (about 60 MB): restart to take up a new download.
    pub fn open(path: Option<&str>) -> Self {
        let Some(path) = path.filter(|p| !p.is_empty()) else {
            return Self::default();
        };
        match Reader::open_readfile(path) {
            Ok(reader) => Self(Some(Arc::new(reader))),
            Err(error) => {
                tracing::warn!(path, %error, "IP addresses are shown without a location: the GeoIP database cannot be read");
                Self::default()
            }
        }
    }

    /// "Mumbai, India", or the country alone. Nothing for an address that is not on the public
    /// internet, or that the database does not know.
    pub fn location(&self, address: &str) -> Option<String> {
        let ip = address.parse::<IpAddr>().ok()?.to_canonical();
        let reader = self.0.as_ref().filter(|_| crate::net::is_public(ip))?;
        let found = reader.lookup(ip).ok()?.decode::<geoip2::City>().ok()??;
        let country = found.country.names.english?;
        Some(match found.city.names.english {
            Some(city) => format!("{city}, {country}"),
            None => country.to_owned(),
        })
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn text(out: &mut Vec<u8>, s: &str) {
        out.push(0x40 | s.len() as u8); // a string of up to 28 bytes
        out.extend_from_slice(s.as_bytes());
    }

    fn map(out: &mut Vec<u8>, entries: u8) {
        out.push(0xe0 | entries);
    }

    fn names(out: &mut Vec<u8>, key: &str, english: &str) {
        text(out, key);
        map(out, 1);
        text(out, "names");
        map(out, 1);
        text(out, "en");
        text(out, english);
    }

    /// A database in the MaxMind format, made here so that none is committed. It has one record,
    /// for the addresses 0.0.0.0 to 127.255.255.255, and nothing for the other half.
    pub fn database(city: Option<&str>) -> Vec<u8> {
        // One node of two 24-bit records: the record at the start of the data, and "none".
        let mut db = vec![0, 0, 17, 0, 0, 1];
        db.extend_from_slice(&[0; 16]);
        map(&mut db, 1 + u8::from(city.is_some()));
        if let Some(city) = city {
            names(&mut db, "city", city);
        }
        names(&mut db, "country", "India");
        db.extend_from_slice(b"\xab\xcd\xefMaxMind.com");
        map(&mut db, 8);
        // uint16 is 0xa0, uint32 0xc0, both with their length; uint64 is an extended type.
        for (key, value) in [
            ("binary_format_major_version", &[0xa1, 2][..]),
            ("binary_format_minor_version", &[0xa0]),
            ("build_epoch", &[0x01, 2, 1]),
            ("ip_version", &[0xa1, 4]),
            ("node_count", &[0xc1, 1]),
            ("record_size", &[0xa1, 24]),
        ] {
            text(&mut db, key);
            db.extend_from_slice(value);
        }
        text(&mut db, "database_type");
        text(&mut db, "GeoLite2-City");
        text(&mut db, "description");
        map(&mut db, 0);
        db
    }

    fn of(database: Vec<u8>) -> GeoIp {
        GeoIp(Some(Arc::new(Reader::from_source(database).unwrap())))
    }

    #[test]
    fn a_public_address_has_a_city_and_a_country_or_the_country_alone() {
        let geo = of(database(Some("Mumbai")));
        for address in ["1.1.1.1", "8.8.8.8", "::ffff:8.8.8.8"] {
            assert_eq!(geo.location(address).as_deref(), Some("Mumbai, India"));
        }
        // Not in the database; not public although the database has a record there; no address.
        for address in [
            "208.67.222.222",
            "10.0.0.1",
            "127.0.0.1",
            "100.64.0.1",
            "192.168.1.1",
            "::1",
            "2606:4700:4700::1111",
            "unknown",
            "",
        ] {
            assert_eq!(geo.location(address), None, "{address}");
        }
        let geo = of(database(None));
        assert_eq!(geo.location("1.1.1.1").as_deref(), Some("India"));
    }

    #[test]
    fn a_database_that_is_not_there_gives_no_locations() {
        let not_one = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        for path in [None, Some(""), Some("/nonexistent/x.mmdb"), Some(not_one)] {
            assert_eq!(GeoIp::open(path).location("1.1.1.1"), None, "{path:?}");
        }
    }
}
