//! Live view, relayed through this server — nothing connects into the home
//! network, and nothing is recorded.
//!
//! 1. A viewer presses "Watch live": `POST /api/cameras/{id}/live/watch`,
//!    repeated every ~15 s while they watch.
//! 2. The Pi's relay is waiting on `GET /api/device/live?wait=25` (a long
//!    poll), which answers `{"wanted": true}` at once.
//! 3. The relay runs ffmpeg (video copied, not re-encoded) and uploads each
//!    2-second chunk: `POST /api/device/live/segment?session=…&duration=…`.
//! 4. Viewers play `GET /api/cameras/{id}/live/index.m3u8` (HLS), whose
//!    chunks come from memory here: only the last few, nothing on disk.
//! 5. Once nobody has asked for ~45 s, chunk uploads are answered
//!    `{"wanted": false}` and the relay stops.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::Notify;

use crate::{
    auth::{AppError, AuthSession},
    routes::AppState,
};

/// How many chunks to keep (and list in the playlist).
const KEEP: usize = 6;
pub const MAX_SEGMENT_BYTES: usize = 8 * 1024 * 1024;
/// A chunk this recent means the feed is flowing.
const LIVE_IF_WITHIN: Duration = Duration::from_secs(10);

struct Segment {
    seq: u64,
    duration: f64,
    bytes: Bytes,
}

#[derive(Default)]
struct Feed {
    /// Someone wants to watch until then.
    wanted_until: Option<Instant>,
    /// The relay's current ffmpeg run; a new one starts the chunks afresh.
    session: Option<String>,
    segments: VecDeque<Segment>,
    /// Never reused, so players always see the sequence move forward.
    next_seq: u64,
    last_segment_at: Option<Instant>,
}

#[derive(Clone)]
pub struct LiveHub {
    feeds: Arc<Mutex<HashMap<i64, Feed>>>,
    wake: Arc<Notify>,
    /// How long one "watch" lasts without being renewed.
    watch_for: Duration,
}

impl Default for LiveHub {
    fn default() -> Self {
        Self::new(Duration::from_secs(45))
    }
}

impl LiveHub {
    pub fn new(watch_for: Duration) -> Self {
        Self { feeds: Arc::default(), wake: Arc::default(), watch_for }
    }

    fn wanted(&self, camera_id: i64) -> bool {
        let feeds = self.feeds.lock().unwrap();
        feeds.get(&camera_id).and_then(|f| f.wanted_until).is_some_and(|t| t > Instant::now())
    }

