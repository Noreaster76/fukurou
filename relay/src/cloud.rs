//! Talking to the fukurō cloud app's device API (bearer device token).
//!
//! Uploads go straight to the bucket: ask the app for a signed URL, PUT the
//! file there, then ask the app to record it (it verifies the file landed).

use std::time::Duration;

use anyhow::{Context, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub struct Cloud {
    base: String,
    token: String,
    http: reqwest::Client,
}

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    ArrivalClip,
    DepartureClip,
    Still,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::ArrivalClip => "arrival_clip",
            Kind::DepartureClip => "departure_clip",
            Kind::Still => "still",
        }
    }
}

/// Unix seconds → RFC 3339 (UTC).
pub fn rfc3339(unix: f64) -> String {
    let nanos = (unix * 1e9) as i128;
    OffsetDateTime::from_unix_timestamp_nanos(nanos)
        .ok()
        .and_then(|t| t.format(&Rfc3339).ok())
        .unwrap_or_default()
}

impl Cloud {
    pub fn new(base: &str, token: &str) -> anyhow::Result<Self> {
        // Generous timeout: a one-minute 1080p clip is ~40 MB.
        let http = reqwest::Client::builder().timeout(Duration::from_secs(300)).build()?;
        Ok(Self { base: base.trim_end_matches('/').to_owned(), token: token.to_owned(), http })
    }

    async fn post(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        let res = self
            .http
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .with_context(|| format!("POST {path}"))?;
        let status = res.status();
        let body: Value = res.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            bail!("cloud answered {status} to POST {path}: {body}");
        }
        Ok(body)
    }

    /// Live view: wait (up to `wait_secs`) until a viewer wants to watch.
    pub async fn live_wanted(&self, wait_secs: u64) -> anyhow::Result<bool> {
        let path = format!("/api/device/live?wait={wait_secs}");
        let res = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .timeout(Duration::from_secs(wait_secs + 15))
            .send()
            .await
            .with_context(|| format!("GET {path}"))?;
        if !res.status().is_success() {
            bail!("cloud answered {} to GET {path}", res.status());
        }
        let body: Value = res.json().await?;
        Ok(body["wanted"].as_bool().unwrap_or(false))
    }

    /// Live view: upload one chunk; returns whether anyone still watches.
    pub async fn live_segment(&self, session: &str, duration: f64, bytes: Vec<u8>) -> anyhow::Result<bool> {
        let path = format!("/api/device/live/segment?session={session}&duration={duration:.3}");
        let res = self
            .http
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .header("content-type", "video/mp2t")
            .timeout(Duration::from_secs(20))
            .body(bytes)
            .send()
            .await
            .context("uploading a live chunk")?;
        if !res.status().is_success() {
            bail!("cloud answered {} to a live chunk", res.status());
        }
        let body: Value = res.json().await?;
        Ok(body["wanted"].as_bool().unwrap_or(false))
    }

    /// "Still here", and whether the camera's video is coming through.
    pub async fn heartbeat(&self, streaming: bool) -> anyhow::Result<()> {
        self.post("/api/device/heartbeat", json!({ "streaming": streaming })).await?;
        Ok(())
    }

    pub async fn upsert_visit(
        &self,
        key: &str,
        start: f64,
        end: Option<f64>,
        label: Option<&str>,
        detected: bool,
        strong_motion_at: Option<f64>,
    ) -> anyhow::Result<()> {
        self.post(
            "/api/device/visits",
            json!({ "visit_key": key, "started_at": rfc3339(start), "ended_at": end.map(rfc3339), "label": label,
                    "detected": detected, "strong_motion_at": strong_motion_at.map(rfc3339) }),
        )
        .await?;
        Ok(())
    }

    pub async fn upload(&self, key: &str, kind: Kind, bytes: Vec<u8>, captured_at: f64) -> anyhow::Result<()> {
        #[derive(Deserialize)]
        struct Upload {
            object_key: String,
            upload_url: String,
            content_type: String,
        }
        let up: Upload =
            serde_json::from_value(self.post("/api/device/uploads", json!({ "visit_key": key, "kind": kind.as_str() })).await?)?;
        let size = bytes.len();
        let res = self
            .http
            .put(&up.upload_url)
            .header("content-type", &up.content_type)
            .body(bytes)
            .send()
            .await
            .context("uploading to the bucket")?;
        if !res.status().is_success() {
            bail!("bucket answered {} to the upload", res.status());
        }
        self.post(
            "/api/device/media",
            json!({ "visit_key": key, "kind": kind.as_str(), "object_key": up.object_key, "captured_at": rfc3339(captured_at) }),
        )
        .await?;
        tracing::info!(visit = key, kind = kind.as_str(), size, "uploaded");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn rfc3339_formats_unix_seconds_in_utc() {
        assert_eq!(super::rfc3339(0.0), "1970-01-01T00:00:00Z");
        assert_eq!(super::rfc3339(1_795_977_908.5), "2026-11-29T18:45:08.5Z");
    }
}
