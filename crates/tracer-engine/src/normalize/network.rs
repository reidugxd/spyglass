//! Microsoft-Windows-Kernel-Network and Microsoft-Windows-DNS-Client (M8 step 1).
//!
//! Facts verified on this machine (docs/ETW-NOTES.md "M8 network"):
//! * the HEADER pid of a Kernel-Network event is often System (4); the owning process is the payload
//!   `PID` (a UInt32, the first property);
//! * `daddr`/`saddr` are IPv4 as a UInt32 whose little-endian bytes are the octets, IPv6 as 16 bytes
//!   in network order; `dport`/`sport` are UInt16 in NETWORK byte order (swap them);
//! * for send AND receive, `daddr:dport` is the REMOTE end and `saddr:sport` the local one;
//! * only sizes and addresses exist: no packet contents are ever available or kept;
//! * DNS-Client 3008 (query completed) is logged by the asking process: `QueryName`, `QueryStatus`,
//!   `QueryResults` ("type: 5 cname;1.2.3.4;" - CNAMEs carry a `type:` prefix).

use crate::model::{Event, Kind, Op};
use crate::state::State;
use crate::state::net::{Bucket, ConnKey, Proto, sec_of};
use etw_core::record::OwnedEvent;
use etw_core::tdh::{Decoded, Value as TdhValue};
use serde_json::{Map, json};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Instant;

pub const EVT_DNS_COMPLETED: u16 = 3008;

fn addr(v: &TdhValue) -> Option<IpAddr> {
    match v {
        TdhValue::Bytes(b) if b.len() == 16 => {
            let mut a = [0u8; 16];
            a.copy_from_slice(b);
            Some(IpAddr::V6(Ipv6Addr::from(a)))
        }
        other => {
            let n = u32::try_from(other.as_u64()?).ok()?;
            Some(IpAddr::V4(Ipv4Addr::from(n.to_le_bytes())))
        }
    }
}

fn port(d: &Decoded, name: &str) -> u16 {
    d.u64(name).map_or(0, |p| (p as u16).swap_bytes())
}

/// (protocol, kind of event) of a Kernel-Network event id.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ev {
    Send,
    Recv,
    Connect,
    Close,
    Accept,
    Fail,
}

fn classify(id: u16) -> Option<(Proto, Ev)> {
    Some(match id {
        10 | 26 => (Proto::Tcp, Ev::Send),
        11 | 27 => (Proto::Tcp, Ev::Recv),
        12 | 28 => (Proto::Tcp, Ev::Connect),
        13 | 29 => (Proto::Tcp, Ev::Close),
        15 | 31 => (Proto::Tcp, Ev::Accept),
        17 => (Proto::Tcp, Ev::Fail),
        42 | 58 => (Proto::Udp, Ev::Send),
        43 | 59 => (Proto::Udp, Ev::Recv),
        _ => return None,
    })
}

/// The payload PID of a Kernel-Network event, read without decoding (the process filter uses it
/// before any TDH work).
pub fn payload_pid(user_data: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(user_data.get(..4)?.try_into().ok()?))
}

