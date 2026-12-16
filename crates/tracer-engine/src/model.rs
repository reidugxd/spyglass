//! The stable output model (CLAUDE.md 5.7). One `Event` serializes to one JSONL line.

use etw_core::time::filetime_to_rfc3339;
use serde::{Serialize, Serializer};
use serde_json::{Map, Value};

/// Bumped on any breaking change of the JSON shape; emitted in the `--json` header line.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Process,
    Image,
    File,
    Registry,
    Network,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Process => "process",
            Kind::Image => "image",
            Kind::File => "file",
            Kind::Registry => "registry",
            Kind::Network => "network",
        }
    }
}

/// Normalized operation names. Serialized as written (`Start`, `Load`, ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Op {
    Start,
    Stop,
    Load,
    Unload,
    /// A new file was created (NtCreateFile with CreateNewFile).
    Create,
    /// An existing file or directory was opened (or the open failed: see `detail.status`).
    Open,
    Read,
    Write,
    Delete,
    Rename,
    Link,
    CreateKey,
    OpenKey,
    DeleteKey,
    SetValue,
    DeleteValue,
    /// A connection was started (TCP connect attempt, or a failed one: `detail.failed`).
    Connect,
    /// An inbound connection was accepted / an established connection was reported.
    Accept,
    /// Bytes sent to a remote address, summed per connection per second.
    Send,
    /// Bytes received from a remote address, summed per connection per second.
    Recv,
}

impl Op {
    pub fn as_str(self) -> &'static str {
        match self {
            Op::Start => "Start",
            Op::Stop => "Stop",
            Op::Load => "Load",
            Op::Unload => "Unload",
            Op::Create => "Create",
            Op::Open => "Open",
            Op::Read => "Read",
            Op::Write => "Write",
            Op::Delete => "Delete",
            Op::Rename => "Rename",
            Op::Link => "Link",
            Op::CreateKey => "CreateKey",
            Op::OpenKey => "OpenKey",
            Op::DeleteKey => "DeleteKey",
            Op::SetValue => "SetValue",
            Op::DeleteValue => "DeleteValue",
            Op::Connect => "Connect",
            Op::Accept => "Accept",
            Op::Send => "Send",
            Op::Recv => "Recv",
        }
    }
}

fn serialize_ts<S: Serializer>(filetime: &i64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&filetime_to_rfc3339(*filetime))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Event {
    /// FILETIME ticks internally; RFC 3339 with microseconds in JSON.
    #[serde(serialize_with = "serialize_ts")]
    pub ts: i64,
    pub pid: u32,
    pub tid: u32,
    #[serde(rename = "proc")]
    pub process: Option<String>,
    pub kind: Kind,
    pub op: Op,
    pub path: Option<String>,
    pub detail: Map<String, Value>,
    pub unresolved: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serializes_to_the_documented_shape() {
        let mut detail = Map::new();
        detail.insert("ppid".into(), json!(100));
        let ev = Event {
            ts: 116_444_736_000_000_000 + 10_000_000,
            pid: 1234,
            tid: 5678,
            process: Some("notepad.exe".into()),
            kind: Kind::Process,
            op: Op::Start,
            path: Some(r"C:\Windows\System32\notepad.exe".into()),
            detail,
            unresolved: false,
        };
        let v: Value = serde_json::to_value(&ev).unwrap();
        assert_eq!(
            v,
            json!({
                "ts": "1970-01-01T00:00:01.000000Z",
                "pid": 1234, "tid": 5678, "proc": "notepad.exe",
                "kind": "process", "op": "Start",
                "path": "C:\\Windows\\System32\\notepad.exe",
                "detail": {"ppid": 100}, "unresolved": false
            })
        );
    }

    #[test]
    fn null_fields_stay_present() {
        let ev = Event {
            ts: 0,
            pid: 0,
            tid: 0,
            process: None,
            kind: Kind::Image,
            op: Op::Load,
            path: None,
            detail: Map::new(),
            unresolved: true,
        };
        let line = serde_json::to_string(&ev).unwrap();
        assert!(
            line.contains("\"proc\":null") && line.contains("\"path\":null"),
            "{line}"
        );
        assert!(!line.contains('\n'));
    }

    #[test]
    fn kind_and_op_names_match_serde() {
        for k in [
            Kind::Process,
            Kind::Image,
            Kind::File,
            Kind::Registry,
            Kind::Network,
        ] {
            assert_eq!(serde_json::to_value(k).unwrap(), json!(k.as_str()));
        }
        for o in [
            Op::Start,
            Op::Stop,
            Op::Load,
            Op::Unload,
            Op::Create,
            Op::Open,
            Op::Read,
            Op::Write,
            Op::Delete,
            Op::Rename,
            Op::Link,
            Op::CreateKey,
            Op::OpenKey,
            Op::DeleteKey,
            Op::SetValue,
            Op::DeleteValue,
        ] {
            assert_eq!(serde_json::to_value(o).unwrap(), json!(o.as_str()));
        }
    }
}
