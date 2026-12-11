use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::process::Command;

use crate::bundle::BundledTools;
use crate::media::{detect_hardware_encoder, MediaError};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Queued,
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobEntry {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub status: JobStatus,
    pub progress: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_path: Option<String>,
    pub created_at: u64,
}

/// Thread-safe async job queue tracking background exports, proxies, AI tasks, and scene detection.
#[derive(Clone, Default)]
pub struct JobQueue {
    next_seq: Arc<AtomicU64>,
    jobs: Arc<Mutex<Vec<JobEntry>>>,
    cancelled: Arc<Mutex<HashSet<String>>>,
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl JobQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue(&self, kind: impl Into<String>, label: impl Into<String>) -> JobEntry {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let entry = JobEntry {
            id: format!("job_{seq}"),
            kind: kind.into(),
            label: label.into(),
            status: JobStatus::Running,
            progress: 0.0,
            error: None,
            result_path: None,
            created_at: unix_ms(),
        };
        self.jobs.lock().unwrap().push(entry.clone());
        entry
    }

    pub fn update_progress(&self, id: &str, progress: f64) {
        let mut g = self.jobs.lock().unwrap();
        if let Some(j) = g.iter_mut().find(|j| j.id == id) {
            if matches!(j.status, JobStatus::Queued | JobStatus::Running) {
                j.status = JobStatus::Running;
                j.progress = progress.clamp(0.0, 1.0);
            }
        }
    }

    pub fn complete(&self, id: &str, result_path: Option<String>) {
        let mut g = self.jobs.lock().unwrap();
        if let Some(j) = g.iter_mut().find(|j| j.id == id) {
            if j.status != JobStatus::Cancelled {
                j.status = JobStatus::Done;
                j.progress = 1.0;
                j.result_path = result_path;
            }
        }
    }

    pub fn fail(&self, id: &str, error: impl Into<String>) {
        let mut g = self.jobs.lock().unwrap();
        if let Some(j) = g.iter_mut().find(|j| j.id == id) {
            if j.status != JobStatus::Cancelled {
                j.status = JobStatus::Failed;
                j.error = Some(error.into());
            }
        }
    }

    pub fn cancel(&self, id: &str) -> bool {
        self.cancelled.lock().unwrap().insert(id.to_string());
        let mut g = self.jobs.lock().unwrap();
        if let Some(j) = g.iter_mut().find(|j| j.id == id) {
            if matches!(j.status, JobStatus::Queued | JobStatus::Running) {
                j.status = JobStatus::Cancelled;
                return true;
            }
        }
        false
    }

    pub fn is_cancelled(&self, id: &str) -> bool {
        self.cancelled.lock().unwrap().contains(id)
    }

    pub fn list(&self) -> Vec<JobEntry> {
        self.jobs.lock().unwrap().clone()
    }

    pub fn snapshot_json(&self) -> Value {
        json!({ "jobs": self.list() })
    }
}

/// Generates a lightweight 720p editing proxy inside `out_dir`.
pub async fn generate_proxy(
    tools: &BundledTools,
    src_path: &Path,
    out_dir: &Path,
) -> Result<PathBuf, MediaError> {
    fs::create_dir_all(out_dir)
        .map_err(|e| MediaError::Failed("proxy_mkdir".into(), 1, e.to_string()))?;
    let stem = src_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("clip");
    let out_path = out_dir.join(format!("{stem}_proxy.mp4"));
    let hw = detect_hardware_encoder(tools).await;
    let vcodec = hw.h264.unwrap_or_else(|| "libx264".into());

    let mut args = vec![
        "-y".to_string(),
        "-i".to_string(),
        src_path.to_string_lossy().into_owned(),
        "-vf".to_string(),
        "scale=-2:720:flags=bilinear,format=yuv420p".to_string(),
        "-c:v".to_string(),
        vcodec.clone(),
    ];
    if vcodec == "h264_videotoolbox" {
        args.extend(["-b:v".into(), "3M".into()]);
    } else {
        args.extend(["-preset".into(), "veryfast".into(), "-crf".into(), "24".into()]);
    }
    args.extend([
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        "128k".into(),
        "-movflags".into(),
        "+faststart".into(),
        out_path.to_string_lossy().into_owned(),
    ]);

    let cmd_path = tools.ffmpeg_cmd();
    let out = Command::new(&cmd_path)
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| MediaError::Spawn(cmd_path.display().to_string(), e))?;

    if !out.status.success() {
        return Err(MediaError::Failed(
            "ffmpeg-proxy".into(),
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ));
    }
    Ok(out_path)
}

/// Parses FFmpeg `showinfo` `pts_time:` timestamps from stderr output.
pub fn parse_showinfo_pts_times(stderr: &str) -> Vec<f64> {
    let mut times = Vec::new();
    for line in stderr.lines() {
        if let Some(idx) = line.find("pts_time:") {
            let rest = &line[idx + 9..];
            let token: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
                .collect();
            if let Ok(t) = token.parse::<f64>() {
                if t.is_finite() && t > 0.2 {
                    if times.last().map_or(true, |&prev: &f64| (t - prev).abs() > 0.35) {
                        times.push((t * 1000.0).round() / 1000.0);
                    }
                }
            }
        }
    }
    times
}

/// Detects visual scene cuts in `src_path` via FFmpeg `select='gt(scene,threshold)',showinfo`.
pub async fn detect_scenes(
    tools: &BundledTools,
    src_path: &Path,
    threshold: f64,
) -> Result<Vec<f64>, MediaError> {
    let thresh = threshold.clamp(0.005, 0.95);
    let vf = format!("select='gt(scene,{thresh:.3})',showinfo");
    let cmd_path = tools.ffmpeg_cmd();
    let out = Command::new(&cmd_path)
        .args(["-i"])
        .arg(src_path)
        .args(["-vf", &vf, "-f", "null", "-"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| MediaError::Spawn(cmd_path.display().to_string(), e))?;

    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() && !stderr.contains("showinfo") {
        return Err(MediaError::Failed(
            "ffmpeg-scene".into(),
            out.status.code().unwrap_or(-1),
            stderr.into_owned(),
        ));
    }
    Ok(parse_showinfo_pts_times(&stderr))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_queue_lifecycle_and_cancel() {
        let q = JobQueue::new();
        let j1 = q.enqueue("export", "Exporting film");
        assert_eq!(j1.status, JobStatus::Running);
        q.update_progress(&j1.id, 0.5);
        assert_eq!(q.list()[0].progress, 0.5);
        q.complete(&j1.id, Some("/tmp/out.mp4".into()));
        assert_eq!(q.list()[0].status, JobStatus::Done);
        assert_eq!(q.list()[0].result_path.as_deref(), Some("/tmp/out.mp4"));

        let j2 = q.enqueue("proxy", "Proxy gen");
        assert!(q.cancel(&j2.id));
        assert!(q.is_cancelled(&j2.id));
        assert_eq!(q.list()[1].status, JobStatus::Cancelled);
    }

    #[test]
    fn parses_showinfo_scene_timestamps() {
        let log = "[Parsed_showinfo_1] n:   0 pts:  4500 pts_time:4.721 pos: 100\n\
                   [Parsed_showinfo_1] n:   1 pts:  9400 pts_time:9.410 pos: 200\n";
        let cuts = parse_showinfo_pts_times(log);
        assert_eq!(cuts, vec![4.721, 9.41]);
    }
}
