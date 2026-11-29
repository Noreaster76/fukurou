//! Web Push: notifications to people's phones and browsers.
//!
//! A browser that agrees to notifications gives us a subscription: a push
//! service URL (Google's, Apple's, Mozilla's…) plus keys for encrypting to
//! it. To notify, we encrypt a small JSON message for that browser and POST
//! it to the push service, signed with our VAPID key (so the service knows
//! it's really us). The push service can't read the message.
//!
//! The VAPID private key is VAPID_PRIVATE_KEY (base64url, 32 bytes; make one
//! with `fukurou-cloud generate-vapid-key`). Without it — development and
//! tests — a random key is used for the run.

use std::time::Duration;

use anyhow::{Context, anyhow};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::json;
use web_push_native::{
    Auth, WebPushBuilder,
    jwt_simple::algorithms::{ECDSAP256PublicKeyLike, ES256KeyPair},
    p256::PublicKey,
};

use crate::routes::AppState;

#[derive(Clone)]
pub struct Push {
    key_pair: std::sync::Arc<ES256KeyPair>,
    /// The public key browsers need to subscribe (base64url, uncompressed P-256).
    pub public_key: String,
    /// Who to contact about our pushes (VAPID "subject"): the site's URL.
    contact: String,
    http: reqwest::Client,
}

pub struct Subscription {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Delivered,
    /// The browser unsubscribed or the subscription expired (404/410).
    Gone,
}

impl Push {
    pub fn new(private_key: Option<&str>, site_url: &str) -> anyhow::Result<Self> {
        let key_pair = match private_key {
            Some(k) => ES256KeyPair::from_bytes(&URL_SAFE_NO_PAD.decode(k.trim()).context("VAPID_PRIVATE_KEY isn't base64url")?)
                .map_err(|e| anyhow!("VAPID_PRIVATE_KEY isn't a P-256 private key: {e}"))?,
            None => ES256KeyPair::generate(),
        };
        let public_key = URL_SAFE_NO_PAD.encode(
            key_pair.public_key().public_key().to_bytes_uncompressed(),
        );
        let http = reqwest::Client::builder().timeout(Duration::from_secs(15)).build()?;
        Ok(Self { key_pair: key_pair.into(), public_key, contact: site_url.to_owned(), http })
    }

    /// A fresh private key, base64url (for `generate-vapid-key`).
    pub fn generate_private_key() -> String {
        URL_SAFE_NO_PAD.encode(ES256KeyPair::generate().to_bytes())
    }

    pub async fn send(&self, sub: &Subscription, payload: &[u8]) -> anyhow::Result<Outcome> {
        let ua_public = PublicKey::from_sec1_bytes(&URL_SAFE_NO_PAD.decode(&sub.p256dh)?)
            .map_err(|_| anyhow!("subscription has a bad p256dh key"))?;
        let ua_auth = Auth::clone_from_slice(&URL_SAFE_NO_PAD.decode(&sub.auth)?);
        let request = WebPushBuilder::new(sub.endpoint.parse()?, ua_public, ua_auth)
            // Undelivered after a day, it's stale; drop it.
            .with_valid_duration(Duration::from_secs(24 * 60 * 60))
            .with_vapid(&self.key_pair, &self.contact)
            .build(payload.to_vec())
            .map_err(|e| anyhow!("building the push request: {e}"))?;
        let res = self.http.execute(reqwest::Request::try_from(request)?).await.context("sending a push")?;
        match res.status().as_u16() {
            200..=299 => Ok(Outcome::Delivered),
            404 | 410 => Ok(Outcome::Gone),
            status => Err(anyhow!("push service answered {status}")),
        }
    }
}

/// Notify all of a person's subscribed browsers; forget dead subscriptions.
pub async fn send_to_user(state: &AppState, user_id: i64, title: &str, body: &str, url: &str) {
    let subs = match sqlx::query_as!(
        Subscription,
        "SELECT endpoint, p256dh, auth FROM push_subscription WHERE user_id = ?",
        user_id
    )
    .fetch_all(&state.db)
    .await
    {
        Ok(subs) => subs,
        Err(err) => {
            tracing::error!(%err, "loading push subscriptions failed");
            return;
        }
    };
    let payload = json!({ "title": title, "body": body, "url": url }).to_string();
    for sub in subs {
        match state.push.send(&sub, payload.as_bytes()).await {
            Ok(Outcome::Delivered) => {}
            Ok(Outcome::Gone) => {
                let _ = sqlx::query!("DELETE FROM push_subscription WHERE endpoint = ?", sub.endpoint).execute(&state.db).await;
                tracing::info!(user_id, "removed an expired push subscription");
            }
            Err(err) => tracing::warn!(err = format!("{err:#}"), user_id, "push failed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, http::{HeaderMap, StatusCode}, routing::post};
    use std::sync::{Arc, Mutex};

    /// A browser's subscription keys, as a real browser would make them.
    fn browser_subscription(endpoint: String) -> Subscription {
        use web_push_native::p256::{SecretKey, elliptic_curve::sec1::ToEncodedPoint};
        let secret = SecretKey::random(&mut web_push_native::p256::elliptic_curve::rand_core::OsRng);
        let public = secret.public_key().to_encoded_point(false);
        Subscription {
            endpoint,
            p256dh: URL_SAFE_NO_PAD.encode(public.as_bytes()),
            auth: URL_SAFE_NO_PAD.encode([7u8; 16]),
        }
    }

    #[tokio::test]
    async fn sends_an_encrypted_vapid_signed_push_and_spots_dead_subscriptions() {
        // A stand-in push service that records what it receives.
        let seen: Arc<Mutex<Vec<(HeaderMap, usize)>>> = Arc::default();
        let log = seen.clone();
        let app = Router::new()
            .route("/live", post(move |headers: HeaderMap, body: axum::body::Bytes| {
                let log = log.clone();
                async move { log.lock().unwrap().push((headers, body.len())); StatusCode::CREATED }
            }))
            .route("/gone", post(|| async { StatusCode::GONE }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let push = Push::new(None, "https://fukurou.example").unwrap();
        assert_eq!(URL_SAFE_NO_PAD.decode(&push.public_key).unwrap().len(), 65, "uncompressed P-256 point");
        let payload = br#"{"title":"Owl!"}"#;
        let live = browser_subscription(format!("http://{addr}/live"));
        assert_eq!(push.send(&live, payload).await.unwrap(), Outcome::Delivered);
        let gone = browser_subscription(format!("http://{addr}/gone"));
        assert_eq!(push.send(&gone, payload).await.unwrap(), Outcome::Gone);

        let (headers, len) = seen.lock().unwrap().pop().unwrap();
        assert_eq!(headers["content-encoding"], "aes128gcm", "encrypted for the browser");
        assert!(len > payload.len(), "ciphertext, not the plain payload");
        let auth = headers["authorization"].to_str().unwrap();
        assert!(auth.starts_with("vapid t=") && auth.contains(&format!("k={}", push.public_key)), "{auth}");
        assert!(headers.contains_key("ttl"));
    }

    #[test]
    fn a_configured_key_round_trips() {
        let private = Push::generate_private_key();
        let a = Push::new(Some(&private), "https://x").unwrap();
        let b = Push::new(Some(&private), "https://x").unwrap();
        assert_eq!(a.public_key, b.public_key);
        assert!(Push::new(Some("not-a-key"), "https://x").is_err());
    }
}
