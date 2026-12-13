//! HTTP routes and the middleware around them.
//!
//! Layout:
//!   /healthz              liveness + database check (for Fly.io and monitoring)
//!   /api/me               who is signed in
//!   /api/auth/...         sign-in (Google, emailed code), sign-out, dev-only shortcut
//!   /api/admin/...        admin-only: outgoing email setup
//!   everything else: the built Svelte app; unknown paths get index.html so
//!                    the front end's own router can handle them.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderName, HeaderValue, StatusCode, header},
    middleware,
    routing::{get, post},
};
use axum_login::AuthManagerLayerBuilder;
use serde_json::json;
use sqlx::SqlitePool;
use tower_http::{
    compression::CompressionLayer,
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeaderLayer,
    trace::TraceLayer,
};
use tower_sessions::{Expiry, SessionManagerLayer, cookie::SameSite, cookie::time::Duration};

use crate::{
    admin_users, alert_settings, device_api, media, visits,
    auth::{self, Backend, Google},
    config::{Config, EmailBackend},
    crypto::Keys,
    email::{Gmail, Mailer},
    email_login, passkeys,
    rate_limit::RateLimiter,
    session_store::SqliteSessionStore,
    storage::Storage,
};

/// Shared state handed to every request handler. Cloning is cheap (the pool
/// and `Arc` are reference-counted handles).
#[derive(Clone)]
pub struct AppState {
    pub db: SqlitePool,
    pub google: Option<Arc<Google>>,
    pub allowed_origins: Arc<Vec<HeaderValue>>,
    pub dev_login: bool,
    pub keys: Keys,
    pub mailer: Mailer,
    pub email_start_limit: Arc<RateLimiter>,
    pub email_verify_limit: Arc<RateLimiter>,
    /// Passkey (WebAuthn) settings: which site passkeys belong to.
    pub webauthn: Arc<webauthn_rs::Webauthn>,
    /// The site's public address, for links in emails.
    pub public_url: Arc<str>,
    /// The media bucket, if configured.
    pub storage: Option<Storage>,
    /// Web Push (phone/browser notifications).
    pub push: crate::push::Push,
    /// Current weather at cameras' locations (cached).
    pub weather: crate::conditions::Weather,
    /// Live view: who's watching, and the latest chunks (in memory).
    pub live: crate::live::LiveHub,
    /// Where the built web app is (share pages are served with preview tags).
    pub web_dir: Arc<str>,
}

impl AppState {
    pub fn new(db: SqlitePool, config: &Config) -> anyhow::Result<Self> {
        let google = match &config.google {
            Some(g) => Some(Arc::new(Google::new(g, &config.public_url)?)),
            None => None,
        };
        let mailer = match (config.email_backend, &config.google) {
            (EmailBackend::Gmail, Some(g)) => Mailer::Gmail(Arc::new(Gmail::new(
                db.clone(),
                config.keys.clone(),
                g.client_id.clone(),
                g.client_secret.clone(),
            )?)),
            _ => Mailer::log(),
        };
        let fifteen_minutes = std::time::Duration::from_secs(15 * 60);
        Ok(Self {
            db,
            google,
            allowed_origins: Arc::new(auth::allowed_origins(&config.public_url, config.production)),
            dev_login: config.dev_login,
            keys: config.keys.clone(),
            mailer,
            email_start_limit: Arc::new(RateLimiter::new(10, fifteen_minutes)),
            email_verify_limit: Arc::new(RateLimiter::new(30, fifteen_minutes)),
            webauthn: Arc::new(build_webauthn(config)?),
            public_url: config.public_url.as_str().into(),
            storage: config.storage.clone(),
            push: crate::push::Push::new(config.vapid_private_key.as_deref(), &config.public_url)?,
            weather: crate::conditions::Weather::new(&config.weather_url)?,
            live: crate::live::LiveHub::default(),
            web_dir: config.web_dir.as_str().into(),
        })
    }

    /// The Gmail sender, when email goes through Gmail.
    pub fn gmail(&self) -> Option<&Arc<Gmail>> {
        match &self.mailer {
            Mailer::Gmail(g) => Some(g),
            Mailer::Log(_) => None,
        }
    }
}

/// Passkeys are bound to the site's domain (the "relying party"), so a
/// passkey made for fukurou.fly.dev only ever works there — phishing sites
/// can't use it.
fn build_webauthn(config: &Config) -> anyhow::Result<webauthn_rs::Webauthn> {
    let origin = webauthn_rs::prelude::Url::parse(&config.public_url)?;
    let rp_id = origin.host_str().ok_or_else(|| anyhow::anyhow!("PUBLIC_URL has no host"))?.to_owned();
    Ok(webauthn_rs::WebauthnBuilder::new(&rp_id, &origin)?
        .rp_name("fukurou")
        // Locally the Vite dev server runs on another port of localhost.
        .allow_any_port(!config.production)
        .build()?)
}

pub fn router(state: AppState, config: &Config) -> Router {
    // Sessions: the browser gets only a random ID in an HttpOnly cookie
    // (invisible to page scripts), Secure (HTTPS-only) in production, and
    // SameSite=Lax (not sent on cross-site form posts). Idle sessions expire
    // after 30 days.
    let sessions = SessionManagerLayer::new(SqliteSessionStore::new(state.db.clone()))
        .with_name("fukurou_session")
        .with_secure(config.production)
        .with_http_only(true)
        .with_same_site(SameSite::Lax)
        .with_expiry(Expiry::OnInactivity(Duration::days(30)));
    let auth_layer = AuthManagerLayerBuilder::new(Backend::new(state.db.clone()), sessions).build();

    let mut api = Router::new()
        .route("/me", get(auth::me).post(auth::update_me))
        .route("/visits", get(visits::list))
        .route("/visits/times", get(visits::times))
        .route("/cameras", get(crate::health::list))
        .route("/cameras/{id}/about", get(crate::about::get))
        .route("/admin/cameras/{id}/about", post(crate::about::save))
        .route("/admin/cameras/{id}/name", post(crate::about::rename))
        .route("/cameras/{id}/conditions", get(crate::conditions::get))
        .route("/cameras/{id}/live/watch", post(crate::live::watch))
        .route("/cameras/{id}/live/index.m3u8", get(crate::live::playlist))
        .route("/cameras/{id}/live/{file}", get(crate::live::segment))
        .route("/device/live", get(crate::live::device_wait))
        .route(
            "/device/live/segment",
            post(crate::live::device_segment)
                .layer(axum::extract::DefaultBodyLimit::max(crate::live::MAX_SEGMENT_BYTES)),
        )
        .route(
            "/admin/cameras/{id}/location",
            get(crate::conditions::get_location).post(crate::conditions::set_location),
        )
        .route(
            "/admin/cameras/{id}/photos",
            post(crate::about::upload_photo)
                .layer(axum::extract::DefaultBodyLimit::max(crate::about::MAX_PHOTO_BYTES + 1024)),
        )
        .route("/admin/cameras/{id}/photos/{photo_id}/delete", post(crate::about::delete_photo))
        .route("/alerts", get(alert_settings::get).post(alert_settings::set))
        .route("/push/subscribe", post(alert_settings::subscribe))
        .route("/push/unsubscribe", post(alert_settings::unsubscribe))
        .route("/push/test", post(alert_settings::test))
        .route("/media/{id}/pin", post(media::pin))
        .route("/media/{id}/unpin", post(media::unpin))
        .route("/admin/visits/{id}/delete", post(media::delete_visit))
        .route("/media/{id}/share", post(crate::share::create))
        .route("/shares", get(crate::share::list_mine))
        .route("/shares/{id}/revoke", post(crate::share::revoke))
        .route("/admin/shares", get(crate::share::list_all))
        .route("/share/{token}", get(crate::share::open))
        .route("/admin/storage", get(media::storage_status).post(media::set_budget))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/google/start", get(auth::google_start))
        .route("/auth/google/callback", get(auth::google_callback))
        .route("/auth/email/start", post(email_login::start))
        .route("/auth/email/verify", post(email_login::verify))
        .route("/admin/email", get(email_login::admin_status))
        .route("/admin/email/test", post(email_login::admin_test))
        .route("/admin/gmail/connect", get(auth::gmail_connect))
        .route("/admin/gmail/disconnect", post(email_login::admin_disconnect_gmail))
        .route("/admin/passkeys", get(passkeys::list))
        .route("/admin/passkeys/{id}", axum::routing::delete(passkeys::delete))
        .route("/admin/passkeys/register/start", post(passkeys::register_start))
        .route("/admin/passkeys/register/finish", post(passkeys::register_finish))
        .route("/admin/step-up/start", post(passkeys::step_up_start))
        .route("/admin/step-up/finish", post(passkeys::step_up_finish))
        .route("/admin/users", get(admin_users::list).post(admin_users::invite))
        .route("/admin/users/{id}/role", post(admin_users::set_role))
        .route("/admin/users/{id}/deactivate", post(admin_users::deactivate))
        .route("/admin/users/{id}/reactivate", post(admin_users::reactivate))
        .route("/device/visits", post(device_api::upsert_visit))
        .route("/device/heartbeat", post(crate::health::heartbeat))
        .route("/device/uploads", post(device_api::upload_url))
        .route("/device/media", post(device_api::register_media));
    if state.dev_login {
        tracing::warn!("DEV_LOGIN is on: /api/auth/dev-login signs anyone in by email");
        api = api
            .route("/auth/dev-login", get(auth::dev_login))
            .route("/dev/outbox", get(email_login::dev_outbox));
    }
    let api = api
        .fallback(api_not_found)
        // Layers run outside-in from the last one added: sessions/auth first,
        // then the cross-site guard, then the handler.
        .layer(middleware::from_fn_with_state(state.clone(), auth::require_same_origin))
        .layer(auth_layer)
        // API answers are per-user; never let a browser or proxy cache them.
        .layer(SetResponseHeaderLayer::overriding(header::CACHE_CONTROL, HeaderValue::from_static("no-store")));

    let index = format!("{}/index.html", config.web_dir);
    let spa = ServeDir::new(&config.web_dir).fallback(ServeFile::new(index));

    let mut app = Router::new()
        .route("/healthz", get(healthz))
        // Share pages, with link-preview tags filled in (outside /api: public).
        .route("/s/{token}", get(crate::share::page))
        .route("/s/{token}/preview.jpg", get(crate::share::preview))
        .nest("/api", api)
        .fallback_service(spa)
        .with_state(state)
        .layer(CompressionLayer::new())
        .layer(TraceLayer::new_for_http());

    for (name, value) in security_headers() {
        app = app.layer(SetResponseHeaderLayer::if_not_present(name, value));
    }
    if config.production {
        // Tell browsers to only ever use HTTPS for this site (one year).
        app = app.layer(SetResponseHeaderLayer::if_not_present(
            header::STRICT_TRANSPORT_SECURITY,
            HeaderValue::from_static("max-age=31536000; includeSubDomains"),
        ));
    }
    app
}

/// Headers sent on every response. Script/style rules live in the page's own
/// CSP <meta> tag, which SvelteKit generates with hashes of its inline
/// scripts; this header adds what a <meta> tag can't express.
fn security_headers() -> [(HeaderName, HeaderValue); 4] {
    [
        (
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static("frame-ancestors 'none'; base-uri 'self'; object-src 'none'; form-action 'self'"),
        ),
        (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        (header::REFERRER_POLICY, HeaderValue::from_static("same-origin")),
        (
            HeaderName::from_static("permissions-policy"),
            // Geolocation only for fukurō's own pages (an admin can fill in a
            // camera's location from their device); nothing embedded gets it.
            HeaderValue::from_static("camera=(), microphone=(), geolocation=(self)"),
        ),
    ]
}

/// GET /healthz: 200 if the app and its database are up, 503 otherwise.
async fn healthz(State(state): State<AppState>) -> (StatusCode, Json<serde_json::Value>) {
    match sqlx::query!("SELECT 1 AS one").fetch_one(&state.db).await {
        Ok(_) => (StatusCode::OK, Json(json!({ "status": "ok" }))),
        Err(err) => {
            tracing::error!(%err, "health check: database unreachable");
            (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "status": "database unavailable" })))
        }
    }
}