    /// A viewer is watching (or still is).
    pub fn watch(&self, camera_id: i64) -> &'static str {
        let mut feeds = self.feeds.lock().unwrap();
        let feed = feeds.entry(camera_id).or_default();
        let was_wanted = feed.wanted_until.is_some_and(|t| t > Instant::now());
        feed.wanted_until = Some(Instant::now() + self.watch_for);
        if !was_wanted {
            self.wake.notify_waiters();
        }
        let flowing = feed.last_segment_at.is_some_and(|t| t.elapsed() < LIVE_IF_WITHIN) && feed.segments.len() >= 2;
        if flowing { "live" } else { "starting" }
    }

    /// The relay's long poll: answers as soon as someone wants to watch, or
    /// after `wait` with `false`.
    pub async fn wait_until_wanted(&self, camera_id: i64, wait: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let notified = self.wake.notified();
            if self.wanted(camera_id) {
                return true;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return self.wanted(camera_id);
            }
        }
    }

    /// Store a chunk from the relay; returns whether anyone still wants it.
    pub fn push(&self, camera_id: i64, session: &str, duration: f64, bytes: Bytes) -> bool {
        let mut feeds = self.feeds.lock().unwrap();
        let feed = feeds.entry(camera_id).or_default();
        if feed.session.as_deref() != Some(session) {
            feed.session = Some(session.to_owned());
            feed.segments.clear();
        }
        let seq = feed.next_seq;
        feed.next_seq += 1;
        feed.segments.push_back(Segment { seq, duration, bytes });
        while feed.segments.len() > KEEP {
            feed.segments.pop_front();
        }
        feed.last_segment_at = Some(Instant::now());
        let wanted = feed.wanted_until.is_some_and(|t| t > Instant::now());
        if !wanted {
            // Stopping: forget the chunks; the next viewer gets fresh ones.
            feed.segments.clear();
            feed.session = None;
        }
        wanted
    }

    /// The HLS playlist, or `None` before there's anything to play.
    pub fn playlist(&self, camera_id: i64) -> Option<String> {
        let feeds = self.feeds.lock().unwrap();
        let feed = feeds.get(&camera_id)?;
        if feed.segments.len() < 2 || feed.last_segment_at.is_none_or(|t| t.elapsed() > LIVE_IF_WITHIN) {
            return None;
        }
        let target = feed.segments.iter().map(|s| s.duration.ceil() as u64).max().unwrap_or(2).max(1);
        let mut m3u8 = format!(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{target}\n#EXT-X-MEDIA-SEQUENCE:{}\n",
            feed.segments[0].seq
        );
        for s in &feed.segments {
            m3u8.push_str(&format!("#EXTINF:{:.3},\n{}.ts\n", s.duration, s.seq));
        }
        Some(m3u8)
    }

    pub fn segment(&self, camera_id: i64, seq: u64) -> Option<Bytes> {
        let feeds = self.feeds.lock().unwrap();
        feeds.get(&camera_id)?.segments.iter().find(|s| s.seq == seq).map(|s| s.bytes.clone())
    }
}

// --- Viewers ------------------------------------------------------------------

fn not_signed_in() -> Response {
    (StatusCode::UNAUTHORIZED, Json(json!({ "error": "not signed in" }))).into_response()
}