fn host_port(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Builds the event for a flushed bucket or a connect/accept.
fn make_event(
    st: &State,
    key: &ConnKey,
    op: Op,
    ts: i64,
    bucket: Option<&Bucket>,
    failed: bool,
) -> Event {
    let ip = key.remote;
    let domain = st.net.domain_for(key.pid, ip);
    let geo = tracer_geo::Geo::try_global().map(|g| g.lookup(ip));
    let host = domain
        .as_deref()
        .map_or_else(|| ip.to_string(), str::to_owned);
    let mut detail = Map::new();
    detail.insert("proto".into(), json!(key.proto.as_str()));
    detail.insert("remote_ip".into(), json!(ip.to_string()));
    detail.insert("port".into(), json!(key.rport));
    if let Some(d) = &domain {
        detail.insert("domain".into(), json!(&**d));
    }
    if tracer_geo::is_private(ip) {
        detail.insert("local_network".into(), json!(true));
    }
    if let Some(g) = geo {
        if let Some(c) = g.country {
            detail.insert("country".into(), json!(c));
        }
        if let Some(a) = g.asn {
            detail.insert("asn".into(), json!(a));
        }
        if let Some(o) = g.org {
            detail.insert("org".into(), json!(o));
        }
    }
    if let Some(b) = bucket {
        detail.insert("bytes".into(), json!(b.bytes));
        detail.insert("packets".into(), json!(b.packets));
        detail.insert("local_port".into(), json!(b.local_port));
    }
    if failed {
        detail.insert("failed".into(), json!(true));
    }
    Event {
        ts,
        pid: key.pid,
        tid: 0,
        process: st.processes.lookup(key.pid).map(|p| p.name.clone()),
        kind: Kind::Network,
        op,
        path: Some(host_port(&host, key.rport)),
        detail,
        unresolved: false,
    }
}

/// An event for a flushed bucket (also used by the pipeline's housekeeping).
pub fn bucket_event(st: &State, key: &ConnKey, b: &Bucket) -> Event {
    make_event(
        st,
        key,
        if key.send { Op::Send } else { Op::Recv },
        b.ts,
        Some(b),
        false,
    )
}

pub fn normalize(ev: &OwnedEvent, d: &Decoded, st: &mut State, _now: Instant) -> Option<Event> {
    if ev.provider() == etw_core::provider::DNS_CLIENT.guid {
        if ev.id() == EVT_DNS_COMPLETED
            && d.u64("QueryStatus") == Some(0)
            && let (Some(name), Some(results)) = (d.str("QueryName"), d.str("QueryResults"))
        {
            st.net.note_dns(ev.pid(), name, results);
        }
        return None;
    }
    if st.net.first_traffic() {
        // About 20 MB of lookup tables, decompressed on a worker thread; events before it is ready have no country.
        tracer_geo::Geo::preload();
    }
    let (proto, what) = classify(ev.id())?;
    let pid = u32::try_from(d.u64("PID")?).ok()?;
    let remote = addr(d.get("daddr")?)?;
    let rport = port(d, "dport");
    let lport = port(d, "sport");
    let key = |send| ConnKey {
        pid,
        proto,
        remote,
        rport,
        send,
    };
    match what {
        Ev::Send | Ev::Recv => {
            let bytes = d.u64("size").unwrap_or(0);
            let flushed =
                st.net
                    .add_traffic(key(what == Ev::Send), ev.timestamp(), bytes, lport)?;
            Some(bucket_event(st, &flushed.0, &flushed.1))
        }
        Ev::Connect => Some(make_event(
            st,
            &key(true),
            Op::Connect,
            ev.timestamp(),
            None,
            false,
        )),
        Ev::Accept => Some(make_event(
            st,
            &key(false),
            Op::Accept,
            ev.timestamp(),
            None,
            false,
        )),
        Ev::Fail => Some(make_event(
            st,
            &key(true),
            Op::Connect,
            ev.timestamp(),
            None,
            true,
        )),
        Ev::Close => {
            // The connection is over: its last second of bytes is reported now.
            for send in [true, false] {
                let k = key(send);
                if let Some(b) = st.net.take(&k) {
                    let e = bucket_event(st, &k, &b);
                    st.queue.push(e);
                }
            }
            None
        }
    }
}

/// The current time as FILETIME ticks.
pub fn now_filetime() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() / 100) as i64
        + 116_444_736_000_000_000
}

/// Flushes the buckets of finished seconds (the pipeline's housekeeping calls it about once a second;
/// a bucket is held one extra second because ETW delivers in batches).
pub fn flush_finished(st: &mut State, now_ts: i64) {
    for (k, b) in st.net.flush_older(sec_of(now_ts) - 1) {
        let e = bucket_event(st, &k, &b);
        st.queue.push(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4_is_little_endian_octets_and_ipv6_is_network_order_bytes() {
        // 192.168.68.52 as ETW logs it: octets in the u32's little-endian bytes.
        let n = u32::from_le_bytes([192, 168, 68, 52]);
        assert_eq!(
            addr(&TdhValue::Unsigned(u64::from(n))).unwrap().to_string(),
            "192.168.68.52"
        );
        let mut b = vec![0u8; 16];
        b[0] = 0x20;
        b[1] = 0x01;
        b[15] = 1;
        assert_eq!(addr(&TdhValue::Bytes(b)).unwrap().to_string(), "2001::1");
    }

    #[test]
    fn ports_are_swapped_from_network_order() {
        // 443 logged as 0xBB01 = 47873 (seen live).
        assert_eq!((47873u16).swap_bytes(), 443);
    }

    #[test]
    fn event_ids_map_to_protocol_and_meaning() {
        assert!(matches!(classify(10), Some((Proto::Tcp, Ev::Send))));
        assert!(matches!(classify(27), Some((Proto::Tcp, Ev::Recv))));
        assert!(matches!(classify(43), Some((Proto::Udp, Ev::Recv))));
        assert!(matches!(classify(12), Some((Proto::Tcp, Ev::Connect))));
        assert!(classify(14).is_none(), "retransmits are not used");
    }

    #[test]
    fn the_payload_pid_is_the_first_u32() {
        assert_eq!(payload_pid(&[0x34, 0x12, 0, 0, 9, 9]), Some(0x1234));
        assert_eq!(payload_pid(&[1, 2]), None);
    }
}
