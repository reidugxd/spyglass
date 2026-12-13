use super::*;
use crate::state::process::ProcInfo;
use etw_core::provider::KERNEL_REGISTRY;
use etw_core::tdh::Value as V;
use etw_core::winutil::DosDevices;
use std::time::Duration;

const SID: &str = "S-1-5-21-1-2-3-1001";

fn st() -> State {
    let mut s = State::new(DosDevices::default()).with_user_sid(SID);
    s.processes.on_start(ProcInfo {
        pid: 100,
        ppid: 1,
        name: "app.exe".into(),
        path: None,
        create_time: 1,
        exited_at: None,
    });
    s
}

fn ev(id: u16, ts: i64) -> OwnedEvent {
    OwnedEvent::synthetic(KERNEL_REGISTRY.guid, id, 0, 100, 7, ts)
}

fn dec(props: Vec<(&str, V)>) -> Decoded {
    Decoded {
        props: props.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
        consumed: 0,
    }
}

fn open_props(base: u64, key: u64, status: u32, disp: u64, rel: &str) -> Decoded {
    dec(vec![
        ("BaseObject", V::Pointer(base)),
        ("KeyObject", V::Pointer(key)),
        ("Status", V::Unsigned(u64::from(status))),
        ("Disposition", V::Unsigned(disp)),
        ("BaseName", V::Str(String::new())),
        ("RelativeName", V::Str(rel.into())),
    ])
}

fn key_props(key: u64, extra: Vec<(&str, V)>) -> Decoded {
    let mut v = vec![
        ("KeyObject", V::Pointer(key)),
        ("Status", V::Unsigned(0)),
        ("KeyName", V::Str(String::new())),
    ];
    v.extend(extra);
    dec(v)
}

fn run(s: &mut State, id: u16, ts: i64, d: &Decoded) -> Option<Event> {
    normalize(&ev(id, ts), d, s, Instant::now())
}

const ROOT: u64 = 0xED50;

/// Opens the current user's hive root the way the kernel reports it, then returns its object.
fn open_hkcu(s: &mut State) -> u64 {
    let e = run(
        s,
        EVT_OPEN_KEY,
        1,
        &open_props(ROOT, 0x10, 0, 0, &format!(r"\REGISTRY\USER\{SID}")),
    )
    .unwrap();
    assert_eq!(e.path.as_deref(), Some("HKCU"));
    0x10
}

// ---------------------------------------------------------------- path mapping

#[test]
fn map_path_cases() {
    let m = |p: &str| map_path(p, Some(SID));
    assert_eq!(
        m(r"\REGISTRY\MACHINE\SOFTWARE\Microsoft"),
        r"HKLM\SOFTWARE\Microsoft"
    );
    assert_eq!(
        m(r"\Registry\Machine\Software\X"),
        r"HKLM\Software\X",
        "case-insensitive"
    );
    assert_eq!(m(r"\REGISTRY\MACHINE"), "HKLM");
    assert_eq!(
        m(&format!(r"\REGISTRY\USER\{SID}\Software\X")),
        r"HKCU\Software\X"
    );
    assert_eq!(
        m(&format!(
            r"\REGISTRY\USER\{}\Software\X",
            SID.to_lowercase()
        )),
        r"HKCU\Software\X"
    );
    assert_eq!(m(&format!(r"\REGISTRY\USER\{SID}")), "HKCU");
    assert_eq!(
        m(&format!(r"\REGISTRY\USER\{SID}_Classes\CLSID")),
        r"HKCU\Software\Classes\CLSID"
    );
    assert_eq!(
        m(r"\REGISTRY\USER\S-1-5-18\Control Panel"),
        r"HKU\S-1-5-18\Control Panel"
    );
    assert_eq!(m(r"\REGISTRY\USER\.DEFAULT\X"), r"HKU\.DEFAULT\X");
    assert_eq!(
        m(r"\REGISTRY\A\{abc}\Root"),
        r"\REGISTRY\A\{abc}\Root",
        "app hives are left alone"
    );
    assert_eq!(m(r"\REGISTRY"), r"\REGISTRY");
    assert_eq!(
        m(r"\REGISTRYX\MACHINE"),
        r"\REGISTRYX\MACHINE",
        "component boundary"
    );
    assert_eq!(m(r"\REGISTRY\MACHINEX\Y"), r"\REGISTRY\MACHINEX\Y");
    assert_eq!(m("Software\\relative"), "Software\\relative");
    assert_eq!(m(""), "");
    assert_eq!(m("日本語"), "日本語");
    assert_eq!(
        map_path(&format!(r"\REGISTRY\USER\{SID}\X"), None),
        format!(r"HKU\{SID}\X"),
        "without a known SID nothing is HKCU"
    );
}

