//! Turning Frigate's motion recordings into visits — pure logic, no I/O.
//!
//! Frigate records only when something moves, in ~10-second segments. The
//! tracker reads those segments (oldest first) and decides:
//!
//! - a **visit** is activity with gaps shorter than `gap` (2 min);
//! - a **still** at the start, then one every 5 minutes of the visit;
//! - the **arrival clip** (first minute, 5 s pre-roll) once that minute has
//!   been recorded — or when the visit ends, if sooner;
//! - the **departure clip** (last minute, 10 s post-roll) when a visit that
//!   lasted over a minute ends;
//! - a visit **ends** once there's been no activity for `gap`.
//!
//! It returns `Action`s for the uploader to carry out; it never does I/O
//! itself, which keeps it easy to test. Times are Unix seconds.

use serde::{Deserialize, Serialize};

pub const GAP_SECS: f64 = 120.0;
pub const PRE_ROLL: f64 = 5.0;
pub const POST_ROLL: f64 = 10.0;
pub const CLIP_SECS: f64 = 60.0;
pub const STILL_EVERY_SECS: f64 = 300.0;
/// Frigate writes a segment only after it's complete; give it time.
pub const SETTLE_SECS: f64 = 20.0;

/// One recording segment from Frigate's API.
#[derive(Clone, Debug, Deserialize)]
pub struct Segment {
    pub start_time: f64,
    pub end_time: f64,
    #[serde(default)]
    pub motion: i64,
    #[serde(default)]
    pub objects: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Action {
    StartVisit { key: String, start: f64 },
    Still { key: String, at: f64 },
    ArrivalClip { key: String, from: f64, to: f64 },
    DepartureClip { key: String, from: f64, to: f64 },
    EndVisit { key: String, start: f64, end: f64 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct OpenVisit {
    key: String,
    start: f64,
    last_end: f64,
    arrival_done: bool,
    stills_taken: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tracker {
    open: Option<OpenVisit>,
    /// Segments ending at or before this have been seen.
    pub seen_until: f64,
}

pub struct Settings {
    pub camera: String,
    /// Segments with less motion than this are ignored (noise).
    pub min_motion: i64,
    pub gap: f64,
}

impl Tracker {
    /// Feed newly available segments (any order; already-seen ones are
    /// skipped) at time `now`; returns what to do.
    pub fn observe(&mut self, settings: &Settings, segments: &[Segment], now: f64) -> Vec<Action> {
        let mut actions = Vec::new();
        let mut fresh: Vec<&Segment> = segments.iter().filter(|s| s.end_time > self.seen_until).collect();
        fresh.sort_by(|a, b| a.start_time.total_cmp(&b.start_time));

        for seg in fresh {
            self.seen_until = self.seen_until.max(seg.end_time);
            if seg.motion < settings.min_motion && seg.objects == 0 {
                continue;
            }
            // A long enough quiet spell before this segment ends the open visit.
            if let Some(open) = &self.open {
                if seg.start_time - open.last_end >= settings.gap {
                    self.close(&mut actions);
                }
            }
            match &mut self.open {
                Some(open) => open.last_end = open.last_end.max(seg.end_time),
                None => {
                    let key = format!("{}-{}", settings.camera, seg.start_time as i64);
                    actions.push(Action::StartVisit { key: key.clone(), start: seg.start_time });
                    self.open = Some(OpenVisit {
                        key,
                        start: seg.start_time,
                        last_end: seg.end_time,
                        arrival_done: false,
                        stills_taken: 0,
                    });
                }
            }
            self.due_media(&mut actions, now);
        }

        self.due_media(&mut actions, now);
        if self.open.as_ref().is_some_and(|o| now - o.last_end >= settings.gap) {
            self.close(&mut actions);
        }
        actions
    }

    /// Stills and the arrival clip that are due for the open visit.
    fn due_media(&mut self, actions: &mut Vec<Action>, now: f64) {
        let Some(open) = &mut self.open else { return };
        // Stills: at the start (+2 s, inside the first segment), then every
        // 5 minutes, as long as the visit has reached that point.
        loop {
            let at = open.start + 2.0 + f64::from(open.stills_taken) * STILL_EVERY_SECS;
            if at > open.last_end {
                break;
            }
            actions.push(Action::Still { key: open.key.clone(), at });
            open.stills_taken += 1;
        }
        // The arrival clip, once its minute is safely on disk.
        if !open.arrival_done && now >= open.start + CLIP_SECS + SETTLE_SECS {
            let to = (open.start + CLIP_SECS - PRE_ROLL).min(open.last_end + POST_ROLL);
            actions.push(Action::ArrivalClip { key: open.key.clone(), from: open.start - PRE_ROLL, to });
            open.arrival_done = true;
        }
    }

    fn close(&mut self, actions: &mut Vec<Action>) {
        let Some(open) = self.open.take() else { return };
        let duration = open.last_end - open.start;
        if !open.arrival_done {
            // A short visit: the arrival clip covers all of it.
            let to = (open.start + CLIP_SECS - PRE_ROLL).min(open.last_end + POST_ROLL);
            actions.push(Action::ArrivalClip { key: open.key.clone(), from: open.start - PRE_ROLL, to });
        }
        if duration > CLIP_SECS {
            actions.push(Action::DepartureClip {
                key: open.key.clone(),
                from: open.last_end - (CLIP_SECS - POST_ROLL),
                to: open.last_end + POST_ROLL,
            });
        }
        actions.push(Action::EndVisit { key: open.key, start: open.start, end: open.last_end });
    }

    /// Is a visit in progress?
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings { camera: "owl_box".into(), min_motion: 1, gap: GAP_SECS }
    }

    /// Back-to-back 10 s segments covering [from, to) with some motion.
    fn active(from: f64, to: f64) -> Vec<Segment> {
        let mut v = vec![];
        let mut t = from;
        while t < to {
            v.push(Segment { start_time: t, end_time: (t + 10.0).min(to), motion: 50, objects: 0 });
            t += 10.0;
        }
        v
    }

    fn kinds(actions: &[Action]) -> Vec<&'static str> {
        actions
            .iter()
            .map(|a| match a {
                Action::StartVisit { .. } => "start",
                Action::Still { .. } => "still",
                Action::ArrivalClip { .. } => "arrival",
                Action::DepartureClip { .. } => "departure",
                Action::EndVisit { .. } => "end",
            })
            .collect()
    }

    #[test]
    fn a_short_visit_gets_one_still_one_clip_then_ends() {
        let mut t = Tracker::default();
        // 30 s of activity starting at t=1000, seen as it happens.
        let a = t.observe(&settings(), &active(1000.0, 1030.0), 1031.0);
        assert_eq!(kinds(&a), ["start", "still"]);
        assert_eq!(a[0], Action::StartVisit { key: "owl_box-1000".into(), start: 1000.0 });
        assert_eq!(a[1], Action::Still { key: "owl_box-1000".into(), at: 1002.0 });
        // A minute in (plus settling time), the arrival clip is due — it
        // covers the whole short visit: 5 s before to 10 s after.
        let a = t.observe(&settings(), &[], 1100.0);
        assert_eq!(a, [Action::ArrivalClip { key: "owl_box-1000".into(), from: 995.0, to: 1040.0 }]);
        // After the 2-minute gap it ends; no departure clip for a short visit.
        let a = t.observe(&settings(), &[], 1150.0);
        assert_eq!(a, [Action::EndVisit { key: "owl_box-1000".into(), start: 1000.0, end: 1030.0 }]);
        assert!(!t.is_open());
    }

    #[test]
    fn a_30_minute_visit_gets_arrival_stills_every_5_min_and_departure() {
        let mut t = Tracker::default();
        let mut all = vec![];
        // Feed it minute by minute, as polling would.
        let mut now = 1000.0;
        while now < 1000.0 + 1800.0 {
            all.extend(t.observe(&settings(), &active(now, now + 60.0), now + 60.0));
            now += 60.0;
        }
        all.extend(t.observe(&settings(), &[], 2800.0 + GAP_SECS + 1.0));
        let k = kinds(&all);
        assert_eq!(k.iter().filter(|&&x| x == "start").count(), 1);
        assert_eq!(k.iter().filter(|&&x| x == "still").count(), 6, "at 0, 5, 10, 15, 20, 25 min");
        assert_eq!(k.iter().filter(|&&x| x == "arrival").count(), 1);
        assert_eq!(*k.last().unwrap(), "end");
        assert!(all.contains(&Action::ArrivalClip { key: "owl_box-1000".into(), from: 995.0, to: 1055.0 }));
        assert!(all.contains(&Action::DepartureClip { key: "owl_box-1000".into(), from: 2750.0, to: 2810.0 }));
        assert!(all.contains(&Action::EndVisit { key: "owl_box-1000".into(), start: 1000.0, end: 2800.0 }));
    }

    #[test]
    fn gaps_shorter_than_two_minutes_stay_one_visit_longer_ones_split() {
        let mut t = Tracker::default();
        let mut segs = active(1000.0, 1020.0);
        segs.extend(active(1100.0, 1120.0)); // 80 s gap: same visit
        segs.extend(active(1300.0, 1320.0)); // 180 s gap: new visit
        let a = t.observe(&settings(), &segs, 1321.0);
        let starts: Vec<_> = a.iter().filter(|x| matches!(x, Action::StartVisit { .. })).collect();
        assert_eq!(starts.len(), 2);
        assert!(a.contains(&Action::EndVisit { key: "owl_box-1000".into(), start: 1000.0, end: 1120.0 }));
    }

    #[test]
    fn noise_below_the_motion_threshold_is_ignored_but_objects_count() {
        let mut t = Tracker::default();
        let s = Settings { min_motion: 20, ..settings() };
        let quiet = Segment { start_time: 1000.0, end_time: 1010.0, motion: 3, objects: 0 };
        assert!(t.observe(&s, &[quiet], 1011.0).is_empty());
        let detected = Segment { start_time: 1010.0, end_time: 1020.0, motion: 3, objects: 1 };
        assert_eq!(kinds(&t.observe(&s, &[detected], 1021.0)), ["start", "still"]);
    }

    #[test]
    fn segments_already_seen_are_not_reprocessed() {
        let mut t = Tracker::default();
        let segs = active(1000.0, 1030.0);
        assert!(!t.observe(&settings(), &segs, 1031.0).is_empty());
        // Polls overlap (we ask Frigate for a bit of history each time).
        assert!(t.observe(&settings(), &segs, 1035.0).is_empty());
    }

    #[test]
    fn state_survives_a_restart() {
        let mut t = Tracker::default();
        t.observe(&settings(), &active(1000.0, 1030.0), 1031.0);
        let saved = serde_json::to_string(&t).unwrap();
        let mut restored: Tracker = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored, t);
        // Restored before the arrival clip was due: both still happen.
        let a = restored.observe(&settings(), &[], 1200.0);
        assert_eq!(kinds(&a), ["arrival", "end"]);
    }
}
