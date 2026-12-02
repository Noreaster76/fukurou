//! Live view: when a viewer wants to watch, stream the camera to the cloud
//! app in 2-second chunks until nobody does.
//!
//! The relay keeps a long poll open to the cloud app (outbound, like
//! everything else). When it says "wanted", ffmpeg reads Frigate's restream
//! of the camera — video copied as is (the camera sends a keyframe every 2
//! s), audio converted to AAC (browsers can't play the camera's G.711) — and
//! writes chunks, reporting each finished one on stdout. Each is uploaded,
//! then deleted. The cloud app answers each upload with whether anyone is
//! still watching; when not, ffmpeg is stopped.

use std::{path::Path, sync::Arc, time::Duration};

use anyhow::{Context, bail};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

use crate::cloud::Cloud;

/// No chunk for this long: the camera isn't sending video; give up this try.
const STALL: Duration = Duration::from_secs(20);

/// ffmpeg's arguments for `source`: an RTSP URL (Frigate's restream), or
/// `lavfi:<video filter>` — a generated test pattern with a tone, for
/// developing without a camera.
pub fn ffmpeg_args(source: &str) -> Vec<String> {
    let mut args: Vec<&str> = vec!["-nostdin", "-loglevel", "error"];
    let input;
    if let Some(pattern) = source.strip_prefix("lavfi:") {
        input = pattern.to_owned();
        args.extend(["-re", "-f", "lavfi", "-i", &input, "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=16000"]);
        args.extend(["-map", "0:v", "-map", "1:a", "-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency"]);
        args.extend(["-pix_fmt", "yuv420p", "-force_key_frames", "expr:gte(t,n_forced*2)"]);
    } else {
        args.extend(["-rtsp_transport", "tcp", "-i", source, "-map", "0:v:0", "-map", "0:a:0?", "-c:v", "copy"]);
    }
    args.extend(["-c:a", "aac", "-ar", "16000", "-ac", "1", "-b:a", "32k"]);
    args.extend(["-f", "segment", "-segment_time", "2", "-segment_format", "mpegts", "-reset_timestamps", "0"]);
    args.extend(["-segment_list", "pipe:1", "-segment_list_type", "csv", "seg%05d.ts"]);
    args.into_iter().map(str::to_owned).collect()
}

/// A finished chunk, as ffmpeg reports it: "seg00004.ts,8.439,10.439".
pub fn parse_line(line: &str) -> Option<(String, f64)> {
    let mut parts = line.trim().split(',');
    let (file, start, end) = (parts.next()?, parts.next()?.parse::<f64>().ok()?, parts.next()?.parse::<f64>().ok()?);
    let safe = file.starts_with("seg") && file.ends_with(".ts") && !file.contains('/');
    (safe && end > start).then(|| (file.to_owned(), end - start))
}

/// Forever: wait for a viewer, stream while wanted, repeat.
pub async fn run(cloud: Arc<Cloud>, source: String) {
    loop {
        match cloud.live_wanted(25).await {
            Ok(true) => {
                tracing::info!("live view: someone is watching; streaming");
                match stream(&cloud, &source).await {
                    Ok(()) => tracing::info!("live view: nobody is watching any more; stopped"),
                    Err(err) => {
                        tracing::warn!(err = format!("{err:#}"), "live view stopped; will retry if still wanted");
                        tokio::time::sleep(Duration::from_secs(3)).await;
                    }
                }
            }
            Ok(false) => {}
            Err(err) => {
                tracing::warn!(err = format!("{err:#}"), "live view: couldn't reach the cloud app; retrying");
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }
    }
}

/// One run of ffmpeg, until nobody is watching (Ok) or it fails.
async fn stream(cloud: &Cloud, source: &str) -> anyhow::Result<()> {
    let dir = std::env::temp_dir().join("fukurou-live");
    let _ = tokio::fs::remove_dir_all(&dir).await;
    tokio::fs::create_dir_all(&dir).await?;
    let session = session_id();
    let mut ffmpeg = Command::new("ffmpeg")
        .args(ffmpeg_args(source))
        .current_dir(&dir)
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("starting ffmpeg")?;
    let mut lines = BufReader::new(ffmpeg.stdout.take().unwrap()).lines();
    loop {
        let line = match tokio::time::timeout(STALL, lines.next_line()).await {
            Err(_) => bail!("no video from the camera for {} s", STALL.as_secs()),
            Ok(Ok(Some(line))) => line,
            Ok(Ok(None)) => bail!("ffmpeg stopped ({})", ffmpeg.wait().await?),
            Ok(Err(err)) => return Err(err).context("reading ffmpeg's output"),
        };
        let Some((file, duration)) = parse_line(&line) else { continue };
        let path = dir.join(&file);
        let bytes = tokio::fs::read(&path).await.with_context(|| format!("reading {file}"))?;
        let _ = tokio::fs::remove_file(&path).await;
        match cloud.live_segment(&session, duration, bytes).await {
            Ok(true) => {}
            Ok(false) => {
                let _ = ffmpeg.kill().await;
                cleanup(&dir).await;
                return Ok(());
            }
            // A dropped chunk is a brief glitch for viewers; keep going.
            Err(err) => tracing::warn!(err = format!("{err:#}"), "live chunk upload failed"),
        }
    }
}

async fn cleanup(dir: &Path) {
    let _ = tokio::fs::remove_dir_all(dir).await;
}

/// Distinguishes one ffmpeg run from the next (not a secret).
fn session_id() -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:x}-{:x}", nanos, std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_are_read_from_ffmpegs_report() {
        assert_eq!(parse_line("seg00004.ts,8.439000,10.439000"), Some(("seg00004.ts".into(), 2.0)));
        assert_eq!(parse_line("seg00006.ts,12.439,13.814\n").map(|(_, d)| (d * 1000.0).round()), Some(1375.0));
        assert_eq!(parse_line("../etc/passwd,0,2"), None, "only our own chunk files");
        assert_eq!(parse_line("garbage"), None);
    }

    #[test]
    fn the_camera_is_copied_not_re_encoded() {
        let args = ffmpeg_args("rtsp://frigate:8554/owl_box_main").join(" ");
        assert!(args.contains("-rtsp_transport tcp -i rtsp://frigate:8554/owl_box_main"), "{args}");
        assert!(args.contains("-c:v copy") && args.contains("-c:a aac"), "{args}");
        assert!(args.contains("-segment_time 2") && args.ends_with("seg%05d.ts"), "{args}");
        let test = ffmpeg_args("lavfi:testsrc2=size=640x360:rate=8").join(" ");
        assert!(test.contains("-f lavfi -i testsrc2=size=640x360:rate=8") && test.contains("libx264"), "{test}");
    }
}
