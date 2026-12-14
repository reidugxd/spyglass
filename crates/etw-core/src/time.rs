//! FILETIME (100 ns ticks since 1601-01-01 UTC) to RFC 3339 with microseconds, and to local time of day.

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime,
};

const FILETIME_UNIX_EPOCH: i64 = 116_444_736_000_000_000;
const TICKS_PER_SEC: i64 = 10_000_000;

/// Days since 1970-01-01 -> (year, month, day). Howard Hinnant's `civil_from_days`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// `2026-12-13T11:31:02.123456Z` (UTC, microsecond precision, truncated not rounded).
pub fn filetime_to_rfc3339(filetime: i64) -> String {
    let since_unix = filetime.saturating_sub(FILETIME_UNIX_EPOCH);
    let secs = since_unix.div_euclid(TICKS_PER_SEC);
    let micros = since_unix.rem_euclid(TICKS_PER_SEC) / 10;
    let (y, mo, d) = civil_from_days(secs.div_euclid(86_400));
    let sod = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}.{micros:06}Z",
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60
    )
}

fn ticks_to_filetime(t: i64) -> FILETIME {
    let t = t.max(0) as u64;
    FILETIME {
        dwLowDateTime: t as u32,
        dwHighDateTime: (t >> 32) as u32,
    }
}

/// Offset of the local time zone from UTC, in 100 ns ticks, at the instant `filetime` (daylight saving
/// time included). 0 if the conversion fails (the caller then shows UTC).
pub fn local_offset_ticks(filetime: i64) -> i64 {
    let ft = ticks_to_filetime(filetime);
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    let mut local_ft = FILETIME::default();
    // SAFETY: every pointer refers to a live local of the right type; a `None` time zone means the
    // current one; the calls only read `ft`/`utc` and write `utc`/`local`/`local_ft`.
    let ok = unsafe {
        FileTimeToSystemTime(&ft, &mut utc).is_ok()
            && SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_ok()
            && SystemTimeToFileTime(&local, &mut local_ft).is_ok()
    };
    if !ok {
        return 0;
    }
    let local_ticks =
        (i64::from(local_ft.dwHighDateTime) << 32) | i64::from(local_ft.dwLowDateTime);
    // Both sides are truncated to whole milliseconds, so compare the whole-second parts.
    let utc_ticks = filetime - filetime.rem_euclid(TICKS_PER_SEC);
    local_ticks - local_ticks.rem_euclid(TICKS_PER_SEC) - utc_ticks
}

/// `HH:MM:SS.mmm` in the local time zone (for pretty mode and the TUI; JSON stays UTC).
pub fn filetime_to_local_hms(filetime: i64) -> String {
    let mut s = String::with_capacity(12);
    filetime_to_local_hms_into(&mut s, filetime);
    s
}

/// [`filetime_to_local_hms`] appended to `out` (no allocation if `out` has room for 12 bytes).
pub fn filetime_to_local_hms_into(out: &mut String, filetime: i64) {
    use std::fmt::Write;
    let shifted = filetime.saturating_add(local_offset_ticks(filetime));
    let secs = shifted.div_euclid(TICKS_PER_SEC);
    let ms = shifted.rem_euclid(TICKS_PER_SEC) / 10_000;
    let sod = secs.rem_euclid(86_400);
    let _ = write!(
        out,
        "{:02}:{:02}:{:02}.{ms:03}",
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_epoch() {
        assert_eq!(
            filetime_to_rfc3339(FILETIME_UNIX_EPOCH),
            "1970-01-01T00:00:00.000000Z"
        );
    }

    #[test]
    fn known_dates() {
        let ft = |unix_secs: i64| FILETIME_UNIX_EPOCH + unix_secs * TICKS_PER_SEC;
        assert_eq!(
            filetime_to_rfc3339(ft(951_782_400)),
            "2000-02-29T00:00:00.000000Z"
        );
        assert_eq!(
            filetime_to_rfc3339(ft(1_797_120_000)),
            "2026-12-13T00:00:00.000000Z"
        );
        assert_eq!(
            filetime_to_rfc3339(ft(1_797_120_000 + 3723)),
            "2026-12-13T01:02:03.000000Z"
        );
    }

    #[test]
    fn microseconds_truncate() {
        let ft = FILETIME_UNIX_EPOCH + 1_234_567; // 0.1234567 s
        assert_eq!(filetime_to_rfc3339(ft), "1970-01-01T00:00:00.123456Z");
    }

    #[test]
    fn filetime_zero_is_1601() {
        assert_eq!(filetime_to_rfc3339(0), "1601-01-01T00:00:00.000000Z");
    }

    #[test]
    fn local_time_is_utc_plus_a_whole_number_of_quarter_hours() {
        let ft = FILETIME_UNIX_EPOCH + (1_797_120_000 + 3723) * TICKS_PER_SEC;
        let off = local_offset_ticks(ft);
        assert_eq!(off % (900 * TICKS_PER_SEC), 0, "offset {off}");
        assert!(off.abs() <= 14 * 3600 * TICKS_PER_SEC);
        let local = filetime_to_local_hms(ft);
        assert_eq!(local.len(), 12, "{local}");
        assert_eq!(&local[8..], ".000");
    }
}
