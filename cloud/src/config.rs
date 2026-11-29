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
    /// True in production: enables HSTS and other HTTPS-only behavior.
    pub production: bool,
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
        Ok(Self {
            database_url,
            port,
            // SQLite allows one writer at a time; a few connections is plenty.
            db_max_connections: 5,
            web_dir: std::env::var("WEB_DIR").unwrap_or_else(|_| "web/build".into()),
            production,
        })
    }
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
