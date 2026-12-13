use super::*;

fn p(name: &str, in_type: i32) -> PropSchema {
    PropSchema {
        name: name.into(),
        in_type: in_type as u16,
        out_type: 0,
        flags: 0,
        count: 0,
        length: 0,
        struct_start: 0,
        struct_members: 0,
    }
}

fn schema(props: Vec<PropSchema>) -> Schema {
    let top_level = props.len();
    Schema {
        props,
        top_level,
        ..Schema::default()
    }
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[test]
fn fixed_width_integers() {
    let s = schema(vec![
        p("a", TDH_INTYPE_UINT8.0),
        p("b", TDH_INTYPE_UINT16.0),
        p("c", TDH_INTYPE_UINT32.0),
        p("d", TDH_INTYPE_UINT64.0),
        p("e", TDH_INTYPE_INT8.0),
        p("f", TDH_INTYPE_INT32.0),
    ]);
    let mut data = vec![0xAB];
    data.extend(0x1234u16.to_le_bytes());
    data.extend(0xDEADBEEFu32.to_le_bytes());
    data.extend(0x0102030405060708u64.to_le_bytes());
    data.push(0xFF); // -1
    data.extend((-5i32).to_le_bytes());
    let d = decode_properties(&s, &data, 8).unwrap();
    assert_eq!(d.u64("a"), Some(0xAB));
    assert_eq!(d.u64("b"), Some(0x1234));
    assert_eq!(d.u64("c"), Some(0xDEADBEEF));
    assert_eq!(d.u64("d"), Some(0x0102030405060708));
    assert_eq!(d.get("e"), Some(&Value::Signed(-1)));
    assert_eq!(d.get("f"), Some(&Value::Signed(-5)));
    assert_eq!(d.consumed, data.len());
}

#[test]
fn pointer_width_comes_from_the_caller_not_a_constant() {
    let s = schema(vec![
        p("ptr", TDH_INTYPE_POINTER.0),
        p("after", TDH_INTYPE_UINT32.0),
    ]);
    let mut d32 = 0x1000u32.to_le_bytes().to_vec();
    d32.extend(7u32.to_le_bytes());
    let r = decode_properties(&s, &d32, 4).unwrap();
    assert_eq!(r.get("ptr"), Some(&Value::Pointer(0x1000)));
    assert_eq!(r.u64("after"), Some(7));

    let mut d64 = 0x7FF6_0000_1000u64.to_le_bytes().to_vec();
    d64.extend(7u32.to_le_bytes());
    let r = decode_properties(&s, &d64, 8).unwrap();
    assert_eq!(r.get("ptr"), Some(&Value::Pointer(0x7FF6_0000_1000)));
    assert_eq!(r.u64("after"), Some(7));
}

#[test]
fn unicode_string_then_integer() {
    let s = schema(vec![
        p("name", TDH_INTYPE_UNICODESTRING.0),
        p("n", TDH_INTYPE_UINT32.0),
    ]);
    let mut data = utf16z(r"\Device\HarddiskVolume3\Windows\notepad.exe");
    data.extend(42u32.to_le_bytes());
    let d = decode_properties(&s, &data, 8).unwrap();
    assert_eq!(
        d.str("name"),
        Some(r"\Device\HarddiskVolume3\Windows\notepad.exe")
    );
    assert_eq!(d.u64("n"), Some(42));
    assert_eq!(d.consumed, data.len());
}

#[test]
fn unicode_string_non_bmp_and_empty() {
    let s = schema(vec![
        p("a", TDH_INTYPE_UNICODESTRING.0),
        p("b", TDH_INTYPE_UNICODESTRING.0),
    ]);
    let mut data = utf16z("日本語🙂");
    data.extend(utf16z(""));
    let d = decode_properties(&s, &data, 8).unwrap();
    assert_eq!(d.str("a"), Some("日本語🙂"));
    assert_eq!(d.str("b"), Some(""));
}

#[test]
fn unpaired_surrogate_is_lossy_not_a_failure() {
    let s = schema(vec![p("a", TDH_INTYPE_UNICODESTRING.0)]);
    let data: Vec<u8> = [0x0041u16, 0xD800, 0x0042, 0]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();
    let d = decode_properties(&s, &data, 8).unwrap();
    assert_eq!(d.str("a"), Some("A\u{FFFD}B"));
}

#[test]
fn unterminated_unicode_string_takes_the_rest() {
    let s = schema(vec![p("a", TDH_INTYPE_UNICODESTRING.0)]);
    let data: Vec<u8> = "abc".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let d = decode_properties(&s, &data, 8).unwrap();
    assert_eq!(d.str("a"), Some("abc"));
}

#[test]
fn ansi_string() {
    let s = schema(vec![
        p("a", TDH_INTYPE_ANSISTRING.0),
        p("n", TDH_INTYPE_UINT8.0),
    ]);
    let d = decode_properties(&s, b"notepad.exe\0\x09", 8).unwrap();
    assert_eq!(d.str("a"), Some("notepad.exe"));
    assert_eq!(d.u64("n"), Some(9));
}

#[test]
fn filetime_guid_bool_hex() {
    let s = schema(vec![
        p("t", TDH_INTYPE_FILETIME.0),
        p("g", TDH_INTYPE_GUID.0),
        p("b", TDH_INTYPE_BOOLEAN.0),
        p("h", TDH_INTYPE_HEXINT32.0),
    ]);
    let guid = GUID::from_u128(0x22FB2CD6_0E7B_422B_A0C7_2FAD1FD0E716);
    let mut data = 133_000_000_000_000_000i64.to_le_bytes().to_vec();
    data.extend(guid.data1.to_le_bytes());
    data.extend(guid.data2.to_le_bytes());
    data.extend(guid.data3.to_le_bytes());
    data.extend(guid.data4);
    data.extend(1u32.to_le_bytes());
    data.extend(0xCAFEu32.to_le_bytes());
    let d = decode_properties(&s, &data, 8).unwrap();
    assert_eq!(
        d.get("t").and_then(Value::as_filetime),
        Some(133_000_000_000_000_000)
    );
    assert_eq!(d.get("g"), Some(&Value::Guid(guid)));
    assert_eq!(d.get("b"), Some(&Value::Bool(true)));
    assert_eq!(d.get("h"), Some(&Value::Hex(0xCAFE)));
}

#[test]
fn sid_formats_like_windows() {
    // S-1-5-18 (LocalSystem)
    let sid = [1u8, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
    assert_eq!(format_sid(&sid).as_deref(), Some("S-1-5-18"));
    // S-1-5-21-1-2-3-1001
    let mut long = vec![1u8, 5, 0, 0, 0, 0, 0, 5];
    for sub in [21u32, 1, 2, 3, 1001] {
        long.extend(sub.to_le_bytes());
    }
    assert_eq!(format_sid(&long).as_deref(), Some("S-1-5-21-1-2-3-1001"));
    assert_eq!(
        format_sid(&long[..10]),
        None,
        "truncated SID must not format"
    );

    let s = schema(vec![p("sid", TDH_INTYPE_SID.0), p("n", TDH_INTYPE_UINT8.0)]);
    let mut data = sid.to_vec();
    data.push(5);
    let d = decode_properties(&s, &data, 8).unwrap();
    assert_eq!(d.str("sid"), Some("S-1-5-18"));
    assert_eq!(d.u64("n"), Some(5));
}

#[test]
fn length_taken_from_an_earlier_property() {
    let mut blob = p("blob", TDH_INTYPE_BINARY.0);
    blob.flags = F_PARAM_LENGTH;
    blob.length = 0; // index of "len"
    let s = schema(vec![
        p("len", TDH_INTYPE_UINT16.0),
        blob,
        p("tail", TDH_INTYPE_UINT8.0),
    ]);
    let data = [3u8, 0, 0xAA, 0xBB, 0xCC, 0x77];
    let d = decode_properties(&s, &data, 8).unwrap();
    assert_eq!(d.get("blob"), Some(&Value::Bytes(vec![0xAA, 0xBB, 0xCC])));
    assert_eq!(d.u64("tail"), Some(0x77));
}

#[test]
fn count_taken_from_an_earlier_property() {
    let mut arr = p("items", TDH_INTYPE_UINT16.0);
    arr.flags = F_PARAM_COUNT;
    arr.count = 0;
    let s = schema(vec![p("n", TDH_INTYPE_UINT8.0), arr]);
    let data = [2u8, 1, 0, 2, 0];
    let d = decode_properties(&s, &data, 8).unwrap();
    assert_eq!(
        d.get("items"),
        Some(&Value::List(vec![Value::Unsigned(1), Value::Unsigned(2)]))
    );
}

#[test]
fn fixed_count_array() {
    let mut arr = p("v", TDH_INTYPE_UINT8.0);
    arr.flags = F_FIXED_COUNT;
    arr.count = 3;
    let d = decode_properties(&schema(vec![arr]), &[7, 8, 9], 8).unwrap();
    assert_eq!(d.get("v").unwrap().to_string(), "[7, 8, 9]");
}

#[test]
fn nested_struct() {
    let mut st = p("st", 0);
    st.flags = F_STRUCT;
    st.struct_start = 1;
    st.struct_members = 2;
    let s = Schema {
        props: vec![st, p("x", TDH_INTYPE_UINT8.0), p("y", TDH_INTYPE_UINT16.0)],
        top_level: 1,
        ..Schema::default()
    };
    let d = decode_properties(&s, &[5, 0x34, 0x12], 8).unwrap();
    assert_eq!(
        d.get("st"),
        Some(&Value::Struct(vec![
            ("x".into(), Value::Unsigned(5)),
            ("y".into(), Value::Unsigned(0x1234)),
        ]))
    );
    assert_eq!(d.consumed, 3);
}

#[test]
fn counted_string_and_manifest_counted_binary() {
    let mut data = 4u16.to_le_bytes().to_vec();
    data.extend("hi".encode_utf16().flat_map(u16::to_le_bytes));
    data.extend(2u16.to_le_bytes());
    data.extend([1u8, 2]);
    let s = schema(vec![
        p("s", TDH_INTYPE_MANIFEST_COUNTEDSTRING.0),
        p("b", TDH_INTYPE_MANIFEST_COUNTEDBINARY.0),
    ]);
    let d = decode_properties(&s, &data, 8).unwrap();
    assert_eq!(d.str("s"), Some("hi"));
    assert_eq!(d.get("b"), Some(&Value::Bytes(vec![1, 2])));
}

#[test]
fn truncated_payload_is_an_error_not_a_guess() {
    let s = schema(vec![p("a", TDH_INTYPE_UINT32.0)]);
    let e = decode_properties(&s, &[1, 2, 3], 8).unwrap_err();
    assert!(
        matches!(
            e,
            TdhError::Truncated {
                need: 4,
                have: 3,
                ..
            }
        ),
        "{e}"
    );
}

#[test]
fn unknown_in_type_stops_decoding() {
    let s = schema(vec![p("a", 9999)]);
    let e = decode_properties(&s, &[0; 8], 8).unwrap_err();
    assert!(
        matches!(e, TdhError::UnknownInType { in_type: 9999, .. }),
        "{e}"
    );
}

#[test]
fn bad_length_reference_is_an_error() {
    let mut blob = p("blob", TDH_INTYPE_BINARY.0);
    blob.flags = F_PARAM_LENGTH;
    blob.length = 7; // no such property
    let e = decode_properties(&schema(vec![blob]), &[0; 4], 8).unwrap_err();
    assert!(matches!(e, TdhError::BadReference { index: 7, .. }), "{e}");
}

#[test]
fn struct_cycle_is_cut_off() {
    let mut st = p("loop", 0);
    st.flags = F_STRUCT;
    st.struct_start = 0;
    st.struct_members = 1; // contains itself
    let s = Schema {
        props: vec![st],
        top_level: 1,
        ..Schema::default()
    };
    let e = decode_properties(&s, &[0; 4], 8).unwrap_err();
    assert!(matches!(e, TdhError::TooDeep(_)), "{e}");
}

#[test]
fn extra_trailing_bytes_are_reported_via_consumed() {
    let s = schema(vec![p("a", TDH_INTYPE_UINT8.0)]);
    let d = decode_properties(&s, &[1, 2, 3], 8).unwrap();
    assert_eq!(d.consumed, 1);
}

#[test]
fn schema_cache_key_includes_version_and_opcode() {
    let a = SchemaKey {
        provider: 1,
        id: 1,
        version: 0,
        opcode: 0,
    };
    let b = SchemaKey { version: 1, ..a };
    let c = SchemaKey { opcode: 1, ..a };
    let mut m = HashMap::new();
    m.insert(a, 1);
    m.insert(b, 2);
    m.insert(c, 3);
    assert_eq!(m.len(), 3);
}

// ---- manifest-backed tests: need no elevation, no live events ----

const KERNEL_PROCESS: GUID = crate::provider::KERNEL_PROCESS.guid;

#[test]
fn manifest_lists_the_process_events_we_use() {
    let events = manifest_events(&KERNEL_PROCESS).unwrap();
    for id in [1u16, 2, 5, 6] {
        assert!(
            events.iter().any(|e| e.Id == id),
            "event {id} missing from manifest"
        );
    }
}

#[test]
#[ignore = "diagnostic: prints every manifest schema; run with --ignored --nocapture"]
fn dump_manifest_schemas() {
    for prov in [
        crate::provider::KERNEL_PROCESS,
        crate::provider::KERNEL_FILE,
        crate::provider::KERNEL_REGISTRY,
    ] {
        println!("=== {}", prov.name);
        let mut events = manifest_events(&prov.guid).unwrap();
        events.sort_by_key(|e| (e.Id, e.Version));
        for d in events {
            match schema_from_manifest(&prov.guid, &d) {
                Ok(s) => {
                    let props: Vec<String> = s
                        .props
                        .iter()
                        .take(s.top_level)
                        .map(|p| format!("{}:{}", p.name, p.in_type))
                        .collect();
                    println!(
                        "id={} v={} task={} op={} kw={:#x} [{}]",
                        d.Id,
                        d.Version,
                        s.task_name,
                        s.opcode_name,
                        d.Keyword,
                        props.join(", ")
                    );
                }
                Err(e) => println!("id={} v={} ERR {e}", d.Id, d.Version),
            }
        }
    }
}

#[test]
fn every_manifest_schema_of_our_providers_is_decodable_by_type() {
    // Every in-type used by the providers we enable must be one the walker understands.
    for prov in [
        crate::provider::KERNEL_PROCESS,
        crate::provider::KERNEL_FILE,
        crate::provider::KERNEL_REGISTRY,
    ] {
        for d in manifest_events(&prov.guid).unwrap() {
            let s = schema_from_manifest(&prov.guid, &d).unwrap();
            // A zeroed payload must fail only by truncation, never by an unknown type.
            if let Err(e) = decode_properties(&s, &[0u8; 4096], 8) {
                assert!(
                    !matches!(e, TdhError::UnknownInType { .. } | TdhError::BadSchema(_)),
                    "{} id={} v={}: {e}",
                    prov.name,
                    d.Id,
                    d.Version
                );
            }
        }
    }
}

#[test]
fn absurd_array_count_is_rejected_without_looping() {
    let mut arr = p("items", TDH_INTYPE_NULL.0);
    arr.flags = F_PARAM_COUNT;
    arr.count = 0;
    let s = schema(vec![p("n", TDH_INTYPE_UINT32.0), arr]);
    let data = u32::MAX.to_le_bytes();
    let e = decode_properties(&s, &data, 8).unwrap_err();
    assert!(matches!(e, TdhError::Truncated { .. }), "{e}");
}

// ---- TDH call protocol and negative caching ----

#[test]
fn fetch_retries_when_the_required_size_changes_between_calls() {
    let mut calls = 0;
    let buf = fetch_info(
        |b, size| {
            calls += 1;
            // SAFETY: `size` is a valid pointer supplied by `fetch_info`.
            let size = unsafe { &mut *size };
            match (calls, b) {
                (1, None) => {
                    *size = 100;
                    ERROR_INSUFFICIENT_BUFFER.0
                }
                (2, Some(_)) => {
                    *size = 200; // grew in the meantime
                    ERROR_INSUFFICIENT_BUFFER.0
                }
                (3, Some(_)) => {
                    *size = 190;
                    ERROR_SUCCESS.0
                }
                other => panic!("unexpected call {other:?}"),
            }
        },
        "test",
    )
    .unwrap();
    assert_eq!((calls, buf.len), (3, 190));
}

#[test]
fn fetch_gives_up_after_the_attempt_limit_and_reports_other_errors_at_once() {
    let mut calls = 0;
    let e = fetch_info(
        |_, size| {
            calls += 1;
            // SAFETY: valid pointer from `fetch_info`.
            unsafe { *size = 64 };
            ERROR_INSUFFICIENT_BUFFER.0
        },
        "test",
    )
    .err()
    .unwrap();
    assert_eq!(calls, TDH_MAX_ATTEMPTS);
    assert!(matches!(e, TdhError::Api { code: 122, .. }));

    let mut calls = 0;
    let e = fetch_info(
        |_, _| {
            calls += 1;
            1168
        },
        "test",
    )
    .err()
    .unwrap();
    assert_eq!(
        (calls, e),
        (
            1,
            TdhError::Api {
                api: "test",
                code: 1168
            }
        )
    );
}

fn probe_event() -> OwnedEvent {
    OwnedEvent::synthetic(GUID::from_u128(7), 1, 0, 1, 1, 1)
}

#[test]
fn transient_failures_are_not_cached_but_not_found_is() {
    let mut cache = SchemaCache::new();
    let ev = probe_event();
    let mut fetches = 0;
    // A transient error (e.g. the buffer race) must be retried on the next event.
    for _ in 0..3 {
        let r = cache.get_with(&ev, |_| {
            fetches += 1;
            Err(TdhError::Api {
                api: "x",
                code: 122,
            })
        });
        assert!(r.is_none());
    }
    assert_eq!(fetches, 3, "transient errors are not cached");
    // The next attempt succeeds and sticks.
    assert!(cache.get_with(&ev, |_| { Ok(Schema::default()) }).is_some());
    assert!(cache.get_with(&ev, |_| panic!("must be cached")).is_some());

    // A definitive NOT_FOUND is cached as a failure.
    let other = OwnedEvent::synthetic(GUID::from_u128(8), 2, 0, 1, 1, 1);
    assert!(
        cache
            .get_with(&other, |_| Err(TdhError::Api {
                api: "x",
                code: 1168
            }))
            .is_none()
    );
    assert!(
        cache
            .get_with(&other, |_| panic!("NOT_FOUND must be cached"))
            .is_none()
    );
}

#[test]
fn manifest_enumeration_survives_concurrent_callers() {
    // The race that made `TdhEnumerateManifestProviderEvents` return INSUFFICIENT_BUFFER twice.
    let threads: Vec<_> = (0..8)
        .map(|_| {
            std::thread::spawn(|| {
                for _ in 0..30 {
                    manifest_schema(&crate::provider::KERNEL_FILE.guid, 24, None).unwrap();
                    manifest_events(&crate::provider::KERNEL_PROCESS.guid).unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
}
