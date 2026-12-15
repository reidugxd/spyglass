//! Filter rules as data (M7.1 step 3): include / exclude / highlight by program, PID, operation,
//! path, folder (subtree) or result, plus a time range. Every rule is visible as a chip in the
//! window; nothing narrows the view without being listed here (a hidden filter is how people get
//! lost in Process Monitor).
//!
//! Semantics, as in Process Monitor: *Exclude* hides what matches; *Include* keeps only what
//! matches, where several includes of the same kind are alternatives and different kinds all have
//! to hold; *Highlight* only marks rows. *Only problems for a program* hides that program's
//! successful events and leaves everybody else alone.

use crate::packed::EventView;
use std::mem::discriminant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Include,
    Exclude,
    Highlight,
    /// Hide the successful events of one program (a `Field::Program` rule).
    OnlyProblems,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Field {
    Program(String),
    Pid(u32),
    Operation(String),
    /// Exactly this path (a renamed file matches by either path).
    Path(String),
    /// This folder or key and everything below it.
    Subtree(String),
    /// A result name as the status column shows it (the raw one, e.g. `ACCESS_DENIED`).
    Result(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub action: Action,
    pub field: Field,
}

impl Rule {
    pub fn new(action: Action, field: Field) -> Self {
        Rule { action, field }
    }

    /// The text of the chip: "Excluded: svchost.exe".
    pub fn label(&self) -> String {
        let (verb, what) = match (&self.action, &self.field) {
            (Action::OnlyProblems, Field::Program(p)) => return format!("Only problems: {p}"),
            (a, f) => (
                match a {
                    Action::Include => "Only",
                    Action::Exclude => "Excluded",
                    Action::Highlight => "Highlighted",
                    Action::OnlyProblems => "Only problems",
                },
                match f {
                    Field::Program(p) => p.clone(),
                    Field::Pid(n) => format!("PID {n}"),
                    Field::Operation(o) => o.clone(),
                    Field::Path(p) => p.clone(),
                    Field::Subtree(p) => format!("{p}\\…"),
                    Field::Result(r) => r.clone(),
                },
            ),
        };
        format!("{verb}: {what}")
    }
}

/// `path` is `prefix` or lies below it (ASCII case-insensitive, whole path components only).
fn in_subtree(path: &str, prefix: &str) -> bool {
    let prefix = prefix.trim_end_matches('\\');
    let (p, q) = (path.as_bytes(), prefix.as_bytes());
    p.len() >= q.len()
        && p[..q.len()].eq_ignore_ascii_case(q)
        && (p.len() == q.len() || p[q.len()] == b'\\')
}

impl Field {
    pub fn matches<E: EventView>(&self, e: &E) -> bool {
        match self {
            Field::Program(n) => e.process().is_some_and(|p| p.eq_ignore_ascii_case(n)),
            Field::Pid(n) => e.pid() == *n,
            Field::Operation(o) => e.op().as_str().eq_ignore_ascii_case(o),
            Field::Path(p) => {
                e.path().is_some_and(|x| x.eq_ignore_ascii_case(p))
                    || e.old_path().is_some_and(|x| x.eq_ignore_ascii_case(p))
            }
            Field::Subtree(p) => {
                e.path().is_some_and(|x| in_subtree(x, p))
                    || e.old_path().is_some_and(|x| in_subtree(x, p))
            }
            // The text the result column shows (a name, a hex code or "no status"). A result chip made
            // from a row carries at most 31 bytes of it, so a full-length chip is a prefix test.
            Field::Result(r) => crate::style::failure_str(e).is_some_and(|s| {
                s.eq_ignore_ascii_case(r)
                    || (r.len() >= 31
                        && s.len() > r.len()
                        && s.is_char_boundary(r.len())
                        && s[..r.len()].eq_ignore_ascii_case(r))
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuleSet {
    pub rules: Vec<Rule>,
    /// Hide events before this timestamp (FILETIME ticks), when set.
    pub not_before: Option<i64>,
    /// Hide events after this timestamp, when set.
    pub not_after: Option<i64>,
}

impl RuleSet {
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty() && self.not_before.is_none() && self.not_after.is_none()
    }

    /// Adds a rule unless the same one is already there.
    pub fn add(&mut self, rule: Rule) {
        if !self.rules.contains(&rule) {
            self.rules.push(rule);
        }
    }

    /// Does the event stay in the view?
    pub fn passes<E: EventView>(&self, e: &E) -> bool {
        if let Some(ts) = e.timestamp()
            && (self.not_before.is_some_and(|t| ts < t) || self.not_after.is_some_and(|t| ts > t))
        {
            return false;
        }
        for r in &self.rules {
            match r.action {
                Action::Exclude if r.field.matches(e) => return false,
                Action::OnlyProblems if !e.failed() && r.field.matches(e) => return false,
                _ => {}
            }
        }
        for (i, r) in self.rules.iter().enumerate() {
            if r.action != Action::Include {
                continue;
            }
            let kind = discriminant(&r.field);
            let first_of_kind = !self.rules[..i]
                .iter()
                .any(|o| o.action == Action::Include && discriminant(&o.field) == kind);
            if first_of_kind
                && !self.rules.iter().any(|o| {
                    o.action == Action::Include
                        && discriminant(&o.field) == kind
                        && o.field.matches(e)
                })
            {
                return false;
            }
        }
        true
    }

    pub fn highlighted<E: EventView>(&self, e: &E) -> bool {
        self.rules
            .iter()
            .any(|r| r.action == Action::Highlight && r.field.matches(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::tests::ev;
    use tracer_engine::model::{Kind, Op};

    fn file(path: &str) -> tracer_engine::model::Event {
        ev(Kind::File, Op::Write, path, None)
    }

    #[test]
    fn subtree_matches_whole_components_only() {
        assert!(in_subtree("C:\\Users\\x\\a.txt", "c:\\users\\X"));
        assert!(in_subtree("C:\\Users\\x", "C:\\Users\\x\\"));
        assert!(!in_subtree("C:\\Users\\xylophone\\a", "C:\\Users\\x"));
    }

    #[test]
    fn exclude_hides_include_narrows_highlight_only_marks() {
        let mut s = RuleSet::default();
        assert!(s.passes(&file("C:\\a")));
        s.add(Rule::new(
            Action::Exclude,
            Field::Subtree("C:\\Windows".into()),
        ));
        assert!(!s.passes(&file("C:\\Windows\\x.dll")));
        assert!(s.passes(&file("C:\\Users\\x")));
        s.add(Rule::new(Action::Include, Field::Operation("Write".into())));
        assert!(s.passes(&file("C:\\Users\\x")));
        s.add(Rule::new(Action::Include, Field::Operation("Read".into())));
        assert!(
            s.passes(&file("C:\\Users\\x")),
            "includes of one kind are alternatives"
        );
        s.add(Rule::new(Action::Include, Field::Pid(99999)));
        assert!(
            !s.passes(&file("C:\\Users\\x")),
            "different kinds must all hold"
        );
        let mut h = RuleSet::default();
        h.add(Rule::new(
            Action::Highlight,
            Field::Operation("Write".into()),
        ));
        assert!(h.passes(&file("C:\\a")) && h.highlighted(&file("C:\\a")));
    }

    #[test]
    fn labels_say_what_the_chip_does() {
        let r = Rule::new(Action::Exclude, Field::Program("svchost.exe".into()));
        assert_eq!(r.label(), "Excluded: svchost.exe");
        let r = Rule::new(Action::OnlyProblems, Field::Program("a.exe".into()));
        assert_eq!(r.label(), "Only problems: a.exe");
    }

    #[test]
    fn a_time_range_hides_outside_events_only_when_the_event_has_a_time() {
        // `Event` carries no packed timestamp, so it is never cut by the range.
        let s = RuleSet {
            not_before: Some(i64::MAX),
            ..RuleSet::default()
        };
        assert!(s.passes(&file("C:\\a")));
    }
}
