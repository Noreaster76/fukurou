//! Each person's alert settings and push subscriptions.
//!
//!   GET  /api/alerts            my settings per camera + the push public key
//!   POST /api/alerts            {camera_id, email, push}
//!   POST /api/push/subscribe    {endpoint, keys: {p256dh, auth}} — this browser
//!   POST /api/push/unsubscribe  {endpoint}
//!   POST /api/push/test         send a test notification to my browsers

use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;

use crate::{
    auth::{AppError, AuthSession, User},
    routes::AppState,
};

async fn signed_in(auth: &AuthSession) -> Result<User, Response> {
    auth.user()
        .await
        .ok_or_else(|| (StatusCode::UNAUTHORIZED, Json(json!({ "error": "not signed in" }))).into_response())
}

pub async fn get(State(state): State<AppState>, auth: AuthSession) -> Result<Response, AppError> {
    let user = match signed_in(&auth).await {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };
    let cameras = sqlx::query!(
        r#"SELECT c.id AS "camera_id!", c.name,
                  p.email_enabled_at IS NOT NULL AS "email!: bool",
                  p.push_enabled_at IS NOT NULL AS "push!: bool"
           FROM camera c LEFT JOIN alert_pref p ON p.camera_id = c.id AND p.user_id = ?
           ORDER BY c.name"#,
        user.id
    )
    .fetch_all(&state.db)
    .await?;
    let cameras: Vec<_> = cameras
        .into_iter()
        .map(|c| json!({ "camera_id": c.camera_id, "name": c.name, "email": c.email, "push": c.push }))
        .collect();
    let subscriptions = sqlx::query_scalar!("SELECT count(*) FROM push_subscription WHERE user_id = ?", user.id)
        .fetch_one(&state.db)
        .await?;
    Ok(Json(json!({
        "cameras": cameras,
        "push_public_key": state.push.public_key,
        "push_subscriptions": subscriptions,
    }))
    .into_response())
}

#[derive(Deserialize)]
pub struct SetRequest {
    camera_id: i64,
    email: bool,
    push: bool,
}

pub async fn set(State(state): State<AppState>, auth: AuthSession, Json(req): Json<SetRequest>) -> Result<Response, AppError> {
    let user = match signed_in(&auth).await {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };
    let camera = sqlx::query_scalar!(r#"SELECT 1 AS "one!" FROM camera WHERE id = ?"#, req.camera_id)
        .fetch_optional(&state.db)
        .await?;
    if camera.is_none() {
        return Ok((StatusCode::NOT_FOUND, Json(json!({ "error": "no such camera" }))).into_response());
    }
    // Keep the original "on since" time when a setting is already on.
    sqlx::query!(
        "INSERT INTO alert_pref (user_id, camera_id, email_enabled_at, push_enabled_at)
         VALUES (?, ?, CASE WHEN ? THEN strftime('%Y-%m-%dT%H:%M:%fZ', 'now') END,
                       CASE WHEN ? THEN strftime('%Y-%m-%dT%H:%M:%fZ', 'now') END)
         ON CONFLICT (user_id, camera_id) DO UPDATE SET
           email_enabled_at = CASE WHEN ? THEN COALESCE(alert_pref.email_enabled_at, excluded.email_enabled_at) END,
           push_enabled_at  = CASE WHEN ? THEN COALESCE(alert_pref.push_enabled_at, excluded.push_enabled_at) END",
        user.id,
        req.camera_id,
        req.email,
        req.push,
        req.email,
        req.push,
    )
    .execute(&state.db)
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Push services we'll deliver to. The server POSTs to a subscription's
/// endpoint, so accepting any URL would let a signed-in person point it at
/// internal addresses.
const PUSH_HOSTS: &[&str] =
    &["fcm.googleapis.com", "push.apple.com", "push.services.mozilla.com", "notify.windows.com"];

fn allowed_endpoint(endpoint: &str) -> bool {
    let Ok(url) = url::Url::parse(endpoint) else { return false };
    let Some(host) = url.host_str() else { return false };
    url.scheme() == "https" && PUSH_HOSTS.iter().any(|h| host == *h || host.ends_with(&format!(".{h}")))
}

#[derive(Deserialize)]
pub struct Keys {
    p256dh: String,
    auth: String,
}

#[derive(Deserialize)]
pub struct SubscribeRequest {
    endpoint: String,
    keys: Keys,
}

pub async fn subscribe(State(state): State<AppState>, auth: AuthSession, Json(req): Json<SubscribeRequest>) -> Result<Response, AppError> {
    let user = match signed_in(&auth).await {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };
    if !allowed_endpoint(&req.endpoint) {
        return Ok((StatusCode::BAD_REQUEST, Json(json!({ "error": "unsupported push service" }))).into_response());
    }
    if req.keys.p256dh.len() > 200 || req.keys.auth.len() > 100 {
        return Ok((StatusCode::BAD_REQUEST, Json(json!({ "error": "bad subscription keys" }))).into_response());
    }
    // One row per browser; if it was someone else's (shared device), it's now mine.
    sqlx::query!(
        "INSERT INTO push_subscription (user_id, endpoint, p256dh, auth) VALUES (?, ?, ?, ?)
         ON CONFLICT (endpoint) DO UPDATE SET user_id = excluded.user_id, p256dh = excluded.p256dh, auth = excluded.auth",
        user.id,
        req.endpoint,
        req.keys.p256dh,
        req.keys.auth,
    )
    .execute(&state.db)
    .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
pub struct UnsubscribeRequest {
    endpoint: String,
}

pub async fn unsubscribe(
    State(state): State<AppState>,
    auth: AuthSession,
    Json(req): Json<UnsubscribeRequest>,
) -> Result<Response, AppError> {
    let user = match signed_in(&auth).await {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };
    sqlx::query!("DELETE FROM push_subscription WHERE endpoint = ? AND user_id = ?", req.endpoint, user.id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub async fn test(State(state): State<AppState>, auth: AuthSession) -> Result<Response, AppError> {
    let user = match signed_in(&auth).await {
        Ok(u) => u,
        Err(r) => return Ok(r),
    };
    let url = format!("{}/", state.public_url);
    crate::push::send_to_user(&state, user.id, "🦉 fukurō test", "Notifications are working.", &url).await;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_real_push_services_are_accepted() {
        use super::allowed_endpoint as ok;
        assert!(ok("https://fcm.googleapis.com/fcm/send/abc"));
        assert!(ok("https://web.push.apple.com/QGxy"));
        assert!(ok("https://updates.push.services.mozilla.com/wpush/v2/x"));
        assert!(!ok("http://fcm.googleapis.com/fcm/send/abc"), "https only");
        assert!(!ok("https://169.254.169.254/latest"), "no internal addresses");
        assert!(!ok("https://evilfcm.googleapis.com.attacker.example/"));
        assert!(!ok("https://localhost/"));
        assert!(!ok("not a url"));
    }
}
