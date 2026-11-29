//! Admin: managing who can use fukurō.
//!
//!   GET  /api/admin/users                      list (admin)
//!   POST /api/admin/users                      invite {email, role, send_email} (admin + step-up)
//!   POST /api/admin/users/{id}/role            change role {role}             (admin + step-up)
//!   POST /api/admin/users/{id}/deactivate      remove access                  (admin + step-up)
//!   POST /api/admin/users/{id}/reactivate      restore access                 (admin + step-up)
//!
//! Safety rails: nobody can deactivate themselves, and the last active admin
//! can't be demoted or deactivated — so the site can't be left without one.
//! Every change goes to the audit log.

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqlitePool;
use tower_sessions::Session;

use crate::{
    auth::{AppError, AuthSession, audit, require_admin},
    email::Email,
    passkeys::require_stepped_up_admin,
    routes::AppState,
};

#[derive(Serialize)]
pub struct UserRow {
    id: i64,
    email: String,
    name: Option<String>,
    role: String,
    created_at: String,
    first_signed_in_at: Option<String>,
    last_active_at: Option<String>,
    deactivated_at: Option<String>,
    invited_by: Option<String>,
}

/// GET /api/admin/users — everyone, most recently active first (never-active
/// invitees after them, newest invite first).
pub async fn list(State(state): State<AppState>, auth: AuthSession) -> Result<Response, AppError> {
    if let Err(denied) = require_admin(&auth).await {
        return Ok(denied);
    }
    let users = sqlx::query_as!(
        UserRow,
        r#"SELECT u.id AS "id!", u.email, u.name, u.role, u.created_at, u.first_signed_in_at,
                  u.last_active_at, u.deactivated_at, i.email AS "invited_by?"
           FROM app_user u LEFT JOIN app_user i ON i.id = u.invited_by_user_id
           ORDER BY u.deactivated_at IS NOT NULL, u.last_active_at IS NULL,
                    u.last_active_at DESC, u.created_at DESC"#
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!({ "users": users })).into_response())
}

#[derive(Deserialize)]
pub struct InviteRequest {
    email: String,
    role: String,
    #[serde(default)]
    send_email: bool,
}

