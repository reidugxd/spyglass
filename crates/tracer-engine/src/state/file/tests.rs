use super::*;

fn t0() -> Instant {
    Instant::now()
}

fn pc(object: u64) -> PendingCreate {
    PendingCreate {
        stack: None,
        ts: 1,
        pid: 1,
        tid: 1,
        object,
        path: Some("C:\\x".into()),
        options: 0,
        attributes: 0,
        share_access: 0,
        new_file: false,
        delete_on_close: false,
    }
}

#[test]
fn create_lookup_close() {
    let mut t = FileTable::new(100);
    assert!(t.on_create(0xA, r"C:\a.txt", 10));
    assert_eq!(t.lookup(0xA, None).as_deref(), Some(r"C:\a.txt"));
    t.on_close(0xA, 20, t0());
    assert!(t.lookup(0xA, None).is_none());
    assert_eq!(
        t.sizes().tombstones,
        0,
        "a Close of a known object needs no tombstone"
    );
}

#[test]
fn unknown_object_resolves_by_key() {
    let mut t = FileTable::new(100);
    t.name_created(0x55, r"C:\named.txt");
    assert_eq!(
        t.lookup(0xDEAD, Some(0x55)).as_deref(),
        Some(r"C:\named.txt")
    );
    assert!(t.lookup(0xDEAD, Some(0x56)).is_none());
    assert!(t.lookup(0xDEAD, None).is_none());
    t.name_deleted(0x55);
    assert!(t.lookup(0xDEAD, Some(0x55)).is_none());
}

#[test]
fn learn_key_makes_later_object_less_reads_resolve() {
    let mut t = FileTable::new(100);
    t.on_create(1, r"C:\f", 1);
    let p = t.lookup(1, None).unwrap();
    t.learn_key(0x77, &p);
    t.on_close(1, 2, t0());
    assert_eq!(t.lookup(1, Some(0x77)).as_deref(), Some(r"C:\f"));
}

#[test]
fn key_counters_split_object_hits_fallback_hits_and_misses() {
    let mut t = FileTable::new(100);
    t.on_create(1, r"C:\a", 1);
    t.name_created(7, r"C:\b");
    // by object / by key (fallback) / key known by neither / no key at all
    assert!(t.lookup(1, Some(99)).is_some());
    assert!(t.lookup(2, Some(7)).is_some());
    assert!(t.lookup(2, Some(99)).is_none());
    assert!(t.lookup(2, None).is_none());
    let s = t.sizes().key_stats;
    assert_eq!(
        (
            s.lookups,
            s.by_object,
            s.by_key,
            s.unresolved_with_key,
            s.unresolved_no_key
        ),
        (4, 1, 1, 1, 1)
    );
    assert_eq!(
        s.fallback_age,
        [1, 0, 0, 0],
        "the key was the newest insert"
    );
    assert_eq!(s.inserts_name_create, 1);
}

#[test]
fn fallback_hits_are_bucketed_by_the_age_of_the_key() {
    let mut t = FileTable::new(50_000);
    t.name_created(1, r"C:\old");
    for k in 100..(100 + 5_000u64) {
        t.name_created(k, r"C:\other"); // 5 000 newer inserts
    }
    assert!(t.lookup(2, Some(1)).is_some());
    assert_eq!(t.sizes().key_stats.fallback_age, [0, 0, 1, 0]);
}

#[test]
fn name_delete_and_learn_and_rename_are_counted() {
    let mut t = FileTable::new(100);
    let p: Arc<str> = Arc::from(r"C:\x");
    t.learn_key(5, &p);
    t.learn_key(5, &p); // same path: not a new insert
    t.name_deleted(5);
    t.name_deleted(5);
    t.on_create(1, r"C:\x", 1);
    t.set_object_path(1, Some(9), r"C:\y");
    let s = t.sizes().key_stats;
    assert_eq!((s.inserts_learn, s.inserts_rename), (1, 1));
    assert_eq!((s.name_delete_hit, s.name_delete_miss), (1, 1));
}

#[test]
fn the_key_map_has_its_own_smaller_cap() {
    let mut t = FileTable::new(DEFAULT_CAP);
    for k in 0..(KEY_CAP as u64 + 4_000) {
        t.name_created(k, r"C:\x");
    }
    let s = t.sizes();
    assert_eq!(s.keys, KEY_CAP);
    assert!(s.evictions >= 4_000, "{s:?}");
    // A small test table keeps its small cap.
    let mut small = FileTable::new(10);
    for k in 0..50u64 {
        small.name_created(k, r"C:\x");
    }
    assert_eq!(small.sizes().keys, 10);
}

