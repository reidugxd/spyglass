# Architecture (M1)

```
spyglass (tracer-cli)  --->  etw-core::trace::LiveTrace
                                |-- session::Session   (StartTraceW / EnableTraceEx2 / ControlTraceW)
                                `-- consumer::Consumer (OpenTraceW, ProcessTrace on "etw-consumer" thread)
                                        callback -> Counters (atomics, per provider)
```

- `etw-core` is generic and owns all FFI. It must not import anything from `tracer-*`.
- **Shutdown** is explicit: `LiveTrace::shutdown()` = stop session -> `ProcessTrace` returns ->
  `CloseTrace` -> join thread -> free callback context. `Drop` calls it only if it was not called.
- **Session is stopped on every exit path:** normal exit (`shutdown`/`Drop`), Ctrl+C / console close
  (`console.rs` sets a flag, main unwinds normally), panic (hook stops the session by name; unwinding
  also runs `Drop`), and a stale session found at startup is stopped by name and the start retried once.
- **Callback is panic-free:** no `unwrap`/`expect`/indexing, wrapped in `catch_unwind` as a backstop
  (a panic escaping an `extern "system"` fn would abort and skip all `Drop`). Caught panics are counted.
- Not handled (cannot be): `taskkill /F`, power loss. The next start cleans up by name.


## M1 additions

```
ETW callback thread                         spyglass-decode thread                  main thread
  Counters (atomics)                          SchemaCache (TDH, cached)               waits for Ctrl+C / duration
  forward? -> OwnedEvent copy --bounded-->    decode_properties (hand-written)        LiveTrace::shutdown()
  channel full? -> channel_drops++            normalize/ (+ State: ProcessTable,      -> consumer frees the context
  own PID? -> excluded_self++                  DosDevices) -> ProcFilter -> Sink        -> Sender drops -> channel disconnects
                                                                                      -> decode thread drains and exits (joined last)
```

- `etw-core::{record,tdh,time,winutil}`: `OwnedEvent`, schema cache + decoder, FILETIME formatting, process snapshot and
  NT->DOS path mapping. `tracer-engine`: `model` (JSON shape), `state` (process table keyed by pid + creation time,
  10 s grace), `normalize/process.rs`, `filter`, `pipeline` (Worker + `run`).
- The decoder is pure (`decode_properties(schema, bytes, ptr_size)`) and stops at the first unknown type or
  truncation instead of guessing offsets; `Decoded.consumed` lets tests assert every payload byte was accounted for.
- The process table is seeded from a Toolhelp snapshot taken AFTER the session is live, so anything that started in
  the gap is still in the channel and overrides the snapshot.
- File/registry events are enabled and counted but only forwarded (and printed) with `--raw` until M2/M3.
- Closing stdout (`| head`) is detected on the write path and turns into a normal shutdown.


## M2 additions

- `etw-core`: `Provider.event_ids` + `EVENT_FILTER_TYPE_EVENT_ID` filtering in `Session::start` (ETW drops the other ids at the source).
- `tracer-engine/state/file.rs`: `FileTable` (capped `FileObject`/`FileKey` maps, interned paths, tombstones) and `PendingCreates`
  (Create held by Irp until OperationEnd, 5 s timeout). `normalize/file.rs` turns Kernel-File events into `Open/Create/Read/Write/
  Delete/Rename/Link`. `State.queue` carries events produced as a side effect (timed-out or replaced creates); `Worker` drains it
  and applies the process filter.
- `Worker::handle` drops OperationEnd events with no pending Create BEFORE TDH decoding.


## M3 additions

- `tracer-engine/state/capped.rs` (shared): `Capped` map, `Interner`, `Tombstones`. `state/registry.rs`: `KeyTable` (`KeyObject -> path`).
- `normalize/registry.rs`: path mapping (`map_path`), key chaining through `BaseObject`, value type/size, opt-in data decoding.
  `normalize/status.rs`: NTSTATUS names shared with the file normalizer.
- `etw-core::elevation::current_user_sid()` (token user SID) so `HKCU` is recognised; `Provider.level` (4 by default).
