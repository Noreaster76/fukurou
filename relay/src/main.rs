//! fukurō relay: runs on the Pi next to Frigate.
//!
//! Every POLL seconds:
//!  1. ask Frigate which motion recordings exist since last time;
//!  2. let the tracker turn them into visit actions (start, stills, clips, end);
//!  3. append those to a job queue saved on disk;
//!  4. work through the queue in order — fetching clips/stills from Frigate
//!     and uploading them via the cloud's device API — retrying failures with
//!     backoff, so network outages and restarts lose nothing.
//!
//! It only ever makes outbound requests: to Frigate (local) and the cloud.

mod cloud;
mod frigate;
mod live;
mod tracker;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use tracing_subscriber::EnvFilter;

use cloud::{Cloud, Kind};
use frigate::Frigate;
use tracker::{Action, Settings, Tracker};

/// A job that keeps failing is dropped after this many tries (≈ a day with
/// backoff capped at 10 minutes), so one bad item can't block the queue.
const MAX_ATTEMPTS: u32 = 150;

#[derive(Serialize, Deserialize)]
struct Job {
    action: Action,
    attempts: u32,
    /// Don't retry before this time (Unix seconds).
    not_before: f64,
}

#[derive(Default, Serialize, Deserialize)]
struct State {
    tracker: Tracker,
    queue: VecDeque<Job>,
}

impl State {
    fn load(path: &Path) -> anyhow::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => serde_json::from_str(&text).context("reading the relay state file"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Write atomically (temp file + rename), so a crash can't corrupt it.
    fn save(&self, path: &Path) -> anyhow::Result<()> {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }
}

struct Config {
    frigate_url: String,
    camera: String,
    cloud_url: String,
    token: String,
    state_path: PathBuf,
    poll: Duration,
    min_motion: i64,
    start_motion: i64,
    strong_motion: i64,
    /// Live view's ffmpeg input (RELAY_LIVE_SOURCE; "off" disables it).
    live_source: String,
    /// Watch Frigate's recordings for visits (RELAY_RECORDINGS=0 turns it off,
    /// e.g. for developing live view without a camera).
    recordings: bool,
}

fn env(key: &str) -> anyhow::Result<String> {
    std::env::var(key).with_context(|| format!("{key} is not set"))
}

impl Config {
    fn from_env() -> anyhow::Result<Self> {
        Ok(Self {
            frigate_url: std::env::var("FRIGATE_URL").unwrap_or_else(|_| "http://frigate:5000".into()),
            camera: std::env::var("FRIGATE_CAMERA").unwrap_or_else(|_| "owl_box".into()),
            cloud_url: env("FUKUROU_CLOUD_URL")?,
            token: env("FUKUROU_DEVICE_TOKEN")?,
            state_path: std::env::var("RELAY_STATE").unwrap_or_else(|_| "/data/relay-state.json".into()).into(),
            poll: Duration::from_secs(std::env::var("RELAY_POLL_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(15)),
            // Defaults from three days of this camera's data (docs/design.md):
            // a resting owl or a departure scores 50–600; empty-box flicker
            // (insects, infrared noise) under 10.
            min_motion: std::env::var("RELAY_MIN_MOTION").ok().and_then(|s| s.parse().ok()).unwrap_or(10),
            start_motion: std::env::var("RELAY_START_MOTION").ok().and_then(|s| s.parse().ok()).unwrap_or(50),
            // An owl in the entrance hole scores 250–320; night-time flicker 50–75.
            strong_motion: std::env::var("RELAY_STRONG_MOTION").ok().and_then(|s| s.parse().ok()).unwrap_or(150),
            live_source: std::env::var("RELAY_LIVE_SOURCE").unwrap_or_else(|_| "rtsp://frigate:8554/owl_box_main".into()),
            recordings: std::env::var("RELAY_RECORDINGS").as_deref() != Ok("0"),
        })
    }
}

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64()
}

/// `fukurou-relay replay <recordings.json> [min_motion] [start_motion] [strong_motion]`:
/// run the tracker over saved Frigate recordings (from
/// `/api/<camera>/recordings?after=…&before=…`) and print the visits it would
/// make — for tuning the motion thresholds against real footage.
fn replay(args: &[String]) -> anyhow::Result<()> {
    let segments: Vec<tracker::Segment> = serde_json::from_str(&std::fs::read_to_string(&args[0])?)?;
    let arg = |i: usize, default: i64| args.get(i).and_then(|s| s.parse().ok()).unwrap_or(default);
    let settings = Settings {
        camera: "replay".into(),
        min_motion: arg(1, 10),
        start_motion: arg(2, 50),
        strong_motion: arg(3, 150),
        gap: tracker::GAP_SECS,
    };
    let mut sorted = segments.clone();
    sorted.sort_by(|a, b| a.end_time.total_cmp(&b.end_time));
    let mut t = Tracker::default();
    let mut actions = vec![];
    // Feed it as polling would: what's finished by each 15 s tick.
    let (first, last) = (sorted.first().map_or(0.0, |s| s.start_time), sorted.last().map_or(0.0, |s| s.end_time));
    t.seen_until = first - 1.0;
    let mut now = first;
    let mut i = 0;
    while now < last + tracker::GAP_SECS + 120.0 {
        let j = sorted.partition_point(|s| s.end_time + tracker::SETTLE_SECS <= now);
        actions.extend(t.observe(&settings, &sorted[i..j], now));
        i = j;
        now += 15.0;
    }
    let (mut visits, mut stills, mut clips, mut detected) = (0, 0, 0, 0);
    for a in &actions {
        match a {
            Action::EndVisit { start, end, .. } => {
                visits += 1;
                println!("visit {:.0} → {:.0} ({:.1} min)", start, end, (end - start) / 60.0);
            }
            Action::Still { .. } => stills += 1,
            Action::ArrivalClip { .. } | Action::DepartureClip { .. } => clips += 1,
            Action::Detected { .. } => detected += 1,
            Action::StrongMotion { at, .. } => println!("  strong motion at {at:.0}"),
            Action::StartVisit { .. } => {}
        }
        if let Action::DepartureClip { from, to, .. } = a {
            println!("  departure clip {from:.0} → {to:.0}");
        }
    }
    println!("{visits} visits ({detected} with an animal detected — those alert), {stills} stills, {clips} clips");
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("replay") {
        return replay(&args[1..]);
    }
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let config = Config::from_env()?;
    let frigate = Frigate::new(&config.frigate_url, &config.camera)?;
    let cloud = Cloud::new(&config.cloud_url, &config.token)?;
    let settings = Settings {
        camera: config.camera.clone(),
        min_motion: config.min_motion,
        start_motion: config.start_motion,
        strong_motion: config.strong_motion,
        gap: tracker::GAP_SECS,
    };

    let mut state = State::load(&config.state_path)?;
    if state.tracker.seen_until == 0.0 {
        // First run: start from now rather than uploading all past footage.
        state.tracker.seen_until = now();
        state.save(&config.state_path)?;
    }
    tracing::info!(camera = config.camera, queued = state.queue.len(), "relay started");

    // Check in with the cloud app about once a minute (camera health).
    let mut last_heartbeat: Option<tokio::time::Instant> = None;
    // Live view runs alongside, on its own connection.
    if config.live_source != "off" {
        let live_cloud = std::sync::Arc::new(Cloud::new(&config.cloud_url, &config.token)?);
        tokio::spawn(live::run(live_cloud, config.live_source.clone()));
        tracing::info!(source = config.live_source, "live view ready");
    }

    let mut tick = tokio::time::interval(config.poll);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = sigterm.recv() => break,
            _ = tokio::signal::ctrl_c() => break,
        }
        if !config.recordings {
            continue;
        }
        if let Err(err) = poll_once(&frigate, &settings, &mut state).await {
            tracing::warn!(err = format!("{err:#}"), "couldn't read from Frigate; will retry");
        }
        state.save(&config.state_path)?;
        if last_heartbeat.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
            last_heartbeat = Some(tokio::time::Instant::now());
            // Frigate unreachable counts as "no video": the Pi is up, the camera isn't seen.
            let streaming = frigate.streaming().await.unwrap_or_else(|err| {
                tracing::warn!(err = format!("{err:#}"), "couldn't read Frigate's stats");
                false
            });
            if let Err(err) = cloud.heartbeat(streaming).await {
                tracing::warn!(err = format!("{err:#}"), "check-in with the cloud app failed; will retry");
            }
        }
        work_queue(&frigate, &cloud, &mut state, &config.state_path).await?;
    }
    state.save(&config.state_path)?;
    tracing::info!("relay stopped");
    Ok(())
}

