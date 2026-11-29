//! Sending email.
//!
//! Production sends through the Gmail API from the owner's Gmail account,
//! which an admin connects once ("Connect Gmail" → Google consent with the
//! send-only `gmail.send` scope). The resulting refresh token is stored
//! encrypted in `email_sender`. Development and tests use a log backend that
//! records messages instead of sending them.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::{STANDARD, URL_SAFE}};
use serde::Deserialize;
use sqlx::SqlitePool;

use crate::crypto::Keys;

#[derive(Clone, Debug, PartialEq)]
pub struct Email {
    pub to: String,
    pub subject: String,
    pub body: String,
}

#[derive(Clone)]
pub enum Mailer {
    Gmail(Arc<Gmail>),
    /// Keeps sent messages in memory (and logs them). Dev and tests.
    Log(Arc<Mutex<Vec<Email>>>),
}

impl Mailer {
    pub fn log() -> Self {
        Mailer::Log(Arc::default())
    }

    pub async fn send(&self, email: Email) -> anyhow::Result<()> {
        validate(&email)?;
        match self {
            Mailer::Gmail(gmail) => gmail.send(&email).await,
            Mailer::Log(outbox) => {
                tracing::info!(to = %email.to, subject = %email.subject, "email (log backend):\n{}", email.body);
                outbox.lock().unwrap().push(email);
                Ok(())
            }
        }
    }

    /// The most recent message (log backend only) — for tests.
    #[cfg(test)]
    pub fn last_sent(&self) -> Option<Email> {
        self.last_sent_to(None)
    }

    /// The most recent message, optionally only those to `to` (log backend).
    pub fn last_sent_to(&self, to: Option<&str>) -> Option<Email> {
        match self {
            Mailer::Log(outbox) => {
                outbox.lock().unwrap().iter().rev().find(|e| to.is_none_or(|t| e.to.eq_ignore_ascii_case(t))).cloned()
            }
            Mailer::Gmail(_) => None,
        }
    }

    #[cfg(test)]
    pub fn sent_count(&self) -> usize {
        match self {
            Mailer::Log(outbox) => outbox.lock().unwrap().len(),
            Mailer::Gmail(_) => 0,
        }
    }
}

/// Refuse anything that could smuggle extra headers into the message.
fn validate(email: &Email) -> anyhow::Result<()> {
    for (field, value) in [("to", &email.to), ("subject", &email.subject)] {
        ensure!(!value.contains(['\r', '\n']), "line break in email {field}");
    }
    ensure!(email.to.contains('@'), "bad recipient");
    Ok(())
}

// ---------------------------------------------------------------------------
// Gmail
// ---------------------------------------------------------------------------

pub struct Gmail {
    db: SqlitePool,
    keys: Keys,
    client_id: String,
    client_secret: String,
    http: reqwest::Client,
    /// Short-lived access token (≈1 h), refreshed from the stored refresh token.
    access: tokio::sync::Mutex<Option<(String, Instant)>>,
}

impl Gmail {
    pub fn new(db: SqlitePool, keys: Keys, client_id: String, client_secret: String) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self { db, keys, client_id, client_secret, http, access: Default::default() })
    }

    /// Which Gmail address mail is sent from, if one is connected.
    pub async fn sender(&self) -> anyhow::Result<Option<String>> {
        Ok(sqlx::query_scalar("SELECT email FROM email_sender WHERE id = 1").fetch_optional(&self.db).await?)
    }

    /// Store (or replace) the connected Gmail account.
    pub async fn connect(&self, email: &str, refresh_token: &str, by_user_id: i64) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO email_sender (id, email, refresh_token_enc, connected_by_user_id) VALUES (1, ?, ?, ?)
             ON CONFLICT (id) DO UPDATE SET email = excluded.email, refresh_token_enc = excluded.refresh_token_enc,
               connected_by_user_id = excluded.connected_by_user_id,
               connected_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        )
        .bind(email)
        .bind(self.keys.encrypt(refresh_token)?)
        .bind(by_user_id)
        .execute(&self.db)
        .await?;
        *self.access.lock().await = None;
        Ok(())
    }

    /// Forget the connected account. Returns its refresh token (decrypted),
    /// so the caller can ask Google to revoke it; `None` if nothing was
    /// connected.
    pub async fn disconnect(&self) -> anyhow::Result<Option<(String, String)>> {
        let row: Option<(String, String)> =
            sqlx::query_as("DELETE FROM email_sender WHERE id = 1 RETURNING email, refresh_token_enc")
                .fetch_optional(&self.db)
                .await?;
        *self.access.lock().await = None;
        row.map(|(email, sealed)| Ok((email, self.keys.decrypt(&sealed)?))).transpose()
    }

    /// Tell Google to revoke a token (best effort: the stored copy is already
    /// gone, so a failure here only leaves an unusable grant on Google's side
    /// until the owner removes it in their Google account settings).
    pub async fn revoke(&self, token: &str) {
        let result = self.http.post("https://oauth2.googleapis.com/revoke").form(&[("token", token)]).send().await;
        match result {
            Ok(res) if res.status().is_success() => tracing::info!("Gmail permission revoked at Google"),
            Ok(res) => tracing::warn!(status = %res.status(), "Google didn't confirm the revocation"),
            Err(err) => tracing::warn!(%err, "couldn't reach Google to revoke the Gmail permission"),
        }
    }

    async fn access_token(&self) -> anyhow::Result<(String, String)> {
        let (sender, sealed): (String, String) =
            sqlx::query_as("SELECT email, refresh_token_enc FROM email_sender WHERE id = 1")
                .fetch_optional(&self.db)
                .await?
                .ok_or_else(|| anyhow!("no Gmail account connected (an admin must connect one)"))?;
        let mut cached = self.access.lock().await;
        if let Some((token, expires)) = cached.as_ref() {
            if Instant::now() < *expires {
                return Ok((sender, token.clone()));
            }
        }
        #[derive(Deserialize)]
        struct TokenResponse {
            access_token: String,
            expires_in: u64,
        }
        let res = self
            .http
            .post("https://oauth2.googleapis.com/token")
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", &self.keys.decrypt(&sealed)?),
                ("client_id", &self.client_id),
                ("client_secret", &self.client_secret),
            ])
            .send()
            .await
            .context("contacting Google's token endpoint")?;
        if !res.status().is_success() {
            bail!("Google refused to refresh the Gmail token ({}); reconnect Gmail", res.status());
        }
        let token: TokenResponse = res.json().await?;
        // Refresh a minute early to be safe.
        let expires = Instant::now() + Duration::from_secs(token.expires_in.saturating_sub(60));
        *cached = Some((token.access_token.clone(), expires));
        Ok((sender, token.access_token))
    }

    async fn send(&self, email: &Email) -> anyhow::Result<()> {
        let (sender, token) = self.access_token().await?;
        let raw = URL_SAFE.encode(mime_message(&sender, email));
        let res = self
            .http
            .post("https://gmail.googleapis.com/gmail/v1/users/me/messages/send")
            .bearer_auth(token)
            .json(&serde_json::json!({ "raw": raw }))
            .send()
            .await
            .context("contacting the Gmail API")?;
        if !res.status().is_success() {
            bail!("Gmail API refused the message ({})", res.status());
        }
        Ok(())
    }
}

