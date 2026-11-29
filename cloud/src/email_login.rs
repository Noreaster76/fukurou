//! Sign-in by emailed code, for invited people without a Google account,
//! plus the admin endpoints for the app's outgoing email.
//!
//!  1. POST /api/auth/email/start  {email}        → always "check your inbox"
//!     (so nobody can probe which addresses are invited). If the address
//!     belongs to an active user, a 6-digit code valid for 10 minutes is
//!     emailed; only its keyed hash is stored.
//!  2. POST /api/auth/email/verify {email, code}  → signed in, or a generic
//!     "that code didn't work".
//!
//! Limits: 3 codes per user per 15 minutes; 5 guesses per code; and per-IP
//! caps on both endpoints.

use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;

use crate::{
    auth::{AppError, AuthSession, audit, require_admin, sign_in_verified},
    crypto::random_code,
    email::Email,
    rate_limit::client_ip,
    routes::AppState,
};

const CODE_TTL_SECS: i64 = 10 * 60;
const CODES_PER_USER_PER_15_MIN: i64 = 3;
const MAX_GUESSES_PER_CODE: i64 = 5;

#[derive(Deserialize)]
pub struct StartRequest {
    email: String,
}

pub async fn start(State(state): State<AppState>, headers: HeaderMap, Json(req): Json<StartRequest>) -> Result<Response, AppError> {
    if !state.email_start_limit.allow(&client_ip(&headers)) {
        return Ok(too_many());
    }
    // Same answer whatever happens below.
    let answer = Json(json!({ "status": "sent-if-invited" })).into_response();

    let email = req.email.trim().to_lowercase();
    let user = sqlx::query!(
        r#"SELECT id AS "id!", email FROM app_user WHERE lower(email) = ? AND deactivated_at IS NULL"#,
        email,
    )
    .fetch_optional(&state.db)
    .await?;
    let Some(user) = user else {
        return Ok(answer);
    };
    let (user_id, address) = (user.id, user.email);
    let recent = sqlx::query_scalar!(
        "SELECT count(*) FROM login_code WHERE user_id = ? AND created_at > unixepoch() - 15 * 60",
        user_id,
    )
    .fetch_one(&state.db)
    .await?;
    if recent >= CODES_PER_USER_PER_15_MIN {
        tracing::info!(user_id, "email code not sent: per-user limit");
        return Ok(answer);
    }

    let code = random_code();
    let mut tx = state.db.begin().await?;
    // Insert first to get the row ID the hash is bound to.
    let id = sqlx::query_scalar!(
        r#"INSERT INTO login_code (user_id, code_hmac, expires_at) VALUES (?, '', unixepoch() + ?) RETURNING id AS "id!""#,
        user_id,
        CODE_TTL_SECS,
    )
    .fetch_one(&mut *tx)
    .await?;
    let mac = state.keys.code_mac(id, &code);
    sqlx::query!("UPDATE login_code SET code_hmac = ? WHERE id = ?", mac, id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let sent = state
        .mailer
        .send(Email {
            to: address,
            subject: format!("{code} is your fukurō sign-in code"),
            body: format!(
                "Your fukurō sign-in code is:\n\n    {code}\n\nIt expires in 10 minutes. \
                 If you didn't ask for it, you can ignore this email.\n"
            ),
        })
        .await;
    if let Err(err) = sent {
        // Don't reveal this to the requester (it would confirm the address is
        // invited); admins see it in the logs.
        tracing::error!(err = format!("{err:#}"), user_id, "sending sign-in code failed");
    }
    Ok(answer)
}

#[derive(Deserialize)]
pub struct VerifyRequest {
    email: String,
    code: String,
}

pub async fn verify(
    State(state): State<AppState>,
    auth: AuthSession,
    headers: HeaderMap,
    Json(req): Json<VerifyRequest>,
) -> Result<Response, AppError> {
    if !state.email_verify_limit.allow(&client_ip(&headers)) {
        return Ok(too_many());
    }
    let rejected = (StatusCode::UNAUTHORIZED, Json(json!({ "error": "That code didn’t work. Check it, or request a new one." })))
        .into_response();

    let email = req.email.trim().to_lowercase();
    let code: String = req.code.chars().filter(char::is_ascii_digit).collect();
    // The user's newest code that's unused and unexpired.
    let row = sqlx::query!(
        r#"SELECT c.id AS "id!", c.code_hmac, c.attempts FROM login_code c JOIN app_user u ON u.id = c.user_id
           WHERE lower(u.email) = ? AND u.deactivated_at IS NULL
             AND c.used_at IS NULL AND c.expires_at > unixepoch()
           ORDER BY c.id DESC LIMIT 1"#,
        email,
    )
    .fetch_optional(&state.db)
    .await?;
    let Some(row) = row else {
        return Ok(rejected);
    };
    let (id, stored, attempts) = (row.id, row.code_hmac, row.attempts);
    if attempts >= MAX_GUESSES_PER_CODE {
        return Ok(rejected);
    }
    sqlx::query!("UPDATE login_code SET attempts = attempts + 1 WHERE id = ?", id).execute(&state.db).await?;
    if code.len() != 6 || !state.keys.code_matches(id, &code, &stored) {
        return Ok(rejected);
    }
    // Spend the code (only if nobody else spent it a moment ago).
    let spent = sqlx::query!("UPDATE login_code SET used_at = unixepoch() WHERE id = ? AND used_at IS NULL", id)
        .execute(&state.db)
        .await?;
    if spent.rows_affected() != 1 {
        return Ok(rejected);
    }
    match sign_in_verified(&auth, &state.db, email, None).await? {
        Some(user) => Ok(Json(user).into_response()),
        None => Ok(rejected),
    }
}

fn too_many() -> Response {
    (StatusCode::TOO_MANY_REQUESTS, Json(json!({ "error": "Too many attempts. Please wait a few minutes." }))).into_response()
}

// ---------------------------------------------------------------------------
// Admin: outgoing email
// ---------------------------------------------------------------------------

/// GET /api/admin/email — is sending set up, and from which address?
pub async fn admin_status(State(state): State<AppState>, auth: AuthSession) -> Result<Response, AppError> {
    if let Err(denied) = require_admin(&auth).await {
        return Ok(denied);
    }
    let body = match state.gmail() {
        Some(gmail) => json!({ "backend": "gmail", "sender": gmail.sender().await? }),
        None => json!({ "backend": "log", "sender": null }),
    };
    Ok(Json(body).into_response())
}

/// POST /api/admin/gmail/disconnect — stop sending from the connected Gmail
/// account and revoke the app's permission at Google.
pub async fn admin_disconnect_gmail(
    State(state): State<AppState>,
    auth: AuthSession,
    session: tower_sessions::Session,
) -> Result<Response, AppError> {
    let admin = match crate::passkeys::require_stepped_up_admin(&auth, &session, &state.db).await {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let Some(gmail) = state.gmail() else {
        return Ok((StatusCode::CONFLICT, Json(json!({ "error": "email isn’t sent through Gmail here" }))).into_response());
    };
    let Some((sender, refresh_token)) = gmail.disconnect().await? else {
        return Ok(Json(json!({ "status": "not-connected" })).into_response());
    };
    gmail.revoke(&refresh_token).await;
    audit(&state.db, Some(admin.id), "email.disconnect_gmail", Some(&sender)).await?;
    tracing::info!(user_id = admin.id, "Gmail disconnected");
    Ok(Json(json!({ "status": "disconnected" })).into_response())
}

/// POST /api/admin/email/test — send a test message to the admin.
pub async fn admin_test(State(state): State<AppState>, auth: AuthSession) -> Result<Response, AppError> {
    let admin = match require_admin(&auth).await {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let result = state
        .mailer
        .send(Email {
            to: admin.email.clone(),
            subject: "fukurō test email 🦉".into(),
            body: "If you can read this, fukurō can send email (sign-in codes, invitations, alerts).\n".into(),
        })
        .await;
    audit(&state.db, Some(admin.id), "email.test", Some(&admin.email)).await?;
    Ok(match result {
        Ok(()) => Json(json!({ "status": "sent", "to": admin.email })).into_response(),
        Err(err) => {
            tracing::error!(err = format!("{err:#}"), "test email failed");
            (StatusCode::BAD_GATEWAY, Json(json!({ "error": format!("{err:#}") }))).into_response()
        }
    })
}

#[derive(Deserialize)]
pub struct OutboxQuery {
    to: Option<String>,
}

/// GET /api/dev/outbox[?to=…] — the last email the log backend "sent" (to
/// that address). Only exists with DEV_LOGIN=1 (never in production); lets
/// browser tests read codes.
pub async fn dev_outbox(State(state): State<AppState>, Query(q): Query<OutboxQuery>) -> Response {
    match state.mailer.last_sent_to(q.to.as_deref()) {
        Some(e) => Json(json!({ "to": e.to, "subject": e.subject, "body": e.body })).into_response(),
        None => (StatusCode::NOT_FOUND, Json(json!({ "error": "no email sent yet" }))).into_response(),
    }
}