/// Read new segments from Frigate and queue the tracker's actions.
async fn poll_once(frigate: &Frigate, settings: &Settings, state: &mut State) -> anyhow::Result<()> {
    let now = now();
    // Ask for a little history too: segments appear only once complete.
    let segments = frigate.segments(state.tracker.seen_until - 60.0, now).await?;
    for action in state.tracker.observe(settings, &segments, now) {
        tracing::info!(?action, "queued");
        state.queue.push_back(Job { action, attempts: 0, not_before: 0.0 });
    }
    Ok(())
}

/// Run queued jobs in order until one fails or isn't due yet.
async fn work_queue(frigate: &Frigate, cloud: &Cloud, state: &mut State, path: &Path) -> anyhow::Result<()> {
    while let Some(job) = state.queue.front_mut() {
        if job.not_before > now() {
            break;
        }
        match run(frigate, cloud, &job.action).await {
            Ok(()) => {
                state.queue.pop_front();
            }
            Err(err) => {
                job.attempts += 1;
                let backoff = (10.0 * 2f64.powi(job.attempts.min(6) as i32)).min(600.0);
                job.not_before = now() + backoff;
                tracing::warn!(err = format!("{err:#}"), attempts = job.attempts, retry_in_secs = backoff, action = ?job.action, "job failed");
                if job.attempts >= MAX_ATTEMPTS {
                    tracing::error!(action = ?job.action, "giving up on job after {MAX_ATTEMPTS} attempts");
                    state.queue.pop_front();
                } else {
                    state.save(path)?;
                    break;
                }
            }
        }
        state.save(path)?;
    }
    Ok(())
}

async fn run(frigate: &Frigate, cloud: &Cloud, action: &Action) -> anyhow::Result<()> {
    match action {
        Action::StartVisit { key, start } => cloud.upsert_visit(key, *start, None, None, false, None).await,
        Action::Detected { key, start } => cloud.upsert_visit(key, *start, None, None, true, None).await,
        Action::StrongMotion { key, start, at } => cloud.upsert_visit(key, *start, None, None, false, Some(*at)).await,
        Action::Still { key, at } => cloud.upload(key, Kind::Still, frigate.still(*at).await?, *at).await,
        Action::ArrivalClip { key, from, to } => cloud.upload(key, Kind::ArrivalClip, frigate.clip(*from, *to).await?, *from).await,
        Action::DepartureClip { key, from, to } => {
            cloud.upload(key, Kind::DepartureClip, frigate.clip(*from, *to).await?, *from).await
        }
        Action::EndVisit { key, start, end } => {
            let label = frigate.label(*start, *end).await.unwrap_or_else(|err| {
                tracing::warn!(err = format!("{err:#}"), "couldn't read detection labels");
                None
            });
            cloud.upsert_visit(key, *start, Some(*end), label.as_deref(), false, None).await
        }
    }
}