async fn camera_exists(state: &AppState, camera_id: i64) -> Result<bool, AppError> {
    Ok(sqlx::query_scalar!(r#"SELECT 1 AS "one!" FROM camera WHERE id = ?"#, camera_id)
        .fetch_optional(&state.db)
        .await?
        .is_some())
}

pub async fn watch(State(state): State<AppState>, auth: AuthSession, Path(camera_id): Path<i64>) -> Result<Response, AppError> {
    if auth.user().await.is_none() {
        return Ok(not_signed_in());
    }
    if !camera_exists(&state, camera_id).await? {
        return Ok((StatusCode::NOT_FOUND, Json(json!({ "error": "no such camera" }))).into_response());
    }
    let status = state.live.watch(camera_id);
    Ok(Json(json!({ "status": status, "playlist": format!("/api/cameras/{camera_id}/live/index.m3u8") })).into_response())
}

const NO_STORE: (header::HeaderName, &str) = (header::CACHE_CONTROL, "no-store");

pub async fn playlist(State(state): State<AppState>, auth: AuthSession, Path(camera_id): Path<i64>) -> Result<Response, AppError> {
    if auth.user().await.is_none() {
        return Ok(not_signed_in());
    }
    Ok(match state.live.playlist(camera_id) {
        Some(m3u8) => ([(header::CONTENT_TYPE, "application/vnd.apple.mpegurl"), NO_STORE], m3u8).into_response(),
        None => (StatusCode::NOT_FOUND, [NO_STORE], "not live yet").into_response(),
    })
}

pub async fn segment(
    State(state): State<AppState>,
    auth: AuthSession,
    Path((camera_id, file)): Path<(i64, String)>,
) -> Result<Response, AppError> {
    if auth.user().await.is_none() {
        return Ok(not_signed_in());
    }
    let Some(seq) = file.strip_suffix(".ts").and_then(|n| n.parse::<u64>().ok()) else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    Ok(match state.live.segment(camera_id, seq) {
        Some(bytes) => ([(header::CONTENT_TYPE, "video/mp2t"), (header::CACHE_CONTROL, "private, max-age=60")], bytes).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}

// --- The Pi's relay -------------------------------------------------------------

#[derive(Deserialize)]
pub struct WaitQuery {
    wait: Option<u64>,
}

pub async fn device_wait(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<WaitQuery>) -> Result<Response, AppError> {
    let device = match crate::device::authenticate(&state.db, &headers).await {
        Ok(d) => d,
        Err(denied) => return Ok(denied),
    };
    let wait = Duration::from_secs(q.wait.unwrap_or(25).min(55));
    let wanted = state.live.wait_until_wanted(device.camera_id, wait).await;
    Ok(Json(json!({ "wanted": wanted })).into_response())
}

#[derive(Deserialize)]
pub struct SegmentQuery {
    session: String,
    duration: f64,
}

pub async fn device_segment(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<SegmentQuery>,
    body: Bytes,
) -> Result<Response, AppError> {
    let device = match crate::device::authenticate(&state.db, &headers).await {
        Ok(d) => d,
        Err(denied) => return Ok(denied),
    };
    let bad = |m: &str| Ok((StatusCode::BAD_REQUEST, Json(json!({ "error": m }))).into_response());
    if q.session.is_empty() || q.session.len() > 64 {
        return bad("session must be 1–64 characters");
    }
    if !(0.1..=30.0).contains(&q.duration) {
        return bad("duration must be 0.1–30 seconds");
    }
    // MPEG-TS packets start with 0x47.
    if body.first() != Some(&0x47) {
        return bad("not an MPEG-TS chunk");
    }
    let wanted = state.live.push(device.camera_id, &q.session, q.duration, body);
    Ok(Json(json!({ "wanted": wanted })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(n: u8) -> Bytes {
        Bytes::from(vec![0x47, n, 0, 0])
    }

    #[tokio::test]
    async fn the_relay_hears_about_a_viewer_at_once() {
        let hub = LiveHub::default();
        let waiter = {
            let hub = hub.clone();
            tokio::spawn(async move { hub.wait_until_wanted(1, Duration::from_secs(10)).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        let started = Instant::now();
        assert_eq!(hub.watch(1), "starting");
        assert!(waiter.await.unwrap(), "woken by the viewer");
        assert!(started.elapsed() < Duration::from_secs(1));
        // Nobody watching camera 2: the poll times out with false.
        assert!(!hub.wait_until_wanted(2, Duration::from_millis(50)).await);
    }

    #[tokio::test]
    async fn the_playlist_lists_the_latest_chunks_with_a_rising_sequence() {
        let hub = LiveHub::default();
        hub.watch(1);
        assert!(hub.playlist(1).is_none(), "nothing yet");
        for n in 0..8 {
            assert!(hub.push(1, "run-a", 2.0, ts(n)));
        }
        assert_eq!(hub.watch(1), "live");
        let m3u8 = hub.playlist(1).unwrap();
        assert!(m3u8.contains("#EXT-X-MEDIA-SEQUENCE:2\n"), "{m3u8}");
        assert!(m3u8.contains("#EXTINF:2.000,\n7.ts\n") && !m3u8.contains("\n1.ts"), "{m3u8}");
        assert_eq!(hub.segment(1, 7).unwrap(), ts(7));
        assert!(hub.segment(1, 1).is_none(), "only the last 6 are kept");
        // A new ffmpeg run starts afresh, but the sequence keeps rising.
        hub.push(1, "run-b", 2.0, ts(9));
        hub.push(1, "run-b", 2.0, ts(10));
        assert!(hub.playlist(1).unwrap().contains("#EXT-X-MEDIA-SEQUENCE:8\n"));
    }

    #[tokio::test]
    async fn once_nobody_watches_the_relay_is_told_to_stop() {
        let hub = LiveHub::new(Duration::from_millis(100));
        hub.watch(1);
        assert!(hub.push(1, "run", 2.0, ts(0)));
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(!hub.push(1, "run", 2.0, ts(1)), "stop");
        assert!(hub.playlist(1).is_none(), "chunks forgotten");
    }
}
