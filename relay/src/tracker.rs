//! Turning Frigate's motion recordings into visits — pure logic, no I/O.
//!
//! Frigate records only when something moves, in ~10-second segments. The
//! tracker reads those segments (oldest first) and decides:
//!
//! - a **visit** starts with a *significant* segment (motion of at least
//!   `start_motion`, or an object Frigate detected), and carries on through
//!   weaker activity (at least `min_motion`) with gaps shorter than `gap`
//!   (2 min). Faint flickers — insects, infrared noise — never start one;
//! - a **still** at the start, then another only when there's significant
//!   motion again, at most one per 5 minutes (a sleeping owl doesn't yield
//!   a near-identical still every 5 minutes);
//! - the **arrival clip** (first minute, 5 s pre-roll) once that minute has
//!   been recorded — or when the visit ends, if sooner;
//! - the **departure clip**: the minute around the visit's *last significant*
//!   motion (45 s before, 15 s after) — that's when the animal leaves; the
//!   faint motion that often trails it is just an empty box. Skipped when the
//!   arrival clip already covers that moment;
//! - a visit **ends** once there's been no activity for `gap`.
//!
//! It returns `Action`s for the uploader to carry out; it never does I/O
//! itself, which keeps it easy to test. Times are Unix seconds.

use serde::{Deserialize, Serialize};

