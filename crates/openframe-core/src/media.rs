use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use tokio::process::Command;

use crate::bundle::BundledTools;

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("Failed to execute {0}: {1}")]
    Spawn(String, #[source] std::io::Error),

    #[error("Tool {0} failed with status {1}: {2}")]
    Failed(String, i32, String),

    #[error("Failed to parse ffprobe output: {0}")]
    Parse(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProbeResult {
    pub duration_s: f64,
    pub has_video: bool,
    pub has_audio: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HardwareEncoderInfo {
    pub available: bool,
    pub h264: Option<String>,
    pub hevc: Option<String>,
}

/// Probes a media file using `ffprobe -v quiet -print_format json -show_format -show_streams`.
pub async fn probe_media(tools: &BundledTools, file: &Path) -> Result<ProbeResult, MediaError> {
    let cmd_path = tools.ffprobe_cmd();
    let out = Command::new(&cmd_path)
        .args(["-v", "quiet", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(file)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| MediaError::Spawn(cmd_path.display().to_string(), e))?;

    if !out.status.success() {
        return Err(MediaError::Failed(
            "ffprobe".into(),
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ));
    }

    let json: Value =
        serde_json::from_slice(&out.stdout).map_err(|e| MediaError::Parse(e.to_string()))?;

    let mut duration_s = json["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);

    let mut has_video = false;
    let mut has_audio = false;
    let mut width = None;
    let mut height = None;
    let mut fps = None;
    let mut video_codec = None;
    let mut audio_codec = None;

    if let Some(streams) = json["streams"].as_array() {
        for s in streams {
            match s["codec_type"].as_str() {
                Some("video") if !has_video => {
                    has_video = true;
                    width = s["width"].as_u64().map(|v| v as u32);
                    height = s["height"].as_u64().map(|v| v as u32);
                    fps = parse_rate(s["avg_frame_rate"].as_str())
                        .or_else(|| parse_rate(s["r_frame_rate"].as_str()));
                    video_codec = s["codec_name"].as_str().map(str::to_string);
                    if duration_s == 0.0 {
                        if let Some(d) = s["duration"].as_str().and_then(|v| v.parse::<f64>().ok()) {
                            duration_s = d;
                        }
                    }
                }
                Some("audio") if !has_audio => {
                    has_audio = true;
                    audio_codec = s["codec_name"].as_str().map(str::to_string);
                    if duration_s == 0.0 {
                        if let Some(d) = s["duration"].as_str().and_then(|v| v.parse::<f64>().ok()) {
                            duration_s = d;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    Ok(ProbeResult {
        duration_s,
        has_video,
        has_audio,
        width,
        height,
        fps,
        video_codec,
        audio_codec,
    })
}

fn parse_rate(rate: Option<&str>) -> Option<f64> {
    let r = rate?;
    if let Some((num_s, den_s)) = r.split_once('/') {
        let num: f64 = num_s.parse().ok()?;
        let den: f64 = den_s.parse().ok()?;
        if den > 0.0 && num > 0.0 {
            return Some(num / den);
        }
    } else if let Ok(v) = r.parse::<f64>() {
        if v > 0.0 {
            return Some(v);
        }
    }
    None
}

/// Detects available hardware encoders (e.g. `h264_videotoolbox` / `hevc_videotoolbox` on macOS).
pub async fn detect_hardware_encoder(tools: &BundledTools) -> HardwareEncoderInfo {
    let cmd_path = tools.ffmpeg_cmd();
    let Ok(out) = Command::new(&cmd_path)
        .args(["-hide_banner", "-encoders"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
    else {
        return HardwareEncoderInfo {
            available: false,
            h264: None,
            hevc: None,
        };
    };

    let text = String::from_utf8_lossy(&out.stdout);
    let h264 = if text.contains("h264_videotoolbox") {
        Some("h264_videotoolbox".to_string())
    } else if text.contains("h264_nvenc") {
        Some("h264_nvenc".to_string())
    } else {
        None
    };
    let hevc = if text.contains("hevc_videotoolbox") {
        Some("hevc_videotoolbox".to_string())
    } else if text.contains("hevc_nvenc") {
        Some("hevc_nvenc".to_string())
    } else {
        None
    };

    HardwareEncoderInfo {
        available: h264.is_some() || hevc.is_some(),
        h264,
        hevc,
    }
}

/// Extracts a JPEG thumbnail at `at_s` into `out_dir` and returns the generated file path.
pub async fn extract_thumbnail(
    tools: &BundledTools,
    media_file: &Path,
    at_s: f64,
    out_dir: &Path,
) -> Result<PathBuf, MediaError> {
    tokio::fs::create_dir_all(out_dir)
        .await
        .map_err(|e| MediaError::Spawn("mkdir".into(), e))?;
    let stem = media_file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("thumb");
    let safe_stem: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let out_file = out_dir.join(format!("{safe_stem}_{:.2}.jpg", at_s.max(0.0)));
    if out_file.is_file() {
        return Ok(out_file);
    }

    let cmd_path = tools.ffmpeg_cmd();
    let ss = format!("{:.3}", at_s.max(0.0));
    let out = Command::new(&cmd_path)
        .args(["-y", "-ss", &ss, "-i"])
        .arg(media_file)
        .args(["-frames:v", "1", "-vf", "scale=320:-2", "-q:v", "4"])
        .arg(&out_file)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| MediaError::Spawn(cmd_path.display().to_string(), e))?;

    if !out.status.success() {
        return Err(MediaError::Failed(
            "ffmpeg thumbnail".into(),
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ));
    }
    Ok(out_file)
}

/// Computes normalized waveform peaks `[0.0 .. 1.0]` using `ffmpeg` mono 8kHz PCM output.
pub async fn extract_peaks(
    tools: &BundledTools,
    media_file: &Path,
    bucket_count: usize,
) -> Result<Vec<f32>, MediaError> {
    let cmd_path = tools.ffmpeg_cmd();
    let out = Command::new(&cmd_path)
        .args(["-v", "error", "-i"])
        .arg(media_file)
        .args(["-vn", "-ac", "1", "-ar", "8000", "-f", "f32le", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| MediaError::Spawn(cmd_path.display().to_string(), e))?;

    if !out.status.success() {
        return Err(MediaError::Failed(
            "ffmpeg peaks".into(),
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ));
    }

    let samples: Vec<f32> = out
        .stdout
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]).abs())
        .collect();

    if samples.is_empty() || bucket_count == 0 {
        return Ok(Vec::new());
    }

    let step = (samples.len() as f64 / bucket_count as f64).max(1.0);
    let mut peaks = Vec::with_capacity(bucket_count);
    for i in 0..bucket_count {
        let start = (i as f64 * step) as usize;
        let end = (((i + 1) as f64 * step) as usize).min(samples.len());
        let max_v = samples[start..end]
            .iter()
            .copied()
            .fold(0.0f32, f32::max)
            .min(1.0);
        peaks.push(max_v);
    }
    Ok(peaks)
}
