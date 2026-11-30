//! Sign-in: invite-only accounts, "Sign in with Google", sessions, and the
//! guard against cross-site requests.
//!
//! How a Google sign-in works (OpenID Connect "authorization code" flow):
//!  1. GET /api/auth/google/start — we make a random `state` (anti-forgery),
//!     `nonce` (ties Google's answer to this attempt) and PKCE verifier (proves
//!     the code is redeemed by whoever started the flow), keep them in the
//!     session, and redirect the browser to Google.
//!  2. Google asks the person to choose an account, then redirects back to
//!     GET /api/auth/google/callback?code=…&state=….
//!  3. We check `state`, trade the code (plus the PKCE verifier) for an ID
//!     token directly with Google, verify the token's signature and nonce, and
//!     read the verified email address.
//!  4. If that email belongs to an active, invited user, we log them in
//!     (axum-login gives the session a fresh ID); otherwise they see
//!     "not invited".

use anyhow::{Context, anyhow};
use axum::{
    Json,
    extract::{Query, Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Redirect, Response},
};
use axum_login::{AuthUser, AuthnBackend, UserId};
use openidconnect::{
    AuthorizationCode, ClientId, ClientSecret, CsrfToken, EndpointMaybeSet, EndpointNotSet,
    EndpointSet, IssuerUrl, Nonce, OAuth2TokenResponse, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, Scope,
    TokenResponse,
    core::{CoreAuthenticationFlow, CoreClient, CoreProviderMetadata},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqlitePool;
use tokio::sync::OnceCell;
use tower_sessions::Session;

use crate::{config::GoogleConfig, routes::AppState};

// ---------------------------------------------------------------------------
// Users and the axum-login backend
// ---------------------------------------------------------------------------

/// A signed-in user, as loaded from `app_user`.
#[derive(Clone, Debug, Serialize)]
pub struct User {
    pub id: i64,
    pub email: String,
    pub name: Option<String>,
    pub role: String,
    /// Changing this invalidates existing sessions (axum-login compares it on
    /// every request). It covers email and role, so a demoted admin is signed
    /// out everywhere.
    #[serde(skip)]
    auth_hash: Vec<u8>,
}

/// The columns we load for a user (checked against the schema at compile
/// time by `query_as!`).
struct UserRow {
    id: i64,
    email: String,
    name: Option<String>,
    role: String,
}

impl From<UserRow> for User {
    fn from(UserRow { id, email, name, role }: UserRow) -> Self {
        let auth_hash = format!("{email}|{role}").into_bytes();
        Self { id, email, name, role, auth_hash }
    }
}

impl AuthUser for User {
    type Id = i64;
    fn id(&self) -> i64 {
        self.id
    }
    fn session_auth_hash(&self) -> &[u8] {
        &self.auth_hash
    }
}

/// What a sign-in method proves about a person: a verified email address.
pub struct Credentials {
    pub verified_email: String,
}

/// Tells axum-login how to find users. `get_user` runs on every request that
/// carries a session, so a deactivated user is signed out on their next click.
#[derive(Clone)]
pub struct Backend {
    db: SqlitePool,
}

impl Backend {
    pub fn new(db: SqlitePool) -> Self {
        Self { db }
    }
}

impl AuthnBackend for Backend {
    type User = User;
    type Credentials = Credentials;
    type Error = sqlx::Error;

    async fn authenticate(&self, creds: Credentials) -> Result<Option<User>, sqlx::Error> {
        let email = creds.verified_email.trim();
        sqlx::query_as!(
            UserRow,
            // `AS "id!"`: SQLite's query analysis can't prove the primary key is
            // non-NULL here; it always is.
            r#"SELECT id AS "id!", email, name, role FROM app_user
               WHERE lower(email) = lower(?) AND deactivated_at IS NULL"#,
            email,
        )
        .fetch_optional(&self.db)
        .await
        .map(|row| row.map(User::from))
    }

    async fn get_user(&self, id: &UserId<Self>) -> Result<Option<User>, sqlx::Error> {
        let user = sqlx::query_as!(
            UserRow,
            "SELECT id, email, name, role FROM app_user WHERE id = ? AND deactivated_at IS NULL",
            id,
        )
        .fetch_optional(&self.db)
        .await?
        .map(User::from);
        if user.is_some() {
            // Record activity, at most every 5 minutes per user.
            sqlx::query!(
                "UPDATE app_user SET last_active_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
                 WHERE id = ? AND (last_active_at IS NULL
                   OR last_active_at < strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-5 minutes'))",
                id,
            )
            .execute(&self.db)
            .await?;
        }
        Ok(user)
    }
}

pub type AuthSession = axum_login::AuthSession<Backend>;

// ---------------------------------------------------------------------------
// Google (OpenID Connect)
// ---------------------------------------------------------------------------

/// The openidconnect client type after discovery + setting a redirect URL.
/// (The type parameters record, at compile time, which Google endpoints are
/// known: authorization yes; token and user-info "maybe", from discovery.)
type GoogleClient =
    CoreClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointMaybeSet, EndpointMaybeSet>;

pub struct Google {
    client_id: String,
    client_secret: String,
    redirect_url: RedirectUrl,
    http: openidconnect::reqwest::Client,
    /// Google's configuration (endpoints, signing keys), fetched on first use
    /// and cached, so a Google hiccup at boot doesn't stop the app starting.
    client: OnceCell<GoogleClient>,
}

impl Google {
    pub fn new(config: &GoogleConfig, public_url: &str) -> anyhow::Result<Self> {
        let http = openidconnect::reqwest::ClientBuilder::new()
            // Never follow redirects when talking to Google (avoids SSRF tricks).
            .redirect(openidconnect::reqwest::redirect::Policy::none())
            .build()
            .context("building HTTP client")?;
        Ok(Self {
            client_id: config.client_id.clone(),
            client_secret: config.client_secret.clone(),
            redirect_url: RedirectUrl::new(format!("{public_url}/api/auth/google/callback"))?,
            http,
            client: OnceCell::new(),
        })
    }

    async fn client(&self) -> anyhow::Result<&GoogleClient> {
        self.client
            .get_or_try_init(|| async {
                let issuer = IssuerUrl::new("https://accounts.google.com".into())?;
                let metadata = CoreProviderMetadata::discover_async(issuer, &self.http)
                    .await
                    .context("fetching Google's OpenID configuration")?;
                Ok::<_, anyhow::Error>(
                    CoreClient::from_provider_metadata(
                        metadata,
                        ClientId::new(self.client_id.clone()),
                        Some(ClientSecret::new(self.client_secret.clone())),
                    )
                    .set_redirect_uri(self.redirect_url.clone()),
                )
            })
            .await
    }
}

/// Why we sent someone to Google.
#[derive(Serialize, Deserialize, PartialEq)]
enum Purpose {
    SignIn,
    /// An admin authorizing the app to send email from their Gmail account.
    ConnectGmail { admin_user_id: i64 },
}

/// Kept in the session between "start" and "callback".
#[derive(Serialize, Deserialize)]
struct PendingGoogle {
    purpose: Purpose,
    state: String,
    nonce: String,
    pkce_verifier: String,
}
const PENDING_GOOGLE: &str = "pending_google";

/// Build the Google URL for `purpose`, remember the one-time values, redirect.
async fn begin_google(google: &Google, session: &Session, purpose: Purpose) -> Result<Response, AppError> {
    let client = google.client().await?;
    let (pkce_challenge, pkce_verifier) = PkceCodeChallenge::new_random_sha256();
    let mut request = client
        .authorize_url(CoreAuthenticationFlow::AuthorizationCode, CsrfToken::new_random, Nonce::new_random)
        .add_scope(Scope::new("email".into()))
        .set_pkce_challenge(pkce_challenge);
    request = match purpose {
        // Always show the account chooser, so people with several Google
        // accounts can pick the invited one.
        Purpose::SignIn => request.add_scope(Scope::new("profile".into())).add_extra_param("prompt", "select_account"),
        // Send-only Gmail access, kept usable while the admin is away
        // ("offline" → a refresh token; "consent" → Google issues a new one).
        Purpose::ConnectGmail { .. } => request
            .add_scope(Scope::new("https://www.googleapis.com/auth/gmail.send".into()))
            .add_extra_param("access_type", "offline")
            .add_extra_param("prompt", "consent select_account"),
    };
    let (url, csrf_state, nonce) = request.url();
    session
        .insert(
            PENDING_GOOGLE,
            PendingGoogle {
                purpose,
                state: csrf_state.secret().clone(),
                nonce: nonce.secret().clone(),
                pkce_verifier: pkce_verifier.secret().clone(),
            },
        )
        .await?;
    Ok(Redirect::to(url.as_str()).into_response())
}

/// GET /api/auth/google/start — redirect to Google's account chooser.
pub async fn google_start(State(state): State<AppState>, session: Session) -> Result<Response, AppError> {
    let Some(google) = &state.google else {
        return Ok(not_found());
    };
    begin_google(google, &session, Purpose::SignIn).await
}

/// GET /api/admin/gmail/connect — an admin grants send-only Gmail access.
/// A browser navigation, so a missing step-up sends them home to do it.
pub async fn gmail_connect(State(state): State<AppState>, auth: AuthSession, session: Session) -> Result<Response, AppError> {
    let admin = match crate::passkeys::stepped_up_admin(&auth, &session, &state.db).await {
        Ok(admin) => admin,
        Err(Ok(_)) => return Ok(Redirect::to("/admin/security?step_up=required").into_response()),
        Err(Err(denied)) => return Ok(denied),
    };
    let Some(google) = &state.google else {
        return Ok(not_found());
    };
    begin_google(google, &session, Purpose::ConnectGmail { admin_user_id: admin.id }).await
}

#[derive(Deserialize)]
pub struct GoogleCallback {
    code: Option<String>,
    state: Option<String>,
}

/// GET /api/auth/google/callback — Google sends the browser back here.
pub async fn google_callback(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Query(query): Query<GoogleCallback>,
) -> Result<Response, AppError> {
    let Some(google) = &state.google else {
        return Ok(not_found());
    };
    // One use only: remove the pending attempt whatever happens next.
    let pending: Option<PendingGoogle> = session.remove(PENDING_GOOGLE).await?;
    let (Some(pending), Some(code), Some(returned_state)) = (pending, query.code, query.state) else {
        // Cancelled at Google, or an old/duplicate callback.
        return Ok(Redirect::to("/?signin=cancelled").into_response());
    };
    if returned_state != pending.state {
        tracing::warn!("Google sign-in: state mismatch");
        return Ok(Redirect::to("/?signin=failed").into_response());
    }

    let client = google.client().await?;
    let token = client
        .exchange_code(AuthorizationCode::new(code))?
        .set_pkce_verifier(PkceCodeVerifier::new(pending.pkce_verifier))
        .request_async(&google.http)
        .await
        .context("exchanging the authorization code with Google")?;
    let id_token = token.id_token().ok_or_else(|| anyhow!("Google returned no ID token"))?;
    let claims = id_token
        .claims(&client.id_token_verifier(), &Nonce::new(pending.nonce))
        .context("verifying Google's ID token")?;

    let Some(email) = claims.email().filter(|_| claims.email_verified() == Some(true)) else {
        return Ok(Redirect::to("/?signin=unverified-email").into_response());
    };

    match pending.purpose {
        Purpose::SignIn => {
            let name = claims.name().and_then(|n| n.get(None)).map(|n| n.to_string());
            sign_in(&auth, &state.db, email.to_string(), name).await
        }
        Purpose::ConnectGmail { admin_user_id } => {
            // Still the same admin who started this?
            match auth.user().await {
                Some(user) if user.id == admin_user_id && user.role == "admin" => {}
                _ => return Ok(Redirect::to("/admin/email?gmail=failed").into_response()),
            }
            let (Some(refresh_token), Some(gmail)) = (token.refresh_token(), state.gmail()) else {
                return Ok(Redirect::to("/admin/email?gmail=failed").into_response());
            };
            gmail.connect(email.as_str(), refresh_token.secret(), admin_user_id).await?;
            audit(&state.db, Some(admin_user_id), "email.connect_gmail", Some(email.as_str())).await?;
            tracing::info!(user_id = admin_user_id, "Gmail connected for sending");
            Ok(Redirect::to("/admin/email?gmail=connected").into_response())
        }
    }
}

/// GET /api/auth/dev-login?email=… — development and test builds only (the
/// route isn't even registered unless DEV_LOGIN=1, which production refuses).
#[derive(Deserialize)]
pub struct DevLogin {
    email: String,
    /// `step_up=1`: also mark the session as passkey-checked (tests can't
    /// perform a real passkey ceremony everywhere).
    #[serde(default)]
    step_up: Option<u8>,
}

pub async fn dev_login(
    State(state): State<AppState>,
    auth: AuthSession,
    session: Session,
    Query(query): Query<DevLogin>,
) -> Result<Response, AppError> {
    let response = sign_in(&auth, &state.db, query.email, None).await?;
    if query.step_up == Some(1) {
        if let Some(user) = auth.user().await {
            crate::passkeys::grant_step_up(&session, user.id).await?;
        }
    }
    Ok(response)
}

/// Sign in by redirect (Google, dev-login): home if invited, else "not invited".
async fn sign_in(auth: &AuthSession, db: &SqlitePool, email: String, name: Option<String>) -> Result<Response, AppError> {
    Ok(match sign_in_verified(auth, db, email, name).await? {
        Some(_) => Redirect::to("/").into_response(),
        None => Redirect::to("/not-invited").into_response(),
    })
}

/// Shared by every sign-in method once an email address is verified: log in
/// the matching active user, if there is one.
pub async fn sign_in_verified(
    auth: &AuthSession,
    db: &SqlitePool,
    email: String,
    name: Option<String>,
) -> Result<Option<User>, AppError> {
    let Some(user) = auth.authenticate(Credentials { verified_email: email }).await? else {
        tracing::info!("sign-in refused: email not invited (or deactivated)");
        return Ok(None);
    };
    auth.login(&user).await?;
    sqlx::query!(
        "UPDATE app_user SET
           first_signed_in_at = COALESCE(first_signed_in_at, strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
           last_active_at     = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
           name               = COALESCE(name, ?)
         WHERE id = ?",
        name,
        user.id,
    )
    .execute(db)
    .await?;
    tracing::info!(user_id = user.id, "signed in");
    Ok(Some(user))
}

/// The signed-in admin, or the response to send instead (401/403).
pub async fn require_admin(auth: &AuthSession) -> Result<User, Response> {
    match auth.user().await {
        Some(user) if user.role == "admin" => Ok(user),
        Some(_) => Err((StatusCode::FORBIDDEN, Json(json!({ "error": "admins only" }))).into_response()),
        None => Err((StatusCode::UNAUTHORIZED, Json(json!({ "error": "not signed in" }))).into_response()),
    }
}

pub async fn audit(db: &SqlitePool, actor: Option<i64>, action: &str, target: Option<&str>) -> sqlx::Result<()> {
    sqlx::query!("INSERT INTO audit_log (actor_user_id, action, target) VALUES (?, ?, ?)", actor, action, target)
        .execute(db)
        .await?;
    Ok(())
}

/// POST /api/auth/logout
pub async fn logout(auth: AuthSession) -> Result<StatusCode, AppError> {
    auth.logout().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct ProfileUpdate {
    name: Option<String>,
}

/// POST /api/me {name} — change my display name (blank clears it).
pub async fn update_me(State(state): State<AppState>, auth: AuthSession, Json(req): Json<ProfileUpdate>) -> Result<Response, AppError> {
    let Some(user) = auth.user().await else {
        return Ok((StatusCode::UNAUTHORIZED, Json(json!({ "error": "not signed in" }))).into_response());
    };
    let name = req.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
    if name.is_some_and(|n| n.chars().count() > 80 || n.chars().any(char::is_control)) {
        return Ok((StatusCode::BAD_REQUEST, Json(json!({ "error": "Names can be up to 80 characters." }))).into_response());
    }
    sqlx::query!("UPDATE app_user SET name = ? WHERE id = ?", name, user.id).execute(&state.db).await?;
    Ok(Json(json!({ "name": name })).into_response())
}

/// GET /api/me — who is signed in (401 if nobody).
pub async fn me(auth: AuthSession) -> Response {
    match auth.user().await {
        Some(user) => Json(user).into_response(),
        None => (StatusCode::UNAUTHORIZED, Json(json!({ "error": "not signed in" }))).into_response(),
    }
}

// ---------------------------------------------------------------------------
// Cross-site request forgery (CSRF) guard
// ---------------------------------------------------------------------------

/// Requests that change something (anything but GET/HEAD/OPTIONS) must come
/// from our own pages. Browsers send an `Origin` header on such requests that
/// a malicious site can't fake; we require it to be ours. (Session cookies are
/// also SameSite=Lax, a second layer.)
pub async fn require_same_origin(State(state): State<AppState>, req: Request, next: Next) -> Response {
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        return next.run(req).await;
    }
    // The device API authenticates with a bearer token, never cookies, so a
    // malicious site can't ride on a browser's session there.
    let path = req.extensions().get::<axum::extract::OriginalUri>().map_or(req.uri().path(), |u| u.0.path());
    if path.starts_with("/api/device/") {
        return next.run(req).await;
    }
    let headers = req.headers();
    let allowed = match headers.get(header::ORIGIN) {
        Some(origin) => state.allowed_origins.iter().any(|o| origin == o),
        // Older browsers may omit Origin on same-origin requests but send this.
        None => headers.get("sec-fetch-site").is_some_and(|v| v == "same-origin"),
    };
    if allowed {
        next.run(req).await
    } else {
        (StatusCode::FORBIDDEN, Json(json!({ "error": "cross-site request refused" }))).into_response()
    }
}

pub fn allowed_origins(public_url: &str, production: bool) -> Vec<HeaderValue> {
    let mut origins = vec![public_url.to_owned()];
    if !production {
        // The Vite dev server (npm run dev) proxies API calls from :5173.
        origins.push("http://localhost:5173".into());
    }
    origins.into_iter().filter_map(|o| HeaderValue::from_str(&o).ok()).collect()
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

/// Any unexpected failure: logged in full, reported to the browser as a bare
/// 500 (no internals leaked).
pub struct AppError(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for AppError {
    fn from(err: E) -> Self {
        Self(err.into())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        tracing::error!(err = format!("{:#}", self.0), "request failed");
        (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "internal error" }))).into_response()
    }
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, Json(json!({ "error": "not found" }))).into_response()
}