pub const GAP_SECS: f64 = 120.0;
pub const PRE_ROLL: f64 = 5.0;
pub const POST_ROLL: f64 = 10.0;
/// The departure clip: this long before the last significant motion…
pub const DEPARTURE_BEFORE: f64 = 45.0;
/// …and this long after it.
pub const DEPARTURE_AFTER: f64 = 15.0;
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
    /// Frigate detected an animal during the visit (first time only): the
    /// cloud app sends alerts on this, not on motion.
    Detected { key: String, start: f64 },
    /// The visit's first strong motion (`Settings::strong_motion`), at `at`.
    /// The cloud app alerts on it if it was dark at the camera then — an
    /// owl in the entrance hole at night often isn't recognized by the
    /// detector, while light (the usual false alarm) only happens by day.
    StrongMotion { key: String, start: f64, at: f64 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct OpenVisit {
    key: String,
    start: f64,
    last_end: f64,
    arrival_done: bool,
    stills_taken: u32,
    /// End of the latest significant segment (0 in state saved by older
    /// versions: treated as `last_end`).
    #[serde(default)]
    last_significant: f64,
    /// When the latest still was taken (0 in older saved state).
    #[serde(default)]
    last_still_at: f64,
    /// Whether a detection has been reported for this visit.
    #[serde(default)]
    detected: bool,
    /// Whether strong motion has been reported for this visit.
    #[serde(default)]
    strong_reported: bool,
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
    /// A visit starts only with at least this much motion (or a detection).
    pub start_motion: i64,
    /// Motion this strong is reported once per visit (night-time alerts).
    pub strong_motion: i64,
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
            let significant = seg.motion >= settings.start_motion || seg.objects > 0;
            if seg.motion < settings.min_motion && !significant {
                continue;
            }
            // A long enough quiet spell before this segment ends the open visit.
            if let Some(open) = &self.open {
                if seg.start_time - open.last_end >= settings.gap {
                    self.close(&mut actions);
                }
            }
            match &mut self.open {
                Some(open) => {
                    open.last_end = open.last_end.max(seg.end_time);
                    if significant {
                        open.last_significant = open.last_significant.max(seg.end_time);
                        // Something's moving: another still, if it's been a while.
                        let at = (seg.start_time + seg.end_time) / 2.0;
                        if at >= open.last_still_at + STILL_EVERY_SECS {
                            actions.push(Action::Still { key: open.key.clone(), at });
                            open.last_still_at = at;
                            open.stills_taken += 1;
                        }
                    }
                }
                // Only significant activity starts a visit.
                None if !significant => continue,
                None => {
                    let key = format!("{}-{}", settings.camera, seg.start_time as i64);
                    actions.push(Action::StartVisit { key: key.clone(), start: seg.start_time });
                    // The first still: 2 s in, inside this first segment.
                    let at = seg.start_time + 2.0;
                    actions.push(Action::Still { key: key.clone(), at });
                    self.open = Some(OpenVisit {
                        key,
                        start: seg.start_time,
                        last_end: seg.end_time,
                        arrival_done: false,
                        stills_taken: 1,
                        last_significant: seg.end_time,
                        last_still_at: at,
                        detected: false,
                        strong_reported: false,
                    });
                }
            }
            // The visit's first detection (after StartVisit, if this segment
            // started it).
            if let Some(open) = &mut self.open {
                if seg.objects > 0 && !open.detected {
                    open.detected = true;
                    actions.push(Action::Detected { key: open.key.clone(), start: open.start });
                }
                if seg.motion >= settings.strong_motion && !open.strong_reported {
                    open.strong_reported = true;
                    let at = (seg.start_time + seg.end_time) / 2.0;
                    actions.push(Action::StrongMotion { key: open.key.clone(), start: open.start, at });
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

    /// The arrival clip, if it's due for the open visit.
    fn due_media(&mut self, actions: &mut Vec<Action>, now: f64) {
        let Some(open) = &mut self.open else { return };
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
        // Around the last significant motion: when the animal left.
        let left = if open.last_significant > 0.0 { open.last_significant } else { open.last_end };
        let arrival_covers_it = left + DEPARTURE_AFTER <= open.start + CLIP_SECS - PRE_ROLL;
        if duration > CLIP_SECS && !arrival_covers_it {
            actions.push(Action::DepartureClip {
                key: open.key.clone(),
                from: left - DEPARTURE_BEFORE,
                to: left + DEPARTURE_AFTER,
            });
        }
        actions.push(Action::EndVisit { key: open.key, start: open.start, end: open.last_end });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings { camera: "owl_box".into(), min_motion: 10, start_motion: 50, strong_motion: 150, gap: GAP_SECS }
    }

    /// Back-to-back 10 s segments covering [from, to) with significant motion.
    fn active(from: f64, to: f64) -> Vec<Segment> {
        moving(from, to, 50)
    }

    /// Back-to-back 10 s segments covering [from, to) with this much motion.
    fn moving(from: f64, to: f64, motion: i64) -> Vec<Segment> {
        let mut v = vec![];
        let mut t = from;
        while t < to {
            v.push(Segment { start_time: t, end_time: (t + 10.0).min(to), motion, objects: 0 });
            t += 10.0;
        }
        v
    }

    fn stills(actions: &[Action]) -> Vec<f64> {
        actions.iter().filter_map(|a| if let Action::Still { at, .. } = a { Some(*at) } else { None }).collect()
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
                Action::Detected { .. } => "detected",
                Action::StrongMotion { .. } => "strong",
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
        assert!(t.open.is_none());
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
        // Around the last significant motion (2800): 45 s before, 15 s after.
        assert!(all.contains(&Action::DepartureClip { key: "owl_box-1000".into(), from: 2755.0, to: 2815.0 }));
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
        let s = settings();
        let quiet = Segment { start_time: 1000.0, end_time: 1010.0, motion: 3, objects: 0 };
        assert!(t.observe(&s, &[quiet], 1011.0).is_empty());
        let detected = Segment { start_time: 1010.0, end_time: 1020.0, motion: 3, objects: 1 };
        assert_eq!(kinds(&t.observe(&s, &[detected], 1021.0)), ["start", "still", "detected"]);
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

    #[test]
    fn faint_motion_never_starts_a_visit_but_keeps_one_going() {
        let mut t = Tracker::default();
        // Ten minutes of flicker in an empty box (insects, IR noise): nothing.
        assert!(t.observe(&settings(), &moving(1000.0, 1600.0, 15), 1601.0).is_empty());
        // A real arrival starts a visit; faint motion after it keeps it open.
        let a = t.observe(&settings(), &active(2000.0, 2020.0), 2021.0);
        assert_eq!(kinds(&a), ["start", "still"]);
        t.observe(&settings(), &moving(2020.0, 2200.0, 15), 2201.0);
        assert_eq!(t.open.as_ref().unwrap().last_end, 2200.0);
        // Below the keep-going threshold counts as quiet.
        let a = t.observe(&settings(), &moving(2200.0, 2400.0, 5), 2401.0);
        assert!(a.contains(&Action::EndVisit { key: "owl_box-2000".into(), start: 2000.0, end: 2200.0 }));
    }

    #[test]
    fn stills_come_only_with_significant_motion_at_most_every_5_minutes() {
        let mut t = Tracker::default();
        let mut all = t.observe(&settings(), &active(1000.0, 1030.0), 1031.0);
        // A sleeping owl: 20 minutes of faint shifting — no more stills.
        all.extend(t.observe(&settings(), &moving(1030.0, 2230.0, 20), 2231.0));
        assert_eq!(stills(&all), [1002.0]);
        // It stirs: a still right away (it's been over 5 minutes)…
        all.extend(t.observe(&settings(), &active(2230.0, 2290.0), 2291.0));
        assert_eq!(stills(&all), [1002.0, 2235.0]);
        // …but not again until 5 minutes after that, however busy it gets.
        all.extend(t.observe(&settings(), &active(2290.0, 2600.0), 2601.0));
        assert_eq!(stills(&all), [1002.0, 2235.0, 2535.0]);
    }

    #[test]
    fn the_departure_clip_frames_the_last_significant_motion_not_the_faint_tail() {
        let mut t = Tracker::default();
        let mut all = t.observe(&settings(), &active(1000.0, 1600.0), 1601.0);
        // The owl leaves at 1600; a minute of faint settling follows.
        all.extend(t.observe(&settings(), &moving(1600.0, 1660.0, 12), 1661.0));
        all.extend(t.observe(&settings(), &[], 1660.0 + GAP_SECS));
        assert!(all.contains(&Action::DepartureClip { key: "owl_box-1000".into(), from: 1555.0, to: 1615.0 }));
        assert!(all.contains(&Action::EndVisit { key: "owl_box-1000".into(), start: 1000.0, end: 1660.0 }));
    }

    #[test]
    fn no_departure_clip_when_the_arrival_clip_already_shows_it() {
        let mut t = Tracker::default();
        // In and out within 30 s, then two minutes of faint settling.
        let mut all = t.observe(&settings(), &active(1000.0, 1030.0), 1031.0);
        all.extend(t.observe(&settings(), &moving(1030.0, 1150.0, 12), 1151.0));
        all.extend(t.observe(&settings(), &[], 1150.0 + GAP_SECS));
        assert_eq!(kinds(&all).iter().filter(|&&k| k == "departure").count(), 0);
        assert_eq!(kinds(&all).iter().filter(|&&k| k == "arrival").count(), 1);
    }

    #[test]
    fn state_saved_by_the_previous_version_still_loads() {
        let old = r#"{"open":{"key":"owl_box-1000","start":1000.0,"last_end":1030.0,"arrival_done":true,"stills_taken":1},"seen_until":1030.0}"#;
        let mut t: Tracker = serde_json::from_str(old).unwrap();
        let a = t.observe(&settings(), &[], 1030.0 + GAP_SECS);
        assert_eq!(kinds(&a), ["end"]);
    }

    #[test]
    fn the_first_detection_in_a_visit_is_reported_once() {
        let mut t = Tracker::default();
        // Motion only (light flicker): a visit, no detection.
        let a = t.observe(&settings(), &active(1000.0, 1030.0), 1031.0);
        assert!(!kinds(&a).contains(&"detected"));
        // Frigate detects something: reported once…
        let seen = |from: f64| Segment { start_time: from, end_time: from + 10.0, motion: 80, objects: 1 };
        let a = t.observe(&settings(), &[seen(1030.0)], 1041.0);
        assert!(a.contains(&Action::Detected { key: "owl_box-1000".into(), start: 1000.0 }));
        // …not again for later detections in the same visit.
        let a = t.observe(&settings(), &[seen(1040.0), seen(1050.0)], 1061.0);
        assert!(!kinds(&a).contains(&"detected"));
        // A detection that starts a visit: StartVisit first, then Detected.
        let mut t = Tracker::default();
        let a = t.observe(&settings(), &[seen(5000.0)], 5011.0);
        assert_eq!(kinds(&a)[..2], ["start", "still"]);
        assert_eq!(*kinds(&a).last().unwrap(), "detected");
    }

    #[test]
    fn the_first_strong_motion_in_a_visit_is_reported_once_with_its_time() {
        let mut t = Tracker::default();
        let moving = |from: f64, motion: i64| Segment { start_time: from, end_time: from + 10.0, motion, objects: 0 };
        // Faint and moderate motion: nothing to report.
        let a = t.observe(&settings(), &[moving(1000.0, 60), moving(1010.0, 140)], 1021.0);
        assert!(!kinds(&a).contains(&"strong"));
        // Strong motion (an owl in the entrance hole): reported, mid-segment.
        let a = t.observe(&settings(), &[moving(1020.0, 270)], 1031.0);
        assert!(a.contains(&Action::StrongMotion { key: "owl_box-1000".into(), start: 1000.0, at: 1025.0 }));
        // Only once per visit.
        let a = t.observe(&settings(), &[moving(1030.0, 300)], 1041.0);
        assert!(!kinds(&a).contains(&"strong"));
    }
}
