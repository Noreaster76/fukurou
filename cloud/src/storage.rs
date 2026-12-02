//! Object storage (the private Tigris bucket): signed URLs and object checks.
//!
//! Video never passes through this server. The Pi uploads straight to the
//! bucket with a short-lived signed PUT URL, and browsers download with
//! short-lived signed GET URLs. Signing happens locally (no network call);
//! only `size` and `delete` talk to the bucket.
//!
//! Tests and local development use an in-memory fake with the same API.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, bail};
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};
use url::Url;

/// How long an upload URL stays valid.
pub const UPLOAD_URL_TTL: Duration = Duration::from_secs(5 * 60);
/// How long a viewing/download URL stays valid.
pub const VIEW_URL_TTL: Duration = Duration::from_secs(60 * 60);

#[derive(Clone)]
pub enum Storage {
    S3(Arc<S3>),
    /// In-memory stand-in: object key → size in bytes (tests).
    #[cfg_attr(not(test), allow(dead_code))]
    Fake(Arc<Mutex<HashMap<String, u64>>>),
}

pub struct S3 {
    bucket: Bucket,
    credentials: Credentials,
    http: reqwest::Client,
}

impl Storage {
    /// From the environment `fly storage create` sets up: BUCKET_NAME,
    /// AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_REGION. The endpoint is
    /// S3_ENDPOINT, defaulting to Tigris; S3_PATH_STYLE=1 addresses the
    /// bucket as `endpoint/bucket/key` (local S3 servers) rather than
    /// `bucket.endpoint/key`. `None` when no bucket is configured.
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let Ok(name) = std::env::var("BUCKET_NAME") else {
            return Ok(None);
        };
        let key = std::env::var("AWS_ACCESS_KEY_ID").context("BUCKET_NAME is set but AWS_ACCESS_KEY_ID isn't")?;
        let secret =
            std::env::var("AWS_SECRET_ACCESS_KEY").context("BUCKET_NAME is set but AWS_SECRET_ACCESS_KEY isn't")?;
        let region = std::env::var("AWS_REGION").unwrap_or_else(|_| "auto".into());
        let endpoint = std::env::var("S3_ENDPOINT").unwrap_or_else(|_| "https://fly.storage.tigris.dev".into());
        let style = if std::env::var("S3_PATH_STYLE").is_ok_and(|v| v == "1") { UrlStyle::Path } else { UrlStyle::VirtualHost };
        let bucket = Bucket::new(endpoint.parse().context("S3_ENDPOINT")?, style, name, region)?;
        let http = reqwest::Client::builder().timeout(Duration::from_secs(20)).build()?;
        Ok(Some(Storage::S3(Arc::new(S3 { bucket, credentials: Credentials::new(key, secret), http }))))
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn fake() -> Self {
        Storage::Fake(Arc::default())
    }

    /// A URL the holder can PUT one object to, for `UPLOAD_URL_TTL`.
    pub fn upload_url(&self, key: &str) -> Url {
        match self {
            Storage::S3(s3) => s3.bucket.put_object(Some(&s3.credentials), key).sign(UPLOAD_URL_TTL),
            Storage::Fake(_) => fake_url("put", key),
        }
    }

    /// A URL to view/download one object, for `VIEW_URL_TTL`.
    pub fn view_url(&self, key: &str) -> Url {
        match self {
            Storage::S3(s3) => s3.bucket.get_object(Some(&s3.credentials), key).sign(VIEW_URL_TTL),
            Storage::Fake(_) => fake_url("get", key),
        }
    }

    /// Like `view_url`, but the browser saves the file as `filename`
    /// instead of showing it.
    pub fn download_url(&self, key: &str, filename: &str) -> Url {
        let disposition = format!("attachment; filename=\"{filename}\"");
        match self {
            Storage::S3(s3) => {
                let mut action = s3.bucket.get_object(Some(&s3.credentials), key);
                action.query_mut().insert("response-content-disposition", disposition);
                action.sign(VIEW_URL_TTL)
            }
            Storage::Fake(_) => {
                let mut url = fake_url("get", key);
                url.query_pairs_mut().append_pair("response-content-disposition", &disposition);
                url
            }
        }
    }