/// POST /api/admin/users — invite someone (optionally emailing them).
pub async fn invite(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Json(req): Json<InviteRequest>,
) -> Result<Response, AppError> {
    let admin = match require_stepped_up_admin(&auth, &session, &state.db).await {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let email = req.email.trim().to_lowercase();
    if !looks_like_email(&email) {
        return Ok(error(StatusCode::BAD_REQUEST, "That doesn’t look like an email address."));
    }
    if !valid_role(&req.role) {
        return Ok(error(StatusCode::BAD_REQUEST, "Role must be admin or viewer."));
    }
    let existing = sqlx::query!(
        r#"SELECT id AS "id!", deactivated_at FROM app_user WHERE lower(email) = ?"#,
        email
    )
    .fetch_optional(&state.db)
    .await?;
    if let Some(existing) = existing {
        let message = if existing.deactivated_at.is_some() {
            "That person was invited before and is deactivated — reactivate them instead."
        } else {
            "That person is already invited."
        };
        return Ok(error(StatusCode::CONFLICT, message));
    }
    let id = sqlx::query_scalar!(
        r#"INSERT INTO app_user (email, role, invited_by_user_id) VALUES (?, ?, ?) RETURNING id AS "id!""#,
        email,
        req.role,
        admin.id,
    )
    .fetch_one(&state.db)
    .await?;
    audit(&state.db, Some(admin.id), &format!("user.invite.{}", req.role), Some(&email)).await?;

    let mut emailed = false;
    if req.send_email {
        let inviter = admin.name.as_deref().unwrap_or(&admin.email);
        let sent = state
            .mailer
            .send(Email {
                to: email.clone(),
                subject: format!("{inviter} invited you to fukurō 🦉"),
                body: format!(
                    "{inviter} invited you to fukurō, a private website for watching a backyard \
                     nest-box camera.\n\nTo sign in, go to {url} and either:\n\n  \
                     • choose “Sign in with Google” with this email address ({email}), or\n  \
                     • enter this email address to get a sign-in code.\n",
                    url = state.public_url,
                ),
            })
            .await;
        match sent {
            Ok(()) => emailed = true,
            Err(err) => tracing::error!(err = format!("{err:#}"), "invitation email failed"),
        }
    }
    Ok((StatusCode::CREATED, Json(json!({ "id": id, "emailed": emailed }))).into_response())
}

#[derive(Deserialize)]
pub struct RoleRequest {
    role: String,
}

/// POST /api/admin/users/{id}/role
pub async fn set_role(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Path(id): Path<i64>,
    Json(req): Json<RoleRequest>,
) -> Result<Response, AppError> {
    let admin = match require_stepped_up_admin(&auth, &session, &state.db).await {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    if !valid_role(&req.role) {
        return Ok(error(StatusCode::BAD_REQUEST, "Role must be admin or viewer."));
    }
    let Some(target) = target(&state.db, id).await? else {
        return Ok(error(StatusCode::NOT_FOUND, "No such user."));
    };
    if target.role == "admin" && req.role != "admin" && is_last_active_admin(&state.db, &target).await? {
        return Ok(error(StatusCode::CONFLICT, "This is the last admin; make someone else an admin first."));
    }
    sqlx::query!("UPDATE app_user SET role = ? WHERE id = ?", req.role, id).execute(&state.db).await?;
    audit(&state.db, Some(admin.id), &format!("user.role.{}", req.role), Some(&target.email)).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// POST /api/admin/users/{id}/deactivate — access ends on their next click
/// (sessions are checked on every request).
pub async fn deactivate(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let admin = match require_stepped_up_admin(&auth, &session, &state.db).await {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let Some(target) = target(&state.db, id).await? else {
        return Ok(error(StatusCode::NOT_FOUND, "No such user."));
    };
    if target.id == admin.id {
        return Ok(error(StatusCode::CONFLICT, "You can’t deactivate yourself."));
    }
    if target.role == "admin" && is_last_active_admin(&state.db, &target).await? {
        return Ok(error(StatusCode::CONFLICT, "This is the last admin; make someone else an admin first."));
    }
    sqlx::query!(
        "UPDATE app_user SET deactivated_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
         WHERE id = ? AND deactivated_at IS NULL",
        id
    )
    .execute(&state.db)
    .await?;
    // Outstanding sign-in codes die with the access.
    sqlx::query!("DELETE FROM login_code WHERE user_id = ?", id).execute(&state.db).await?;
    audit(&state.db, Some(admin.id), "user.deactivate", Some(&target.email)).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// POST /api/admin/users/{id}/reactivate
pub async fn reactivate(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let admin = match require_stepped_up_admin(&auth, &session, &state.db).await {
        Ok(admin) => admin,
        Err(denied) => return Ok(denied),
    };
    let Some(target) = target(&state.db, id).await? else {
        return Ok(error(StatusCode::NOT_FOUND, "No such user."));
    };
    sqlx::query!("UPDATE app_user SET deactivated_at = NULL WHERE id = ?", id).execute(&state.db).await?;
    audit(&state.db, Some(admin.id), "user.reactivate", Some(&target.email)).await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

// ---------------------------------------------------------------------------

struct Target {
    id: i64,
    email: String,
    role: String,
    deactivated_at: Option<String>,
}

async fn target(db: &SqlitePool, id: i64) -> sqlx::Result<Option<Target>> {
    sqlx::query_as!(
        Target,
        r#"SELECT id AS "id!", email, role, deactivated_at FROM app_user WHERE id = ?"#,
        id
    )
    .fetch_optional(db)
    .await
}

/// Is `target` an active admin with no other active admin besides them?
async fn is_last_active_admin(db: &SqlitePool, target: &Target) -> sqlx::Result<bool> {
    if target.deactivated_at.is_some() {
        return Ok(false);
    }
    let others = sqlx::query_scalar!(
        "SELECT count(*) FROM app_user WHERE role = 'admin' AND deactivated_at IS NULL AND id != ?",
        target.id
    )
    .fetch_one(db)
    .await?;
    Ok(others == 0)
}

fn valid_role(role: &str) -> bool {
    matches!(role, "admin" | "viewer")
}

fn looks_like_email(email: &str) -> bool {
    let Some((local, domain)) = email.split_once('@') else { return false };
    !local.is_empty() && domain.contains('.') && !email.contains(char::is_whitespace) && email.len() <= 254
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}
