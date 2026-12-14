//! Activity per target over time: the data behind the thermal strip. One *lane* per monitored
//! target; each lane counts the events of the last minute in 250 ms buckets (by EVENT time, so the
//! strip is right even though ETW delivers a second late). Counting is O(lanes) per event with no
//! allocation; a renderer copies a lane's 240 counts with [`Heat::fill`].

/// Width of one bucket.
pub const BUCKET_MS: i64 = 250;
/// Buckets shown: 60 seconds.
pub const BUCKETS: usize = 240;
const RING: usize = 256;
const TICKS_PER_MS: i64 = 10_000;
const BUCKET_TICKS: i64 = BUCKET_MS * TICKS_PER_MS;

/// Which events a lane counts: a process name (substring, case-insensitive) or a PID; an empty
/// spec counts everything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneSpec {
    pub label: String,
    needle: String,
    pid: Option<u32>,
}

impl LaneSpec {
    /// The lane of "everything" (used when no target is chosen).
    pub fn all(label: impl Into<String>) -> Self {
        LaneSpec {
            label: label.into(),
            needle: String::new(),
            pid: None,
        }
    }

    /// A target typed or picked by the user: a process name or a PID (same rule as `p:` in the filter).
    pub fn target(spec: &str) -> Self {
        let spec = spec.trim();
        LaneSpec {
            label: spec.to_owned(),
            needle: spec.to_ascii_lowercase(),
            pid: spec.parse().ok(),
        }
    }

    pub fn matches(&self, name: Option<&str>, pid: u32) -> bool {
        if self.needle.is_empty() {
            return true;
        }
        self.pid == Some(pid)
            || name.is_some_and(|n| {
                let (h, nd) = (n.as_bytes(), self.needle.as_bytes());
                nd.len() <= h.len() && h.windows(nd.len()).any(|w| w.eq_ignore_ascii_case(nd))
            })
    }
}

pub struct Heat {
    lanes: Vec<LaneSpec>,
    /// Per lane: the bucket id each ring slot currently holds, and its count.
    stamp: Vec<[i64; RING]>,
    count: Vec<[u32; RING]>,
}

fn bucket_of(filetime: i64) -> i64 {
    filetime.div_euclid(BUCKET_TICKS)
}

impl Heat {
    pub fn new(lanes: Vec<LaneSpec>) -> Self {
        let n = lanes.len();
        Heat {
            lanes,
            stamp: vec![[i64::MIN; RING]; n],
            count: vec![[0; RING]; n],
        }
    }

    pub fn lanes(&self) -> &[LaneSpec] {
        &self.lanes
    }

    /// Counts one event in every lane that matches it.
    pub fn record(&mut self, filetime: i64, name: Option<&str>, pid: u32) {
        let id = bucket_of(filetime);
        let slot = id.rem_euclid(RING as i64) as usize;
        for (i, lane) in self.lanes.iter().enumerate() {
            if !lane.matches(name, pid) {
                continue;
            }
            let stamp = &mut self.stamp[i][slot];
            if *stamp > id {
                continue; // older than what the slot holds: out of the window
            }
            if *stamp < id {
                *stamp = id;
                self.count[i][slot] = 0;
            }
            self.count[i][slot] = self.count[i][slot].saturating_add(1);
        }
    }

    /// Copies the last [`BUCKETS`] buckets of every lane into `out` (lane-major, oldest first), the
    /// newest being the bucket of `now_filetime`. Returns the lane count. `out` is reused.
    pub fn fill(&self, now_filetime: i64, out: &mut Vec<u32>) -> usize {
        out.clear();
        let now = bucket_of(now_filetime);
        for lane in 0..self.lanes.len() {
            for k in 0..BUCKETS as i64 {
                let id = now - (BUCKETS as i64 - 1) + k;
                let slot = id.rem_euclid(RING as i64) as usize;
                out.push(if self.stamp[lane][slot] == id {
                    self.count[lane][slot]
                } else {
                    0
                });
            }
        }
        self.lanes.len()
    }
}

/// Events per second of a bucket holding `count` events.
pub fn rate(count: u32) -> f32 {
    count as f32 * (1000.0 / BUCKET_MS as f32)
}

/// The FILETIME at the left edge of bucket `index` (0 = oldest) of a window ending at `now_filetime`.
pub fn bucket_start(now_filetime: i64, index: usize) -> i64 {
    (bucket_of(now_filetime) - (BUCKETS as i64 - 1) + index as i64) * BUCKET_TICKS
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 133_800_000_000_000_000;

    #[test]
    fn events_land_in_their_bucket_and_only_in_matching_lanes() {
        let mut h = Heat::new(vec![
            LaneSpec::target("discord.exe"),
            LaneSpec::target("4242"),
            LaneSpec::all("all"),
        ]);
        h.record(T0, Some("Discord.exe"), 1);
        h.record(T0 + 1_000_000, Some("Discord.exe"), 1); // same 250 ms bucket
        h.record(T0 + BUCKET_TICKS, Some("steam.exe"), 4242);
        let mut out = Vec::new();
        assert_eq!(h.fill(T0 + BUCKET_TICKS, &mut out), 3);
        assert_eq!(out.len(), 3 * BUCKETS);
        let at = |lane: usize, back: usize| out[lane * BUCKETS + BUCKETS - 1 - back];
        assert_eq!(
            (at(0, 1), at(0, 0)),
            (2, 0),
            "discord: two in the older bucket"
        );
        assert_eq!((at(1, 1), at(1, 0)), (0, 1), "pid lane: one in the newest");
        assert_eq!(
            (at(2, 1), at(2, 0)),
            (2, 1),
            "the all lane counts everything"
        );
    }

    #[test]
    fn old_buckets_scroll_out_and_stale_slots_are_never_reported() {
        let mut h = Heat::new(vec![LaneSpec::all("all")]);
        h.record(T0, None, 1);
        let mut out = Vec::new();
        h.fill(T0 + BUCKETS as i64 * BUCKET_TICKS, &mut out); // 60 s later
        assert!(out.iter().all(|c| *c == 0));
        // The ring slot is reused by a newer bucket; an even older late event must not clobber it.
        h.record(T0 + RING as i64 * BUCKET_TICKS, None, 1);
        h.record(T0, None, 1);
        h.fill(T0 + RING as i64 * BUCKET_TICKS, &mut out);
        assert_eq!(out[BUCKETS - 1], 1);
    }

    #[test]
    fn rate_and_bucket_start_are_consistent() {
        assert_eq!(rate(250), 1000.0);
        let now = T0 + 5;
        assert!(bucket_start(now, BUCKETS - 1) <= now);
        assert!(bucket_start(now, BUCKETS - 1) + BUCKET_TICKS > now);
        assert_eq!(
            bucket_start(now, BUCKETS - 2) + BUCKET_TICKS,
            bucket_start(now, BUCKETS - 1)
        );
    }

    #[test]
    fn lane_matching_follows_the_filter_rule() {
        let l = LaneSpec::target("chrome");
        assert!(l.matches(Some("Chrome.exe"), 1));
        assert!(!l.matches(Some("edge.exe"), 1));
        assert!(!l.matches(None, 1));
        assert!(LaneSpec::target("77").matches(None, 77));
    }
}