    /// The object's size, or `None` if it doesn't exist.
    pub async fn size(&self, key: &str) -> anyhow::Result<Option<u64>> {
        match self {
            Storage::S3(s3) => {
                let url = s3.bucket.head_object(Some(&s3.credentials), key).sign(Duration::from_secs(60));
                let res = s3.http.head(url).send().await.context("checking an object in the bucket")?;
                match res.status().as_u16() {
                    // Read the Content-Length *header*: reqwest's
                    // `content_length()` describes the response body, which
                    // for HEAD is always empty (it reported every object as
                    // 0 bytes).
                    200 => Ok(res.headers().get("content-length").and_then(|v| v.to_str().ok()?.parse().ok())),
                    404 => Ok(None),
                    status => bail!("bucket answered {status} to HEAD {key}"),
                }
            }
            Storage::Fake(objects) => Ok(objects.lock().unwrap().get(key).copied()),
        }
    }

    /// Upload `bytes` from this server (for small files such as admins'
    /// photos; the Pi uploads video directly with `upload_url`).
    pub async fn put(&self, key: &str, bytes: Vec<u8>, content_type: &str) -> anyhow::Result<()> {
        match self {
            Storage::S3(s3) => {
                let url = s3.bucket.put_object(Some(&s3.credentials), key).sign(Duration::from_secs(60));
                let res = s3
                    .http
                    .put(url)
                    .header("content-type", content_type)
                    .body(bytes)
                    .send()
                    .await
                    .context("uploading to the bucket")?;
                if !res.status().is_success() {
                    bail!("bucket answered {} to PUT {key}", res.status());
                }
                Ok(())
            }
            Storage::Fake(objects) => {
                objects.lock().unwrap().insert(key.to_owned(), bytes.len() as u64);
                Ok(())
            }
        }
    }

    pub async fn delete(&self, key: &str) -> anyhow::Result<()> {
        match self {
            Storage::S3(s3) => {
                let url = s3.bucket.delete_object(Some(&s3.credentials), key).sign(Duration::from_secs(60));
                let res = s3.http.delete(url).send().await.context("deleting an object in the bucket")?;
                if !(res.status().is_success() || res.status().as_u16() == 404) {
                    bail!("bucket answered {} to DELETE {key}", res.status());
                }
                Ok(())
            }
            Storage::Fake(objects) => {
                objects.lock().unwrap().remove(key);
                Ok(())
            }
        }
    }

    /// Fake only: pretend an object of `bytes` was uploaded.
    #[cfg(test)]
    pub fn fake_put(&self, key: &str, bytes: u64) {
        if let Storage::Fake(objects) = self {
            objects.lock().unwrap().insert(key.to_owned(), bytes);
        }
    }
}

fn fake_url(op: &str, key: &str) -> Url {
    let mut url = Url::parse("https://fake-storage.invalid/").unwrap();
    url.set_path(key);
    url.query_pairs_mut().append_pair("op", op);
    url
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real S3 code path against a tiny local server that answers HEAD
    /// like a bucket does (headers only). Regression test: the size must come
    /// from the Content-Length header, not the (empty) HEAD body.
    #[tokio::test]
    async fn size_reads_content_length_from_a_head_response() {
        use axum::{Router, http::StatusCode, routing::head};
        let app = Router::new()
            .route("/b/present.jpg", head(|| async { ([("content-length", "191234")], "") }))
            .route("/b/missing.jpg", head(|| async { StatusCode::NOT_FOUND }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let bucket = Bucket::new(format!("http://{addr}").parse().unwrap(), UrlStyle::Path, "b", "auto").unwrap();
        let storage = Storage::S3(Arc::new(S3 {
            bucket,
            credentials: Credentials::new("tid_test", "tsec_test"),
            http: reqwest::Client::new(),
        }));
        assert_eq!(storage.size("present.jpg").await.unwrap(), Some(191_234));
        assert_eq!(storage.size("missing.jpg").await.unwrap(), None);
    }

    #[test]
    fn signed_urls_are_scoped_and_expire() {
        let bucket = Bucket::new("https://fly.storage.tigris.dev".parse().unwrap(), UrlStyle::VirtualHost, "b", "auto").unwrap();
        let storage = Storage::S3(Arc::new(S3 {
            bucket,
            credentials: Credentials::new("tid_test", "tsec_test"),
            http: reqwest::Client::new(),
        }));
        let put = storage.upload_url("clips/1/a.mp4");
        assert_eq!(put.host_str(), Some("b.fly.storage.tigris.dev"));
        assert_eq!(put.path(), "/clips/1/a.mp4");
        let q: HashMap<_, _> = put.query_pairs().into_owned().collect();
        assert_eq!(q["X-Amz-Expires"], "300");
        assert!(q.contains_key("X-Amz-Signature"));
        assert!(!put.as_str().contains("tsec_test"), "the secret never appears in a URL");
        let get = storage.view_url("clips/1/a.mp4");
        let q: HashMap<_, _> = get.query_pairs().into_owned().collect();
        assert_eq!(q["X-Amz-Expires"], "3600");
    }
}
