//! Privacy mode (M8 step 4.2): hides what identifies the person or the machine, wherever text is
//! shown or exported: the user name in profile paths (`C:\Users\<you>` -> `%USERPROFILE%`), the
//! computer name, account SIDs and private/local IP addresses. One process-wide switch, so the
//! table, the details, the feed, the reports and the copy/export actions all agree.

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

static ON: AtomicBool = AtomicBool::new(false);
static IDENT: OnceLock<RwLock<(String, String)>> = OnceLock::new();

fn ident() -> &'static RwLock<(String, String)> {
    IDENT.get_or_init(|| {
        RwLock::new((
            std::env::var("USERNAME").unwrap_or_default(),
            std::env::var("COMPUTERNAME").unwrap_or_default(),
        ))
    })
}

pub fn set_enabled(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Overrides the detected user and computer name (tests, and a future "mask another name").
pub fn set_identity(user: &str, computer: &str) {
    if let Ok(mut g) = ident().write() {
        *g = (user.to_owned(), computer.to_owned());
    }
}

/// `s` with identifying parts hidden when privacy mode is on; borrowed and untouched when it is off
/// or there is nothing to hide (no allocation on the common path).
pub fn apply(s: &str) -> Cow<'_, str> {
    if !enabled() {
        return Cow::Borrowed(s);
    }
    mask(s)
}

/// The same, always on (reports and exports use this when their own privacy option is set).
pub fn mask(s: &str) -> Cow<'_, str> {
    match ident().read() {
        Ok(g) => mask_with(s, &g.0, &g.1),
        Err(_) => Cow::Borrowed(s),
    }
}

/// Masks every string inside a JSON value (keys are left alone). Use this, not [`mask`] on the
/// serialized text: JSON escapes a backslash as two, which no path pattern would match.
pub fn mask_json(v: &mut serde_json::Value, always: bool) {
    match v {
        serde_json::Value::String(s) => {
            let masked = if always { mask(s) } else { apply(s) };
            if let Cow::Owned(m) = masked {
                *s = m;
            }
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(|x| mask_json(x, always)),
        serde_json::Value::Object(o) => o.values_mut().for_each(|x| mask_json(x, always)),
        _ => {}
    }
}

fn replace_ci(s: &str, needle: &str, with: &str, boundary: bool) -> Option<String> {
    if needle.len() < 2 {
        return None;
    }
    let (hay_l, n_l) = (s.to_ascii_lowercase(), needle.to_ascii_lowercase());
    let mut out = String::new();
    let (mut last, mut found) = (0, false);
    let mut from = 0;
    while let Some(i) = hay_l[from..].find(&n_l) {
        let at = from + i;
        let end = at + n_l.len();
        let word = |c: Option<u8>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_');
        let ok = !boundary
            || (!word(at.checked_sub(1).map(|p| s.as_bytes()[p]))
                && !word(s.as_bytes().get(end).copied()));
        if ok {
            out.push_str(&s[last..at]);
            out.push_str(with);
            last = end;
            found = true;
        }
        from = end;
    }
    found.then(|| {
        out.push_str(&s[last..]);
        out
    })
}

fn private_ip(a: [u32; 4]) -> bool {
    a[0] == 10
        || a[0] == 127
        || (a[0] == 172 && (16..=31).contains(&a[1]))
        || (a[0] == 192 && a[1] == 168)
        || (a[0] == 169 && a[1] == 254)
}

/// Replaces dotted-quad private addresses by `<local IP>`.
fn mask_ips(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = String::new();
    let (mut last, mut i, mut found) = (0, 0, false);
    while i < b.len() {
        if b[i].is_ascii_digit()
            && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'.'))
        {
            let mut j = i;
            let mut parts = Vec::new();
            loop {
                let st = j;
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                }
                if j == st || j - st > 3 {
                    parts.clear();
                    break;
                }
                parts.push(s[st..j].parse::<u32>().unwrap_or(999));
                if parts.len() == 4 || j >= b.len() || b[j] != b'.' {
                    break;
                }
                j += 1;
            }
            let tail_ok = j >= b.len()
                || !(b[j].is_ascii_alphanumeric()
                    || b[j] == b'.' && j + 1 < b.len() && b[j + 1].is_ascii_digit());
            if parts.len() == 4
                && parts.iter().all(|&p| p <= 255)
                && tail_ok
                && private_ip([parts[0], parts[1], parts[2], parts[3]])
            {
                out.push_str(&s[last..i]);
                out.push_str("<local IP>");
                last = j;
                found = true;
                i = j;
                continue;
            }
        }
        i += 1;
    }
    found.then(|| {
        out.push_str(&s[last..]);
        out
    })
}

/// `S-1-5-21-...` account SIDs (the user's own and any other) become `<SID>`.
fn mask_sids(s: &str) -> Option<String> {
    let l = s.to_ascii_lowercase();
    let key = "s-1-5-21-";
    if !l.contains(key) {
        return None;
    }
    let mut out = String::new();
    let mut rest = 0;
    while let Some(i) = l[rest..].find(key) {
        let at = rest + i;
        let mut end = at + key.len();
        while end < s.len() && (s.as_bytes()[end].is_ascii_digit() || s.as_bytes()[end] == b'-') {
            end += 1;
        }
        out.push_str(&s[rest..at]);
        out.push_str("<SID>");
        rest = end;
    }
    out.push_str(&s[rest..]);
    Some(out)
}

