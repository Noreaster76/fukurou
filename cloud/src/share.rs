//! Share links: a public, expiring, revocable link to one clip or still.
//!
//!   POST /api/media/{id}/share {days}   anyone signed in → {url, ...}
//!   GET  /api/shares                     my links
//!   GET  /api/admin/shares               every link (admins)
//!   POST /api/shares/{id}/revoke         the link's creator, or an admin
//!   GET  /api/share/{token}              public: what the link shows
//!
//! The token (22 base62 characters, 128 random bits) appears only in the
//! link; just its SHA-256 is stored. A link stops working when it expires,
//! is revoked, or its creator loses access. Shared media are kept by the
//! storage budget while a link to them is active.

use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::{
    auth::{AppError, AuthSession, audit, require_admin},
    crypto::random_bytes,
    routes::AppState,
};

pub const DAY_CHOICES: [i64; 3] = [1, 7, 30];
const BASE62: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// 22 base62 characters from 128 random bits.
fn new_token() -> String {
    let mut n = u128::from_le_bytes(random_bytes::<16>());
    (0..22)
        .map(|_| {
            let c = BASE62[(n % 62) as usize] as char;
            n /= 62;
            c
        })
        .collect()
}

fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn not_signed_in() -> Response {
    (StatusCode::UNAUTHORIZED, Json(json!({ "error": "not signed in" }))).into_response()
}

#[derive(Deserialize)]
pub struct CreateRequest {
    days: i64,
}

pub async fn create(
    State(state): State<AppState>,
    auth: AuthSession,
    Path(media_id): Path<i64>,
    Json(req): Json<CreateRequest>,
) -> Result<Response, AppError> {
    let Some(user) = auth.user().await else { return Ok(not_signed_in()) };
    if !DAY_CHOICES.contains(&req.days) {
        return Ok((StatusCode::BAD_REQUEST, Json(json!({ "error": "Links last 1, 7 or 30 days." }))).into_response());
    }
    let exists = sqlx::query_scalar!(r#"SELECT 1 AS "one!" FROM media WHERE id = ?"#, media_id).fetch_optional(&state.db).await?;
    if exists.is_none() {
        return Ok((StatusCode::NOT_FOUND, Json(json!({ "error": "That clip or still is gone." }))).into_response());
    }
    let token = new_token();
    let token_hash = hash(&token);
    let modifier = format!("+{} days", req.days);
    let row = sqlx::query!(
        r#"INSERT INTO share_link (media_id, created_by_user_id, token_hash, expires_at)
           VALUES (?, ?, ?, strftime('%Y-%m-%dT%H:%M:%fZ', 'now', ?))
           RETURNING id AS "id!", expires_at"#,
        media_id,
        user.id,
        token_hash,
        modifier
    )
    .fetch_one(&state.db)
    .await?;
    audit(&state.db, Some(user.id), "share.create", Some(&format!("link {} → media {media_id}", row.id))).await?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "id": row.id, "url": format!("{}/s/{token}", state.public_url), "expires_at": row.expires_at })),
    )
        .into_response())
}

/// One link as listed (never the token: it can't be recovered).
async fn list_where(state: &AppState, only_user: Option<i64>) -> Result<Vec<serde_json::Value>, AppError> {
    let rows = sqlx::query!(
        r#"SELECT s.id AS "id!", s.media_id, m.kind, m.captured_at, c.name AS camera,
                  s.created_at, s.expires_at, s.revoked_at, s.views, s.last_viewed_at,
                  u.email AS created_by, u.name AS created_by_name,
                  (s.revoked_at IS NULL AND s.expires_at > strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                   AND u.deactivated_at IS NULL) AS "active!: bool"
           FROM share_link s
           JOIN media m ON m.id = s.media_id
           JOIN visit v ON v.id = m.visit_id
           JOIN camera c ON c.id = v.camera_id
           JOIN app_user u ON u.id = s.created_by_user_id
           WHERE (? IS NULL OR s.created_by_user_id = ?)
             AND s.expires_at > strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-30 days')
           ORDER BY s.created_at DESC, s.id DESC"#,
        only_user,
        only_user
    )
    .fetch_all(&state.db)
    .await?;
    let thumbs: Vec<_> = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id, "media_id": r.media_id, "kind": r.kind, "captured_at": r.captured_at, "camera": r.camera,
                "created_at": r.created_at, "expires_at": r.expires_at, "revoked_at": r.revoked_at,
                "views": r.views, "last_viewed_at": r.last_viewed_at, "active": r.active,
                "created_by": r.created_by_name.unwrap_or(r.created_by),
            })
        })
        .collect();
    Ok(thumbs)
}

pub async fn list_mine(State(state): State<AppState>, auth: AuthSession) -> Result<Response, AppError> {
    let Some(user) = auth.user().await else { return Ok(not_signed_in()) };
    Ok(Json(json!({ "links": list_where(&state, Some(user.id)).await? })).into_response())
}

