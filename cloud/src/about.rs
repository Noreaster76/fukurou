//! "About this camera": Markdown an admin writes, with photos of the box.
//!
//!   GET  /api/cameras/{id}/about                     everyone signed in
//!   POST /api/admin/cameras/{id}/about {markdown}    admins (passkey check)
//!   POST /api/admin/cameras/{id}/name {name}         admins: rename the camera
//!   POST /api/admin/cameras/{id}/photos              admins; body = the image
//!   POST /api/admin/cameras/{id}/photos/{pid}/delete admins
//!
//! The text places photos with `![alt text](photo:<id>)`; the browser swaps
//! in each photo's short-lived signed URL and renders the Markdown
//! (sanitized). Photos aren't visit media, so the storage budget never
//! evicts them.

use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use tower_sessions::Session;

use crate::{
    auth::{AppError, AuthSession, audit},
    crypto::random_bytes,
    passkeys::require_stepped_up_admin,
    routes::AppState,
};

pub const MAX_MARKDOWN_CHARS: usize = 20_000;
pub const MAX_PHOTO_BYTES: usize = 10 * 1024 * 1024;
const MAX_PHOTOS: i64 = 20;

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

pub async fn get(State(state): State<AppState>, auth: AuthSession, Path(camera_id): Path<i64>) -> Result<Response, AppError> {
    if auth.user().await.is_none() {
        return Ok(error(StatusCode::UNAUTHORIZED, "not signed in"));
    }
    let Some(camera) = sqlx::query!(
        "SELECT name, about_markdown, about_updated_at FROM camera WHERE id = ?",
        camera_id
    )
    .fetch_optional(&state.db)
    .await?
    else {
        return Ok(error(StatusCode::NOT_FOUND, "no such camera"));
    };
    let photos = sqlx::query!(
        r#"SELECT id AS "id!", object_key, bytes FROM camera_photo WHERE camera_id = ? ORDER BY id"#,
        camera_id
    )
    .fetch_all(&state.db)
    .await?;
    let photos: Vec<_> = photos
        .into_iter()
        .map(|p| {
            let url = state.storage.as_ref().map(|s| s.view_url(&p.object_key).to_string());
            json!({ "id": p.id, "url": url, "bytes": p.bytes })
        })
        .collect();
    Ok(Json(json!({
        "camera_id": camera_id,
        "name": camera.name,
        "markdown": camera.about_markdown,
        "updated_at": camera.about_updated_at,
        "photos": photos,
    }))
    .into_response())
}

#[derive(Deserialize)]
pub struct SaveRequest {
    markdown: String,
}

pub async fn save(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Path(camera_id): Path<i64>,
    Json(req): Json<SaveRequest>,
) -> Result<Response, AppError> {
    let admin = match require_stepped_up_admin(&auth, &session, &state.db).await {
        Ok(a) => a,
        Err(denied) => return Ok(denied),
    };
    if req.markdown.chars().count() > MAX_MARKDOWN_CHARS {
        return Ok(error(StatusCode::BAD_REQUEST, "That's too long (20,000 characters at most)."));
    }
    let updated = sqlx::query!(
        "UPDATE camera SET about_markdown = ?, about_updated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
                           about_updated_by_user_id = ?
         WHERE id = ?",
        req.markdown,
        admin.id,
        camera_id
    )
    .execute(&state.db)
    .await?
    .rows_affected();
    if updated == 0 {
        return Ok(error(StatusCode::NOT_FOUND, "no such camera"));
    }
    audit(&state.db, Some(admin.id), "camera.about", Some(&camera_id.to_string())).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
pub struct RenameRequest {
    name: String,
}

pub const MAX_NAME_CHARS: usize = 60;

/// Rename a camera. Everything that shows the name (visits, status, alerts,
/// emails) reads it when it's shown or sent, so the change applies
/// everywhere from now on. The slug (storage paths, the Pi) stays.
pub async fn rename(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Path(camera_id): Path<i64>,
    Json(req): Json<RenameRequest>,
) -> Result<Response, AppError> {
    let admin = match require_stepped_up_admin(&auth, &session, &state.db).await {
        Ok(a) => a,
        Err(denied) => return Ok(denied),
    };
    let name = req.name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return Ok(error(StatusCode::BAD_REQUEST, "Names can be 1–60 characters."));
    }
    let taken = sqlx::query_scalar!(
        r#"SELECT 1 AS "one!" FROM camera WHERE lower(name) = lower(?) AND id != ?"#,
        name,
        camera_id
    )
    .fetch_optional(&state.db)
    .await?;
    if taken.is_some() {
        return Ok(error(StatusCode::CONFLICT, "Another camera already has that name."));
    }
    let Some(old) = sqlx::query_scalar!("SELECT name FROM camera WHERE id = ?", camera_id).fetch_optional(&state.db).await? else {
        return Ok(error(StatusCode::NOT_FOUND, "no such camera"));
    };
    sqlx::query!("UPDATE camera SET name = ? WHERE id = ?", name, camera_id).execute(&state.db).await?;
    audit(&state.db, Some(admin.id), "camera.rename", Some(&format!("{camera_id}: {old} → {name}"))).await?;
    Ok(Json(json!({ "name": name })).into_response())
}