/// Unknown /api/... paths get a JSON 404 rather than the Svelte app's page.
async fn api_not_found() -> (StatusCode, Json<serde_json::Value>) {
    (StatusCode::NOT_FOUND, Json(json!({ "error": "not found" })))
}

// Tests run with `cargo test`. Each `#[sqlx::test]` gets its own freshly
// created and migrated SQLite database, deleted afterwards.
#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{HeaderMap, Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt; // for `oneshot`: send one request to the router

    const ORIGIN: &str = "http://localhost:3000";

    fn test_config() -> Config {
        Config {
            database_url: String::new(),
            port: 3000,
            db_max_connections: 1,
            web_dir: "web/build".into(),
            production: false,
            public_url: ORIGIN.into(),
            google: None,
            dev_login: true,
            keys: Keys::random(),
            email_backend: EmailBackend::Log,
            storage: Some(Storage::fake()),
            vapid_private_key: None,
            // Nothing listens on port 9: weather is "unavailable" unless a
            // test supplies a stand-in.
            weather_url: "http://127.0.0.1:9".into(),
        }
    }

    fn app_with(db: SqlitePool, config: &Config) -> Router {
        router(AppState::new(db, config).unwrap(), config)
    }

    fn app(db: SqlitePool) -> Router {
        app_with(db, &test_config())
    }

    struct Res {
        status: StatusCode,
        headers: HeaderMap,
        body: String,
    }

    impl Res {
        /// The session cookie a response set, as a `Cookie:` header value.
        fn cookie(&self) -> String {
            let set = self.headers.get(header::SET_COOKIE).expect("no Set-Cookie").to_str().unwrap();
            set.split(';').next().unwrap().to_owned()
        }
    }

    async fn send(app: &Router, req: Request<Body>) -> Res {
        let res = app.clone().oneshot(req).await.unwrap();
        let (parts, body) = res.into_parts();
        let bytes = body.collect().await.unwrap().to_bytes();
        Res { status: parts.status, headers: parts.headers, body: String::from_utf8_lossy(&bytes).into_owned() }
    }

    async fn get(app: &Router, path: &str, cookie: Option<&str>) -> Res {
        let mut req = Request::get(path);
        if let Some(c) = cookie {
            req = req.header(header::COOKIE, c);
        }
        send(app, req.body(Body::empty()).unwrap()).await
    }

    async fn post(app: &Router, path: &str, cookie: Option<&str>, origin: Option<&str>) -> Res {
        let mut req = Request::post(path);
        if let Some(c) = cookie {
            req = req.header(header::COOKIE, c);
        }
        if let Some(o) = origin {
            req = req.header(header::ORIGIN, o);
        }
        send(app, req.body(Body::empty()).unwrap()).await
    }

    /// POST JSON from our own origin.
    async fn post_json(app: &Router, path: &str, body: serde_json::Value, cookie: Option<&str>) -> Res {
        let mut req = Request::post(path).header(header::ORIGIN, ORIGIN).header(header::CONTENT_TYPE, "application/json");
        if let Some(c) = cookie {
            req = req.header(header::COOKIE, c);
        }
        send(app, req.body(Body::from(body.to_string())).unwrap()).await
    }

    /// Invite a user and sign them in via the dev-login route; returns the cookie.
    async fn signed_in(app: &Router, db: &SqlitePool, email: &str, role: &str) -> String {
        sqlx::query("INSERT INTO app_user (email, role) VALUES (?, ?)").bind(email).bind(role).execute(db).await.unwrap();
        let res = get(app, &format!("/api/auth/dev-login?email={email}"), None).await;
        assert_eq!(res.status, StatusCode::SEE_OTHER);
        assert_eq!(res.headers[header::LOCATION], "/");
        res.cookie()
    }

    #[sqlx::test]
    async fn healthz_reports_ok_with_database(db: SqlitePool) {
        let res = get(&app(db), "/healthz", None).await;
        assert_eq!(res.status, StatusCode::OK);
        assert_eq!(res.body, r#"{"status":"ok"}"#);
    }

    #[sqlx::test]
    async fn unknown_api_path_is_json_404(db: SqlitePool) {
        let res = get(&app(db), "/api/does-not-exist", None).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND);
        assert_eq!(res.body, r#"{"error":"not found"}"#);
    }

    #[sqlx::test]
    async fn security_headers_on_every_response(db: SqlitePool) {
        let res = get(&app(db), "/healthz", None).await;
        let csp = res.headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(csp.contains("frame-ancestors 'none'"), "CSP was {csp}");
        assert_eq!(res.headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        // HSTS only in production.
        assert!(!res.headers.contains_key(header::STRICT_TRANSPORT_SECURITY));
    }

    #[sqlx::test]
    async fn hsts_and_secure_cookies_in_production(db: SqlitePool) {
        sqlx::query("INSERT INTO app_user (email, role) VALUES ('a@example.com', 'admin')").execute(&db).await.unwrap();
        let config = Config { production: true, public_url: "https://fukurou.example".into(), ..test_config() };
        let app = app_with(db, &config);
        let res = get(&app, "/healthz", None).await;
        assert!(res.headers.contains_key(header::STRICT_TRANSPORT_SECURITY));
        // (dev-login is on in this synthetic config only to obtain a cookie;
        // real production config refuses DEV_LOGIN.)
        let res = get(&app, "/api/auth/dev-login?email=a@example.com", None).await;
        let cookie = res.headers[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.contains("Secure") && cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"), "{cookie}");
    }

    #[sqlx::test]
    async fn me_is_401_when_signed_out(db: SqlitePool) {
        let res = get(&app(db), "/api/me", None).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
        assert_eq!(res.headers[header::CACHE_CONTROL], "no-store");
    }

    #[sqlx::test]
    async fn invited_user_can_sign_in(db: SqlitePool) {
        let app = app(db.clone());
        let cookie = signed_in(&app, &db, "Owl.Fan@Example.com", "viewer").await;
        let res = get(&app, "/api/me", Some(&cookie)).await;
        assert_eq!(res.status, StatusCode::OK);
        let me: serde_json::Value = serde_json::from_str(&res.body).unwrap();
        assert_eq!(me["email"], "Owl.Fan@Example.com");
        assert_eq!(me["role"], "viewer");
        let (first, last): (Option<String>, Option<String>) =
            sqlx::query_as("SELECT first_signed_in_at, last_active_at FROM app_user").fetch_one(&db).await.unwrap();
        assert!(first.is_some() && last.is_some());
    }

    #[sqlx::test]
    async fn email_match_ignores_case(db: SqlitePool) {
        let app = app(db.clone());
        sqlx::query("INSERT INTO app_user (email, role) VALUES ('owl@example.com', 'viewer')").execute(&db).await.unwrap();
        let res = get(&app, "/api/auth/dev-login?email=OWL@EXAMPLE.COM", None).await;
        assert_eq!(res.headers[header::LOCATION], "/");
    }

    #[sqlx::test]
    async fn uninvited_email_is_refused(db: SqlitePool) {
        let res = get(&app(db), "/api/auth/dev-login?email=stranger@example.com", None).await;
        assert_eq!(res.status, StatusCode::SEE_OTHER);
        assert_eq!(res.headers[header::LOCATION], "/not-invited");
    }

    #[sqlx::test]
    async fn deactivated_user_is_signed_out_on_next_request(db: SqlitePool) {
        let app = app(db.clone());
        let cookie = signed_in(&app, &db, "gone@example.com", "viewer").await;
        sqlx::query("UPDATE app_user SET deactivated_at = 'now'").execute(&db).await.unwrap();
        let res = get(&app, "/api/me", Some(&cookie)).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
        // …and can't sign back in.
        let res = get(&app, "/api/auth/dev-login?email=gone@example.com", None).await;
        assert_eq!(res.headers[header::LOCATION], "/not-invited");
    }

    #[sqlx::test]
    async fn role_change_invalidates_sessions(db: SqlitePool) {
        let app = app(db.clone());
        let cookie = signed_in(&app, &db, "boss@example.com", "admin").await;
        sqlx::query("UPDATE app_user SET role = 'viewer'").execute(&db).await.unwrap();
        let res = get(&app, "/api/me", Some(&cookie)).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test]
    async fn logout_requires_same_origin(db: SqlitePool) {
        let app = app(db.clone());
        let cookie = signed_in(&app, &db, "a@example.com", "viewer").await;
        // A cross-site attempt (or no Origin at all) is refused…
        let res = post(&app, "/api/auth/logout", Some(&cookie), Some("https://evil.example")).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
        let res = post(&app, "/api/auth/logout", Some(&cookie), None).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
        assert_eq!(get(&app, "/api/me", Some(&cookie)).await.status, StatusCode::OK);
        // …while our own page's request works and ends the session.
        let res = post(&app, "/api/auth/logout", Some(&cookie), Some(ORIGIN)).await;
        assert_eq!(res.status, StatusCode::NO_CONTENT);
        assert_eq!(get(&app, "/api/me", Some(&cookie)).await.status, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test]
    async fn dev_login_absent_unless_enabled(db: SqlitePool) {
        let config = Config { dev_login: false, ..test_config() };
        let res = get(&app_with(db, &config), "/api/auth/dev-login?email=a@example.com", None).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND);
    }

    #[sqlx::test]
    async fn google_routes_404_when_not_configured(db: SqlitePool) {
        let res = get(&app(db), "/api/auth/google/start", None).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND);
    }

    #[sqlx::test]
    async fn create_admin_invites_then_promotes(db: SqlitePool) {
        let msg = crate::cli::create_admin(&db, "  First.Admin@Example.com ").await.unwrap();
        assert!(msg.contains("invited first.admin@example.com"), "{msg}");
        sqlx::query("UPDATE app_user SET role = 'viewer', deactivated_at = 'x'").execute(&db).await.unwrap();
        let msg = crate::cli::create_admin(&db, "first.admin@example.com").await.unwrap();
        assert!(msg.contains("now an active admin"), "{msg}");
        let (role, deactivated): (String, Option<String>) =
            sqlx::query_as("SELECT role, deactivated_at FROM app_user").fetch_one(&db).await.unwrap();
        assert_eq!((role.as_str(), deactivated), ("admin", None));
        assert!(crate::cli::create_admin(&db, "not an email").await.is_err());
        let audits: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log").fetch_one(&db).await.unwrap();
        assert_eq!(audits, 2);
    }


    // --- Email sign-in codes ----------------------------------------------

    /// App plus a handle on the mailer, to read "sent" emails.
    fn app_and_mailer(db: SqlitePool) -> (Router, Mailer) {
        let config = test_config();
        let state = AppState::new(db, &config).unwrap();
        let mailer = state.mailer.clone();
        (router(state, &config), mailer)
    }

    fn code_from(mailer: &Mailer) -> String {
        let email = mailer.last_sent().expect("no email sent");
        email.subject.split_whitespace().next().unwrap().to_owned()
    }

    async fn invite(db: &SqlitePool, email: &str, role: &str) {
        sqlx::query("INSERT INTO app_user (email, role) VALUES (?, ?)").bind(email).bind(role).execute(db).await.unwrap();
    }

    #[sqlx::test]
    async fn email_code_signs_in_an_invited_user(db: SqlitePool) {
        let (app, mailer) = app_and_mailer(db.clone());
        invite(&db, "owl@example.com", "viewer").await;
        let res = post_json(&app, "/api/auth/email/start", json!({ "email": " OWL@example.com " }), None).await;
        assert_eq!(res.status, StatusCode::OK);
        let sent = mailer.last_sent().unwrap();
        assert_eq!(sent.to, "owl@example.com");
        let code = code_from(&mailer);
        assert!(code.len() == 6 && sent.body.contains(&code));
        // The database holds only a hash.
        let stored: String = sqlx::query_scalar("SELECT code_hmac FROM login_code").fetch_one(&db).await.unwrap();
        assert!(!stored.contains(&code));

        let res = post_json(&app, "/api/auth/email/verify", json!({ "email": "owl@example.com", "code": code }), None).await;
        assert_eq!(res.status, StatusCode::OK);
        let me = get(&app, "/api/me", Some(&res.cookie())).await;
        assert_eq!(me.status, StatusCode::OK);
        // Single use.
        let res = post_json(&app, "/api/auth/email/verify", json!({ "email": "owl@example.com", "code": code }), None).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test]
    async fn uninvited_email_gets_same_answer_but_no_mail(db: SqlitePool) {
        let (app, mailer) = app_and_mailer(db);
        let res = post_json(&app, "/api/auth/email/start", json!({ "email": "stranger@example.com" }), None).await;
        assert_eq!(res.status, StatusCode::OK);
        assert_eq!(res.body, r#"{"status":"sent-if-invited"}"#);
        assert_eq!(mailer.sent_count(), 0);
    }

    #[sqlx::test]
    async fn a_code_locks_after_five_wrong_guesses(db: SqlitePool) {
        let (app, mailer) = app_and_mailer(db.clone());
        invite(&db, "owl@example.com", "viewer").await;
        post_json(&app, "/api/auth/email/start", json!({ "email": "owl@example.com" }), None).await;
        let code = code_from(&mailer);
        let wrong = if code == "000000" { "111111" } else { "000000" };
        for _ in 0..5 {
            let res = post_json(&app, "/api/auth/email/verify", json!({ "email": "owl@example.com", "code": wrong }), None).await;
            assert_eq!(res.status, StatusCode::UNAUTHORIZED);
        }
        let res = post_json(&app, "/api/auth/email/verify", json!({ "email": "owl@example.com", "code": code }), None).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED, "the right code must no longer work");
    }

    #[sqlx::test]
    async fn expired_codes_are_rejected(db: SqlitePool) {
        let (app, mailer) = app_and_mailer(db.clone());
        invite(&db, "owl@example.com", "viewer").await;
        post_json(&app, "/api/auth/email/start", json!({ "email": "owl@example.com" }), None).await;
        sqlx::query("UPDATE login_code SET expires_at = unixepoch() - 1").execute(&db).await.unwrap();
        let res = post_json(&app, "/api/auth/email/verify", json!({ "email": "owl@example.com", "code": code_from(&mailer) }), None).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    }

    #[sqlx::test]
    async fn at_most_three_codes_per_user_per_15_minutes(db: SqlitePool) {
        let (app, mailer) = app_and_mailer(db.clone());
        invite(&db, "owl@example.com", "viewer").await;
        for _ in 0..5 {
            post_json(&app, "/api/auth/email/start", json!({ "email": "owl@example.com" }), None).await;
        }
        assert_eq!(mailer.sent_count(), 3);
    }

    #[sqlx::test]
    async fn email_start_is_rate_limited_per_ip(db: SqlitePool) {
        let (app, _) = app_and_mailer(db);
        for _ in 0..10 {
            let res = post_json(&app, "/api/auth/email/start", json!({ "email": "x@example.com" }), None).await;
            assert_eq!(res.status, StatusCode::OK);
        }
        let res = post_json(&app, "/api/auth/email/start", json!({ "email": "x@example.com" }), None).await;
        assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    }

    #[sqlx::test]
    async fn email_admin_endpoints_are_admin_only(db: SqlitePool) {
        let (app, mailer) = app_and_mailer(db.clone());
        assert_eq!(get(&app, "/api/admin/email", None).await.status, StatusCode::UNAUTHORIZED);
        let viewer = signed_in(&app, &db, "viewer@example.com", "viewer").await;
        assert_eq!(get(&app, "/api/admin/email", Some(&viewer)).await.status, StatusCode::FORBIDDEN);
        assert_eq!(post_json(&app, "/api/admin/email/test", json!({}), Some(&viewer)).await.status, StatusCode::FORBIDDEN);
        assert_eq!(get(&app, "/api/admin/gmail/connect", Some(&viewer)).await.status, StatusCode::FORBIDDEN);
        assert_eq!(post_json(&app, "/api/admin/gmail/disconnect", json!({}), Some(&viewer)).await.status, StatusCode::FORBIDDEN);

        let admin = signed_in(&app, &db, "admin@example.com", "admin").await;
        // Changing email settings needs a passkey step-up first.
        let res = post_json(&app, "/api/admin/gmail/disconnect", json!({}), Some(&admin)).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
        assert!(res.body.contains(r#""step_up":"enroll""#), "{}", res.body);
        let res = get(&app, "/api/admin/gmail/connect", Some(&admin)).await;
        assert_eq!(res.headers[header::LOCATION], "/admin/security?step_up=required");
        let res = get(&app, "/api/admin/email", Some(&admin)).await;
        assert_eq!(res.status, StatusCode::OK);
        assert_eq!(res.body, r#"{"backend":"log","sender":null}"#);
        let res = post_json(&app, "/api/admin/email/test", json!({}), Some(&admin)).await;
        assert_eq!(res.status, StatusCode::OK);
        assert_eq!(mailer.last_sent().unwrap().to, "admin@example.com");
    }

    #[sqlx::test]
    async fn dev_outbox_absent_unless_dev_login(db: SqlitePool) {
        let config = Config { dev_login: false, ..test_config() };
        let res = get(&app_with(db, &config), "/api/dev/outbox", None).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND);
        assert_eq!(res.body, r#"{"error":"not found"}"#);
    }


    // --- Passkeys and step-up ---------------------------------------------

    #[sqlx::test]
    async fn passkey_endpoints_are_admin_only(db: SqlitePool) {
        let app = app(db.clone());
        assert_eq!(get(&app, "/api/admin/passkeys", None).await.status, StatusCode::UNAUTHORIZED);
        let viewer = signed_in(&app, &db, "viewer@example.com", "viewer").await;
        assert_eq!(get(&app, "/api/admin/passkeys", Some(&viewer)).await.status, StatusCode::FORBIDDEN);
        for path in ["/api/admin/passkeys/register/start", "/api/admin/step-up/start"] {
            assert_eq!(post_json(&app, path, json!({}), Some(&viewer)).await.status, StatusCode::FORBIDDEN, "{path}");
        }
    }

    #[sqlx::test]
    async fn new_admin_has_no_passkeys_and_must_enroll(db: SqlitePool) {
        let app = app(db.clone());
        let admin = signed_in(&app, &db, "admin@example.com", "admin").await;
        let res = get(&app, "/api/admin/passkeys", Some(&admin)).await;
        assert_eq!(res.body, r#"{"passkeys":[],"step_up_until":null}"#);
        // No passkey to check yet → "enroll".
        let res = post_json(&app, "/api/admin/step-up/start", json!({}), Some(&admin)).await;
        assert_eq!(res.status, StatusCode::CONFLICT);
        assert!(res.body.contains(r#""step_up":"enroll""#), "{}", res.body);
        // Step-up-protected actions say the same.
        let res = send(
            &app,
            Request::delete("/api/admin/passkeys/1").header(header::ORIGIN, ORIGIN).header(header::COOKIE, &admin).body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
        assert!(res.body.contains(r#""step_up":"enroll""#), "{}", res.body);
    }

    #[sqlx::test]
    async fn first_passkey_enrollment_starts_with_a_webauthn_challenge(db: SqlitePool) {
        let app = app(db.clone());
        let admin = signed_in(&app, &db, "admin@example.com", "admin").await;
        let res = post_json(&app, "/api/admin/passkeys/register/start", json!({}), Some(&admin)).await;
        assert_eq!(res.status, StatusCode::OK);
        let options: serde_json::Value = serde_json::from_str(&res.body).unwrap();
        let pk = &options["publicKey"];
        assert_eq!(pk["rp"]["id"], "localhost");
        assert_eq!(pk["user"]["name"], "admin@example.com");
        assert!(pk["challenge"].as_str().is_some_and(|c| c.len() >= 32));
        // Finishing with garbage fails cleanly (400, not 500).
        let res = post_json(&app, "/api/admin/passkeys/register/finish", json!({ "credential": {} }), Some(&admin)).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "malformed credential JSON is rejected: {}", res.body);
    }

    #[sqlx::test]
    async fn adding_a_second_passkey_needs_a_step_up(db: SqlitePool) {
        let app = app(db.clone());
        let admin = signed_in(&app, &db, "admin@example.com", "admin").await;
        // Pretend one passkey is already enrolled.
        sqlx::query("INSERT INTO passkey (user_id, credential_id, passkey, name) VALUES (1, 'x', '{}', 'Phone')")
            .execute(&db)
            .await
            .unwrap();
        let res = post_json(&app, "/api/admin/passkeys/register/start", json!({}), Some(&admin)).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
        assert!(res.body.contains(r#""step_up":"verify""#), "{}", res.body);

        // Recovery: the reset command clears them, and enrolling works again.
        let removed = crate::cli::run(&db, &["reset-passkeys".into(), " ADMIN@example.com ".into()]).await;
        assert!(removed.is_ok());
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM passkey").fetch_one(&db).await.unwrap();
        assert_eq!(left, 0);
        let res = post_json(&app, "/api/admin/passkeys/register/start", json!({}), Some(&admin)).await;
        assert_eq!(res.status, StatusCode::OK);
    }


    // --- Admin: users -------------------------------------------------------

    /// Sign in an (already invited) user via dev-login, optionally stepped up.
    async fn sign_in_as(app: &Router, email: &str, step_up: bool) -> String {
        let q = if step_up { "&step_up=1" } else { "" };
        let res = get(app, &format!("/api/auth/dev-login?email={email}{q}"), None).await;
        assert_eq!(res.headers[header::LOCATION], "/", "{email} should be able to sign in");
        res.cookie()
    }

    async fn users_json(app: &Router, cookie: &str) -> serde_json::Value {
        let res = get(app, "/api/admin/users", Some(cookie)).await;
        assert_eq!(res.status, StatusCode::OK);
        serde_json::from_str(&res.body).unwrap()
    }

    async fn audit_actions(db: &SqlitePool) -> Vec<String> {
        sqlx::query_scalar("SELECT action FROM audit_log ORDER BY id").fetch_all(db).await.unwrap()
    }

    #[sqlx::test]
    async fn user_list_is_admin_only_and_changes_need_step_up(db: SqlitePool) {
        let app = app(db.clone());
        invite(&db, "boss@example.com", "admin").await;
        invite(&db, "viewer@example.com", "viewer").await;
        assert_eq!(get(&app, "/api/admin/users", None).await.status, StatusCode::UNAUTHORIZED);
        let viewer = sign_in_as(&app, "viewer@example.com", false).await;
        assert_eq!(get(&app, "/api/admin/users", Some(&viewer)).await.status, StatusCode::FORBIDDEN);
        let invite_body = json!({ "email": "new@example.com", "role": "viewer" });
        assert_eq!(post_json(&app, "/api/admin/users", invite_body.clone(), Some(&viewer)).await.status, StatusCode::FORBIDDEN);

        // An admin can list without a step-up, but changes need one.
        let boss = sign_in_as(&app, "boss@example.com", false).await;
        assert_eq!(users_json(&app, &boss).await["users"].as_array().unwrap().len(), 2);
        let res = post_json(&app, "/api/admin/users", invite_body, Some(&boss)).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN);
        assert!(res.body.contains("step-up required"), "{}", res.body);
        for path in ["/api/admin/users/2/role", "/api/admin/users/2/deactivate", "/api/admin/users/2/reactivate"] {
            let res = post_json(&app, path, json!({ "role": "admin" }), Some(&boss)).await;
            assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
        }
    }

    #[sqlx::test]
    async fn admin_invites_a_viewer_who_can_then_sign_in(db: SqlitePool) {
        let (app, mailer) = app_and_mailer(db.clone());
        invite(&db, "boss@example.com", "admin").await;
        let boss = sign_in_as(&app, "boss@example.com", true).await;

        let res = post_json(&app, "/api/admin/users", json!({ "email": " New.Person@Example.com ", "role": "viewer", "send_email": true }), Some(&boss)).await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
        assert!(res.body.contains(r#""emailed":true"#));
        let mail = mailer.last_sent().unwrap();
        assert_eq!(mail.to, "new.person@example.com");
        assert!(mail.subject.contains("invited you to fukurō"));
        assert!(mail.body.contains("http://localhost:3000"), "invite links to the site: {}", mail.body);

        let users = users_json(&app, &boss).await;
        let new = users["users"].as_array().unwrap().iter().find(|u| u["email"] == "new.person@example.com").unwrap();
        assert_eq!(new["role"], "viewer");
        assert_eq!(new["invited_by"], "boss@example.com");
        assert!(new["last_active_at"].is_null());

        // The invitee can sign in, as a viewer.
        let viewer = sign_in_as(&app, "new.person@example.com", false).await;
        let me = get(&app, "/api/me", Some(&viewer)).await;
        assert!(me.body.contains(r#""role":"viewer""#));

        // Duplicates and bad input are refused.
        let res = post_json(&app, "/api/admin/users", json!({ "email": "NEW.PERSON@example.com", "role": "viewer" }), Some(&boss)).await;
        assert_eq!(res.status, StatusCode::CONFLICT);
        let res = post_json(&app, "/api/admin/users", json!({ "email": "not-an-email", "role": "viewer" }), Some(&boss)).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST);
        let res = post_json(&app, "/api/admin/users", json!({ "email": "x@example.com", "role": "owner" }), Some(&boss)).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST);
        assert_eq!(audit_actions(&db).await, vec!["user.invite.viewer"]);
    }

    #[sqlx::test]
    async fn deactivating_ends_access_and_reactivating_restores_it(db: SqlitePool) {
        let (app, mailer) = app_and_mailer(db.clone());
        invite(&db, "boss@example.com", "admin").await;
        invite(&db, "viewer@example.com", "viewer").await;
        let boss = sign_in_as(&app, "boss@example.com", true).await;
        let viewer = sign_in_as(&app, "viewer@example.com", false).await;
        // An outstanding sign-in code should die with the access.
        post_json(&app, "/api/auth/email/start", json!({ "email": "viewer@example.com" }), None).await;
        let code = code_from(&mailer);

        let res = post_json(&app, "/api/admin/users/2/deactivate", json!({}), Some(&boss)).await;
        assert_eq!(res.status, StatusCode::NO_CONTENT);
        assert_eq!(get(&app, "/api/me", Some(&viewer)).await.status, StatusCode::UNAUTHORIZED);
        let res = post_json(&app, "/api/auth/email/verify", json!({ "email": "viewer@example.com", "code": code }), None).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
        let res = get(&app, "/api/auth/dev-login?email=viewer@example.com", None).await;
        assert_eq!(res.headers[header::LOCATION], "/not-invited");
        // Deactivated people sort last.
        let users = users_json(&app, &boss).await;
        assert_eq!(users["users"][1]["email"], "viewer@example.com");
        assert!(users["users"][1]["deactivated_at"].is_string());

        let res = post_json(&app, "/api/admin/users/2/reactivate", json!({}), Some(&boss)).await;
        assert_eq!(res.status, StatusCode::NO_CONTENT);
        sign_in_as(&app, "viewer@example.com", false).await;
        assert_eq!(audit_actions(&db).await, vec!["user.deactivate", "user.reactivate"]);
    }

    #[sqlx::test]
    async fn the_last_admin_cannot_be_removed_or_demoted(db: SqlitePool) {
        let app = app(db.clone());
        invite(&db, "boss@example.com", "admin").await;
        invite(&db, "viewer@example.com", "viewer").await;
        let boss = sign_in_as(&app, "boss@example.com", true).await;
        // Not yourself…
        let res = post_json(&app, "/api/admin/users/1/deactivate", json!({}), Some(&boss)).await;
        assert_eq!(res.status, StatusCode::CONFLICT);
        assert!(res.body.contains("yourself"));
        // …and not the last admin's role.
        let res = post_json(&app, "/api/admin/users/1/role", json!({ "role": "viewer" }), Some(&boss)).await;
        assert_eq!(res.status, StatusCode::CONFLICT);
        assert!(res.body.contains("last admin"));
        // With a second admin, demoting yourself works (and ends your admin session).
        let res = post_json(&app, "/api/admin/users/2/role", json!({ "role": "admin" }), Some(&boss)).await;
        assert_eq!(res.status, StatusCode::NO_CONTENT);
        let res = post_json(&app, "/api/admin/users/1/role", json!({ "role": "viewer" }), Some(&boss)).await;
        assert_eq!(res.status, StatusCode::NO_CONTENT);
        assert_eq!(get(&app, "/api/me", Some(&boss)).await.status, StatusCode::UNAUTHORIZED);
        assert_eq!(audit_actions(&db).await, vec!["user.role.admin", "user.role.viewer"]);
        // Unknown users are a 404.
        let new_admin = sign_in_as(&app, "viewer@example.com", true).await;
        let res = post_json(&app, "/api/admin/users/99/deactivate", json!({}), Some(&new_admin)).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND);
    }


    // --- Device API -----------------------------------------------------------

    /// App, storage handle, and a device token for camera "owl-box".
    async fn device_app(db: SqlitePool) -> (Router, Storage, String) {
        let (app, storage, token, _) = device_app_with_mailer(db).await;
        (app, storage, token)
    }

    /// Same, plus the app's (log) mailer, to check sent email.
    async fn device_app_with_mailer(db: SqlitePool) -> (Router, Storage, String, Mailer) {
        let config = test_config();
        let state = AppState::new(db.clone(), &config).unwrap();
        let (storage, mailer) = (state.storage.clone().unwrap(), state.mailer.clone());
        crate::device::create_camera(&db, "owl-box", "Owl box").await.unwrap();
        let token = crate::device::issue_token(&db, "owl-box").await.unwrap();
        (router(state, &config), storage, token, mailer)
    }

    /// POST JSON as a device: bearer token, no cookies, no Origin.
    async fn device_post(app: &Router, path: &str, token: &str, body: serde_json::Value) -> (StatusCode, serde_json::Value) {
        let req = Request::post(path)
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let res = send(app, req).await;
        (res.status, serde_json::from_str(&res.body).unwrap_or(json!({ "raw": res.body })))
    }

    #[sqlx::test]
    async fn device_uploads_a_clip_for_a_visit(db: SqlitePool) {
        let (app, storage, token) = device_app(db.clone()).await;
        let (status, v) = device_post(&app, "/api/device/visits", &token,
            json!({ "visit_key": "v1", "started_at": "2026-11-29T21:42:00-05:00", "label": "bird" })).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let visit_id = v["visit_id"].as_i64().unwrap();

        let (status, up) = device_post(&app, "/api/device/uploads", &token, json!({ "visit_key": "v1", "kind": "arrival_clip" })).await;
        assert_eq!(status, StatusCode::OK, "{up}");
        let key = up["object_key"].as_str().unwrap().to_owned();
        assert!(key.starts_with(&format!("cameras/owl-box/visits/{visit_id}/arrival_clip-")) && key.ends_with(".mp4"), "{key}");
        assert_eq!(up["content_type"], "video/mp4");
        assert!(up["upload_url"].as_str().unwrap().contains(&key));

        // Registering before uploading fails…
        let media = json!({ "visit_key": "v1", "kind": "arrival_clip", "object_key": key, "captured_at": "2026-11-30T02:42:05Z" });
        let (status, _) = device_post(&app, "/api/device/media", &token, media.clone()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // …after uploading it's recorded, once.
        storage.fake_put(&key, 25_000_000);
        assert_eq!(device_post(&app, "/api/device/media", &token, media.clone()).await.0, StatusCode::CREATED);
        assert_eq!(device_post(&app, "/api/device/media", &token, media).await.0, StatusCode::OK);
        let (bytes, started): (i64, String) =
            sqlx::query_as("SELECT m.bytes, v.started_at FROM media m JOIN visit v ON v.id = m.visit_id").fetch_one(&db).await.unwrap();
        assert_eq!(bytes, 25_000_000);
        assert_eq!(started, "2026-11-30T02:42:00.000Z", "times are stored in UTC");

        // Ending the visit later keeps the label.
        device_post(&app, "/api/device/visits", &token, json!({ "visit_key": "v1", "started_at": "2026-11-30T02:42:00Z", "ended_at": "2026-11-30T03:12:00Z" })).await;
        let (ended, label): (Option<String>, Option<String>) = sqlx::query_as("SELECT ended_at, label FROM visit").fetch_one(&db).await.unwrap();
        assert_eq!((ended.as_deref(), label.as_deref()), (Some("2026-11-30T03:12:00.000Z"), Some("bird")));
    }

    #[sqlx::test]
    async fn device_api_rejects_bad_tokens_foreign_keys_and_oversized_files(db: SqlitePool) {
        let (app, storage, token) = device_app(db.clone()).await;
        let visit = json!({ "visit_key": "v1", "started_at": "2026-11-30T02:42:00Z" });
        assert_eq!(device_post(&app, "/api/device/visits", "fkd_nope", visit.clone()).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(device_post(&app, "/api/device/visits", &token, json!({ "visit_key": "v1", "started_at": "yesterday" })).await.0, StatusCode::BAD_REQUEST);
        device_post(&app, "/api/device/visits", &token, visit).await;

        // A key outside this visit's prefix is refused, even if it exists.
        storage.fake_put("cameras/other/visits/1/arrival_clip-x.mp4", 10);
        let (status, _) = device_post(&app, "/api/device/media", &token, json!({ "visit_key": "v1", "kind": "arrival_clip",
            "object_key": "cameras/other/visits/1/arrival_clip-x.mp4", "captured_at": "2026-11-30T02:42:00Z" })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Oversized stills are refused and deleted.
        let (_, up) = device_post(&app, "/api/device/uploads", &token, json!({ "visit_key": "v1", "kind": "still" })).await;
        let key = up["object_key"].as_str().unwrap().to_owned();
        storage.fake_put(&key, 6 * 1024 * 1024);
        let (status, _) = device_post(&app, "/api/device/media", &token, json!({ "visit_key": "v1", "kind": "still",
            "object_key": key, "captured_at": "2026-11-30T02:42:00Z" })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(storage.size(&key).await.unwrap(), None, "deleted");

        // Uploads for an unknown visit are refused.
        let (status, _) = device_post(&app, "/api/device/uploads", &token, json!({ "visit_key": "nope", "kind": "still" })).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        // A revoked token stops working.
        crate::device::revoke_tokens(&db, "owl-box").await.unwrap();
        assert_eq!(device_post(&app, "/api/device/uploads", &token, json!({ "visit_key": "v1", "kind": "still" })).await.0, StatusCode::UNAUTHORIZED);
    }


    // --- Visit list ---------------------------------------------------------

    #[sqlx::test]
    async fn signed_in_people_see_visits_newest_first_with_media_urls(db: SqlitePool) {
        let (app, storage, token) = device_app(db.clone()).await;
        assert_eq!(get(&app, "/api/visits", None).await.status, StatusCode::UNAUTHORIZED);
        // Three visits; the middle one has a clip and a still.
        for (key, start) in [("a", "2026-11-28T10:00:00Z"), ("b", "2026-11-29T10:00:00Z"), ("c", "2026-11-30T10:00:00Z")] {
            device_post(&app, "/api/device/visits", &token, json!({ "visit_key": key, "started_at": start })).await;
        }
        for kind in ["arrival_clip", "still"] {
            let (_, up) = device_post(&app, "/api/device/uploads", &token, json!({ "visit_key": "b", "kind": kind })).await;
            let key = up["object_key"].as_str().unwrap().to_owned();
            storage.fake_put(&key, 1000);
            device_post(&app, "/api/device/media", &token,
                json!({ "visit_key": "b", "kind": kind, "object_key": key, "captured_at": "2026-11-29T10:00:05Z" })).await;
        }
        let viewer = signed_in(&app, &db, "viewer@example.com", "viewer").await;
        let res = get(&app, "/api/visits?limit=2", Some(&viewer)).await;
        assert_eq!(res.status, StatusCode::OK);
        let page: serde_json::Value = serde_json::from_str(&res.body).unwrap();
        let visits = page["visits"].as_array().unwrap();
        assert_eq!(visits.len(), 2);
        assert_eq!(visits[0]["started_at"], "2026-11-30T10:00:00.000Z");
        assert_eq!(visits[0]["camera"], "Owl box");
        let media = visits[1]["media"].as_array().unwrap();
        assert_eq!(media.len(), 2);
        assert!(media[0]["url"].as_str().unwrap().contains("cameras/owl-box/visits/"));
        assert_eq!(media[0]["pinned"], false);
        // Next page.
        let next = page["next_before"].as_str().unwrap();
        let res = get(&app, &format!("/api/visits?limit=2&before={next}"), Some(&viewer)).await;
        let page: serde_json::Value = serde_json::from_str(&res.body).unwrap();
        assert_eq!(page["visits"].as_array().unwrap().len(), 1);
        assert_eq!(page["visits"][0]["started_at"], "2026-11-28T10:00:00.000Z");
        assert!(page["next_before"].is_null());
    }


    // --- Pinning and the storage budget ---------------------------------------

    /// A visit with two stills (sizes in bytes) for the device_app camera;
    /// returns the media IDs.
    async fn two_stills(db: &SqlitePool, storage: &Storage, sizes: [i64; 2]) -> [i64; 2] {
        sqlx::query("INSERT INTO visit (camera_id, visit_key, started_at)
                     SELECT id, 'v', '2026-01-01T00:00:00.000Z' FROM camera WHERE slug = 'owl-box'")
            .execute(db).await.unwrap();
        let mut ids = [0; 2];
        for (i, size) in sizes.iter().enumerate() {
            storage.fake_put(&format!("k{i}"), *size as u64);
            ids[i] = sqlx::query_scalar("INSERT INTO media (visit_id, kind, object_key, content_type, bytes, captured_at)
                 VALUES ((SELECT max(id) FROM visit), 'still', ?, 'image/jpeg', ?, ?) RETURNING id")
                .bind(format!("k{i}")).bind(size).bind(format!("2026-01-01T00:00:0{i}.000Z"))
                .fetch_one(db).await.unwrap();
        }
        ids
    }

    #[sqlx::test]
    async fn anyone_signed_in_can_pin_and_unpin(db: SqlitePool) {
        let (app, storage, _) = device_app(db.clone()).await;
        let [a, _] = two_stills(&db, &storage, [100, 100]).await;
        assert_eq!(post_json(&app, &format!("/api/media/{a}/pin"), json!({}), None).await.status, StatusCode::UNAUTHORIZED);
        let viewer = signed_in(&app, &db, "viewer@example.com", "viewer").await;
        let res = post_json(&app, &format!("/api/media/{a}/pin"), json!({}), Some(&viewer)).await;
        assert_eq!(res.status, StatusCode::OK);
        let visits = get(&app, "/api/visits", Some(&viewer)).await;
        assert!(visits.body.contains(r#""pinned":true"#), "{}", visits.body);
        // Pinning twice is harmless; unpinning works; unknown media is a 404.
        post_json(&app, &format!("/api/media/{a}/pin"), json!({}), Some(&viewer)).await;
        assert_eq!(post_json(&app, &format!("/api/media/{a}/unpin"), json!({}), Some(&viewer)).await.status, StatusCode::OK);
        assert_eq!(post_json(&app, "/api/media/999/pin", json!({}), Some(&viewer)).await.status, StatusCode::NOT_FOUND);
        let actions: Vec<String> = sqlx::query_scalar("SELECT action FROM audit_log ORDER BY id").fetch_all(&db).await.unwrap();
        assert_eq!(actions, ["cli.create_camera", "cli.issue_device_token", "media.pin", "media.unpin"]);
    }

    #[sqlx::test]
    async fn admins_see_storage_and_can_lower_the_budget_which_applies_at_once(db: SqlitePool) {
        let (app, storage, _) = device_app(db.clone()).await;
        let [_, newer] = two_stills(&db, &storage, [700_000_000, 700_000_000]).await;
        let viewer = signed_in(&app, &db, "viewer@example.com", "viewer").await;
        assert_eq!(get(&app, "/api/admin/storage", Some(&viewer)).await.status, StatusCode::FORBIDDEN);

        invite(&db, "boss@example.com", "admin").await;
        let boss = sign_in_as(&app, "boss@example.com", false).await;
        let res = get(&app, "/api/admin/storage", Some(&boss)).await;
        assert_eq!(res.body, r#"{"used_bytes":1400000000,"pinned_bytes":0,"budget_bytes":10000000000}"#);
        // Changing the budget needs a step-up and a sane value.
        assert_eq!(post_json(&app, "/api/admin/storage", json!({ "budget_gb": 1 }), Some(&boss)).await.status, StatusCode::FORBIDDEN);
        let boss = sign_in_as(&app, "boss@example.com", true).await;
        assert_eq!(post_json(&app, "/api/admin/storage", json!({ "budget_gb": 0.5 }), Some(&boss)).await.status, StatusCode::BAD_REQUEST);
        // Lowering it to 1 GB evicts the older still at once; the newer stays.
        let res = post_json(&app, "/api/admin/storage", json!({ "budget_gb": 1 }), Some(&boss)).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.body);
        assert!(res.body.contains(r#""used_bytes":700000000"#), "{}", res.body);
        let left: Vec<i64> = sqlx::query_scalar("SELECT id FROM media").fetch_all(&db).await.unwrap();
        assert_eq!(left, [newer]);
        assert_eq!(storage.size("k0").await.unwrap(), None);
    }


    // --- Alerts ---------------------------------------------------------------

    async fn turn_on_email_alerts(db: &SqlitePool, email: &str) {
        sqlx::query("INSERT INTO alert_pref (user_id, camera_id, email_enabled_at)
                     SELECT u.id, c.id, 'x' FROM app_user u, camera c WHERE u.email = ? AND c.slug = 'owl-box'")
            .bind(email).execute(db).await.unwrap();
    }

    /// A visit in which Frigate detected an animal (what triggers alerts).
    async fn start_visit(app: &Router, token: &str, key: &str) {
        let (status, _) = device_post(app, "/api/device/visits", token,
            json!({ "visit_key": key, "started_at": "2026-11-30T02:42:00Z", "detected": true })).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[sqlx::test]
    async fn a_new_visit_emails_people_who_opted_in_at_most_once_a_day(db: SqlitePool) {
        let (app, _, token, mailer) = device_app_with_mailer(db.clone()).await;
        invite(&db, "fan@example.com", "viewer").await;
        invite(&db, "quiet@example.com", "viewer").await; // never opts in
        turn_on_email_alerts(&db, "fan@example.com").await;

        start_visit(&app, &token, "v1").await;
        assert_eq!(mailer.sent_count(), 1, "only the person who opted in");
        let mail = mailer.last_sent().unwrap();
        assert_eq!(mail.to, "fan@example.com");
        assert_eq!(mail.subject, "🦉 Activity at Owl box — Sun 9:42 PM");
        assert!(mail.body.contains("http://localhost:3000/#visit-1"), "{}", mail.body);
        assert!(mail.body.contains("Profile page: http://localhost:3000/profile"), "{}", mail.body);
        // Two more visits within 24 hours are held back, not sent.
        start_visit(&app, &token, "v2").await;
        start_visit(&app, &token, "v3").await;
        let held: i64 = sqlx::query_scalar("SELECT held_back FROM alert_pref").fetch_one(&db).await.unwrap();
        assert_eq!(held, 2);
        assert_eq!(mailer.sent_count(), 1, "held back, not sent");
        // Updating an existing visit doesn't count as a new one.
        device_post(&app, "/api/device/visits", &token, json!({ "visit_key": "v3", "started_at": "2026-11-30T02:42:00Z", "ended_at": "2026-11-30T03:00:00Z" })).await;
        let held: i64 = sqlx::query_scalar("SELECT held_back FROM alert_pref").fetch_one(&db).await.unwrap();
        assert_eq!(held, 2);
        // A day later, the next visit alerts again (and resets the count).
        sqlx::query("UPDATE alert_pref SET last_alert_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-25 hours')").execute(&db).await.unwrap();
        start_visit(&app, &token, "v4").await;
        assert_eq!(mailer.sent_count(), 2);
        assert!(mailer.last_sent().unwrap().body.contains("…and 2 more visits since your last alert."));
        let held: i64 = sqlx::query_scalar("SELECT held_back FROM alert_pref").fetch_one(&db).await.unwrap();
        assert_eq!(held, 0);
        // A deactivated person gets nothing.
        sqlx::query("UPDATE app_user SET deactivated_at = 'x' WHERE email = 'fan@example.com'").execute(&db).await.unwrap();
        sqlx::query("UPDATE alert_pref SET last_alert_at = NULL").execute(&db).await.unwrap();
        start_visit(&app, &token, "v5").await;
        assert_eq!(mailer.sent_count(), 2);
    }


    #[sqlx::test]
    async fn people_manage_their_own_alert_settings_and_subscriptions(db: SqlitePool) {
        let (app, _, token, mailer) = device_app_with_mailer(db.clone()).await;
        assert_eq!(get(&app, "/api/alerts", None).await.status, StatusCode::UNAUTHORIZED);
        let fan = signed_in(&app, &db, "fan@example.com", "viewer").await;
        let res = get(&app, "/api/alerts", Some(&fan)).await;
        let v: serde_json::Value = serde_json::from_str(&res.body).unwrap();
        assert_eq!(v["cameras"][0]["name"], "Owl box");
        assert_eq!(v["cameras"][0]["email"], false, "off by default");
        assert_eq!(v["push_public_key"].as_str().unwrap().len(), 87, "65-byte key, base64url");

        // Turn email on → a new visit emails them.
        let res = post_json(&app, "/api/alerts", json!({ "camera_id": 1, "email": true, "push": false }), Some(&fan)).await;
        assert_eq!(res.status, StatusCode::NO_CONTENT);
        start_visit(&app, &token, "v1").await;
        assert_eq!(mailer.last_sent().unwrap().to, "fan@example.com");
        // Off again → the setting reads back off.
        post_json(&app, "/api/alerts", json!({ "camera_id": 1, "email": false, "push": false }), Some(&fan)).await;
        let v: serde_json::Value = serde_json::from_str(&get(&app, "/api/alerts", Some(&fan)).await.body).unwrap();
        assert_eq!(v["cameras"][0]["email"], false);
        assert_eq!(post_json(&app, "/api/alerts", json!({ "camera_id": 99, "email": true, "push": false }), Some(&fan)).await.status, StatusCode::NOT_FOUND);

        // Subscriptions: real push services only; unsubscribe removes it.
        let sub = json!({ "endpoint": "https://fcm.googleapis.com/fcm/send/abc", "keys": { "p256dh": "BXX", "auth": "YY" } });
        assert_eq!(post_json(&app, "/api/push/subscribe", sub.clone(), Some(&fan)).await.status, StatusCode::NO_CONTENT);
        let bad = json!({ "endpoint": "https://10.0.0.1/x", "keys": { "p256dh": "BXX", "auth": "YY" } });
        assert_eq!(post_json(&app, "/api/push/subscribe", bad, Some(&fan)).await.status, StatusCode::BAD_REQUEST);
        let v: serde_json::Value = serde_json::from_str(&get(&app, "/api/alerts", Some(&fan)).await.body).unwrap();
        assert_eq!(v["push_subscriptions"], 1);
        post_json(&app, "/api/push/unsubscribe", json!({ "endpoint": "https://fcm.googleapis.com/fcm/send/abc" }), Some(&fan)).await;
        let v: serde_json::Value = serde_json::from_str(&get(&app, "/api/alerts", Some(&fan)).await.body).unwrap();
        assert_eq!(v["push_subscriptions"], 0);
    }


    #[sqlx::test]
    async fn people_can_change_their_display_name(db: SqlitePool) {
        let app = app(db.clone());
        assert_eq!(post_json(&app, "/api/me", json!({ "name": "Gabe" }), None).await.status, StatusCode::UNAUTHORIZED);
        let me = signed_in(&app, &db, "owl@example.com", "viewer").await;
        let res = post_json(&app, "/api/me", json!({ "name": "  Owl Fan  " }), Some(&me)).await;
        assert_eq!(res.status, StatusCode::OK);
        assert!(get(&app, "/api/me", Some(&me)).await.body.contains(r#""name":"Owl Fan""#));
        // Blank clears it; too long or control characters are refused.
        post_json(&app, "/api/me", json!({ "name": " " }), Some(&me)).await;
        assert!(get(&app, "/api/me", Some(&me)).await.body.contains(r#""name":null"#));
        let long = "x".repeat(81);
        assert_eq!(post_json(&app, "/api/me", json!({ "name": long }), Some(&me)).await.status, StatusCode::BAD_REQUEST);
        assert_eq!(post_json(&app, "/api/me", json!({ "name": "a\nb" }), Some(&me)).await.status, StatusCode::BAD_REQUEST);
    }


    #[sqlx::test]
    async fn visits_can_be_bounded_to_a_day_and_their_times_listed(db: SqlitePool) {
        let (app, _, token, _) = device_app_with_mailer(db.clone()).await;
        for (key, at) in [("a", "2026-11-28T23:30:00Z"), ("b", "2026-11-29T12:00:00Z"), ("c", "2026-11-29T18:00:00Z"), ("d", "2026-11-30T01:00:00Z")] {
            device_post(&app, "/api/device/visits", &token, json!({ "visit_key": key, "started_at": at })).await;
        }
        assert_eq!(get(&app, "/api/visits/times?from=2026-11-29T00:00:00.000Z&to=2026-11-30T00:00:00.000Z", None).await.status, StatusCode::UNAUTHORIZED);
        let me = signed_in(&app, &db, "fan@example.com", "viewer").await;
        let v: serde_json::Value = serde_json::from_str(
            &get(&app, "/api/visits/times?from=2026-11-29T00:00:00.000Z&to=2026-11-30T00:00:00.000Z", Some(&me)).await.body,
        )
        .unwrap();
        assert_eq!(v["times"], json!(["2026-11-29T12:00:00.000Z", "2026-11-29T18:00:00.000Z"]));
        // One day's visits, newest first.
        let v: serde_json::Value = serde_json::from_str(
            &get(&app, "/api/visits?after=2026-11-29T00:00:00.000Z&before=2026-11-30T00:00:00.000Z", Some(&me)).await.body,
        )
        .unwrap();
        let starts: Vec<_> = v["visits"].as_array().unwrap().iter().map(|v| v["started_at"].as_str().unwrap()).collect();
        assert_eq!(starts, ["2026-11-29T18:00:00.000Z", "2026-11-29T12:00:00.000Z"]);
    }

    #[sqlx::test]
    async fn the_pi_checks_in_and_admins_hear_about_an_outage_once(db: SqlitePool) {
        let (app, _, token, mailer) = device_app_with_mailer(db.clone()).await;
        let admin = signed_in(&app, &db, "boss@example.com", "admin").await;
        // Not set up yet: no status.
        let v: serde_json::Value = serde_json::from_str(&get(&app, "/api/cameras", Some(&admin)).await.body).unwrap();
        assert_eq!(v["cameras"][0]["checked_in_at"], serde_json::Value::Null);
        assert_eq!(device_post(&app, "/api/device/heartbeat", "fkd_nope", json!({ "streaming": true })).await.0, StatusCode::UNAUTHORIZED);

        // Streaming: both times set.
        assert_eq!(device_post(&app, "/api/device/heartbeat", &token, json!({ "streaming": true })).await.0, StatusCode::NO_CONTENT);
        let v: serde_json::Value = serde_json::from_str(&get(&app, "/api/cameras", Some(&admin)).await.body).unwrap();
        assert!(v["cameras"][0]["streaming_at"].is_string() && v["cameras"][0]["checked_in_at"].is_string());
        assert!(v["now"].is_string());

        // Video stopped two hours ago; the Pi still checks in.
        sqlx::query("UPDATE camera SET streaming_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now', '-2 hours')").execute(&db).await.unwrap();
        device_post(&app, "/api/device/heartbeat", &token, json!({ "streaming": false })).await;
        let state = AppState::new(db.clone(), &test_config()).unwrap();
        let state = AppState { mailer: mailer.clone(), ..state };
        crate::health::check(&state).await.unwrap();
        let mail = mailer.last_sent_to(Some("boss@example.com")).unwrap();
        assert_eq!(mail.subject, "fukurō: Owl box — no video from the camera");
        // A second check: no second email for the same outage.
        crate::health::check(&state).await.unwrap();
        assert_eq!(mailer.sent_count(), 1);
    }

    // --- About this camera ----------------------------------------------------

    async fn post_bytes(app: &Router, path: &str, bytes: Vec<u8>, cookie: &str) -> Res {
        let req = Request::post(path)
            .header(header::COOKIE, cookie)
            .header(header::ORIGIN, "http://localhost:3000")
            .header(header::CONTENT_TYPE, "image/jpeg")
            .body(Body::from(bytes))
            .unwrap();
        send(app, req).await
    }

    #[sqlx::test]
    async fn admins_write_about_text_and_add_photos_everyone_reads_it(db: SqlitePool) {
        let (app, storage, _token) = device_app(db.clone()).await;
        invite(&db, "boss@example.com", "admin").await;
        let viewer = signed_in(&app, &db, "fan@example.com", "viewer").await;
        let locked = sign_in_as(&app, "boss@example.com", false).await;
        let boss = sign_in_as(&app, "boss@example.com", true).await;
        let jpeg = [&[0xFF, 0xD8, 0xFF, 0xE0][..], &[0u8; 2000]].concat();

        assert_eq!(get(&app, "/api/cameras/1/about", None).await.status, StatusCode::UNAUTHORIZED);
        let v: serde_json::Value = serde_json::from_str(&get(&app, "/api/cameras/1/about", Some(&viewer)).await.body).unwrap();
        assert_eq!(v["markdown"], "");
        assert_eq!(v["photos"], json!([]));

        // Viewers can't edit; admins need the passkey check.
        let text = json!({ "markdown": "A **screech owl** box.\n\n![East side](photo:1)" });
        assert_eq!(post_json(&app, "/api/admin/cameras/1/about", text.clone(), Some(&viewer)).await.status, StatusCode::FORBIDDEN);
        assert_eq!(post_json(&app, "/api/admin/cameras/1/about", text.clone(), Some(&locked)).await.status, StatusCode::FORBIDDEN);
        assert_eq!(post_bytes(&app, "/api/admin/cameras/1/photos", jpeg.clone(), &viewer).await.status, StatusCode::FORBIDDEN);

        let res = post_bytes(&app, "/api/admin/cameras/1/photos", jpeg.clone(), &boss).await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
        let photo: serde_json::Value = serde_json::from_str(&res.body).unwrap();
        assert_eq!(photo["id"], 1);
        let key: String = sqlx::query_scalar("SELECT object_key FROM camera_photo").fetch_one(&db).await.unwrap();
        assert!(key.starts_with("cameras/owl-box/about/") && key.ends_with(".jpg"), "{key}");
        assert_eq!(storage.size(&key).await.unwrap(), Some(2004));
        // Not an image (e.g. SVG, which can carry scripts): refused.
        let svg = b"<svg onload=alert(1)>".to_vec();
        assert_eq!(post_bytes(&app, "/api/admin/cameras/1/photos", svg, &boss).await.status, StatusCode::BAD_REQUEST);

        assert_eq!(post_json(&app, "/api/admin/cameras/1/about", text, Some(&boss)).await.status, StatusCode::NO_CONTENT);
        let v: serde_json::Value = serde_json::from_str(&get(&app, "/api/cameras/1/about", Some(&viewer)).await.body).unwrap();
        assert!(v["markdown"].as_str().unwrap().contains("![East side](photo:1)"));
        assert_eq!(v["photos"][0]["id"], 1);
        assert!(v["photos"][0]["url"].as_str().unwrap().contains("about/"));
        let too_long = json!({ "markdown": "x".repeat(20_001) });
        assert_eq!(post_json(&app, "/api/admin/cameras/1/about", too_long, Some(&boss)).await.status, StatusCode::BAD_REQUEST);
        assert_eq!(post_json(&app, "/api/admin/cameras/9/about", json!({ "markdown": "" }), Some(&boss)).await.status, StatusCode::NOT_FOUND);

        // Deleting removes it from the bucket too.
        assert_eq!(post(&app, "/api/admin/cameras/1/photos/1/delete", Some(&boss), Some("http://localhost:3000")).await.status, StatusCode::NO_CONTENT);
        assert_eq!(storage.size(&key).await.unwrap(), None);
        let v: serde_json::Value = serde_json::from_str(&get(&app, "/api/cameras/1/about", Some(&viewer)).await.body).unwrap();
        assert_eq!(v["photos"], json!([]));
    }

    #[sqlx::test]
    async fn renaming_a_camera_changes_its_name_everywhere_including_alert_emails(db: SqlitePool) {
        let (app, _, token, mailer) = device_app_with_mailer(db.clone()).await;
        invite(&db, "boss@example.com", "admin").await;
        let viewer = signed_in(&app, &db, "fan@example.com", "viewer").await;
        let boss = sign_in_as(&app, "boss@example.com", true).await;
        let rename = |name: &str| json!({ "name": name });

        assert_eq!(post_json(&app, "/api/admin/cameras/1/name", rename("Hacked"), Some(&viewer)).await.status, StatusCode::FORBIDDEN);
        let res = post_json(&app, "/api/admin/cameras/1/name", rename("  Screech   Owl  House "), Some(&boss)).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.body);
        assert!(res.body.contains(r#""name":"Screech Owl House""#), "whitespace tidied: {}", res.body);
        assert_eq!(post_json(&app, "/api/admin/cameras/1/name", rename("   "), Some(&boss)).await.status, StatusCode::BAD_REQUEST);
        assert_eq!(post_json(&app, "/api/admin/cameras/1/name", rename(&"x".repeat(61)), Some(&boss)).await.status, StatusCode::BAD_REQUEST);
        assert_eq!(post_json(&app, "/api/admin/cameras/9/name", rename("Nope"), Some(&boss)).await.status, StatusCode::NOT_FOUND);
        crate::device::create_camera(&db, "garden", "Garden").await.unwrap();
        assert_eq!(post_json(&app, "/api/admin/cameras/2/name", rename("screech owl house"), Some(&boss)).await.status, StatusCode::CONFLICT);

        // Shown everywhere: camera status, About, alert settings, visits, and alert emails.
        for path in ["/api/cameras", "/api/cameras/1/about", "/api/alerts"] {
            assert!(get(&app, path, Some(&viewer)).await.body.contains("Screech Owl House"), "{path}");
        }
        turn_on_email_alerts(&db, "fan@example.com").await;
        start_visit(&app, &token, "v1").await;
        assert!(get(&app, "/api/visits", Some(&viewer)).await.body.contains(r#""camera":"Screech Owl House""#));
        assert!(mailer.last_sent_to(Some("fan@example.com")).unwrap().subject.contains("Screech Owl House"));
        let audit: String = sqlx::query_scalar("SELECT target FROM audit_log WHERE action = 'camera.rename'").fetch_one(&db).await.unwrap();
        assert_eq!(audit, "1: Owl box → Screech Owl House");
    }

    #[sqlx::test]
    async fn admins_set_a_location_viewers_see_time_and_weather_but_not_coordinates(db: SqlitePool) {
        let (url, _, _) = crate::conditions::tests::fake_open_meteo().await;
        let mut config = test_config();
        config.weather_url = url;
        let app = app_with(db.clone(), &config);
        crate::device::create_camera(&db, "owl-box", "Owl box").await.unwrap();
        sqlx::query("UPDATE camera SET timezone = 'America/Chicago'").execute(&db).await.unwrap();
        invite(&db, "boss@example.com", "admin").await;
        let viewer = signed_in(&app, &db, "fan@example.com", "viewer").await;
        let boss = sign_in_as(&app, "boss@example.com", true).await;

        // No location yet: the time zone, but no weather.
        let v: serde_json::Value = serde_json::from_str(&get(&app, "/api/cameras/1/conditions", Some(&viewer)).await.body).unwrap();
        assert_eq!(v, json!({ "timezone": "America/Chicago", "weather": null }));
        assert_eq!(get(&app, "/api/cameras/1/conditions", None).await.status, StatusCode::UNAUTHORIZED);

        // Only stepped-up admins set it, and only valid coordinates.
        let here = json!({ "latitude": 40.788581234, "longitude": -73.966101234 });
        assert_eq!(post_json(&app, "/api/admin/cameras/1/location", here.clone(), Some(&viewer)).await.status, StatusCode::FORBIDDEN);
        assert_eq!(get(&app, "/api/admin/cameras/1/location", Some(&viewer)).await.status, StatusCode::FORBIDDEN);
        for bad in [json!({ "latitude": 91, "longitude": 0 }), json!({ "latitude": 40, "longitude": null })] {
            assert_eq!(post_json(&app, "/api/admin/cameras/1/location", bad, Some(&boss)).await.status, StatusCode::BAD_REQUEST);
        }
        let res = post_json(&app, "/api/admin/cameras/1/location", here, Some(&boss)).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.body);
        let v: serde_json::Value = serde_json::from_str(&res.body).unwrap();
        assert_eq!(v["latitude"], 40.78858, "stored to ~1 m");
        assert_eq!(v["timezone"], "America/New_York", "time zone follows the location");

        // Viewers: weather and time zone, never the coordinates.
        let body = get(&app, "/api/cameras/1/conditions", Some(&viewer)).await.body;
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["timezone"], "America/New_York");
        assert_eq!(v["weather"], json!({ "temperature_c": 4.5, "weather_code": 61, "is_day": false }));
        assert!(!body.contains("40.7") && !body.contains("73.9"), "{body}");

        // Clearing the location: no weather; the time zone stays.
        post_json(&app, "/api/admin/cameras/1/location", json!({ "latitude": null, "longitude": null }), Some(&boss)).await;
        let v: serde_json::Value = serde_json::from_str(&get(&app, "/api/cameras/1/conditions", Some(&viewer)).await.body).unwrap();
        assert_eq!(v, json!({ "timezone": "America/New_York", "weather": null }));
    }

    // --- Live view ---------------------------------------------------------------

    async fn device_request(app: &Router, req: axum::http::request::Builder, token: &str, body: Vec<u8>) -> Res {
        send(app, req.header(header::AUTHORIZATION, format!("Bearer {token}")).body(Body::from(body)).unwrap()).await
    }

    #[sqlx::test]
    async fn a_viewer_asks_the_pi_streams_and_viewers_play_from_memory(db: SqlitePool) {
        let (app, _, token) = device_app(db.clone()).await;
        let viewer = signed_in(&app, &db, "fan@example.com", "viewer").await;
        assert_eq!(post(&app, "/api/cameras/1/live/watch", None, Some("http://localhost:3000")).await.status, StatusCode::UNAUTHORIZED);
        assert_eq!(get(&app, "/api/cameras/1/live/index.m3u8", None).await.status, StatusCode::UNAUTHORIZED);
        assert_eq!(device_request(&app, Request::get("/api/device/live?wait=0"), "fkd_nope", vec![]).await.status, StatusCode::UNAUTHORIZED);

        // Nobody watching: the Pi's poll says no.
        let res = device_request(&app, Request::get("/api/device/live?wait=0"), &token, vec![]).await;
        assert_eq!(res.body, r#"{"wanted":false}"#);

        // A viewer presses "Watch live"; the Pi's (waiting) poll says yes.
        let poll = {
            let (app, token) = (app.clone(), token.clone());
            tokio::spawn(async move { device_request(&app, Request::get("/api/device/live?wait=10"), &token, vec![]).await })
        };
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let res = post(&app, "/api/cameras/1/live/watch", Some(&viewer), Some("http://localhost:3000")).await;
        assert!(res.body.contains(r#""status":"starting""#), "{}", res.body);
        assert_eq!(poll.await.unwrap().body, r#"{"wanted":true}"#);
        assert_eq!(get(&app, "/api/cameras/1/live/index.m3u8", Some(&viewer)).await.status, StatusCode::NOT_FOUND, "nothing yet");

        // The Pi sends chunks; viewers get a playlist and the chunks.
        let chunk = |n: u8| vec![0x47, n, 0, 0];
        for n in 0..3 {
            let res = device_request(&app, Request::post("/api/device/live/segment?session=s1&duration=2.0"), &token, chunk(n)).await;
            assert_eq!(res.body, r#"{"wanted":true}"#);
        }
        let not_ts = device_request(&app, Request::post("/api/device/live/segment?session=s1&duration=2.0"), &token, b"<html>".to_vec()).await;
        assert_eq!(not_ts.status, StatusCode::BAD_REQUEST);
        let res = get(&app, "/api/cameras/1/live/index.m3u8", Some(&viewer)).await;
        assert_eq!(res.status, StatusCode::OK);
        assert_eq!(res.headers[header::CONTENT_TYPE], "application/vnd.apple.mpegurl");
        assert!(res.body.contains("#EXT-X-MEDIA-SEQUENCE:0\n") && res.body.contains("\n2.ts\n"), "{}", res.body);
        let seg = get(&app, "/api/cameras/1/live/2.ts", Some(&viewer)).await;
        assert_eq!(seg.status, StatusCode::OK);
        assert_eq!(seg.headers[header::CONTENT_TYPE], "video/mp2t");
        assert_eq!(get(&app, "/api/cameras/1/live/2.ts", None).await.status, StatusCode::UNAUTHORIZED);
        assert!(post(&app, "/api/cameras/1/live/watch", Some(&viewer), Some("http://localhost:3000")).await.body.contains(r#""status":"live""#));
    }

    // --- Share links -------------------------------------------------------------

    fn token_of(url: &str) -> String {
        url.rsplit("/s/").next().unwrap().to_owned()
    }

    #[sqlx::test]
    async fn share_links_open_without_signing_in_until_revoked_expired_or_the_sharer_leaves(db: SqlitePool) {
        let (app, storage, _) = device_app(db.clone()).await;
        let [a, b] = two_stills(&db, &storage, [100, 100]).await;
        let fan = signed_in(&app, &db, "fan@example.com", "viewer").await;
        let other = signed_in(&app, &db, "other@example.com", "viewer").await;
        let boss = signed_in(&app, &db, "boss@example.com", "admin").await;

        assert_eq!(post_json(&app, &format!("/api/media/{a}/share"), json!({}), None).await.status, StatusCode::UNAUTHORIZED);
        let res = post_json(&app, &format!("/api/media/{a}/share"), json!({}), Some(&fan)).await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.body);
        let link: serde_json::Value = serde_json::from_str(&res.body).unwrap();
        let url = link["url"].as_str().unwrap();
        assert!(url.starts_with("http://localhost:3000/s/"), "{url}");
        let token = token_of(url);
        assert_eq!(token.len(), 22);
        let expires: String = sqlx::query_scalar("SELECT expires_at FROM share_link").fetch_one(&db).await.unwrap();
        let days = (expires.parse::<jiff::Timestamp>().unwrap() - jiff::Timestamp::now()).as_secs_f64() / 86400.0;
        assert!((6.99..=7.0).contains(&days), "7 days: {days}");
        let stored: String = sqlx::query_scalar("SELECT token_hash FROM share_link").fetch_one(&db).await.unwrap();
        assert!(!stored.contains(&token), "only a hash is stored");

        // Anyone with the link — no sign-in — sees it and can download it.
        let res = get(&app, &format!("/api/share/{token}"), None).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.body);
        assert_eq!(res.headers["x-robots-tag"], "noindex");
        let shown: serde_json::Value = serde_json::from_str(&res.body).unwrap();
        assert_eq!(shown["kind"], "still");
        assert_eq!(shown["title"], "A moment at Owl box");
        assert_eq!(shown["camera"], "Owl box");
        assert!(shown["url"].as_str().unwrap().contains("/k0"));
        assert!(shown["download_url"].as_str().unwrap().contains("response-content-disposition=attachment"));
        assert_eq!(get(&app, "/api/share/AAAAAAAAAAAAAAAAAAAAAA", None).await.status, StatusCode::NOT_FOUND);

        // The page itself carries link-preview tags; its picture is a fresh
        // signed URL each time, served from fukurō's own address.
        let page = get(&app, &format!("/s/{token}"), None).await;
        assert_eq!(page.status, StatusCode::OK);
        assert!(page.body.contains(r#"<meta property="og:title" content="A moment at Owl box">"#), "{}", page.body);
        assert!(page.body.contains(&format!(r#"<meta property="og:image" content="http://localhost:3000/s/{token}/preview.jpg">"#)));
        assert!(page.body.contains(r#"<meta name="robots" content="noindex">"#));
        let pic = get(&app, &format!("/s/{token}/preview.jpg"), None).await;
        assert_eq!(pic.status, StatusCode::FOUND);
        assert!(pic.headers[header::LOCATION].to_str().unwrap().contains("/k0"));
        // A made-up link: the plain page (no tags), and no picture.
        let plain = get(&app, "/s/AAAAAAAAAAAAAAAAAAAAAA", None).await;
        assert!(!plain.body.contains("og:title") && plain.body.contains("noindex"));
        assert_eq!(get(&app, "/s/AAAAAAAAAAAAAAAAAAAAAA/preview.jpg", None).await.status, StatusCode::NOT_FOUND);

        // Lists: mine, and all for admins only. Opens aren't counted.
        let mine: serde_json::Value = serde_json::from_str(&get(&app, "/api/shares", Some(&fan)).await.body).unwrap();
        assert_eq!(mine["links"][0]["active"], true);
        assert!(mine["links"][0].get("views").is_none());
        assert!(!get(&app, "/api/shares", Some(&fan)).await.body.contains(&token), "tokens are never listed");
        let theirs: serde_json::Value = serde_json::from_str(&get(&app, "/api/shares", Some(&other)).await.body).unwrap();
        assert_eq!(theirs["links"], json!([]));
        assert_eq!(get(&app, "/api/admin/shares", Some(&fan)).await.status, StatusCode::FORBIDDEN);
        assert!(get(&app, "/api/admin/shares", Some(&boss)).await.body.contains("fan@example.com"));

        // The storage budget keeps shared media: over budget, the unshared one goes.
        crate::retention::set_budget(&db, 150).await.unwrap();
        crate::retention::enforce(&db, &storage).await.unwrap();
        let left: Vec<i64> = sqlx::query_scalar("SELECT id FROM media").fetch_all(&db).await.unwrap();
        assert_eq!(left, [a], "b ({b}) evicted, the shared one kept");

        // Revoking: not by someone else; by the creator, yes — then it's gone.
        let id = link["id"].as_i64().unwrap();
        assert_eq!(post_json(&app, &format!("/api/shares/{id}/revoke"), json!({}), Some(&other)).await.status, StatusCode::FORBIDDEN);
        assert_eq!(post_json(&app, &format!("/api/shares/{id}/revoke"), json!({}), Some(&fan)).await.status, StatusCode::NO_CONTENT);
        assert_eq!(get(&app, &format!("/api/share/{token}"), None).await.status, StatusCode::NOT_FOUND);
        assert!(!get(&app, &format!("/s/{token}"), None).await.body.contains("og:image"), "no preview once off");
        assert_eq!(get(&app, &format!("/s/{token}/preview.jpg"), None).await.status, StatusCode::NOT_FOUND);

        // Expired links, and links from people who lost access, stop working.
        let fresh = |app: Router, cookie: String| async move {
            let res = post_json(&app, &format!("/api/media/{a}/share"), json!({}), Some(&cookie)).await;
            token_of(serde_json::from_str::<serde_json::Value>(&res.body).unwrap()["url"].as_str().unwrap())
        };
        let t = fresh(app.clone(), fan.clone()).await;
        sqlx::query("UPDATE share_link SET expires_at = '2000-01-01T00:00:00.000Z' WHERE revoked_at IS NULL").execute(&db).await.unwrap();
        assert_eq!(get(&app, &format!("/api/share/{t}"), None).await.status, StatusCode::NOT_FOUND, "expired");
        let t = fresh(app.clone(), fan.clone()).await;
        assert_eq!(get(&app, &format!("/api/share/{t}"), None).await.status, StatusCode::OK);
        sqlx::query("UPDATE app_user SET deactivated_at = 'x' WHERE email = 'fan@example.com'").execute(&db).await.unwrap();
        assert_eq!(get(&app, &format!("/api/share/{t}"), None).await.status, StatusCode::NOT_FOUND, "sharer deactivated");
    }

    #[sqlx::test]
    async fn a_shared_clip_previews_with_its_visits_first_still_and_downloads_as_mp4(db: SqlitePool) {
        let (app, storage, _) = device_app(db.clone()).await;
        let [_still, _] = two_stills(&db, &storage, [100, 100]).await;
        storage.fake_put("clip.mp4", 5000);
        let clip: i64 = sqlx::query_scalar("INSERT INTO media (visit_id, kind, object_key, content_type, bytes, captured_at)
             VALUES ((SELECT max(id) FROM visit), 'departure_clip', 'clip.mp4', 'video/mp4', 5000, '2026-01-01T00:00:05.000Z') RETURNING id")
            .fetch_one(&db).await.unwrap();
        let fan = signed_in(&app, &db, "fan@example.com", "viewer").await;
        let res = post_json(&app, &format!("/api/media/{clip}/share"), json!({}), Some(&fan)).await;
        let token = token_of(serde_json::from_str::<serde_json::Value>(&res.body).unwrap()["url"].as_str().unwrap());
        let shown: serde_json::Value = serde_json::from_str(&get(&app, &format!("/api/share/{token}"), None).await.body).unwrap();
        assert_eq!(shown["title"], "A departure from Owl box");
        assert_eq!(shown["content_type"], "video/mp4");
        assert!(shown["filename"].as_str().unwrap().ends_with(".mp4"));
        let pic = get(&app, &format!("/s/{token}/preview.jpg"), None).await;
        assert!(pic.headers[header::LOCATION].to_str().unwrap().contains("/k0"), "the visit's first still");
    }

    #[sqlx::test]
    async fn motion_alone_never_alerts_the_first_detection_does_once(db: SqlitePool) {
        let (app, _, token, mailer) = device_app_with_mailer(db.clone()).await;
        invite(&db, "fan@example.com", "viewer").await;
        turn_on_email_alerts(&db, "fan@example.com").await;
        let visit = |detected: bool, ended: Option<&str>| {
            json!({ "visit_key": "flicker", "started_at": "2026-12-05T15:27:33Z", "ended_at": ended, "detected": detected })
        };
        // Motion only (light through the hole): a visit, but no alert.
        device_post(&app, "/api/device/visits", &token, visit(false, None)).await;
        assert_eq!(mailer.sent_count(), 0);
        // Later in the same visit, Frigate detects an animal: one alert.
        device_post(&app, "/api/device/visits", &token, visit(true, None)).await;
        assert_eq!(mailer.sent_count(), 1);
        assert!(mailer.last_sent().unwrap().body.starts_with("An animal was spotted"));
        // Further updates (more detections, the end) don't alert again.
        device_post(&app, "/api/device/visits", &token, visit(true, Some("2026-12-05T15:35:03Z"))).await;
        device_post(&app, "/api/device/visits", &token, visit(false, Some("2026-12-05T15:35:03Z"))).await;
        assert_eq!(mailer.sent_count(), 1);
        let detected: Option<String> = sqlx::query_scalar("SELECT detected_at FROM visit").fetch_one(&db).await.unwrap();
        assert!(detected.is_some(), "kept once set");
    }

    #[sqlx::test]
    async fn visits_can_be_limited_to_those_with_an_animal(db: SqlitePool) {
        let (app, _, token) = device_app(db.clone()).await;
        for (key, at, detected) in [("owl", "2026-12-05T10:00:00Z", true), ("flicker", "2026-12-05T11:00:00Z", false)] {
            device_post(&app, "/api/device/visits", &token, json!({ "visit_key": key, "started_at": at, "detected": detected })).await;
        }
        let me = signed_in(&app, &db, "fan@example.com", "viewer").await;
        let all: serde_json::Value = serde_json::from_str(&get(&app, "/api/visits", Some(&me)).await.body).unwrap();
        assert_eq!(all["visits"].as_array().unwrap().len(), 2);
        assert_eq!(all["visits"][0]["detected"], false);
        let animals: serde_json::Value = serde_json::from_str(&get(&app, "/api/visits?detected=1", Some(&me)).await.body).unwrap();
        let starts: Vec<_> = animals["visits"].as_array().unwrap().iter().map(|v| v["started_at"].as_str().unwrap()).collect();
        assert_eq!(starts, ["2026-12-05T10:00:00.000Z"]);
        let range = "from=2026-12-05T00:00:00.000Z&to=2026-12-06T00:00:00.000Z";
        let t: serde_json::Value = serde_json::from_str(&get(&app, &format!("/api/visits/times?{range}&detected=1"), Some(&me)).await.body).unwrap();
        assert_eq!(t["times"].as_array().unwrap().len(), 1);
        let t: serde_json::Value = serde_json::from_str(&get(&app, &format!("/api/visits/times?{range}"), Some(&me)).await.body).unwrap();
        assert_eq!(t["times"].as_array().unwrap().len(), 2);
    }

    #[sqlx::test]
    async fn admins_delete_a_visit_with_its_media_and_share_links_but_not_if_pinned(db: SqlitePool) {
        let (app, storage, _) = device_app(db.clone()).await;
        let [a, b] = two_stills(&db, &storage, [100, 100]).await; // both in visit 1
        invite(&db, "boss@example.com", "admin").await;
        let viewer = signed_in(&app, &db, "fan@example.com", "viewer").await;
        let locked = sign_in_as(&app, "boss@example.com", false).await;
        let boss = sign_in_as(&app, "boss@example.com", true).await;
        post_json(&app, &format!("/api/media/{a}/share"), json!({}), Some(&viewer)).await;
        let delete = "/api/admin/visits/1/delete";

        assert_eq!(post_json(&app, delete, json!({}), None).await.status, StatusCode::UNAUTHORIZED);
        assert_eq!(post_json(&app, delete, json!({}), Some(&viewer)).await.status, StatusCode::FORBIDDEN);
        assert_eq!(post_json(&app, delete, json!({}), Some(&locked)).await.status, StatusCode::FORBIDDEN, "passkey check");

        // Pinned media keep the visit.
        post_json(&app, &format!("/api/media/{b}/pin"), json!({}), Some(&viewer)).await;
        let res = post_json(&app, delete, json!({}), Some(&boss)).await;
        assert_eq!(res.status, StatusCode::CONFLICT);
        assert!(res.body.contains("Unpin it first"), "{}", res.body);
        post_json(&app, &format!("/api/media/{b}/unpin"), json!({}), Some(&viewer)).await;

        assert_eq!(post_json(&app, delete, json!({}), Some(&boss)).await.status, StatusCode::NO_CONTENT);
        let left: (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM visit), (SELECT count(*) FROM media), (SELECT count(*) FROM share_link)",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(left, (0, 0, 0), "visit, media and share links gone");
        assert_eq!(storage.size("k0").await.unwrap(), None, "files gone from the bucket");
        let audit: (Option<i64>, String) = sqlx::query_as("SELECT actor_user_id, target FROM audit_log WHERE action = 'visit.delete'")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(audit.1, "1");
        assert!(audit.0.is_some(), "who did it");
        assert_eq!(post_json(&app, delete, json!({}), Some(&boss)).await.status, StatusCode::NOT_FOUND);
    }

    #[sqlx::test]
    async fn strong_motion_after_dark_alerts_once_by_day_it_does_not(db: SqlitePool) {
        let (app, _, token, mailer) = device_app_with_mailer(db.clone()).await;
        sqlx::query("UPDATE camera SET latitude = 40.78, longitude = -73.97, timezone = 'America/New_York'").execute(&db).await.unwrap();
        invite(&db, "fan@example.com", "viewer").await;
        turn_on_email_alerts(&db, "fan@example.com").await;
        let report = |key: &str, start: &str, strong: Option<&str>, detected: bool| {
            json!({ "visit_key": key, "started_at": start, "strong_motion_at": strong, "detected": detected })
        };
        // The owl in the entrance hole at 5:36 AM (dark): alert, no detection needed.
        device_post(&app, "/api/device/visits", &token, report("owl", "2026-12-12T10:36:04Z", None, false)).await;
        assert_eq!(mailer.sent_count(), 0, "a visit alone doesn't alert");
        device_post(&app, "/api/device/visits", &token, report("owl", "2026-12-12T10:36:04Z", Some("2026-12-12T10:36:19Z"), false)).await;
        assert_eq!(mailer.sent_count(), 1);
        assert!(mailer.last_sent().unwrap().body.starts_with("Something moved in the nest box after dark."));
        // A later detection in the same visit: no second alert.
        device_post(&app, "/api/device/visits", &token, report("owl", "2026-12-12T10:36:04Z", None, true)).await;
        assert_eq!(mailer.sent_count(), 1);

        // Strong motion at noon (sunbeams): no alert, and not an "animal" visit.
        sqlx::query("UPDATE alert_pref SET last_alert_at = NULL").execute(&db).await.unwrap(); // lift the daily cap
        device_post(&app, "/api/device/visits", &token, report("sun", "2026-12-12T17:00:00Z", Some("2026-12-12T17:00:05Z"), false)).await;
        assert_eq!(mailer.sent_count(), 1);
        let me = signed_in(&app, &db, "viewer@example.com", "viewer").await;
        let animals: serde_json::Value = serde_json::from_str(&get(&app, "/api/visits?detected=1", Some(&me)).await.body).unwrap();
        let keys: Vec<_> = animals["visits"].as_array().unwrap().iter().map(|v| v["started_at"].as_str().unwrap()).collect();
        assert_eq!(keys, ["2026-12-12T10:36:04.000Z"], "only the night visit counts as an animal");
        assert_eq!(animals["visits"][0]["night_motion"], true);

        let bad = report("x", "2026-12-12T10:36:04Z", Some("yesterday"), false);
        assert_eq!(device_post(&app, "/api/device/visits", &token, bad).await.0, StatusCode::BAD_REQUEST);
    }
}