/// A minimal RFC 5322 message: UTF-8 plain text, base64-encoded so any
/// characters (é, 🦉) survive.
fn mime_message(from: &str, email: &Email) -> String {
    let subject = format!("=?UTF-8?B?{}?=", STANDARD.encode(&email.subject));
    let body = STANDARD.encode(&email.body);
    // Wrap the base64 body at 76 characters per line, as MIME requires.
    let body: Vec<&str> = body.as_bytes().chunks(76).map(|c| std::str::from_utf8(c).unwrap()).collect();
    format!(
        "From: fukurou <{from}>\r\nTo: {to}\r\nSubject: {subject}\r\nMIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=\"UTF-8\"\r\nContent-Transfer-Encoding: base64\r\n\r\n{body}\r\n",
        to = email.to,
        body = body.join("\r\n"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[sqlx::test]
    async fn gmail_connect_then_disconnect(db: SqlitePool) {
        let gmail = Gmail::new(db.clone(), Keys::random(), "id".into(), "secret".into()).unwrap();
        assert_eq!(gmail.disconnect().await.unwrap(), None);
        gmail.connect("owner@gmail.com", "refresh-123", 1).await.ok();
        // (connect needs a real user for the foreign key; insert one and retry)
        sqlx::query("INSERT INTO app_user (id, email, role) VALUES (1, 'owner@gmail.com', 'admin')").execute(&db).await.unwrap();
        gmail.connect("owner@gmail.com", "refresh-123", 1).await.unwrap();
        assert_eq!(gmail.sender().await.unwrap().as_deref(), Some("owner@gmail.com"));
        let stored: String = sqlx::query_scalar("SELECT refresh_token_enc FROM email_sender").fetch_one(&db).await.unwrap();
        assert!(!stored.contains("refresh-123"), "stored encrypted");
        let gone = gmail.disconnect().await.unwrap();
        assert_eq!(gone, Some(("owner@gmail.com".into(), "refresh-123".into())));
        assert_eq!(gmail.sender().await.unwrap(), None);
    }

    fn email(to: &str, subject: &str) -> Email {
        Email { to: to.into(), subject: subject.into(), body: "Hoot 🦉".into() }
    }

    #[tokio::test]
    async fn header_injection_is_refused() {
        let mailer = Mailer::log();
        assert!(mailer.send(email("a@example.com\r\nBcc: evil@example.com", "hi")).await.is_err());
        assert!(mailer.send(email("a@example.com", "hi\nBcc: evil@example.com")).await.is_err());
        assert_eq!(mailer.sent_count(), 0);
        mailer.send(email("a@example.com", "hi")).await.unwrap();
        assert_eq!(mailer.sent_count(), 1);
    }

    #[test]
    fn mime_encodes_unicode_subject_and_body() {
        let msg = mime_message("owner@gmail.com", &email("a@example.com", "Owl café 🦉"));
        assert!(msg.starts_with("From: fukurou <owner@gmail.com>\r\nTo: a@example.com\r\n"));
        assert!(msg.contains(&format!("Subject: =?UTF-8?B?{}?=", STANDARD.encode("Owl café 🦉"))));
        assert!(msg.ends_with(&format!("{}\r\n", STANDARD.encode("Hoot 🦉"))));
    }
}
