use std::path::Path;
use std::process::Stdio;

use openframe_project::{LinkedPath, Project};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::process::Command;
use uuid::Uuid;

use crate::ops::{CutError, Result};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AngleSwitch {
    pub id: String,
    pub at_s: f64,
    pub angle_index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CameraSection {
    pub id: String,
    pub start_s: f64,
    pub end_s: f64,
    pub layout: String,
    pub scale: f64,
    pub x: f64,
    pub y: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<String>,
}

fn ensure_multicam_obj(project: &mut Project) -> &mut Map<String, Value> {
    if !project.extra.get("multicam").map(|v| v.is_object()).unwrap_or(false) {
        project.extra.insert(
            "multicam".into(),
            json!({
                "enabled": false,
                "activeAngles": [],
                "switches": [],
                "micLevels": {},
                "micAngles": {},
                "followSpeakers": false
            }),
        );
    }
    project.extra.get_mut("multicam").unwrap().as_object_mut().unwrap()
}

fn ensure_camera_obj(project: &mut Project) -> &mut Map<String, Value> {
    if !project.extra.get("camera").map(|v| v.is_object()).unwrap_or(false) {
        project.extra.insert(
            "camera".into(),
            json!({
                "layout": "pip-bottom-right",
                "delayS": 0.0,
                "transition": "fade",
                "scale": 0.28,
                "x": 0.82,
                "y": 0.80,
                "sections": []
            }),
        );
    }
    project.extra.get_mut("camera").unwrap().as_object_mut().unwrap()
}

pub fn set_multicam_enabled(project: &mut Project, enabled: bool) {
    let mc = ensure_multicam_obj(project);
    mc.insert("enabled".into(), json!(enabled));
}

pub fn add_angles(project: &mut Project, source_id: Option<&str>, paths: &[String]) -> Result<usize> {
    let (added, non_empty) = {
        let src = if let Some(sid) = source_id {
            project
                .sources
                .iter_mut()
                .find(|s| s.id == sid)
                .ok_or_else(|| CutError::NotFound(sid.to_string()))?
        } else {
            project
                .sources
                .first_mut()
                .ok_or_else(|| CutError::NotFound("No source in project".to_string()))?
        };
        let angles = src.angles.get_or_insert_with(Vec::new);
        let mut added = 0usize;
        for p in paths {
            if !angles.iter().any(|a| a.path == *p) {
                angles.push(LinkedPath {
                    path: p.clone(),
                    missing: Some(!Path::new(p).exists()),
                    extra: Map::new(),
                });
                added += 1;
            }
        }
        (added, !angles.is_empty())
    };
    set_multicam_enabled(project, non_empty);
    Ok(added)
}

pub fn remove_angle(project: &mut Project, index: usize) -> Result<bool> {
    if let Some(src) = project.sources.first_mut() {
        if let Some(angles) = &mut src.angles {
            if index < angles.len() {
                angles.remove(index);
                return Ok(true);
            }
        }
    }
    Ok(false)
}

pub fn set_angles_on(project: &mut Project, active_indices: Vec<usize>) {
    let mc = ensure_multicam_obj(project);
    mc.insert("activeAngles".into(), json!(active_indices));
}

pub fn set_angle_at(project: &mut Project, at_s: f64, angle_index: usize, transition: Option<String>) -> AngleSwitch {
    let mc = ensure_multicam_obj(project);
    let mut switches: Vec<AngleSwitch> = mc
        .get("switches")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    switches.retain(|s| (s.at_s - at_s).abs() > 0.08);
    let sw = AngleSwitch {
        id: format!("ang_{}", &Uuid::new_v4().simple().to_string()[..8]),
        at_s: at_s.max(0.0),
        angle_index,
        transition,
    };
    switches.push(sw.clone());
    switches.sort_by(|a, b| a.at_s.total_cmp(&b.at_s));
    mc.insert("switches".into(), json!(switches));
    mc.insert("enabled".into(), json!(true));
    sw
}

pub fn set_mic_level(project: &mut Project, mic_index: usize, db: f64) {
    let mc = ensure_multicam_obj(project);
    let mut map: Map<String, Value> = mc
        .get("micLevels")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    map.insert(mic_index.to_string(), json!(db.clamp(-60.0, 24.0)));
    mc.insert("micLevels".into(), Value::Object(map));
}

pub fn remove_mic(project: &mut Project, index: usize) -> bool {
    if let Some(src) = project.sources.first_mut() {
        if let Some(mics) = &mut src.mics {
            if index < mics.len() {
                mics.remove(index);
                return true;
            }
        }
    }
    false
}

pub fn set_mic_angle(project: &mut Project, mic_index: usize, angle_index: usize) {
    let mc = ensure_multicam_obj(project);
    let mut map: Map<String, Value> = mc
        .get("micAngles")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    map.insert(mic_index.to_string(), json!(angle_index));
    mc.insert("micAngles".into(), Value::Object(map));
}

/// Pure speaker switcher from per-mic RMS energy windows (`window_s` stride).
pub fn choose_speaker_switches_from_rms(mic_windows: &[Vec<f64>], window_s: f64) -> Vec<AngleSwitch> {
    if mic_windows.is_empty() || window_s <= 0.0 {
        return Vec::new();
    }
    let num_windows = mic_windows.iter().map(|m| m.len()).min().unwrap_or(0);
    if num_windows == 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut prev_angle: Option<usize> = None;
    for w in 0..num_windows {
        let mut best_idx = 0usize;
        let mut best_val = -1.0f64;
        for (mi, track) in mic_windows.iter().enumerate() {
            if track[w] > best_val {
                best_val = track[w];
                best_idx = mi;
            }
        }
        if prev_angle != Some(best_idx) {
            out.push(AngleSwitch {
                id: format!("spk_{}", w),
                at_s: (w as f64 * window_s * 100.0).round() / 100.0,
                angle_index: best_idx,
                transition: Some("cut".into()),
            });
            prev_angle = Some(best_idx);
        }
    }
    out
}

/// Extracts 8kHz mono PCM per mic path via FFmpeg and generates speaker-follow angle switches.
pub async fn follow_speakers_from_mics(
    ffmpeg_bin: &Path,
    mic_paths: &[String],
    window_s: f64,
) -> Result<Vec<AngleSwitch>> {
    if mic_paths.is_empty() {
        return Ok(Vec::new());
    }
    let stride = window_s.clamp(0.5, 10.0);
    let samples_per_win = (8000.0 * stride) as usize;
    let mut all_windows: Vec<Vec<f64>> = Vec::with_capacity(mic_paths.len());

    for path in mic_paths {
        let out = Command::new(ffmpeg_bin)
            .args(["-i", path, "-vn", "-ac", "1", "-ar", "8000", "-f", "s16le", "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .await
            .map_err(|e| CutError::Invalid(e.to_string()))?;
        let pcm: Vec<i16> = out
            .stdout
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]))
            .collect();
        let mut win_rms = Vec::new();
        for chunk in pcm.chunks(samples_per_win.max(1)) {
            let sum_sq: f64 = chunk.iter().map(|&s| (s as f64 / 32768.0).powi(2)).sum();
            win_rms.push((sum_sq / chunk.len() as f64).sqrt());
        }
        all_windows.push(win_rms);
    }

    Ok(choose_speaker_switches_from_rms(&all_windows, stride))
}

