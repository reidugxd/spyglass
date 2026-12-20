//! Declarative behavior rules (M8 step 3): plain TOML data matched against normalized events.
//! The built-in set is `rules/default.toml`; users add or replace rules (same `id`) with files in
//! `%APPDATA%\Spyglass\rules\*.toml`. Stateful detectors (rates, sequences) are code in `alerts.rs`.

use crate::model::{Event, Kind, Op};
use serde::Deserialize;

pub const DEFAULT_RULES: &str = include_str!("../rules/default.toml");

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    pub attack: Option<String>,
    pub severity: String,
    pub title: String,
    pub why: String,
    pub kind: Option<String>,
    #[serde(default)]
    pub ops: Vec<String>,
    #[serde(default)]
    pub path_any: Vec<String>,
    #[serde(default)]
    pub path_all: Vec<String>,
    #[serde(default)]
    pub path_none: Vec<String>,
    #[serde(default)]
    pub name_any: Vec<String>,
    #[serde(default)]
    pub value_any: Vec<String>,
    #[serde(default)]
    pub process_any: Vec<String>,
    #[serde(default)]
    pub process_not: Vec<String>,
    #[serde(default)]
    pub parent_any: Vec<String>,
    #[serde(default)]
    pub process_path_any: Vec<String>,
    #[serde(default)]
    pub include_failed: bool,
}

#[derive(Deserialize)]
struct File {
    #[serde(default)]
    rule: Vec<Rule>,
}

/// What the matcher needs besides the event itself.
#[derive(Default, Clone, Copy)]
pub struct Context<'a> {
    pub parent: Option<&'a str>,
    pub process_path: Option<&'a str>,
}

/// Parses one TOML document. Rule fields are normalized to lowercase here, once.
pub fn parse(text: &str) -> Result<Vec<Rule>, String> {
    let f: File = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut rules = f.rule;
    for r in &mut rules {
        for v in [
            &mut r.path_any,
            &mut r.path_all,
            &mut r.path_none,
            &mut r.name_any,
            &mut r.value_any,
            &mut r.process_any,
            &mut r.process_not,
            &mut r.parent_any,
            &mut r.process_path_any,
        ] {
            for s in v.iter_mut() {
                *s = s.to_ascii_lowercase();
            }
        }
    }
    for r in &rules {
        let has_matcher = r.kind.is_some()
            || !(r.ops.is_empty()
                && r.path_any.is_empty()
                && r.path_all.is_empty()
                && r.name_any.is_empty()
                && r.value_any.is_empty()
                && r.process_any.is_empty()
                && r.parent_any.is_empty()
                && r.process_path_any.is_empty());
        if !has_matcher {
            return Err(format!(
                "rule '{}' has no condition and would match everything",
                r.id
            ));
        }
    }
    Ok(rules)
}

/// Built-ins first, then every file's rules; a later rule with the same id replaces the earlier.
pub fn merge(base: Vec<Rule>, extra: Vec<Rule>) -> Vec<Rule> {
    let mut out = base;
    for r in extra {
        match out.iter().position(|o| o.id == r.id) {
            Some(i) => out[i] = r,
            None => out.push(r),
        }
    }
    out
}

/// ASCII-case-insensitive substring test without allocating (`needle` is already lowercase).
pub fn contains_ci(hay: &str, needle: &str) -> bool {
    let (h, n) = (hay.as_bytes(), needle.as_bytes());
    n.is_empty() || (h.len() >= n.len() && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n)))
}

pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// True when the operation failed (an NTSTATUS error code).
pub fn failed(e: &Event) -> bool {
    e.detail
        .get("status")
        .and_then(|s| s.as_str())
        .and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok())
        .is_some_and(|c| c >= 0xC000_0000)
}

pub fn op_name(op: Op) -> &'static str {
    match op {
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

fn kind_str(k: Kind) -> &'static str {
    k.as_str()
}

impl Rule {
    /// Cheap part of the match (no allocation): kind, operation, failure.
    pub fn applies_to(&self, e: &Event) -> bool {
        if let Some(k) = &self.kind
            && k != kind_str(e.kind)
        {
            return false;
        }
        if !self.ops.is_empty() && !self.ops.iter().any(|o| o == op_name(e.op)) {
            return false;
        }
        self.include_failed || !failed(e)
    }