#[test]
fn pending_queue_is_bounded_by_live_creates_not_by_the_create_rate() {
    let mut p = PendingCreates::default();
    let now = Instant::now();
    // Creates that complete at once leave a stale queue entry each, behind a live one that never expires here.
    p.insert(1, pc(1), now);
    for irp in 2..50_000u64 {
        p.insert(irp, pc(irp), now);
        p.take(irp);
    }
    assert_eq!(p.len(), 1);
    assert!(
        p.order.len() <= 2 + 1024 + 1,
        "queue grew to {}",
        p.order.len()
    );
    // The live one is still there and still expires normally.
    assert_eq!(
        p.drain_expired(now + Duration::from_secs(60), PENDING_TIMEOUT)
            .len(),
        1
    );
}

#[test]
fn equal_paths_share_one_allocation() {
    let mut t = FileTable::new(100);
    t.on_create(1, r"C:\same", 1);
    t.on_create(2, r"C:\same", 2);
    let (a, b) = (t.lookup(1, None).unwrap(), t.lookup(2, None).unwrap());
    assert!(Arc::ptr_eq(&a, &b));
    assert_eq!(t.sizes().interned, 1);
}

#[test]
fn interner_sweeps_strings_nobody_uses() {
    let mut t = FileTable::new(64);
    for i in 0..1000u64 {
        t.on_create(i, &format!(r"C:\f{i}"), 1);
        t.on_close(i, 2, t0());
    }
    assert!(t.sizes().interned < 200, "interned={}", t.sizes().interned);
}

#[test]
fn object_map_is_capped_oldest_first() {
    let mut t = FileTable::new(3);
    for i in 1..=5u64 {
        t.on_create(i, &format!("C:\\{i}"), i as i64);
    }
    let s = t.sizes();
    assert_eq!((s.objects, s.peak_objects, s.evictions), (3, 3, 2));
    assert!(t.lookup(1, None).is_none() && t.lookup(2, None).is_none());
    assert!(t.lookup(3, None).is_some() && t.lookup(5, None).is_some());
}

#[test]
fn key_map_is_capped_too() {
    let mut t = FileTable::new(2);
    for k in 1..=10u64 {
        t.name_created(k, &format!("C:\\{k}"));
    }
    assert_eq!(t.sizes().keys, 2);
    assert!(t.lookup(0, Some(10)).is_some() && t.lookup(0, Some(1)).is_none());
}

#[test]
fn reinserting_a_key_does_not_make_it_evictable_by_its_stale_queue_entry() {
    let mut t = FileTable::new(2);
    t.on_create(1, "a", 1);
    t.on_create(2, "b", 2);
    t.on_create(1, "a2", 3); // refresh 1: its first queue entry is now stale
    t.on_create(3, "c", 4); // evicts 2 (oldest live), not 1
    assert!(t.lookup(1, None).is_some() && t.lookup(3, None).is_some());
    assert!(t.lookup(2, None).is_none());
}

// ---- out-of-order delivery ----

#[test]
fn late_older_create_does_not_resurrect_a_closed_object() {
    let mut t = FileTable::new(100);
    // Close (ts=100) arrives first, the Create (ts=50) arrives afterwards.
    t.on_close(0xA, 100, t0());
    assert_eq!(t.sizes().tombstones, 1);
    assert!(
        !t.on_create(0xA, r"C:\old.txt", 50),
        "stale create must be rejected"
    );
    assert!(t.lookup(0xA, None).is_none());
}

#[test]
fn newer_create_after_a_tombstone_is_a_legitimate_reuse_of_the_address() {
    let mut t = FileTable::new(100);
    t.on_close(0xA, 100, t0());
    assert!(t.on_create(0xA, r"C:\new.txt", 200));
    assert_eq!(t.lookup(0xA, None).as_deref(), Some(r"C:\new.txt"));
    assert_eq!(t.sizes().tombstones, 0);
}

#[test]
fn tombstones_expire() {
    let mut t = FileTable::new(100);
    let now = t0();
    t.on_close(0xA, 100, now);
    t.expire_tombstones(now + Duration::from_secs(5));
    assert_eq!(t.sizes().tombstones, 1);
    t.expire_tombstones(now + Duration::from_secs(11));
    assert_eq!(t.sizes().tombstones, 0);
    assert!(
        t.on_create(0xA, r"C:\ok", 50),
        "after expiry an old create is accepted again"
    );
}

#[test]
fn tombstone_replaced_by_a_newer_close_survives_the_old_expiry() {
    let mut t = FileTable::new(100);
    let now = t0();
    t.on_close(0xA, 100, now);
    t.on_close(0xA, 300, now + Duration::from_secs(8));
    t.expire_tombstones(now + Duration::from_secs(11));
    assert_eq!(
        t.sizes().tombstones,
        1,
        "the newer tombstone is still within its TTL"
    );
    assert!(!t.on_create(0xA, "x", 200));
}

#[test]
fn tombstone_count_is_capped() {
    let mut t = FileTable::new(100);
    for i in 0..(10_000_u64 + 500) {
        t.on_close(i, 1, t0());
    }
    assert_eq!(t.sizes().tombstones, 10_000);
}

