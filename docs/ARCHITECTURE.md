# Architecture (M0)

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
