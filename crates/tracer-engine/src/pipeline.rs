//! The decode side: `OwnedEvent` -> TDH decode (cached) -> normalize -> filter -> sink.

use crate::filter::ProcFilter;
use crate::model::Event;
use crate::normalize::normalize;
use crate::state::State;
use crate::state::process::GRACE;
use crossbeam_channel::{Receiver, RecvTimeoutError};
use etw_core::provider::{KERNEL_FILE, KERNEL_PROCESS, KERNEL_REGISTRY};
use etw_core::record::OwnedEvent;
use etw_core::tdh::{CacheStats, Decoded, SchemaCache, decode_properties};
use etw_core::time::filetime_to_rfc3339;
use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, Instant};

/// A decoded event as TDH sees it, for `--raw` debugging.
#[derive(Debug, Clone)]
pub struct RawRecord {
    pub ts: i64,
    pub pid: u32,
    pub tid: u32,
    pub provider: String,
    pub task: String,
    pub id: u16,
    pub version: u8,
    pub opcode: u8,
    pub decoded: Option<Decoded>,
    pub error: Option<String>,
    /// Payload bytes the schema did not account for.
    pub trailing: usize,
}

impl fmt::Display for RawRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {}:{} {}/{} id={} v={} op={}",
            filetime_to_rfc3339(self.ts),
            self.pid,
            self.tid,
            self.provider,
            self.task,
            self.id,
            self.version,
            self.opcode
        )?;
        if let Some(d) = &self.decoded {
            for (k, v) in &d.props {
                write!(f, " {k}={v}")?;
            }
        }
        if self.trailing > 0 {
            write!(f, " [+{} undecoded bytes]", self.trailing)?;
        }
        if let Some(e) = &self.error {
            write!(f, " [ERROR: {e}]")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub enum Output {
    Event(Event),
    Raw(RawRecord),
}

pub trait Sink {
    fn emit(&mut self, out: Output);
    /// Called when the channel is idle (a good moment to flush) and once at the end.
    fn idle(&mut self);
}

#[derive(Debug, Clone, Default)]
pub struct WorkerConfig {
    /// Emit `Output::Raw` for every received event instead of normalized events.
    pub raw: bool,
    pub filter: ProcFilter,
}

#[derive(Debug, Clone, Default)]
pub struct WorkerStats {
    pub received: u64,
    pub decoded: u64,
    pub no_schema: u64,
    pub decode_errors: u64,
    /// Decoded events whose schema left payload bytes unaccounted for.
    pub trailing_bytes_events: u64,
    pub emitted: u64,
    pub filtered_out: u64,
    /// `"provider id vN"` -> count, for events that failed to decode.
    pub failures_by_event: BTreeMap<String, u64>,
    pub schema_cache: CacheStats,
}

pub struct Worker {
    cfg: WorkerConfig,
    cache: SchemaCache,
    pub state: State,
    pub stats: WorkerStats,
}

pub fn provider_short_name(g: &etw_core::GUID) -> &'static str {
    if *g == KERNEL_PROCESS.guid {
        "Process"
    } else if *g == KERNEL_FILE.guid {
        "File"
    } else if *g == KERNEL_REGISTRY.guid {
        "Registry"
    } else {
        "Other"
    }
}

impl Worker {
    pub fn new(cfg: WorkerConfig, state: State) -> Self {
        Self {
            cfg,
            cache: SchemaCache::new(),
            state,
            stats: WorkerStats::default(),
        }
    }

    fn fail(&mut self, ev: &OwnedEvent) {
        let key = format!(
            "{} id={} v{}",
            provider_short_name(&ev.provider()),
            ev.id(),
            ev.version()
        );
        *self.stats.failures_by_event.entry(key).or_default() += 1;
    }

    pub fn handle(&mut self, ev: &OwnedEvent, out: &mut dyn FnMut(Output)) {
        self.stats.received += 1;
        let schema = self.cache.get(ev);
        self.stats.schema_cache = self.cache.stats;
        let Some(schema) = schema else {
            self.stats.no_schema += 1;
            self.fail(ev);
            if self.cfg.raw {
                out(Output::Raw(raw_record(
                    ev,
                    "",
                    None,
                    Some("no TDH schema".into()),
                    0,
                )));
            }
            return;
        };
        let decoded = match decode_properties(&schema, &ev.user_data, ev.pointer_size()) {
            Ok(d) => d,
            Err(e) => {
                self.stats.decode_errors += 1;
                self.fail(ev);
                if self.cfg.raw {
                    out(Output::Raw(raw_record(
                        ev,
                        &schema.task_name,
                        None,
                        Some(e.to_string()),
                        0,
                    )));
                }
                return;
            }
        };
        self.stats.decoded += 1;
        let trailing = ev.user_data.len().saturating_sub(decoded.consumed);
        if trailing > 0 {
            self.stats.trailing_bytes_events += 1;
        }

        // Always run the normalizers: they keep the process table current.
        let normalized = normalize(ev, &decoded, &mut self.state, Instant::now());

        if self.cfg.raw {
            if self.raw_matches(ev, &decoded) {
                self.stats.emitted += 1;
                out(Output::Raw(raw_record(
                    ev,
                    &schema.task_name,
                    Some(decoded),
                    None,
                    trailing,
                )));
            } else {
                self.stats.filtered_out += 1;
            }
        } else if let Some(e) = normalized {
            if self.cfg.filter.matches(e.pid, e.process.as_deref()) {
                self.stats.emitted += 1;
                out(Output::Event(e));
            } else {
                self.stats.filtered_out += 1;
            }
        }
    }

    /// For `--raw` the header PID may be the creator and the payload PID the subject; accept either.
    fn raw_matches(&self, ev: &OwnedEvent, d: &Decoded) -> bool {
        if self.cfg.filter.is_empty() {
            return true;
        }
        let name_of = |pid: u32| self.state.processes.lookup(pid).map(|p| p.name.clone());
        let header = ev.pid();
        let payload = d.u64("ProcessID").and_then(|v| u32::try_from(v).ok());
        self.cfg.filter.matches(header, name_of(header).as_deref())
            || payload.is_some_and(|p| self.cfg.filter.matches(p, name_of(p).as_deref()))
    }

    pub fn purge(&mut self, now: Instant) {
        self.state.processes.purge(now, GRACE);
    }
}

fn raw_record(
    ev: &OwnedEvent,
    task: &str,
    decoded: Option<Decoded>,
    error: Option<String>,
    trailing: usize,
) -> RawRecord {
    RawRecord {
        ts: ev.timestamp(),
        pid: ev.pid(),
        tid: ev.tid(),
        provider: provider_short_name(&ev.provider()).to_owned(),
        task: task.to_owned(),
        id: ev.id(),
        version: ev.version(),
        opcode: ev.opcode(),
        decoded,
        error,
        trailing,
    }
}

/// Runs until the sender side of the channel is gone and the channel is drained.
pub fn run(rx: &Receiver<OwnedEvent>, worker: &mut Worker, sink: &mut dyn Sink) {
    let mut last_purge = Instant::now();
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(ev) => worker.handle(&ev, &mut |o| sink.emit(o)),
            Err(RecvTimeoutError::Timeout) => sink.idle(),
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if last_purge.elapsed() >= Duration::from_secs(1) {
            worker.purge(Instant::now());
            last_purge = Instant::now();
        }
    }
    sink.idle();
}
