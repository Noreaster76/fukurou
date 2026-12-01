//! Reading from Frigate's HTTP API (on the Pi's private Docker network).

use std::time::Duration;

use anyhow::{Context, bail};
use serde::Deserialize;

use crate::tracker::Segment;

pub struct Frigate {
    base: String,
    camera: String,
    http: reqwest::Client,
}

impl Frigate {
    pub fn new(base: &str, camera: &str) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(120)).build()?;
        Ok(Self { base: base.trim_end_matches('/').to_owned(), camera: camera.to_owned(), http })
    }

    async fn get(&self, path: &str) -> anyhow::Result<reqwest::Response> {
        let url = format!("{}{path}", self.base);
        let res = self.http.get(&url).send().await.with_context(|| format!("GET {url}"))?;
        if !res.status().is_success() {
            bail!("Frigate answered {} to GET {path}", res.status());
        }
        Ok(res)
    }

    /// Is Frigate receiving video from the camera right now?
    pub async fn streaming(&self) -> anyhow::Result<bool> {
        let stats: serde_json::Value = self.get("/api/stats").await?.json().await?;
        let fps = stats["cameras"][&self.camera]["camera_fps"].as_f64().unwrap_or(0.0);
        Ok(fps > 0.0)
    }

    /// Recording segments overlapping [after, before] (Unix seconds).
    pub async fn segments(&self, after: f64, before: f64) -> anyhow::Result<Vec<Segment>> {
        let path = format!("/api/{}/recordings?after={after:.0}&before={before:.0}", self.camera);
        Ok(self.get(&path).await?.json().await?)
    }

    /// An MP4 of [from, to], cut from the recordings (no re-encoding).
    pub async fn clip(&self, from: f64, to: f64) -> anyhow::Result<Vec<u8>> {
        let path = format!("/api/{}/start/{:.0}/end/{:.0}/clip.mp4", self.camera, from.floor(), to.ceil());
        let bytes = self.get(&path).await?.bytes().await?;
        if bytes.len() < 1024 {
            bail!("Frigate returned an unusably small clip ({} bytes) for {path}", bytes.len());
        }
        Ok(bytes.to_vec())
    }

    /// A JPEG of the recorded frame at `at`.
    pub async fn still(&self, at: f64) -> anyhow::Result<Vec<u8>> {
        let path = format!("/api/{}/recordings/{at:.2}/snapshot.jpg", self.camera);
        Ok(self.get(&path).await?.bytes().await?.to_vec())
    }

    /// The most common thing Frigate's detector saw during [from, to], if
    /// anything (e.g. "bird", "cat"). Motion-only visits have none.
    pub async fn label(&self, from: f64, to: f64) -> anyhow::Result<Option<String>> {
        #[derive(Deserialize)]
        struct Review {
            data: ReviewData,
        }
        #[derive(Deserialize)]
        struct ReviewData {
            #[serde(default)]
            objects: Vec<String>,
        }
        let path = format!("/api/review?cameras={}&after={:.0}&before={:.0}&limit=100", self.camera, from - 5.0, to + 5.0);
        let reviews: Vec<Review> = self.get(&path).await?.json().await?;
        let mut counts: Vec<(String, usize)> = Vec::new();
        for object in reviews.into_iter().flat_map(|r| r.data.objects) {
            match counts.iter_mut().find(|(o, _)| *o == object) {
                Some((_, n)) => *n += 1,
                None => counts.push((object, 1)),
            }
        }
        Ok(counts.into_iter().max_by_key(|(_, n)| *n).map(|(o, _)| o))
    }
}
