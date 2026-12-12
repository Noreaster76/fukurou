//! The device API: what the Pi's relay calls (with its `fkd_` bearer token).
//!
//!   POST /api/device/visits   {visit_key, started_at, ended_at?, label?, detected?}
//!        Create or update a visit (idempotent by visit_key). `detected`:
//!        Frigate saw an animal; `strong_motion_at`: strong motion, which
//!        counts the same if it was dark at the camera. Either alerts — once
//!        per visit.
//!   POST /api/device/uploads  {visit_key, kind}
//!        → {object_key, upload_url, content_type, max_bytes}: a signed URL
//!        to PUT one file into the bucket. The server picks the key, inside
//!        this camera's own prefix.
//!   POST /api/device/media    {visit_key, kind, object_key, captured_at}
//!        Record an uploaded file. The server checks it really is in the
//!        bucket, under this camera's prefix, and not oversized (deleting it
//!        if it is). Idempotent by object_key.
//!
//! No cookies here, so the cross-site guard doesn't apply (see auth.rs).

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use time::{OffsetDateTime, format_description::well_known::Rfc3339, macros::format_description};

use crate::{
    auth::AppError,
    crypto::random_bytes,
    device::{self, Device},
    routes::AppState,
    storage::Storage,
};

const MAX_CLIP_BYTES: u64 = 100 * 1024 * 1024;
const MAX_STILL_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    ArrivalClip,
    DepartureClip,
    Still,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::ArrivalClip => "arrival_clip",
            Kind::DepartureClip => "departure_clip",
            Kind::Still => "still",
        }
    }
    fn content_type(self) -> &'static str {
        if self == Kind::Still { "image/jpeg" } else { "video/mp4" }
    }
    fn extension(self) -> &'static str {
        if self == Kind::Still { "jpg" } else { "mp4" }
    }
    fn max_bytes(self) -> u64 {
        if self == Kind::Still { MAX_STILL_BYTES } else { MAX_CLIP_BYTES }
    }
}

/// Authenticate the device and make sure storage is configured.
async fn device_and_storage(state: &AppState, headers: &HeaderMap) -> Result<(Device, Storage), Response> {
    let device = device::authenticate(&state.db, headers).await?;
    let storage = state.storage.clone().ok_or_else(|| {
        (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": "media storage isn't configured" }))).into_response()
    })?;
    Ok((device, storage))
}

/// Normalize an RFC 3339 timestamp to our stored form (UTC, milliseconds).
fn normalize_time(s: &str) -> Option<String> {
    let t = OffsetDateTime::parse(s, &Rfc3339).ok()?.to_offset(time::UtcOffset::UTC);
    t.format(format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z")).ok()
}

fn bad_request(message: &str) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "error": message }))).into_response()
}

async fn visit_id(state: &AppState, device: &Device, visit_key: &str) -> Result<Option<i64>, AppError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT id AS "id!" FROM visit WHERE camera_id = ? AND visit_key = ?"#,
        device.camera_id,
        visit_key
    )
    .fetch_optional(&state.db)
    .await?)
}

// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct VisitRequest {
    visit_key: String,
    started_at: String,
    ended_at: Option<String>,
    label: Option<String>,
    #[serde(default)]
    detected: bool,
    /// The visit's first strong motion: an alert if it was dark then.
    strong_motion_at: Option<String>,
}

pub async fn upsert_visit(State(state): State<AppState>, headers: HeaderMap, Json(req): Json<VisitRequest>) -> Result<Response, AppError> {
    let (device, _) = match device_and_storage(&state, &headers).await {
        Ok(ok) => ok,
        Err(denied) => return Ok(denied),
    };
    if req.visit_key.is_empty() || req.visit_key.len() > 100 {
        return Ok(bad_request("visit_key must be 1–100 characters"));
    }
    let Some(started_at) = normalize_time(&req.started_at) else {
        return Ok(bad_request("started_at must be an RFC 3339 timestamp"));
    };
    let ended_at = match req.ended_at.as_deref().map(normalize_time) {
        None => None,
        Some(Some(t)) => Some(t),
        Some(None) => return Ok(bad_request("ended_at must be an RFC 3339 timestamp")),
    };
    let label = req.label.filter(|l| !l.is_empty());
    if label.as_ref().is_some_and(|l| l.len() > 40 || !l.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
        return Ok(bad_request("label must be a short word like \"bird\""));
    }
    // Alerts go out when an animal is first detected — not for motion alone
    // (light through the entrance hole, sunbeams, the camera switching
    // between day and night mode).
    let already_detected = sqlx::query_scalar!(
        r#"SELECT detected_at IS NOT NULL AS "detected!: bool" FROM visit WHERE camera_id = ? AND visit_key = ?"#,
        device.camera_id,
        req.visit_key
    )
    .fetch_optional(&state.db)
    .await?
    .unwrap_or(false);
    let id = sqlx::query_scalar!(
        r#"INSERT INTO visit (camera_id, visit_key, started_at, ended_at, label, detected_at)
           VALUES (?, ?, ?, ?, ?, CASE WHEN ? THEN strftime('%Y-%m-%dT%H:%M:%fZ', 'now') END)
           ON CONFLICT (camera_id, visit_key) DO UPDATE SET
             ended_at = COALESCE(excluded.ended_at, visit.ended_at),
             label = COALESCE(excluded.label, visit.label),
             detected_at = COALESCE(visit.detected_at, excluded.detected_at)
           RETURNING id AS "id!""#,
        device.camera_id,
        req.visit_key,
        started_at,
        ended_at,
        label,
        req.detected,
    )
    .fetch_one(&state.db)
    .await?;
    // Strong motion after dark counts like a detection.
    let mut night_motion = false;
    if let Some(at) = req.strong_motion_at.as_deref() {
        let Some(at) = normalize_time(at) else {
            return Ok(bad_request("strong_motion_at must be an RFC 3339 timestamp"));
        };
        let camera = sqlx::query!("SELECT latitude, longitude, timezone FROM camera WHERE id = ?", device.camera_id)
            .fetch_one(&state.db)
            .await?;
        let when: jiff::Timestamp = at.parse().map_err(|e| anyhow::anyhow!("{e}"))?;
        if crate::conditions::dark_at(camera.latitude, camera.longitude, &camera.timezone, when) {
            night_motion = sqlx::query!(
                "UPDATE visit SET night_motion_at = ? WHERE id = ? AND night_motion_at IS NULL",
                at,
                id
            )
            .execute(&state.db)
            .await?
            .rows_affected()
                == 1;
        }
    }
    let reason = if req.detected && !already_detected {
        Some(crate::alerts::Reason::Detected)
    } else if night_motion {
        Some(crate::alerts::Reason::NightMotion)
    } else {
        None
    };
    // Each visit alerts at most once, whichever comes first.
    if let Some(reason) = reason {
        let first = sqlx::query!(
            "UPDATE visit SET alerted_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ? AND alerted_at IS NULL",
            id
        )
        .execute(&state.db)
        .await?
        .rows_affected()
            == 1;
        if first {
            crate::alerts::visit_alert(&state, device.camera_id, id, reason).await;
        }
    }
    Ok(Json(json!({ "visit_id": id })).into_response())
}

