use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};

use crate::bundle::BundledTools;
use crate::media::MediaError;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AvDevice {
    pub index: String,
    pub kind: String,
    pub name: String,
}

/// Parses FFmpeg `avfoundation -list_devices true` output into structured video & audio capture devices.
pub fn parse_avfoundation_devices(stderr: &str) -> Vec<AvDevice> {
    let mut devices = Vec::new();
    let mut current_kind = String::new();
    for line in stderr.lines() {
        if line.contains("AVFoundation video devices:") {
            current_kind = "video".into();
            continue;
        }
        if line.contains("AVFoundation audio devices:") {
            current_kind = "audio".into();
            continue;
        }
        if current_kind.is_empty() {
            continue;
        }
        // Match lines like `[AVFoundation indev @ ...] [0] FaceTime HD Camera`
        if let Some(after_indev) = line.rsplit('[').next() {
            if let Some((idx, name)) = after_indev.split_once(']') {
                let idx_trim = idx.trim();
                let name_trim = name.trim();
                if idx_trim.chars().all(|c| c.is_ascii_digit()) && !name_trim.is_empty() {
                    devices.push(AvDevice {
                        index: idx_trim.to_string(),
                        kind: current_kind.clone(),
                        name: name_trim.to_string(),
                    });
                }
            }
        }
    }
    devices
}

/// Lists available macOS AVFoundation screen/camera/microphone capture sources.
pub async fn list_avfoundation_devices(tools: &BundledTools) -> Result<Vec<AvDevice>, MediaError> {
    if !cfg!(target_os = "macos") {
        return Ok(Vec::new());
    }
    let cmd_path = tools.ffmpeg_cmd();
    let out = Command::new(&cmd_path)
        .args(["-f", "avfoundation", "-list_devices", "true", "-i", ""])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| MediaError::Spawn(cmd_path.display().to_string(), e))?;
    Ok(parse_avfoundation_devices(&String::from_utf8_lossy(&out.stderr)))
}

struct ActiveRecording {
    output_path: PathBuf,
    child: Child,
}

/// Manages background macOS AVFoundation screen + audio recording via FFmpeg.
#[derive(Clone, Default)]
pub struct RecorderManager {
    active: Arc<Mutex<Option<ActiveRecording>>>,
}

impl RecorderManager {
    pub fn is_recording(&self) -> bool {
        self.active.lock().unwrap().is_some()
    }

    pub fn current_output(&self) -> Option<PathBuf> {
        self.active
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| r.output_path.clone())
    }

    pub fn start(
        &self,
        tools: &BundledTools,
        video_idx: &str,
        audio_idx: Option<&str>,
        output_path: PathBuf,
    ) -> Result<PathBuf, String> {
        let mut guard = self.active.lock().unwrap();
        if guard.is_some() {
            return Err("Recording already in progress".into());
        }
        let input_spec = match audio_idx {
            Some(a) if !a.is_empty() => format!("{video_idx}:{a}"),
            _ => format!("{video_idx}:none"),
        };
        let mut cmd = Command::new(tools.ffmpeg_cmd());
        cmd.args([
            "-y",
            "-f",
            "avfoundation",
            "-framerate",
            "30",
            "-capture_cursor",
            "1",
            "-i",
            &input_spec,
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ]);
        if audio_idx.map_or(false, |a| !a.is_empty()) {
            cmd.args(["-c:a", "aac", "-b:a", "192k"]);
        }
        cmd.arg(&output_path);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        let child = cmd.spawn().map_err(|e| format!("Failed to start recorder: {e}"))?;
        *guard = Some(ActiveRecording {
            output_path: output_path.clone(),
            child,
        });
        Ok(output_path)
    }

    pub async fn stop(&self) -> Result<Option<PathBuf>, String> {
        let rec = { self.active.lock().unwrap().take() };
        let Some(mut active) = rec else {
            return Ok(None);
        };
        // Send graceful 'q' to ffmpeg stdin so MP4 moov atom finalizes cleanly
        if let Some(mut stdin) = active.child.stdin.take() {
            use tokio::io::AsyncWriteExt;
            let _ = stdin.write_all(b"q\n").await;
            let _ = stdin.flush().await;
        }
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            active.child.wait(),
        )
        .await;
        Ok(Some(active.output_path))
    }

    pub async fn cancel(&self) -> Result<bool, String> {
        let rec = { self.active.lock().unwrap().take() };
        let Some(mut active) = rec else {
            return Ok(false);
        };
        let _ = active.child.kill().await;
        let _ = std::fs::remove_file(&active.output_path);
        Ok(true)
    }
}

/// Checks macOS capture availability/permissions without blocking.
pub async fn check_recorder_permissions(tools: &BundledTools) -> serde_json::Value {
    let devs = list_avfoundation_devices(tools).await.unwrap_or_default();
    let has_video = devs.iter().any(|d| d.kind == "video");
    let has_audio = devs.iter().any(|d| d.kind == "audio");
    serde_json::json!({
        "screen": has_video,
        "camera": has_video,
        "microphone": has_audio,
        "deviceCount": devs.len()
    })
}

/// Opens macOS System Settings -> Privacy & Security -> Screen Recording.
pub fn open_macos_privacy_settings(section: &str) -> bool {
    let target = match section {
        "camera" => "x-apple.systempreferences:com.apple.preference.security?Privacy_Camera",
        "microphone" | "mic" => "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
        _ => "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
    };
    std::process::Command::new("/usr/bin/open")
        .arg(target)
        .spawn()
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_avfoundation_device_list() {
        let sample = "\
[AVFoundation indev @ 0x1] AVFoundation video devices:\n\
[AVFoundation indev @ 0x1] [0] FaceTime HD Camera\n\
[AVFoundation indev @ 0x1] [1] Capture screen 0\n\
[AVFoundation indev @ 0x1] AVFoundation audio devices:\n\
[AVFoundation indev @ 0x1] [0] MacBook Pro Microphone\n";
        let devs = parse_avfoundation_devices(sample);
        assert_eq!(devs.len(), 3);
        assert_eq!(devs[1].kind, "video");
        assert_eq!(devs[1].index, "1");
        assert_eq!(devs[1].name, "Capture screen 0");
        assert_eq!(devs[2].kind, "audio");
        assert_eq!(devs[2].name, "MacBook Pro Microphone");
    }
}