#[test]
fn failed_create_is_forgotten_immediately() {
    let mut t = FileTable::new(100);
    t.on_create(9, r"C:\missing", 1);
    t.forget_object(9);
    assert!(t.lookup(9, None).is_none());
}

#[test]
fn rename_updates_path_for_object_and_key() {
    let mut t = FileTable::new(100);
    t.on_create(1, r"C:\a", 1);
    t.set_object_path(1, Some(7), r"C:\b");
    assert_eq!(t.lookup(1, None).as_deref(), Some(r"C:\b"));
    assert_eq!(t.lookup(99, Some(7)).as_deref(), Some(r"C:\b"));
}

// ---- pending creates ----

#[test]
fn pending_take_and_contains() {
    let mut p = PendingCreates::default();
    let now = t0();
    assert!(p.insert(0x10, pc(1), now).is_none());
    assert!(p.contains(0x10) && !p.contains(0x11));
    assert_eq!(p.take(0x10).unwrap().object, 1);
    assert!(p.is_empty());
}

#[test]
fn irp_reuse_returns_the_replaced_pending_create() {
    let mut p = PendingCreates::default();
    let now = t0();
    p.insert(0x10, pc(1), now);
    let replaced = p
        .insert(0x10, pc(2), now + Duration::from_millis(1))
        .unwrap();
    assert_eq!(replaced.object, 1);
    assert_eq!(p.len(), 1);
}

#[test]
fn pending_expires_in_insertion_order_and_skips_taken_ones() {
    let mut p = PendingCreates::default();
    let now = t0();
    p.insert(1, pc(1), now);
    p.insert(2, pc(2), now + Duration::from_secs(1));
    p.insert(3, pc(3), now + Duration::from_secs(4));
    p.take(2); // completed normally
    let out = p.drain_expired(now + Duration::from_secs(6), PENDING_TIMEOUT);
    assert_eq!(out.iter().map(|c| c.object).collect::<Vec<_>>(), [1]);
    assert_eq!(p.len(), 1);
    let out = p.drain_expired(now + Duration::from_secs(10), PENDING_TIMEOUT);
    assert_eq!(out.len(), 1);
    assert!(p.is_empty());
}

#[test]
fn replaced_irp_is_not_expired_by_its_stale_queue_entry() {
    let mut p = PendingCreates::default();
    let now = t0();
    p.insert(1, pc(1), now);
    p.insert(1, pc(2), now + Duration::from_secs(4));
    // t=6: the first entry is 6 s old but replaced; the live one is only 2 s old.
    assert!(
        p.drain_expired(now + Duration::from_secs(6), PENDING_TIMEOUT)
            .is_empty()
    );
    assert_eq!(p.len(), 1);
}

#[test]
fn close_reports_delete_on_close_objects() {
    let mut t = FileTable::new(100);
    t.on_create(1, r"C:\gone", 1);
    t.on_create(2, r"C:\stays", 2);
    t.mark_delete_on_close(1);
    let c1 = t.on_close(1, 10, t0()).unwrap();
    assert!(c1.delete_on_close && &*c1.path == r"C:\gone");
    assert!(!t.on_close(2, 11, t0()).unwrap().delete_on_close);
    assert!(
        t.on_close(3, 12, t0()).is_none(),
        "unknown object: nothing to report"
    );
}

#[test]
fn rename_keeps_the_delete_on_close_flag() {
    let mut t = FileTable::new(100);
    t.on_create(1, r"C:", 1);
    t.mark_delete_on_close(1);
    t.set_object_path(1, None, r"C:");
    let c = t.on_close(1, 5, t0()).unwrap();
    assert!(c.delete_on_close && &*c.path == r"C:");
}

#[test]
fn bookkeeping_invariant_holds_over_a_mixed_sequence() {
    let mut t = FileTable::new(5);
    let now = t0();
    for i in 0..40u64 {
        t.on_create(i, &format!("C:\\{i}"), i as i64);
        match i % 4 {
            0 => {
                t.on_close(i, 100 + i as i64, now);
            }
            1 => t.forget_object(i),
            2 => {
                t.on_create(i, "again", 1); // re-insert of a live object is not a new object
            }
            _ => {}
        }
        t.on_close(1000 + i, 1, now); // unknown object: not counted as closed
    }
    let s = t.sizes();
    assert_eq!(s.added, 40);
    assert_eq!(
        s.added,
        s.closed + s.forgotten + t.object_evictions() + s.objects as u64,
        "{s:?}"
    );
}

#[test]
fn expiring_many_tombstones_is_linear() {
    let mut t = FileTable::new(100);
    let now = t0();
    for i in 0..10_000_u64 {
        t.on_close(i, 1, now);
    }
    let started = Instant::now();
    t.expire_tombstones(now + Duration::from_secs(60));
    assert_eq!(t.sizes().tombstones, 0);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "expiry took {:?}",
        started.elapsed()
    );
}
