//! Network state (M8 step 1): per-process IP -> domain map from DNS-Client answers, and per-second
//! byte buckets per connection, so a download is one row a second instead of thousands of events.
//! Metadata only: addresses, ports and byte COUNTS; packet contents are never seen.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;

/// FILETIME ticks per second.
const TICKS: i64 = 10_000_000;
/// Distinct (pid, ip) answers kept; the oldest half is dropped when the map is full.
const DNS_CAP: usize = 20_000;
/// Open buckets kept; everything is flushed when the map is full (a port scan, not normal traffic).
const BUCKET_CAP: usize = 20_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Proto {
    Tcp,
    Udp,
}

impl Proto {
    pub fn as_str(self) -> &'static str {
        match self {
            Proto::Tcp => "tcp",
            Proto::Udp => "udp",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConnKey {
    pub pid: u32,
    pub proto: Proto,
    pub remote: IpAddr,
    pub rport: u16,
    pub send: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bucket {
    /// Whole second (FILETIME / 10^7) the bytes belong to.
    pub sec: i64,
    /// Timestamp of the first event in the bucket.
    pub ts: i64,
    pub bytes: u64,
    pub packets: u32,
    pub local_port: u16,
}

#[derive(Default)]
pub struct NetState {
    dns: HashMap<(u32, IpAddr), Arc<str>>,
    /// Any process' answer, for connections made by a process whose own lookup we did not see
    /// (a lookup done by a service on its behalf).
    dns_any: HashMap<IpAddr, Arc<str>>,
    buckets: HashMap<ConnKey, Bucket>,
    geo_started: bool,
}

/// The addresses in a DNS-Client `QueryResults` string such as
/// `type: 5 www.x.com-c-3.edgekey.net;2.17.117.222;`. CNAME entries (`type: ...`) are skipped.
pub fn parse_results(results: &str) -> Vec<IpAddr> {
    results
        .split(';')
        .filter(|s| !s.starts_with("type:"))
        .filter_map(|s| s.trim().parse::<IpAddr>().ok())
        .collect()
}

impl NetState {
    /// Remembers that `name` resolved to the addresses in `results` for `pid`.
    pub fn note_dns(&mut self, pid: u32, name: &str, results: &str) {
        let name: Arc<str> = Arc::from(name.trim_end_matches('.'));
        for ip in parse_results(results) {
            if self.dns.len() >= DNS_CAP {
                let drop: Vec<_> = self.dns.keys().take(DNS_CAP / 2).copied().collect();
                for k in drop {
                    self.dns.remove(&k);
                }
                self.dns_any.clear();
            }
            self.dns.insert((pid, ip), Arc::clone(&name));
            self.dns_any.insert(ip, Arc::clone(&name));
        }
    }

    pub fn domain_for(&self, pid: u32, ip: IpAddr) -> Option<Arc<str>> {
        self.dns
            .get(&(pid, ip))
            .or_else(|| self.dns_any.get(&ip))
            .cloned()
    }

    /// Adds traffic; returns the previous bucket of this connection when the second changed.
    pub fn add_traffic(
        &mut self,
        key: ConnKey,
        ts: i64,
        bytes: u64,
        local_port: u16,
    ) -> Option<(ConnKey, Bucket)> {
        let sec = ts.div_euclid(TICKS);
        let mut flushed = None;
        if self.buckets.len() >= BUCKET_CAP && !self.buckets.contains_key(&key) {
            // Never hold unbounded state; the caller drains `flush_all` on the next purge.
            return Some((
                key,
                Bucket {
                    sec,
                    ts,
                    bytes,
                    packets: 1,
                    local_port,
                },
            ));
        }
        match self.buckets.get_mut(&key) {
            Some(b) if b.sec == sec => {
                b.bytes += bytes;
                b.packets += 1;
            }
            Some(b) => {
                let old = std::mem::replace(
                    b,
                    Bucket {
                        sec,
                        ts,
                        bytes,
                        packets: 1,
                        local_port,
                    },
                );
                flushed = Some((key, old));
            }
            None => {
                self.buckets.insert(
                    key,
                    Bucket {
                        sec,
                        ts,
                        bytes,
                        packets: 1,
                        local_port,
                    },
                );
            }
        }
        flushed
    }

    /// Buckets whose second is older than `now_sec` (they can not grow any more).
    pub fn flush_older(&mut self, now_sec: i64) -> Vec<(ConnKey, Bucket)> {
        let old: Vec<ConnKey> = self
            .buckets
            .iter()
            .filter(|(_, b)| b.sec < now_sec)
            .map(|(k, _)| k.clone())
            .collect();
        old.into_iter()
            .filter_map(|k| self.buckets.remove(&k).map(|b| (k, b)))
            .collect()
    }

    /// Removes and returns the open bucket of `key`.
    pub fn take(&mut self, key: &ConnKey) -> Option<Bucket> {
        self.buckets.remove(key)
    }

    pub fn flush_all(&mut self) -> Vec<(ConnKey, Bucket)> {
        self.buckets.drain().collect()
    }

    /// True the first time it is called: the caller then starts loading the geo databases.
    pub fn first_traffic(&mut self) -> bool {
        !std::mem::replace(&mut self.geo_started, true)
    }

    pub fn open_buckets(&self) -> usize {
        self.buckets.len()
    }

    pub fn dns_entries(&self) -> usize {
        self.dns.len()
    }
}

/// FILETIME ticks -> whole seconds.
pub fn sec_of(ts: i64) -> i64 {
    ts.div_euclid(TICKS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(send: bool) -> ConnKey {
        ConnKey {
            pid: 7,
            proto: Proto::Tcp,
            remote: "1.2.3.4".parse().unwrap(),
            rport: 443,
            send,
        }
    }

    #[test]
    fn results_skip_cnames_and_keep_both_families() {
        let r = "type: 5 www.microsoft.com-c-3.edgekey.net;2.17.117.222;2606:4700:10::6814:179a;";
        let ips = parse_results(r);
        assert_eq!(ips.len(), 2);
        assert!(ips.contains(&"2.17.117.222".parse().unwrap()));
        assert!(parse_results("").is_empty());
    }

    #[test]
    fn a_domain_is_found_for_the_asking_process_then_for_any() {
        let mut n = NetState::default();
        n.note_dns(7, "example.com.", "93.184.216.34;");
        let ip: IpAddr = "93.184.216.34".parse().unwrap();
        assert_eq!(&*n.domain_for(7, ip).unwrap(), "example.com");
        assert_eq!(&*n.domain_for(9, ip).unwrap(), "example.com");
        assert!(n.domain_for(7, "8.8.8.8".parse().unwrap()).is_none());
    }

    #[test]
    fn traffic_in_one_second_is_one_bucket_and_the_next_second_flushes_it() {
        let mut n = NetState::default();
        let t = 100 * TICKS;
        assert!(n.add_traffic(key(true), t, 10, 5000).is_none());
        assert!(n.add_traffic(key(true), t + 1000, 20, 5000).is_none());
        assert!(n.add_traffic(key(false), t + 1000, 99, 5000).is_none());
        let (k, b) = n.add_traffic(key(true), t + TICKS, 5, 5000).unwrap();
        assert!(k.send);
        assert_eq!((b.bytes, b.packets, b.sec), (30, 2, 100));
        // The recv bucket is still open until its second passes.
        assert_eq!(n.open_buckets(), 2);
        let rest = n.flush_older(102);
        assert_eq!(rest.len(), 2);
        assert_eq!(n.open_buckets(), 0);
    }
}