/// The image type, judged by the file's own first bytes (not by what the
/// browser claims).
fn sniff(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(("image/jpeg", "jpg"))
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", "png"))
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else {
        None
    }
}

pub async fn upload_photo(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Path(camera_id): Path<i64>,
    body: Bytes,
) -> Result<Response, AppError> {
    let admin = match require_stepped_up_admin(&auth, &session, &state.db).await {
        Ok(a) => a,
        Err(denied) => return Ok(denied),
    };
    let Some(storage) = state.storage.clone() else {
        return Ok(error(StatusCode::SERVICE_UNAVAILABLE, "media storage isn't configured"));
    };
    let Some(slug) = sqlx::query_scalar!("SELECT slug FROM camera WHERE id = ?", camera_id).fetch_optional(&state.db).await? else {
        return Ok(error(StatusCode::NOT_FOUND, "no such camera"));
    };
    let Some((content_type, ext)) = sniff(&body) else {
        return Ok(error(StatusCode::BAD_REQUEST, "Photos must be JPEG, PNG or WebP images."));
    };
    if body.len() > MAX_PHOTO_BYTES {
        return Ok(error(StatusCode::PAYLOAD_TOO_LARGE, "That photo is too large (10 MB at most)."));
    }
    let count = sqlx::query_scalar!("SELECT count(*) FROM camera_photo WHERE camera_id = ?", camera_id).fetch_one(&state.db).await?;
    if count >= MAX_PHOTOS {
        return Ok(error(StatusCode::BAD_REQUEST, "That's the most photos a camera can have (20). Delete one first."));
    }
    let random: String = random_bytes::<8>().iter().map(|b| format!("{b:02x}")).collect();
    let object_key = format!("cameras/{slug}/about/{random}.{ext}");
    let bytes = body.len() as i64;
    storage.put(&object_key, body.to_vec(), content_type).await?;
    let id = sqlx::query_scalar!(
        r#"INSERT INTO camera_photo (camera_id, object_key, content_type, bytes, uploaded_by_user_id)
           VALUES (?, ?, ?, ?, ?) RETURNING id AS "id!""#,
        camera_id,
        object_key,
        content_type,
        bytes,
        admin.id
    )
    .fetch_one(&state.db)
    .await?;
    audit(&state.db, Some(admin.id), "camera.photo_upload", Some(&id.to_string())).await?;
    let url = storage.view_url(&object_key).to_string();
    Ok((StatusCode::CREATED, [(header::CACHE_CONTROL, "no-store")], Json(json!({ "id": id, "url": url, "bytes": bytes })))
        .into_response())
}

pub async fn delete_photo(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Path((camera_id, photo_id)): Path<(i64, i64)>,
) -> Result<Response, AppError> {
    let admin = match require_stepped_up_admin(&auth, &session, &state.db).await {
        Ok(a) => a,
        Err(denied) => return Ok(denied),
    };
    let Some(key) = sqlx::query_scalar!("SELECT object_key FROM camera_photo WHERE id = ? AND camera_id = ?", photo_id, camera_id)
        .fetch_optional(&state.db)
        .await?
    else {
        return Ok(error(StatusCode::NOT_FOUND, "no such photo"));
    };
    if let Some(storage) = &state.storage {
        storage.delete(&key).await?;
    }
    sqlx::query!("DELETE FROM camera_photo WHERE id = ?", photo_id).execute(&state.db).await?;
    audit(&state.db, Some(admin.id), "camera.photo_delete", Some(&photo_id.to_string())).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    #[test]
    fn photo_types_come_from_the_bytes() {
        use super::sniff;
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0]), Some(("image/jpeg", "jpg")));
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n...."), Some(("image/png", "png")));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some(("image/webp", "webp")));
        assert_eq!(sniff(b"<svg xmlns=..."), None, "no SVG (it can carry scripts)");
        assert_eq!(sniff(b"GIF89a"), None);
    }
}