// --- Camera PiP Operations ---

pub fn add_camera(project: &mut Project, camera_path: &str) {
    if let Some(src) = project.sources.first_mut() {
        src.camera = Some(LinkedPath {
            path: camera_path.to_string(),
            missing: Some(!Path::new(camera_path).exists()),
            extra: Map::new(),
        });
    }
    let cam = ensure_camera_obj(project);
    cam.insert("path".into(), json!(camera_path));
}

pub fn clear_camera(project: &mut Project) {
    for src in &mut project.sources {
        src.camera = None;
    }
    project.extra.remove("camera");
}

pub fn set_camera_layout(project: &mut Project, layout: &str) {
    let cam = ensure_camera_obj(project);
    cam.insert("layout".into(), json!(layout));
}

pub fn set_camera_transition(project: &mut Project, transition: &str) {
    let cam = ensure_camera_obj(project);
    cam.insert("transition".into(), json!(transition));
}

pub fn set_camera_delay(project: &mut Project, delay_s: f64) {
    let cam = ensure_camera_obj(project);
    cam.insert("delayS".into(), json!(delay_s));
}

pub fn set_camera_framing(project: &mut Project, scale: f64, x: f64, y: f64) {
    let cam = ensure_camera_obj(project);
    cam.insert("scale".into(), json!(scale.clamp(0.1, 2.0)));
    cam.insert("x".into(), json!(x.clamp(0.0, 1.0)));
    cam.insert("y".into(), json!(y.clamp(0.0, 1.0)));
}

