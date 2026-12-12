//! The visit list for signed-in people.
//!
//!   GET /api/visits[?before=<started_at>&after=<time>&limit=<n>]
//!   GET /api/visits/times?from=<time>&to=<time>
//!
//! Newest first, each visit with its clips and stills. Media come with
//! short-lived signed URLs straight to the bucket (1 hour), so they work in
//! <video>/<img> tags without passing through this server. `before` pages
//! back through older visits (pass the last visit's `started_at`); `after`
//! bounds the list below (e.g. to one day).
//!
//! `times` lists just the start times of visits in a range, for the
//! calendar: the browser groups them into days and hours in its own time
//! zone. Times are RFC 3339 UTC with milliseconds (`toISOString()`), the
//! form they're stored in, so they compare as strings.

use std::collections::BTreeMap;

use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    auth::{AppError, AuthSession},
    routes::AppState,
};

const DEFAULT_LIMIT: i64 = 20;
const MAX_LIMIT: i64 = 100;

#[derive(Deserialize)]
pub struct ListQuery {
    before: Option<String>,
    after: Option<String>,
    limit: Option<i64>,
    /// `detected=1`: only visits with an animal (a detection, or strong
    /// motion after dark).
    #[serde(default)]
    detected: Option<u8>,
}

const MAX_TIMES: i64 = 10_000;

#[derive(Deserialize)]
pub struct TimesQuery {
    from: String,
    to: String,
    #[serde(default)]
    detected: Option<u8>,
}

pub async fn times(State(state): State<AppState>, auth: AuthSession, Query(q): Query<TimesQuery>) -> Result<Response, AppError> {
    if auth.user().await.is_none() {
        return Ok((StatusCode::UNAUTHORIZED, Json(json!({ "error": "not signed in" }))).into_response());
    }
    let only_detected = i64::from(q.detected.unwrap_or(0) == 1);
    let times = sqlx::query_scalar!(
        "SELECT started_at FROM visit WHERE started_at >= ? AND started_at < ? AND (? = 0 OR detected_at IS NOT NULL OR night_motion_at IS NOT NULL)
         ORDER BY started_at LIMIT ?",
        q.from,
        q.to,
        only_detected,
        MAX_TIMES,
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!({ "times": times })).into_response())
}

#[derive(Serialize)]
struct Visit {
    id: i64,
    camera: String,
    started_at: String,
    ended_at: Option<String>,
    label: Option<String>,
    /// Frigate detected an animal.
    detected: bool,
    /// Strong motion after dark (likely an animal the detector missed).
    night_motion: bool,
    media: Vec<Media>,
}

#[derive(Serialize)]
struct Media {
    id: i64,
    kind: String,
    content_type: String,
    bytes: i64,
    captured_at: String,
    url: Option<String>,
    pinned: bool,
}

pub async fn list(State(state): State<AppState>, auth: AuthSession, Query(q): Query<ListQuery>) -> Result<Response, AppError> {
    if auth.user().await.is_none() {
        return Ok((StatusCode::UNAUTHORIZED, Json(json!({ "error": "not signed in" }))).into_response());
    }
    let limit = q.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT);
    // "Before the end of time" when not paging.
    let before = q.before.unwrap_or_else(|| "9999".into());
    let after = q.after.unwrap_or_default();
    let only_detected = i64::from(q.detected.unwrap_or(0) == 1);

    let rows = sqlx::query!(
        r#"SELECT v.id AS "id!", c.name AS camera, v.started_at, v.ended_at, v.label,
                  v.detected_at IS NOT NULL AS "detected!: bool",
                  v.night_motion_at IS NOT NULL AS "night_motion!: bool"
           FROM visit v JOIN camera c ON c.id = v.camera_id
           WHERE v.started_at < ? AND v.started_at >= ? AND (? = 0 OR v.detected_at IS NOT NULL OR v.night_motion_at IS NOT NULL)
           ORDER BY v.started_at DESC, v.id DESC LIMIT ?"#,
        before,
        after,
        only_detected,
        limit,
    )
    .fetch_all(&state.db)
    .await?;

    let media_rows = sqlx::query!(
        r#"SELECT m.id AS "id!", m.visit_id, m.kind, m.content_type, m.bytes, m.captured_at, m.object_key,
                  m.pinned_at IS NOT NULL AS "pinned!: bool"
           FROM media m
           WHERE m.visit_id IN (SELECT v.id FROM visit v WHERE v.started_at < ? AND v.started_at >= ?
                                AND (? = 0 OR v.detected_at IS NOT NULL OR v.night_motion_at IS NOT NULL)
                                ORDER BY v.started_at DESC, v.id DESC LIMIT ?)
           ORDER BY m.captured_at, m.id"#,
        before,
        after,
        only_detected,
        limit,
    )
    .fetch_all(&state.db)
    .await?;

    let mut media: BTreeMap<i64, Vec<Media>> = BTreeMap::new();
    for m in media_rows {
        media.entry(m.visit_id).or_default().push(Media {
            id: m.id,
            kind: m.kind,
            content_type: m.content_type,
            bytes: m.bytes,
            captured_at: m.captured_at,
            url: state.storage.as_ref().map(|s| s.view_url(&m.object_key).to_string()),
            pinned: m.pinned,
        });
    }
    let visits: Vec<Visit> = rows
        .into_iter()
        .map(|r| Visit {
            media: media.remove(&r.id).unwrap_or_default(),
            id: r.id,
            camera: r.camera,
            started_at: r.started_at,
            ended_at: r.ended_at,
            label: r.label,
            detected: r.detected,
            night_motion: r.night_motion,
        })
        .collect();
    let next_before = (visits.len() as i64 == limit).then(|| visits.last().map(|v| v.started_at.clone())).flatten();
    Ok(Json(json!({ "visits": visits, "next_before": next_before })).into_response())
}