#[test]
fn join_handles_separators() {
    assert_eq!(join("HKCU", "Software"), r"HKCU\Software");
    assert_eq!(join(r"HKCU\A", r"\B"), r"HKCU\A\B");
    assert_eq!(join("HKCU", ""), "HKCU");
}

// ---------------------------------------------------------------- opens and chains

#[test]
fn absolute_open_maps_the_hive_and_registers_the_key() {
    let mut s = st();
    let e = run(
        &mut s,
        EVT_OPEN_KEY,
        5,
        &open_props(ROOT, 0x20, 0, 0, r"\REGISTRY\MACHINE\SOFTWARE\Microsoft"),
    )
    .unwrap();
    assert_eq!(
        (e.kind, e.op, e.pid, e.tid),
        (Kind::Registry, Op::OpenKey, 100, 7)
    );
    assert_eq!(e.path.as_deref(), Some(r"HKLM\SOFTWARE\Microsoft"));
    assert_eq!(e.process.as_deref(), Some("app.exe"));
    assert_eq!(e.detail["status"], json!("0x00000000"));
    assert_eq!(e.detail["status_name"], json!("SUCCESS"));
    assert!(!e.unresolved);
    assert_eq!(
        s.registry.lookup(0x20).as_deref(),
        Some(r"HKLM\SOFTWARE\Microsoft")
    );
}

#[test]
fn real_chain_create_set_delete_value_delete_key_close() {
    // The sequence captured live for RegCreateKeyEx(HKCU, "Software\SpyglassTest\Run1").
    let mut s = st();
    let hkcu = open_hkcu(&mut s);
    // First the kernel's lookup of the whole path fails...
    let miss = run(
        &mut s,
        EVT_CREATE_KEY,
        2,
        &open_props(hkcu, 0, 0xC000_0034, 0, r"Software\SpyglassTest\Run1"),
    )
    .unwrap();
    assert_eq!(
        miss.path.as_deref(),
        Some(r"HKCU\Software\SpyglassTest\Run1")
    );
    assert_eq!(miss.detail["status_name"], json!("OBJECT_NAME_NOT_FOUND"));
    assert!(miss.detail.get("disposition").is_none());
    assert_eq!(
        s.registry.sizes().keys,
        1,
        "a failed create (KeyObject 0) registers nothing"
    );
    // ...then one CreateKey per component.
    let sw = run(
        &mut s,
        EVT_CREATE_KEY,
        3,
        &open_props(hkcu, 0x30, 0, 2, "Software"),
    )
    .unwrap();
    assert_eq!(
        (sw.path.as_deref(), sw.detail["disposition"].clone()),
        (Some(r"HKCU\Software"), json!("opened_existing"))
    );
    let t = run(
        &mut s,
        EVT_CREATE_KEY,
        4,
        &open_props(0x30, 0x40, 0, 1, "SpyglassTest"),
    )
    .unwrap();
    assert_eq!(
        (t.path.as_deref(), t.detail["disposition"].clone()),
        (Some(r"HKCU\Software\SpyglassTest"), json!("created"))
    );
    let run1 = run(
        &mut s,
        EVT_CREATE_KEY,
        5,
        &open_props(0x40, 0x50, 0, 1, "Run1"),
    )
    .unwrap();
    assert_eq!(run1.op, Op::CreateKey);
    assert_eq!(
        run1.path.as_deref(),
        Some(r"HKCU\Software\SpyglassTest\Run1")
    );

    let set = run(
        &mut s,
        EVT_SET_VALUE,
        6,
        &key_props(
            0x50,
            vec![
                ("Type", V::Unsigned(1)),
                ("DataSize", V::Unsigned(24)),
                ("ValueName", V::Str("Name".into())),
            ],
        ),
    )
    .unwrap();
    assert_eq!(
        (set.op, set.path.as_deref()),
        (Op::SetValue, Some(r"HKCU\Software\SpyglassTest\Run1"))
    );
    assert_eq!(set.detail["value"], json!("Name"));
    assert_eq!(
        (set.detail["value_type"].clone(), set.detail["size"].clone()),
        (json!("REG_SZ"), json!(24))
    );
    assert!(
        set.detail.get("data").is_none(),
        "no data without --reg-data"
    );

    let del = run(
        &mut s,
        EVT_DELETE_VALUE,
        7,
        &key_props(0x50, vec![("ValueName", V::Str("Name".into()))]),
    )
    .unwrap();
    assert_eq!(
        (del.op, del.path.as_deref()),
        (Op::DeleteValue, Some(r"HKCU\Software\SpyglassTest\Run1"))
    );
    run(&mut s, EVT_CLOSE_KEY, 8, &key_props(0x50, vec![]));
    assert!(s.registry.lookup(0x50).is_none(), "Close evicts");

    // Reopen relative to the retained parent, then delete it.
    let again = run(
        &mut s,
        EVT_OPEN_KEY,
        9,
        &open_props(0x40, 0x60, 0, 0, "Run1"),
    )
    .unwrap();
    assert_eq!(
        again.path.as_deref(),
        Some(r"HKCU\Software\SpyglassTest\Run1")
    );
    let dk = run(&mut s, EVT_DELETE_KEY, 10, &key_props(0x60, vec![])).unwrap();
    assert_eq!(
        (dk.op, dk.path.as_deref()),
        (Op::DeleteKey, Some(r"HKCU\Software\SpyglassTest\Run1"))
    );
}