    /// Full match (no allocation: comparisons ignore ASCII case in place).
    pub fn matches(&self, e: &Event, path: &str, ctx: &Context) -> bool {
        if !self.applies_to(e) {
            return false;
        }
        let proc = e.process.as_deref().unwrap_or("");
        if !self.process_any.is_empty()
            && !self
                .process_any
                .iter()
                .any(|p| p.eq_ignore_ascii_case(proc))
        {
            return false;
        }
        if self
            .process_not
            .iter()
            .any(|p| p.eq_ignore_ascii_case(proc))
        {
            return false;
        }
        if !self.path_any.is_empty() && !self.path_any.iter().any(|p| contains_ci(path, p)) {
            return false;
        }
        if !self.path_all.iter().all(|p| contains_ci(path, p)) {
            return false;
        }
        if self.path_none.iter().any(|p| contains_ci(path, p)) {
            return false;
        }
        if !self.name_any.is_empty()
            && !self
                .name_any
                .iter()
                .any(|n| n.eq_ignore_ascii_case(file_name(path)))
        {
            return false;
        }
        if !self.value_any.is_empty() {
            let v = e.detail.get("value").and_then(|v| v.as_str()).unwrap_or("");
            if !self.value_any.iter().any(|x| x.eq_ignore_ascii_case(v)) {
                return false;
            }
        }
        if !self.parent_any.is_empty() {
            let p = ctx.parent.unwrap_or("");
            if !self.parent_any.iter().any(|x| x.eq_ignore_ascii_case(p)) {
                return false;
            }
        }
        if !self.process_path_any.is_empty() {
            let p = ctx.process_path.unwrap_or("");
            if !self.process_path_any.iter().any(|x| contains_ci(p, x)) {
                return false;
            }
        }
        true
    }

    pub fn fill(&self, template: &str, e: &Event) -> String {
        template
            .replace("{process}", e.process.as_deref().unwrap_or("A program"))
            .replace("{path}", e.path.as_deref().unwrap_or("(unknown)"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_rules_parse_and_are_well_formed() {
        let rules = parse(DEFAULT_RULES).unwrap();
        assert!(rules.len() >= 14);
        let mut ids: Vec<_> = rules.iter().map(|r| r.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), rules.len(), "unique ids");
        for r in &rules {
            assert!(
                ["info", "low", "medium", "high"].contains(&r.severity.as_str()),
                "{}",
                r.id
            );
            let text = format!("{} {}", r.title, r.why).to_lowercase();
            assert!(
                !text.contains("malware") && !text.contains("virus"),
                "{}",
                r.id
            );
            assert!(r.attack.is_some(), "{} carries an ATT&CK id", r.id);
        }
    }

    #[test]
    fn a_user_rule_with_the_same_id_replaces_the_built_in() {
        let base = parse(DEFAULT_RULES).unwrap();
        let n = base.len();
        let mine = parse(
            "[[rule]]\nid='persistence-run-key'\nkind='file'\nseverity='low'\ntitle='t'\nwhy='w'\n[[rule]]\nid='mine'\nkind='file'\nseverity='info'\ntitle='t'\nwhy='w'\n",
        )
        .unwrap();
        let m = merge(base, mine);
        assert_eq!(m.len(), n + 1);
        assert_eq!(
            m.iter()
                .find(|r| r.id == "persistence-run-key")
                .unwrap()
                .severity,
            "low"
        );
    }

    #[test]
    fn a_rule_without_conditions_or_with_a_misspelled_field_is_rejected() {
        assert!(parse("[[rule]]\nid='x'\nseverity='low'\ntitle='t'\nwhy='w'\n").is_err());
        assert!(
            parse("[[rule]]\nid='x'\nseverity='low'\nkind='file'\npath_anny=['a']\ntitle='t'\nwhy='w'\n")
                .is_err()
        );
        assert!(
            parse("[[rule]]\nid='x'\nseverity='low'\nprocess_not=['a.exe']\ntitle='t'\nwhy='w'\n")
                .is_err(),
            "only exclusions is not a condition"
        );
    }

    #[test]
    fn bad_toml_is_an_error_not_a_panic() {
        assert!(parse("[[rule]\nid=").is_err());
    }
}
