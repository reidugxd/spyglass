//! Offline IP lookups (M8 step 1).
//!
//! Data: "IP to Country Lite" and "IP to ASN Lite" by DB-IP (https://db-ip.com), CC BY 4.0, bundled
//! gzip-compressed in `data/`. Attribution required wherever the results are shown: "IP Geolocation
//! by DB-IP". NOTHING here ever contacts a server: an IP address of a connection the user is
//! watching is never sent anywhere.
//!
//! Honesty: the country is where the address block is REGISTERED. CDNs and clouds announce blocks
//! that serve users in many countries, so a "US" next to a CDN address does not say where the server
//! physically is. Labels in the UI say "registered in", not "located in".

use maxminddb::{Reader, geoip2};
use std::io::Read;
use std::net::IpAddr;
use std::sync::OnceLock;

static GLOBAL: OnceLock<Geo> = OnceLock::new();
static COUNTRY_GZ: &[u8] = include_bytes!("../data/dbip-country-lite.mmdb.gz");
static ASN_GZ: &[u8] = include_bytes!("../data/dbip-asn-lite.mmdb.gz");

pub const ATTRIBUTION: &str = "IP Geolocation by DB-IP";
pub const ATTRIBUTION_URL: &str = "https://db-ip.com";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GeoInfo {
    /// Two-letter country code where the address block is registered.
    pub country: Option<String>,
    pub asn: Option<u32>,
    pub org: Option<String>,
}

pub struct Geo {
    country: Option<Reader<Vec<u8>>>,
    asn: Option<Reader<Vec<u8>>>,
}

fn open(gz: &[u8]) -> Option<Reader<Vec<u8>>> {
    let mut raw = Vec::with_capacity(gz.len() * 2);
    flate2::read::GzDecoder::new(gz)
        .read_to_end(&mut raw)
        .ok()?;
    Reader::from_source(raw).ok()
}

impl Geo {
    /// Decompresses both databases (about 20 MB, tens of milliseconds): call it off the UI thread.
    pub fn load() -> Geo {
        Geo {
            country: open(COUNTRY_GZ),
            asn: open(ASN_GZ),
        }
    }

    /// The shared instance, loaded on first use (blocks while it loads).
    pub fn global() -> &'static Geo {
        GLOBAL.get_or_init(Geo::load)
    }

    /// The shared instance if it has finished loading; never blocks.
    pub fn try_global() -> Option<&'static Geo> {
        GLOBAL.get()
    }

    /// Starts loading on a background thread (idempotent), so the first lookup does not stall.
    pub fn preload() {
        if GLOBAL.get().is_none() {
            let _ = std::thread::Builder::new()
                .name("geo-load".into())
                .spawn(|| {
                    Geo::global();
                });
        }
    }

    pub fn lookup(&self, ip: IpAddr) -> GeoInfo {
        if is_private(ip) {
            return GeoInfo::default();
        }
        let mut info = GeoInfo::default();
        if let Some(r) = &self.country
            && let Ok(res) = r.lookup(ip)
            && let Ok(Some(c)) = res.decode::<geoip2::Country>()
        {
            info.country = c.country.iso_code.map(str::to_owned);
        }
        if let Some(r) = &self.asn
            && let Ok(res) = r.lookup(ip)
            && let Ok(Some(a)) = res.decode::<geoip2::Isp>()
        {
            info.asn = a.autonomous_system_number;
            info.org = a.autonomous_system_organization.map(str::to_owned);
        }
        info
    }
}

/// Addresses that are not on the internet: loopback, private ranges, link-local, unspecified.
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            a.is_loopback()
                || a.is_private()
                || a.is_link_local()
                || a.is_unspecified()
                || a.is_broadcast()
                || a.octets()[0] == 100 && (64..128).contains(&a.octets()[1]) // CGNAT 100.64/10
        }
        IpAddr::V6(a) => {
            a.is_loopback()
                || a.is_unspecified()
                || (a.segments()[0] & 0xfe00) == 0xfc00 // unique local fc00::/7
                || (a.segments()[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn well_known_addresses_resolve_offline() {
        let g = Geo::load();
        let dns = g.lookup("8.8.8.8".parse().unwrap());
        assert_eq!(dns.country.as_deref(), Some("US"));
        assert_eq!(dns.asn, Some(15169), "{dns:?}");
        assert!(
            dns.org
                .as_deref()
                .unwrap_or("")
                .to_lowercase()
                .contains("google")
        );
    }

    #[test]
    fn private_and_loopback_addresses_are_never_looked_up() {
        let g = Geo::load();
        for ip in [
            "127.0.0.1",
            "192.168.1.5",
            "10.0.0.2",
            "169.254.1.1",
            "100.64.1.1",
            "::1",
            "fe80::1",
            "fd00::1",
        ] {
            let ip: IpAddr = ip.parse().unwrap();
            assert!(is_private(ip), "{ip}");
            assert_eq!(g.lookup(ip), GeoInfo::default());
        }
        assert!(!is_private("1.1.1.1".parse().unwrap()));
    }
}

#[cfg(test)]
mod size_probe {
    use super::*;

    /// Numbers for the "embedded or separate file" decision. Run:
    /// cargo test -p tracer-geo --release -- --ignored --nocapture size_probe
    #[test]
    #[ignore]
    fn size_probe() {
        let raw_len = |gz: &[u8]| {
            let mut raw = Vec::new();
            flate2::read::GzDecoder::new(gz)
                .read_to_end(&mut raw)
                .unwrap();
            raw.len()
        };
        let (c, a) = (raw_len(COUNTRY_GZ), raw_len(ASN_GZ));
        let t = std::time::Instant::now();
        let g = Geo::load();
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let _ = g.lookup("8.8.8.8".parse().unwrap());
        println!(
            "geo: embedded gz {:.1} MB (country {:.1} + asn {:.1}); decompressed in memory {:.1} MB; load {:.0} ms",
            (COUNTRY_GZ.len() + ASN_GZ.len()) as f64 / 1_048_576.0,
            COUNTRY_GZ.len() as f64 / 1_048_576.0,
            ASN_GZ.len() as f64 / 1_048_576.0,
            (c + a) as f64 / 1_048_576.0,
            ms
        );
    }
}