#[test]
fn open_relative_to_an_unseen_base_is_unresolved_never_guessed() {
    let mut s = st();
    let e = run(
        &mut s,
        EVT_OPEN_KEY,
        1,
        &open_props(0xDEAD, 0x70, 0, 0, r"Software\Policies"),
    )
    .unwrap();
    assert!(e.unresolved && e.path.is_none());
    assert_eq!(e.detail["relative_name"], json!(r"Software\Policies"));
    assert_eq!(e.detail["base_object"], json!("0xdead"));
    // The key object is still unknown, so a later SetValue is unresolved too, with the raw object.
    let set = run(
        &mut s,
        EVT_SET_VALUE,
        2,
        &key_props(
            0x70,
            vec![
                ("Type", V::Unsigned(4)),
                ("DataSize", V::Unsigned(4)),
                ("ValueName", V::Str("v".into())),
            ],
        ),
    )
    .unwrap();
    assert!(set.unresolved && set.detail["key_object"] == json!("0x70"));
}

#[test]
fn base_name_is_used_when_the_base_object_is_unknown() {
    let mut s = st();
    let d = dec(vec![
        ("BaseObject", V::Pointer(0xBEEF)),
        ("KeyObject", V::Pointer(0x80)),
        ("Status", V::Unsigned(0)),
        ("Disposition", V::Unsigned(0)),
        ("BaseName", V::Str(r"\REGISTRY\MACHINE\SYSTEM".into())),
        ("RelativeName", V::Str("Setup".into())),
    ]);
    let e = run(&mut s, EVT_OPEN_KEY, 1, &d).unwrap();
    assert_eq!(e.path.as_deref(), Some(r"HKLM\SYSTEM\Setup"));
}

#[test]
fn reparse_statuses_are_named_and_register_nothing() {
    let mut s = st();
    let e = run(
        &mut s,
        EVT_OPEN_KEY,
        1,
        &open_props(
            ROOT,
            0,
            260,
            0,
            r"\REGISTRY\MACHINE\SYSTEM\CurrentControlSet",
        ),
    )
    .unwrap();
    assert_eq!(e.detail["status_name"], json!("REPARSE"));
    assert_eq!(s.registry.sizes().keys, 0);
}