#[derive(Deserialize)]
pub struct UploadRequest {
    visit_key: String,
    kind: Kind,
}

pub async fn upload_url(State(state): State<AppState>, headers: HeaderMap, Json(req): Json<UploadRequest>) -> Result<Response, AppError> {
    let (device, storage) = match device_and_storage(&state, &headers).await {
        Ok(ok) => ok,
        Err(denied) => return Ok(denied),
    };
    let Some(visit_id) = visit_id(&state, &device, &req.visit_key).await? else {
        return Ok((StatusCode::NOT_FOUND, Json(json!({ "error": "no such visit; create it first" }))).into_response());
    };
    let random: String = random_bytes::<8>().iter().map(|b| format!("{b:02x}")).collect();
    let object_key = format!(
        "{}{}-{random}.{}",
        prefix(&device, visit_id),
        req.kind.as_str(),
        req.kind.extension()
    );
    Ok(Json(json!({
        "object_key": object_key,
        "upload_url": storage.upload_url(&object_key).as_str(),
        "content_type": req.kind.content_type(),
        "max_bytes": req.kind.max_bytes(),
    }))
    .into_response())
}

/// Where a camera's files for one visit live in the bucket.
fn prefix(device: &Device, visit_id: i64) -> String {
    format!("cameras/{}/visits/{visit_id}/", device.camera_slug)
}

#[derive(Deserialize)]
pub struct MediaRequest {
    visit_key: String,
    kind: Kind,
    object_key: String,
    captured_at: String,
}

pub async fn register_media(State(state): State<AppState>, headers: HeaderMap, Json(req): Json<MediaRequest>) -> Result<Response, AppError> {
    let (device, storage) = match device_and_storage(&state, &headers).await {
        Ok(ok) => ok,
        Err(denied) => return Ok(denied),
    };
    let Some(visit_id) = visit_id(&state, &device, &req.visit_key).await? else {
        return Ok((StatusCode::NOT_FOUND, Json(json!({ "error": "no such visit" }))).into_response());
    };
    // Only keys this server could have handed out for this camera, visit and kind.
    let expected = format!("{}{}-", prefix(&device, visit_id), req.kind.as_str());
    if !req.object_key.starts_with(&expected) || req.object_key.contains("..") {
        return Ok(bad_request("object_key doesn't belong to this visit"));
    }
    let Some(captured_at) = normalize_time(&req.captured_at) else {
        return Ok(bad_request("captured_at must be an RFC 3339 timestamp"));
    };
    let Some(bytes) = storage.size(&req.object_key).await? else {
        return Ok(bad_request("that file hasn't been uploaded"));
    };
    if bytes == 0 || bytes > req.kind.max_bytes() {
        storage.delete(&req.object_key).await?;
        return Ok(bad_request("file is empty or too large; it was deleted"));
    }
    let bytes = bytes as i64;
    let (kind, content_type) = (req.kind.as_str(), req.kind.content_type());
    let inserted = sqlx::query!(
        "INSERT INTO media (visit_id, kind, object_key, content_type, bytes, captured_at) VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT (object_key) DO NOTHING",
        visit_id,
        kind,
        req.object_key,
        content_type,
        bytes,
        captured_at,
    )
    .execute(&state.db)
    .await?
    .rows_affected();
    let status = if inserted == 1 { StatusCode::CREATED } else { StatusCode::OK };
    Ok((status, Json(json!({ "status": if inserted == 1 { "recorded" } else { "already recorded" } }))).into_response())
}