pub fn mask_with<'a>(s: &'a str, user: &str, computer: &str) -> Cow<'a, str> {
    let mut cur: Cow<'a, str> = Cow::Borrowed(s);
    if !user.is_empty() {
        let pat = format!("\\users\\{user}").to_ascii_lowercase();
        if let Some(r) = replace_profile(&cur, &pat) {
            cur = Cow::Owned(r);
        }
    }
    if !computer.is_empty()
        && let Some(r) = replace_ci(&cur, computer, "<computer>", true)
    {
        cur = Cow::Owned(r);
    }
    if let Some(r) = mask_sids(&cur) {
        cur = Cow::Owned(r);
    }
    if let Some(r) = mask_ips(&cur) {
        cur = Cow::Owned(r);
    }
    cur
}

/// `X:\Users\name` (a drive letter, then the profile folder) -> `%USERPROFILE%`.
fn replace_profile(s: &str, pat: &str) -> Option<String> {
    let l = s.to_ascii_lowercase();
    let mut out = String::new();
    let (mut last, mut from, mut found) = (0, 0, false);
    while let Some(i) = l[from..].find(pat) {
        let at = from + i;
        let end = at + pat.len();
        let after_ok = s
            .as_bytes()
            .get(end)
            .is_none_or(|&c| c == b'\\' || c == b'/' || !c.is_ascii_alphanumeric());
        if after_ok
            && at >= 2
            && s.as_bytes()[at - 1] == b':'
            && s.as_bytes()[at - 2].is_ascii_alphabetic()
        {
            out.push_str(&s[last..at - 2]);
            out.push_str("%USERPROFILE%");
            last = end;
            found = true;
        }
        from = end;
    }
    found.then(|| {
        out.push_str(&s[last..]);
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(s: &str) -> String {
        mask_with(s, "Reidu", "DESKTOP-ABC123").into_owned()
    }

    #[test]
    fn the_profile_folder_becomes_userprofile() {
        assert_eq!(
            m(r"C:\Users\Reidu\AppData\Roaming\x.dat"),
            r"%USERPROFILE%\AppData\Roaming\x.dat"
        );
        assert_eq!(m(r"d:\users\reidu"), "%USERPROFILE%");
        assert_eq!(
            m(r"C:\Users\Reiduxyz\a"),
            r"C:\Users\Reiduxyz\a",
            "another user whose name starts the same"
        );
        assert_eq!(m(r"C:\Users\Other\a"), r"C:\Users\Other\a");
    }

    #[test]
    fn the_computer_name_is_hidden_as_a_whole_word() {
        assert_eq!(m(r"\\DESKTOP-ABC123\share\f"), r"\\<computer>\share\f");
        assert_eq!(m("desktop-abc123x"), "desktop-abc123x");
    }

    #[test]
    fn sids_are_hidden() {
        assert_eq!(
            m(r"HKU\S-1-5-21-111-222-333-1001\Software"),
            r"HKU\<SID>\Software"
        );
        assert_eq!(
            m(r"HKLM\S-1-5-18"),
            r"HKLM\S-1-5-18",
            "well-known SIDs are not personal"
        );
    }

    #[test]
    fn only_private_addresses_are_hidden() {
        assert_eq!(m("192.168.1.20:443"), "<local IP>:443");
        assert_eq!(m("10.0.0.5"), "<local IP>");
        assert_eq!(m("172.20.1.1 and 172.40.1.1"), "<local IP> and 172.40.1.1");
        assert_eq!(m("203.0.113.9"), "203.0.113.9");
        assert_eq!(m("v1.2.3.4.5"), "v1.2.3.4.5");
        assert_eq!(m("10.0.0.256"), "10.0.0.256");
    }

    #[test]
    fn nothing_to_hide_borrows() {
        assert!(matches!(
            mask_with("C:\\Windows\\x", "Reidu", "PC1"),
            Cow::Borrowed(_)
        ));
    }

    #[test]
    fn json_strings_are_masked_inside_the_value_not_the_escaped_text() {
        set_identity("Reidu", "PC1");
        let mut v =
            serde_json::json!({"a": r"C:\Users\Reidu\Documents\x.txt", "n": [r"\\PC1\share", 5]});
        let text = v.to_string();
        assert!(
            mask(&text).contains("Reidu"),
            "the escaped text defeats the path pattern"
        );
        mask_json(&mut v, true);
        let out = v.to_string();
        assert!(!out.contains("Reidu") && !out.contains("PC1"), "{out}");
        assert!(out.contains("%USERPROFILE%"));
    }

    #[test]
    fn the_switch_controls_apply() {
        set_identity("Reidu", "PC1");
        set_enabled(false);
        assert_eq!(apply(r"C:\Users\Reidu\a"), r"C:\Users\Reidu\a");
        set_enabled(true);
        assert_eq!(apply(r"C:\Users\Reidu\a"), r"%USERPROFILE%\a");
        set_enabled(false);
        assert_eq!(mask(r"C:\Users\Reidu\a"), r"%USERPROFILE%\a");
    }
}