#[test]
fn default_value_is_shown_as_default() {
    let mut s = st();
    run(
        &mut s,
        EVT_OPEN_KEY,
        1,
        &open_props(ROOT, 0x20, 0, 0, r"\REGISTRY\MACHINE\X"),
    );
    let e = run(
        &mut s,
        EVT_SET_VALUE,
        2,
        &key_props(
            0x20,
            vec![
                ("Type", V::Unsigned(1)),
                ("DataSize", V::Unsigned(2)),
                ("ValueName", V::Str(String::new())),
            ],
        ),
    )
    .unwrap();
    assert_eq!(e.detail["value"], json!("(Default)"));
    let d = run(
        &mut s,
        EVT_DELETE_VALUE,
        3,
        &key_props(0x20, vec![("ValueName", V::Str(String::new()))]),
    )
    .unwrap();
    assert_eq!(d.detail["value"], json!("(Default)"));
}

#[test]
fn failed_value_operations_carry_their_status() {
    let mut s = st();
    run(
        &mut s,
        EVT_OPEN_KEY,
        1,
        &open_props(ROOT, 0x20, 0, 0, r"\REGISTRY\MACHINE\X"),
    );
    let mut d = key_props(0x20, vec![("ValueName", V::Str("nope".into()))]);
    d.props.iter_mut().find(|(k, _)| k == "Status").unwrap().1 = V::Unsigned(0xC000_0034);
    let e = run(&mut s, EVT_DELETE_VALUE, 2, &d).unwrap();
    assert_eq!(e.detail["status_name"], json!("OBJECT_NAME_NOT_FOUND"));
}

#[test]
fn close_before_a_late_older_open_does_not_resurrect_the_key() {
    let mut s = st();
    run(&mut s, EVT_CLOSE_KEY, 100, &key_props(0x90, vec![]));
    run(
        &mut s,
        EVT_OPEN_KEY,
        50,
        &open_props(ROOT, 0x90, 0, 0, r"\REGISTRY\MACHINE\Late"),
    );
    assert!(s.registry.lookup(0x90).is_none());
    run(
        &mut s,
        EVT_OPEN_KEY,
        200,
        &open_props(ROOT, 0x90, 0, 0, r"\REGISTRY\MACHINE\Reused"),
    );
    assert_eq!(s.registry.lookup(0x90).as_deref(), Some(r"HKLM\Reused"));
}

#[test]
fn keyname_is_only_a_fallback_when_absolute() {
    let mut s = st();
    let e = run(&mut s, EVT_DELETE_KEY, 1, &key_props(0xA0, vec![])).unwrap();
    assert!(e.unresolved, "empty KeyName and unknown object");
    let mut d = key_props(0xA1, vec![]);
    d.props.iter_mut().find(|(k, _)| k == "KeyName").unwrap().1 =
        V::Str(r"\REGISTRY\MACHINE\FromName".into());
    assert_eq!(
        run(&mut s, EVT_DELETE_KEY, 2, &d).unwrap().path.as_deref(),
        Some(r"HKLM\FromName")
    );
}

#[test]
fn malformed_and_unhandled_events_do_not_panic() {
    let mut s = st();
    for id in [EVT_DELETE_KEY, EVT_SET_VALUE, EVT_DELETE_VALUE] {
        assert!(run(&mut s, id, 1, &dec(vec![])).is_none(), "id {id}");
    }
    assert!(run(&mut s, EVT_CLOSE_KEY, 1, &dec(vec![])).is_none());
    assert!(run(&mut s, 4, 1, &dec(vec![])).is_none());
    // An open with nothing in it is reported unresolved rather than dropped or panicking.
    assert!(
        run(&mut s, EVT_OPEN_KEY, 1, &dec(vec![]))
            .unwrap()
            .unresolved
    );
}

