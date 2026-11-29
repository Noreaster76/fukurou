//! Configuration, read once at startup from environment variables.
//! Locally these come from cloud/.env (see .env.example); on Fly.io from
//! fly.toml [env] and `fly secrets`.

use anyhow::{Context, bail};

pub struct Config {
    /// SQLite database, e.g. sqlite://data/fukurou.db (relative to the
    /// working directory) or sqlite:///data/fukurou.db (absolute, on Fly).
    pub database_url: String,
    /// Port to listen on.
    pub port: u16,
    pub db_max_connections: u32,
    /// Directory holding the built SvelteKit app (web/build).
    pub web_dir: String,
    /// True in production: enables HSTS, Secure cookies, and other
    /// HTTPS-only behavior.
    pub production: bool,
    /// The site's public origin, e.g. https://fukurou.fly.dev — used for the
    /// Google redirect URL and to reject cross-site requests. No trailing slash.
    pub public_url: String,
    /// "Sign in with Google". `None` disables it (e.g. in tests).
    pub google: Option<GoogleConfig>,
    /// Development/test-only sign-in shortcut (`/api/auth/dev-login`), so
    /// browser tests can sign in without Google. Refused in production.
    pub dev_login: bool,
}

pub struct GoogleConfig {
    pub client_id: String,
    pub client_secret: String,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        // Load cloud/.env if present (local development only; never required).
        load_dotenv(".env");

        let database_url = std::env::var("DATABASE_URL").context("DATABASE_URL is not set")?;
        let port = match std::env::var("PORT") {
            Ok(p) => p.parse().context("PORT must be a number")?,
            Err(_) => 3000,
        };
        let production = match std::env::var("APP_ENV").as_deref() {
            Ok("production") => true,
            Ok("development") | Err(_) => false,
            Ok(other) => bail!("APP_ENV must be 'production' or 'development', not {other:?}"),
        };
        let public_url = match std::env::var("PUBLIC_URL") {
            Ok(url) => url.trim_end_matches('/').to_owned(),
            Err(_) if production => bail!("PUBLIC_URL must be set in production"),
            Err(_) => format!("http://localhost:{port}"),
        };
        let google = match (non_empty("GOOGLE_CLIENT_ID"), non_empty("GOOGLE_CLIENT_SECRET")) {
            (Some(client_id), Some(client_secret)) => Some(GoogleConfig { client_id, client_secret }),
            (None, None) => None,
            _ => bail!("set both GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET, or neither"),
        };
        let dev_login = std::env::var("DEV_LOGIN").as_deref() == Ok("1");
        if production && dev_login {
            bail!("DEV_LOGIN must never be enabled in production");
        }
        Ok(Self {
            database_url,
            port,
            // SQLite allows one writer at a time; a few connections is plenty.
            db_max_connections: 5,
            web_dir: std::env::var("WEB_DIR").unwrap_or_else(|_| "web/build".into()),
            production,
            public_url,
            google,
            dev_login,
        })
    }
}

fn non_empty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

/// Minimal .env loader: KEY=VALUE lines, `#` comments. Variables already set in
/// the real environment win.
fn load_dotenv(path: &str) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            if std::env::var_os(key).is_none() {
                // SAFETY: called at startup, before any other threads exist.
                unsafe { std::env::set_var(key, value.trim()) };
            }
        }
    }
}
