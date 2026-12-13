//! Process filter (`--proc`), applied as early as the engine can: right after normalization,
//! before anything is formatted or written.

#[derive(Debug, Clone, Default)]
pub struct ProcFilter {
    names: Vec<String>,
    pids: Vec<u32>,
}

impl ProcFilter {
    /// Each spec is a PID (all digits) or a case-insensitive process name.
    pub fn new<S: AsRef<str>>(specs: &[S]) -> Self {
        let mut f = Self::default();
        for s in specs {
            let s = s.as_ref().trim();
            match s.parse::<u32>() {
                Ok(pid) => f.pids.push(pid),
                Err(_) if !s.is_empty() => f.names.push(s.to_lowercase()),
                Err(_) => {}
            }
        }
        f
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && self.pids.is_empty()
    }

    pub fn matches(&self, pid: u32, name: Option<&str>) -> bool {
        if self.is_empty() {
            return true;
        }
        self.pids.contains(&pid)
            || name.is_some_and(|n| {
                let n = n.to_lowercase();
                self.names.contains(&n)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_filter_matches_everything() {
        assert!(ProcFilter::new::<&str>(&[]).matches(1, None));
    }

    #[test]
    fn name_match_is_case_insensitive_and_exact() {
        let f = ProcFilter::new(&["Notepad.EXE"]);
        assert!(f.matches(5, Some("notepad.exe")));
        assert!(f.matches(5, Some("NOTEPAD.exe")));
        assert!(!f.matches(5, Some("notepad.exe.bak")));
        assert!(!f.matches(5, None));
    }

    #[test]
    fn pid_specs_match_by_pid() {
        let f = ProcFilter::new(&["1234", "x.exe"]);
        assert!(f.matches(1234, None));
        assert!(f.matches(1, Some("x.exe")));
        assert!(!f.matches(1235, Some("y.exe")));
    }

    #[test]
    fn blank_specs_are_ignored() {
        assert!(ProcFilter::new(&["  ", ""]).is_empty());
    }
}