#[test]
fn table_sizes_follow_the_workload() {
    let mut s = st();
    for i in 1..=5u64 {
        run(
            &mut s,
            EVT_OPEN_KEY,
            i as i64,
            &open_props(ROOT, 0x100 + i, 0, 0, &format!(r"\REGISTRY\MACHINE\K{i}")),
        );
    }
    for i in 1..=3u64 {
        run(
            &mut s,
            EVT_CLOSE_KEY,
            10 + i as i64,
            &key_props(0x100 + i, vec![]),
        );
    }
    let z = s.key_sizes();
    assert_eq!((z.added, z.closed, z.keys), (5, 3, 2));
    s.maintain(Instant::now() + Duration::from_secs(60));
}

// ---------------------------------------------------------------- value data

fn utf16le(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn set_detail(s: &mut State, props: Vec<(&str, V)>) -> Map<String, Value> {
    run(
        s,
        EVT_OPEN_KEY,
        1,
        &open_props(ROOT, 0x20, 0, 0, r"\REGISTRY\MACHINE\X"),
    );
    let mut v = vec![("ValueName", V::Str("v".into()))];
    v.extend(props);
    run(s, EVT_SET_VALUE, 2, &key_props(0x20, v))
        .unwrap()
        .detail
}

#[test]
fn data_is_opt_in_and_decoded_by_type() {
    let sz = utf16le("héllo");
    let mk = |reg_data: bool| {
        let mut s = st().with_reg_data(reg_data);
        set_detail(
            &mut s,
            vec![
                ("Type", V::Unsigned(1)),
                ("DataSize", V::Unsigned(sz.len() as u64)),
                ("CapturedDataSize", V::Unsigned(sz.len() as u64)),
                ("CapturedData", V::Bytes(sz.clone())),
            ],
        )
    };
    let off = mk(false);
    assert!(
        off.get("data").is_none() && off.get("truncated").is_none(),
        "{off:?}"
    );
    assert_eq!(off["value_type"], json!("REG_SZ"));
    let on = mk(true);
    assert_eq!(on["data"], json!("héllo"));
    assert!(on.get("truncated").is_none());
}

#[test]
fn nothing_captured_gives_null_data_and_truncated() {
    // What this machine actually delivers: DataSize > 0 but CapturedDataSize == 0.
    let mut s = st().with_reg_data(true);
    let d = set_detail(
        &mut s,
        vec![
            ("Type", V::Unsigned(4)),
            ("DataSize", V::Unsigned(4)),
            ("CapturedDataSize", V::Unsigned(0)),
            ("CapturedData", V::Bytes(vec![])),
        ],
    );
    assert_eq!(d["data"], Value::Null);
    assert_eq!(d["truncated"], json!(true));
}

#[test]
fn truncated_is_set_when_captured_is_smaller_for_every_type() {
    for (ty, bytes) in [
        (4u64, vec![1u8, 0, 0, 0]),
        (1, utf16le("ab")),
        (3, vec![9u8; 4]),
        (11, vec![1u8; 8]),
    ] {
        let mut s = st().with_reg_data(true);
        let d = set_detail(
            &mut s,
            vec![
                ("Type", V::Unsigned(ty)),
                ("DataSize", V::Unsigned(bytes.len() as u64 + 100)),
                ("CapturedDataSize", V::Unsigned(bytes.len() as u64)),
                ("CapturedData", V::Bytes(bytes)),
            ],
        );
        assert_eq!(d["truncated"], json!(true), "type {ty}");
    }
}

#[test]
fn previous_data_is_decoded_the_same_way() {
    let new = utf16le("second");
    let old = utf16le("first value");
    let mut s = st().with_reg_data(true);
    let d = set_detail(
        &mut s,
        vec![
            ("Type", V::Unsigned(1)),
            ("DataSize", V::Unsigned(new.len() as u64)),
            ("CapturedDataSize", V::Unsigned(new.len() as u64)),
            ("CapturedData", V::Bytes(new)),
            ("PreviousDataType", V::Unsigned(1)),
            ("PreviousDataSize", V::Unsigned(old.len() as u64)),
            ("PreviousDataCapturedSize", V::Unsigned(old.len() as u64)),
            ("PreviousData", V::Bytes(old)),
        ],
    );
    assert_eq!(
        (d["data"].clone(), d["previous_data"].clone()),
        (json!("second"), json!("first value"))
    );
    assert_eq!(d["previous_type"], json!("REG_SZ"));
    assert!(d.get("truncated").is_none());
}

#[test]
fn previous_type_and_size_show_without_reg_data_but_not_the_content() {
    let mut s = st();
    let d = set_detail(
        &mut s,
        vec![
            ("Type", V::Unsigned(4)),
            ("DataSize", V::Unsigned(4)),
            ("PreviousDataType", V::Unsigned(4)),
            ("PreviousDataSize", V::Unsigned(4)),
        ],
    );
    assert_eq!(
        (d["previous_type"].clone(), d["previous_size"].clone()),
        (json!("REG_DWORD"), json!(4))
    );
    assert!(d.get("previous_data").is_none());
}

#[test]
fn decode_data_types_and_truncation_limits() {
    assert_eq!(decode_data(4, &42u32.to_le_bytes()), (json!(42), false));
    assert_eq!(decode_data(5, &42u32.to_be_bytes()), (json!(42), false));
    assert_eq!(decode_data(11, &7u64.to_le_bytes()), (json!(7), false));
    assert_eq!(decode_data(1, &utf16le("ok")), (json!("ok"), false));
    // Strings: 64 characters.
    let (v, cut) = decode_data(1, &utf16le(&"x".repeat(200)));
    assert_eq!(
        (v.as_str().unwrap().chars().count(), cut),
        (MAX_STR_CHARS, true)
    );
    let exactly = "y".repeat(MAX_STR_CHARS);
    assert_eq!(decode_data(2, &utf16le(&exactly)), (json!(exactly), false));
    // Binary: 32 bytes, hex.
    let (v, cut) = decode_data(3, &[0xAB; 100]);
    assert_eq!((v.as_str().unwrap().len(), cut), (MAX_BIN_BYTES * 2, true));
    assert_eq!(decode_data(3, &[1, 2, 255]), (json!("0102ff"), false));
    // MULTI_SZ
    assert_eq!(
        decode_data(
            7,
            &utf16le("a\0b")
                .iter()
                .copied()
                .chain([0, 0])
                .collect::<Vec<u8>>()
        ),
        (json!(["a", "b"]), false)
    );
    let many = (0..20)
        .map(|i| format!("s{i}"))
        .collect::<Vec<_>>()
        .join("\0");
    let (v, cut) = decode_data(7, &utf16le(&many));
    assert_eq!((v.as_array().unwrap().len(), cut), (8, true));
}

#[test]
fn decode_data_is_defensive() {
    // Odd length, missing terminator, lone surrogate, too-short numbers, empty input: no panic.
    assert_eq!(
        decode_data(1, &[b'a', 0, b'b']).0,
        json!("a"),
        "odd trailing byte dropped"
    );
    assert_eq!(
        decode_data(1, &[b'a', 0, b'b', 0]).0,
        json!("ab"),
        "no terminator is fine"
    );
    assert_eq!(
        decode_data(1, &[0x00, 0xD8, b'x', 0]).0,
        json!("\u{FFFD}x"),
        "lone surrogate"
    );
    assert_eq!(
        decode_data(4, &[1, 2]).0,
        json!("0102"),
        "short DWORD falls back to hex"
    );
    assert_eq!(decode_data(11, &[1]).0, json!("01"));
    assert_eq!(decode_data(1, &[]).0, json!(""));
    assert_eq!(decode_data(7, &[]).0, json!([]));
    assert_eq!(decode_data(3, &[]).0, json!(""));
    assert_eq!(decode_data(99, &[1, 2, 3]).0, json!("010203"));
    assert_eq!(type_name(99), "REG_UNKNOWN(99)");
    assert_eq!(type_name(11), "REG_QWORD");
}

#[test]
fn an_empty_value_is_empty_not_null() {
    let mut s = st().with_reg_data(true);
    let d = set_detail(
        &mut s,
        vec![
            ("Type", V::Unsigned(1)),
            ("DataSize", V::Unsigned(0)),
            ("CapturedDataSize", V::Unsigned(0)),
            ("CapturedData", V::Bytes(vec![])),
        ],
    );
    assert_eq!(d["data"], json!(""));
    assert!(
        d.get("truncated").is_none(),
        "nothing was cut: the value is empty"
    );
}