pub fn set_camera_section(project: &mut Project, mut section: CameraSection) -> CameraSection {
    let cam = ensure_camera_obj(project);
    let mut sections: Vec<CameraSection> = cam
        .get("sections")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if section.id.is_empty() {
        section.id = format!("cam_{}", &Uuid::new_v4().simple().to_string()[..8]);
    }
    if let Some(existing) = sections.iter_mut().find(|s| s.id == section.id) {
        *existing = section.clone();
    } else {
        sections.push(section.clone());
    }
    sections.sort_by(|a, b| a.start_s.total_cmp(&b.start_s));
    cam.insert("sections".into(), json!(sections));
    section
}

pub fn clear_camera_sections(project: &mut Project) {
    let cam = ensure_camera_obj(project);
    cam.insert("sections".into(), json!([]));
}

pub fn remove_camera_section(project: &mut Project, id: &str) -> bool {
    let cam = ensure_camera_obj(project);
    let mut sections: Vec<CameraSection> = cam
        .get("sections")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let before = sections.len();
    sections.retain(|s| s.id != id);
    let removed = sections.len() < before;
    cam.insert("sections".into(), json!(sections));
    removed
}

pub fn split_camera_section(project: &mut Project, at_s: f64) -> Option<String> {
    let cam = ensure_camera_obj(project);
    let mut sections: Vec<CameraSection> = cam
        .get("sections")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let idx = sections
        .iter()
        .position(|s| s.start_s + 0.05 < at_s && at_s < s.end_s - 0.05)?;
    let orig = sections[idx].clone();
    sections[idx].end_s = at_s;
    let new_id = format!("cam_{}", &Uuid::new_v4().simple().to_string()[..8]);
    sections.insert(
        idx + 1,
        CameraSection {
            id: new_id.clone(),
            start_s: at_s,
            end_s: orig.end_s,
            layout: orig.layout,
            scale: orig.scale,
            x: orig.x,
            y: orig.y,
            transition: orig.transition,
        },
    );
    cam.insert("sections".into(), json!(sections));
    Some(new_id)
}

pub fn move_camera_change(project: &mut Project, section_id: &str, new_start_s: f64) -> bool {
    let cam = ensure_camera_obj(project);
    let mut sections: Vec<CameraSection> = cam
        .get("sections")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let Some(pos) = sections.iter().position(|s| s.id == section_id) else {
        return false;
    };
    let clamped = new_start_s.max(0.0).min(sections[pos].end_s - 0.05);
    sections[pos].start_s = clamped;
    if pos > 0 {
        sections[pos - 1].end_s = clamped;
    }
    cam.insert("sections".into(), json!(sections));
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use openframe_project::create_project;

    #[test]
    fn speaker_switches_and_camera_section_split() {
        let mics = vec![vec![0.8, 0.7, 0.1, 0.1], vec![0.1, 0.2, 0.9, 0.85]];
        let sw = choose_speaker_switches_from_rms(&mics, 2.0);
        assert_eq!(sw.len(), 2);
        assert_eq!(sw[0].angle_index, 0);
        assert!((sw[1].at_s - 4.0).abs() < 1e-6);
        assert_eq!(sw[1].angle_index, 1);

        let mut p = create_project("Cam");
        set_camera_section(
            &mut p,
            CameraSection {
                id: "s1".into(),
                start_s: 0.0,
                end_s: 10.0,
                layout: "pip".into(),
                scale: 0.3,
                x: 0.8,
                y: 0.8,
                transition: None,
            },
        );
        let right = split_camera_section(&mut p, 4.0).unwrap();
        assert!(!right.is_empty());
        assert!(move_camera_change(&mut p, &right, 5.0));
        let secs = p.extra["camera"]["sections"].as_array().unwrap();
        assert_eq!(secs.len(), 2);
        assert_eq!(secs[0]["endS"], json!(5.0));
    }
}
