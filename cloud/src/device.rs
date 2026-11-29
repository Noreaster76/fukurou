//! Device tokens: how the Pi's relay proves it's "the uploader for camera X".
//!
//! A token is 32 random bytes (base64url) with an `fkd_` prefix, shown once
//! when issued and stored only as a SHA-256 hash. The relay sends it as
//! `Authorization: Bearer fkd_…`. A token grants nothing else: no user
//! account, no admin powers — just uploading media for its one camera.
//! (A fast hash is fine here: unlike passwords, these tokens are long and
//! random, so they can't be guessed from the hash.)

use axum::{
    Json,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::crypto::random_bytes;

const PREFIX: &str = "fkd_";

/// The camera an authenticated request is acting for.
#[derive(Debug, Clone)]
pub struct Device {
    pub camera_id: i64,
    pub camera_slug: String,
}

fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Check the request's bearer token; the device, or a 401 to return.
pub async fn authenticate(db: &SqlitePool, headers: &HeaderMap) -> Result<Device, Response> {
    let unauthorized = || (StatusCode::UNAUTHORIZED, Json(json!({ "error": "invalid device token" }))).into_response();
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|t| t.starts_with(PREFIX))
        .ok_or_else(unauthorized)?;
    let token_hash = hash(token);
    let found = sqlx::query!(
        r#"SELECT t.id AS "id!", c.id AS "camera_id!", c.slug FROM device_token t JOIN camera c ON c.id = t.camera_id
           WHERE t.token_hash = ? AND t.revoked_at IS NULL"#,
        token_hash
    )
    .fetch_optional(db)
    .await
    .map_err(|e| {
        tracing::error!(%e, "device token lookup failed");
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    })?
    .ok_or_else(unauthorized)?;
    // Note when the device was last heard from (at most once a minute).
    let _ = sqlx::query!(
        "UPDATE device_token SET last_seen_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
         WHERE id = ? AND (last_seen_at IS NULL OR last_seen_at < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-1 minute'))",
        found.id
    )
    .execute(db)
    .await;
    Ok(Device { camera_id: found.camera_id, camera_slug: found.slug })
}

// ---------------------------------------------------------------------------
// Admin commands (run from a terminal; see cli.rs)
// ---------------------------------------------------------------------------

pub async fn create_camera(db: &SqlitePool, slug: &str, name: &str) -> anyhow::Result<String> {
    let id = sqlx::query_scalar!(r#"INSERT INTO camera (slug, name) VALUES (?, ?) RETURNING id AS "id!""#, slug, name)
        .fetch_one(db)
        .await?;
    sqlx::query!("INSERT INTO audit_log (action, target) VALUES ('cli.create_camera', ?)", slug).execute(db).await?;
    Ok(format!("created camera #{id} {slug:?} ({name})"))
}

/// Issue a new token for a camera. Returned once; only its hash is kept.
pub async fn issue_token(db: &SqlitePool, slug: &str) -> anyhow::Result<String> {
    let camera_id = sqlx::query_scalar!(r#"SELECT id AS "id!" FROM camera WHERE slug = ?"#, slug)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| anyhow::anyhow!("no camera {slug:?} (create it with create-camera)"))?;
    let token = format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(random_bytes::<32>()));
    let token_hash = hash(&token);
    sqlx::query!("INSERT INTO device_token (camera_id, token_hash) VALUES (?, ?)", camera_id, token_hash)
        .execute(db)
        .await?;
    sqlx::query!("INSERT INTO audit_log (action, target) VALUES ('cli.issue_device_token', ?)", slug)
        .execute(db)
        .await?;
    Ok(token)
}

pub async fn revoke_tokens(db: &SqlitePool, slug: &str) -> anyhow::Result<u64> {
    let n = sqlx::query!(
        "UPDATE device_token SET revoked_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
         WHERE revoked_at IS NULL AND camera_id = (SELECT id FROM camera WHERE slug = ?)",
        slug
    )
    .execute(db)
    .await?
    .rows_affected();
    sqlx::query!("INSERT INTO audit_log (action, target) VALUES ('cli.revoke_device_tokens', ?)", slug)
        .execute(db)
        .await?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn bearer(token: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, HeaderValue::from_str(&format!("Bearer {token}")).unwrap());
        h
    }

    #[sqlx::test]
    async fn tokens_authenticate_until_revoked(db: SqlitePool) {
        create_camera(&db, "owl-box", "Owl box").await.unwrap();
        let token = issue_token(&db, "owl-box").await.unwrap();
        assert!(token.starts_with("fkd_") && token.len() > 40);
        let stored: String = sqlx::query_scalar("SELECT token_hash FROM device_token").fetch_one(&db).await.unwrap();
        assert!(!stored.contains(&token[4..]), "only the hash is stored");

        let device = authenticate(&db, &bearer(&token)).await.unwrap();
        assert_eq!(device.camera_slug, "owl-box");
        assert!(authenticate(&db, &bearer("fkd_wrong")).await.is_err());
        assert!(authenticate(&db, &HeaderMap::new()).await.is_err());

        assert_eq!(revoke_tokens(&db, "owl-box").await.unwrap(), 1);
        assert!(authenticate(&db, &bearer(&token)).await.is_err());
        assert!(issue_token(&db, "no-such-camera").await.is_err());
    }
}