pub async fn list_all(State(state): State<AppState>, auth: AuthSession) -> Result<Response, AppError> {
    if let Err(denied) = require_admin(&auth).await {
        return Ok(denied);
    }
    Ok(Json(json!({ "links": list_where(&state, None).await? })).into_response())
}

pub async fn revoke(State(state): State<AppState>, auth: AuthSession, Path(id): Path<i64>) -> Result<Response, AppError> {
    let Some(user) = auth.user().await else { return Ok(not_signed_in()) };
    let Some(owner) = sqlx::query_scalar!("SELECT created_by_user_id FROM share_link WHERE id = ?", id)
        .fetch_optional(&state.db)
        .await?
    else {
        return Ok((StatusCode::NOT_FOUND, Json(json!({ "error": "no such link" }))).into_response());
    };
    if owner != user.id && user.role != "admin" {
        return Ok((StatusCode::FORBIDDEN, Json(json!({ "error": "Only its creator or an admin can turn off a link." }))).into_response());
    }
    sqlx::query!(
        "UPDATE share_link SET revoked_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), revoked_by_user_id = ?
         WHERE id = ? AND revoked_at IS NULL",
        user.id,
        id
    )
    .execute(&state.db)
    .await?;
    audit(&state.db, Some(user.id), "share.revoke", Some(&id.to_string())).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// "fukuro-owl-box-2026-11-30-1651.mp4": camera, local time, type.
fn filename(camera: &str, timezone: &str, captured_at: &str, ext: &str) -> String {
    let slug: String = camera
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let when = captured_at
        .parse::<jiff::Timestamp>()
        .ok()
        .and_then(|t| t.in_tz(timezone).ok())
        .map(|z| z.strftime("%Y-%m-%d-%H%M").to_string())
        .unwrap_or_else(|| "clip".into());
    format!("fukuro-{}-{when}.{ext}", if slug.is_empty() { "camera".into() } else { slug })
}

/// Public. Unknown, expired and revoked links all look the same.
pub async fn open(State(state): State<AppState>, Path(token): Path<String>) -> Result<Response, AppError> {
    let gone = || {
        (
            StatusCode::NOT_FOUND,
            [(header::CACHE_CONTROL, "no-store"), (header::HeaderName::from_static("x-robots-tag"), "noindex")],
            Json(json!({ "error": "This link has expired or been turned off." })),
        )
            .into_response()
    };
    if token.len() != 22 || !token.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Ok(gone());
    }
    let token_hash = hash(&token);
    let Some(link) = sqlx::query!(
        r#"SELECT s.id AS "id!", m.object_key, m.kind, m.content_type, m.captured_at, s.expires_at,
                  c.name AS camera, c.timezone
           FROM share_link s
           JOIN media m ON m.id = s.media_id
           JOIN visit v ON v.id = m.visit_id
           JOIN camera c ON c.id = v.camera_id
           JOIN app_user u ON u.id = s.created_by_user_id
           WHERE s.token_hash = ? AND s.revoked_at IS NULL
             AND s.expires_at > strftime('%Y-%m-%dT%H:%M:%fZ', 'now') AND u.deactivated_at IS NULL"#,
        token_hash
    )
    .fetch_optional(&state.db)
    .await?
    else {
        return Ok(gone());
    };
    let Some(storage) = &state.storage else { return Ok(gone()) };
    sqlx::query!(
        "UPDATE share_link SET views = views + 1, last_viewed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now') WHERE id = ?",
        link.id
    )
    .execute(&state.db)
    .await?;
    let ext = if link.content_type == "video/mp4" { "mp4" } else { "jpg" };
    let name = filename(&link.camera, &link.timezone, &link.captured_at, ext);
    Ok((
        [(header::CACHE_CONTROL, "no-store"), (header::HeaderName::from_static("x-robots-tag"), "noindex")],
        Json(json!({
            "kind": link.kind,
            "content_type": link.content_type,
            "captured_at": link.captured_at,
            "timezone": link.timezone,
            "camera": link.camera,
            "expires_at": link.expires_at,
            "url": storage.view_url(&link.object_key).to_string(),
            "download_url": storage.download_url(&link.object_key, &name).to_string(),
            "filename": name,
        })),
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_22_base62_characters_and_unpredictable() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 22);
        assert!(a.bytes().all(|c| c.is_ascii_alphanumeric()));
        assert_ne!(a, b);
    }

    #[test]
    fn download_names_say_what_and_when() {
        assert_eq!(
            filename("Screech Owl McMansion", "America/New_York", "2026-11-30T21:51:12.000Z", "mp4"),
            "fukuro-screech-owl-mcmansion-2026-11-30-1651.mp4"
        );
        assert_eq!(filename("🦉", "UTC", "2026-11-30T21:51:12.000Z", "jpg"), "fukuro-camera-2026-11-30-2151.jpg");
    }
}
