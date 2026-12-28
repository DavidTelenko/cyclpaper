//! Clock based variant resolution.
//!
//! Resolution is stateless: it only depends on the current local wall time, so suspend/resume,
//! timezone changes and DST jumps are handled by simply resolving again.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::pack::ClockTime;

/// Variant schedule resolved for one instant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResolvedPlan {
    /// Variant active now.
    pub variant: String,
    /// When the active variant started (today or yesterday).
    pub since: ClockTime,
    /// Variant active before `since`.
    pub previous: String,
    /// Seconds elapsed since `since`.
    pub elapsed_secs: u32,
    pub next_variant: String,
    pub next_boundary: ClockTime,
    pub secs_until_next: u32,
}

impl ResolvedPlan {
    /// Linear crossfade progress in `[0, 1)` while within `duration_ms` after the boundary.
    pub fn transition_progress(&self, duration_ms: u64) -> Option<f32> {
        let elapsed_ms = u64::from(self.elapsed_secs) * 1000;
        (self.previous != self.variant && elapsed_ms < duration_ms)
            .then_some(elapsed_ms as f32 / duration_ms as f32)
    }
}

/// Continuous interpolation between two adjacent clock stops at a given time of day.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ContinuousSample {
    /// Variant active at or before `now` (wrapping across midnight).
    pub from: String,
    /// Variant active at or after `now` (wrapping across midnight).
    pub to: String,
    /// Linear blend factor in `[0.0, 1.0]` from `from` (0.0) to `to` (1.0).
    pub t: f32,
}

/// Resolves the continuous pair `(from, to, t)` across a 24h clock schedule (like `worlds`).
/// Returns `None` when `clock` is empty.
pub fn resolve_continuous(
    clock: &BTreeMap<String, ClockTime>,
    now: ClockTime,
) -> Option<ContinuousSample> {
    let mut entries: Vec<(ClockTime, &str)> = clock.iter().map(|(n, t)| (*t, n.as_str())).collect();
    entries.sort();
    let n = entries.len();
    if n == 0 {
        return None;
    }
    if n == 1 {
        let only = entries[0].1.to_owned();
        return Some(ContinuousSample {
            from: only.clone(),
            to: only,
            t: 0.0,
        });
    }
    let active = entries
        .iter()
        .rposition(|(t, _)| *t <= now)
        .unwrap_or(n - 1);
    let next = (active + 1) % n;
    let (since, from) = entries[active];
    let (next_time, to) = entries[next];
    let elapsed = since.seconds_until(now);
    if elapsed == 0 {
        return Some(ContinuousSample {
            from: from.to_owned(),
            to: from.to_owned(),
            t: 0.0,
        });
    }
    let span = since.seconds_until(next_time);
    let span = if span == 0 {
        ClockTime::SECONDS_PER_DAY
    } else {
        span
    };
    Some(ContinuousSample {
        from: from.to_owned(),
        to: to.to_owned(),
        t: (elapsed as f32 / span as f32).clamp(0.0, 1.0),
    })
}
/// Resolves which variant of `clock` is active at `now`. `None` when there are no hints.
pub fn resolve(clock: &BTreeMap<String, ClockTime>, now: ClockTime) -> Option<ResolvedPlan> {
    let mut entries: Vec<(ClockTime, &str)> = clock.iter().map(|(n, t)| (*t, n.as_str())).collect();
    entries.sort();
    let n = entries.len();
    if n == 0 {
        return None;
    }
    let active = entries
        .iter()
        .rposition(|(t, _)| *t <= now)
        .unwrap_or(n - 1);
    let (since, variant) = entries[active];
    let (_, previous) = entries[(active + n - 1) % n];
    let (next_boundary, next_variant) = entries[(active + 1) % n];
    let until = now.seconds_until(next_boundary);
    Some(ResolvedPlan {
        variant: variant.to_owned(),
        since,
        previous: previous.to_owned(),
        elapsed_secs: since.seconds_until(now),
        next_variant: next_variant.to_owned(),
        next_boundary,
        secs_until_next: if until == 0 {
            ClockTime::SECONDS_PER_DAY
        } else {
            until
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> ClockTime {
        s.parse().unwrap()
    }

    fn clock() -> BTreeMap<String, ClockTime> {
        [
            ("dawn", "06:00"),
            ("day", "09:00"),
            ("dusk", "17:30"),
            ("night", "21:00"),
        ]
        .into_iter()
        .map(|(n, s)| (n.to_owned(), t(s)))
        .collect()
    }

    #[test]
    fn resolves_within_day() {
        let p = resolve(&clock(), t("10:15")).unwrap();
        assert_eq!((p.variant.as_str(), p.previous.as_str()), ("day", "dawn"));
        assert_eq!(p.next_variant, "dusk");
        assert_eq!(p.elapsed_secs, 75 * 60);
        assert_eq!(p.secs_until_next, 7 * 3600 + 15 * 60);
    }

    #[test]
    fn wraps_over_midnight() {
        let p = resolve(&clock(), t("02:00")).unwrap();
        assert_eq!(p.variant, "night");
        assert_eq!(p.since, t("21:00"));
        assert_eq!(p.elapsed_secs, 5 * 3600);
        assert_eq!(
            (p.next_variant.as_str(), p.secs_until_next),
            ("dawn", 4 * 3600)
        );
    }

    #[test]
    fn boundary_is_inclusive_and_transition_progress() {
        let p = resolve(&clock(), t("17:30")).unwrap();
        assert_eq!(p.variant, "dusk");
        assert_eq!(p.transition_progress(4000), Some(0.0));
        let p = resolve(&clock(), t("17:30:02")).unwrap();
        assert_eq!(p.transition_progress(4000), Some(0.5));
        let p = resolve(&clock(), t("17:30:04")).unwrap();
        assert_eq!(p.transition_progress(4000), None);
    }

    #[test]
    fn single_and_empty() {
        assert!(resolve(&BTreeMap::new(), t("12:00")).is_none());
        let one: BTreeMap<_, _> = [("only".to_owned(), t("08:00"))].into();
        let p = resolve(&one, t("08:00")).unwrap();
        assert_eq!(p.secs_until_next, 86_400);
        assert_eq!(p.transition_progress(4000), None);
    }

    #[test]
    fn continuous_interpolates_and_wraps_midnight() {
        assert!(resolve_continuous(&BTreeMap::new(), t("12:00")).is_none());
        // Exact stop hits t=0 on that variant.
        let s = resolve_continuous(&clock(), t("06:00")).unwrap();
        assert_eq!((s.from.as_str(), s.to.as_str(), s.t), ("dawn", "dawn", 0.0));
        // Midpoint between dawn (06:00) and day (09:00) is 07:30 -> t = 0.5.
        let s = resolve_continuous(&clock(), t("07:30")).unwrap();
        assert_eq!((s.from.as_str(), s.to.as_str()), ("dawn", "day"));
        assert!((s.t - 0.5).abs() < 1e-6);
        // Midnight wrap: night (21:00) to dawn (06:00) is 9h; 01:30 is 4.5h -> t = 0.5.
        let s = resolve_continuous(&clock(), t("01:30")).unwrap();
        assert_eq!((s.from.as_str(), s.to.as_str()), ("night", "dawn"));
        assert!((s.t - 0.5).abs() < 1e-6);
    }
}
