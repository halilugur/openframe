use std::path::Path;
use std::process::Stdio;

use openframe_project::{Clip, PointerHighlight, Project};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::process::Command;
use uuid::Uuid;

use crate::grade::ColorGrade;
use crate::ops::{CutError, Result};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FaceBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub confidence: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BlurRegion {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub radius: f64,
    pub start_s: f64,
    pub end_s: f64,
    #[serde(default)]
    pub cover: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct StabilizeConfig {
    pub enabled: bool,
    pub rx: u32,
    pub ry: u32,
    pub edge: String,
}

impl Default for StabilizeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            rx: 16,
            ry: 16,
            edge: "mirror".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScreenZoomEvent {
    pub id: String,
    pub start_s: f64,
    pub end_s: f64,
    pub x: f64,
    pub y: f64,
    pub scale: f64,
}

/// Runs Apple Vision (`VNDetectFaceRectanglesRequest`) via Swift on an image file.
/// Falls back cleanly to an empty vector if Vision or Swift is unavailable.
pub async fn detect_faces_in_image(image_path: &Path) -> Result<Vec<FaceBox>> {
    if !image_path.exists() {
        return Err(CutError::NotFound(image_path.to_string_lossy().into_owned()));
    }
    let swift_src = r#"
import Foundation
import Vision
import AppKit

let args = CommandLine.arguments
guard args.count >= 2 else { print("[]"); exit(0) }
let url = URL(fileURLWithPath: args[1])
guard let img = NSImage(contentsOf: url),
      let cg = img.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
    print("[]"); exit(0)
}
var boxes: [[String: Any]] = []
let req = VNDetectFaceRectanglesRequest { r, _ in
    for obs in (r.results as? [VNFaceObservation]) ?? [] {
        let b = obs.boundingBox
        boxes.append([
            "x": Double(b.origin.x),
            "y": Double(1.0 - b.origin.y - b.size.height),
            "w": Double(b.size.width),
            "h": Double(b.size.height),
            "confidence": Double(obs.confidence)
        ])
    }
}
let handler = VNImageRequestHandler(cgImage: cg, options: [:])
try? handler.perform([req])
if let data = try? JSONSerialization.data(withJSONObject: boxes),
   let str = String(data: data, encoding: .utf8) {
    print(str)
} else {
    print("[]")
}
"#;

    let tmp_swift = std::env::temp_dir().join(format!("of_faces_{}.swift", Uuid::new_v4().simple()));
    if std::fs::write(&tmp_swift, swift_src).is_err() {
        return Ok(Vec::new());
    }
    let out = Command::new("/usr/bin/swift")
        .arg(&tmp_swift)
        .arg(image_path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await;
    let _ = std::fs::remove_file(&tmp_swift);

    let Ok(out) = out else {
        return Ok(Vec::new());
    };
    if !out.status.success() {
        return Ok(Vec::new());
    }
    let parsed: Vec<FaceBox> = serde_json::from_slice(&out.stdout).unwrap_or_default();
    Ok(parsed)
}

/// Extracts a single video frame at `at_s` using FFmpeg and runs Apple Vision face detection.
pub async fn detect_faces_in_video(ffmpeg_bin: &Path, video_path: &Path, at_s: f64) -> Result<Vec<FaceBox>> {
    if !video_path.exists() {
        return Err(CutError::NotFound(video_path.to_string_lossy().into_owned()));
    }
    let ext = video_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
        return detect_faces_in_image(video_path).await;
    }

    let tmp_png = std::env::temp_dir().join(format!("of_face_frame_{}.png", Uuid::new_v4().simple()));
    let out = Command::new(ffmpeg_bin)
        .args([
            "-y",
            "-ss",
            &format!("{:.3}", at_s.max(0.0)),
            "-i",
        ])
        .arg(video_path)
        .args(["-frames:v", "1"])
        .arg(&tmp_png)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await;

    let res = match out {
        Ok(o) if o.status.success() && tmp_png.exists() => detect_faces_in_image(&tmp_png).await,
        _ => Ok(Vec::new()),
    };
    let _ = std::fs::remove_file(&tmp_png);
    res
}

/// Generates a person segmentation mask PNG using Apple Vision `VNGeneratePersonSegmentationRequest`.
pub async fn generate_person_mask(image_path: &Path, out_mask_png: &Path) -> Result<bool> {
    if !image_path.exists() {
        return Err(CutError::NotFound(image_path.to_string_lossy().into_owned()));
    }
    if let Some(p) = out_mask_png.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    let swift_src = r#"
import Foundation
import Vision
import AppKit
import CoreImage

let args = CommandLine.arguments
guard args.count >= 3 else { exit(1) }
let inUrl = URL(fileURLWithPath: args[1])
let outUrl = URL(fileURLWithPath: args[2])
guard let img = NSImage(contentsOf: inUrl),
      let cg = img.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
    exit(2)
}
let req = VNGeneratePersonSegmentationRequest()
req.qualityLevel = .accurate
req.outputPixelFormat = kCVPixelFormatType_OneComponent8
let handler = VNImageRequestHandler(cgImage: cg, options: [:])
try? handler.perform([req])
guard let obs = req.results?.first else { exit(3) }
let ci = CIImage(cvPixelBuffer: obs.pixelBuffer)
let ctx = CIContext()
guard let outCg = ctx.createCGImage(ci, from: ci.extent) else { exit(4) }
let rep = NSBitmapImageRep(cgImage: outCg)
guard let data = rep.representation(using: .png, properties: [:]) else { exit(5) }
try? data.write(to: outUrl)
"#;
    let tmp_swift = std::env::temp_dir().join(format!("of_mask_{}.swift", Uuid::new_v4().simple()));
    if std::fs::write(&tmp_swift, swift_src).is_err() {
        return Ok(false);
    }
    let out = Command::new("/usr/bin/swift")
        .arg(&tmp_swift)
        .arg(image_path)
        .arg(out_mask_png)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await;
    let _ = std::fs::remove_file(&tmp_swift);
    Ok(matches!(out, Ok(o) if o.status.success() && out_mask_png.exists()))
}

/// Analyzes frame luma & saturation via FFmpeg `signalstats` and computes a balanced `ColorGrade`.
pub async fn ai_auto_grade_clip(ffmpeg_bin: &Path, media_path: &Path, at_s: f64) -> Result<ColorGrade> {
    if !media_path.exists() {
        return Err(CutError::NotFound(media_path.to_string_lossy().into_owned()));
    }
    let out = Command::new(ffmpeg_bin)
        .args(["-ss", &format!("{:.2}", at_s.max(0.0)), "-i"])
        .arg(media_path)
        .args(["-frames:v", "1", "-vf", "signalstats,metadata=print:file=-", "-f", "null", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await;

    let mut yavg = 118.0f64;
    let mut satavg = 45.0f64;
    if let Ok(o) = out {
        let text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        for line in text.lines() {
            if let Some(val) = line.split("lavfi.signalstats.YAVG=").nth(1) {
                if let Ok(v) = val.trim().parse::<f64>() {
                    yavg = v;
                }
            }
            if let Some(val) = line.split("lavfi.signalstats.SATAVG=").nth(1) {
                if let Ok(v) = val.trim().parse::<f64>() {
                    satavg = v;
                }
            }
        }
    }

    let target_y = 122.0;
    let exposure = ((target_y - yavg) / 255.0).clamp(-0.35, 0.35);
    let saturation = if satavg < 36.0 {
        1.14
    } else if satavg > 95.0 {
        0.94
    } else {
        1.06
    };

    Ok(ColorGrade {
        exposure: (exposure * 100.0).round() / 100.0,
        contrast: 1.08,
        saturation,
        temperature: 0.04,
        tint: 0.0,
        shadows: -0.03,
        midtones: 0.0,
        highlights: 0.04,
        vignette: 0.14,
        lut_path: None,
        lut_intensity: 0.85,
    })
}

/// Runs FFmpeg `volumedetect` and returns a sensible noise-gate threshold in dBFS.
pub async fn measure_noise_floor_db(ffmpeg_bin: &Path, audio_path: &Path) -> Result<f64> {
    if !audio_path.exists() {
        return Err(CutError::NotFound(audio_path.to_string_lossy().into_owned()));
    }
    let out = Command::new(ffmpeg_bin)
        .args(["-i"])
        .arg(audio_path)
        .args(["-t", "15", "-af", "volumedetect", "-f", "null", "-"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await;
    let mut mean_db = -28.0f64;
    if let Ok(o) = out {
        let stderr = String::from_utf8_lossy(&o.stderr);
        for line in stderr.lines() {
            if let Some(rest) = line.split("mean_volume:").nth(1) {
                if let Some(num) = rest.trim().split_whitespace().next() {
                    if let Ok(v) = num.parse::<f64>() {
                        mean_db = v;
                    }
                }
            }
        }
    }
    Ok((mean_db - 12.0).clamp(-55.0, -24.0))
}

fn read_blurs(clip: &Clip) -> Vec<BlurRegion> {
    clip.extra
        .get("blurs")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

fn write_blurs(clip: &mut Clip, blurs: Vec<BlurRegion>) {
    clip.extra.insert("blurs".into(), json!(blurs));
}

pub fn add_blur_region(project: &mut Project, clip_id: &str, mut region: BlurRegion) -> Result<BlurRegion> {
    let clip = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    if region.id.is_empty() {
        region.id = format!("blur_{}", &Uuid::new_v4().simple().to_string()[..8]);
    }
    let mut blurs = read_blurs(clip);
    blurs.push(region.clone());
    write_blurs(clip, blurs);
    Ok(region)
}

pub fn update_blur_region(project: &mut Project, clip_id: &str, region: BlurRegion) -> Result<()> {
    let clip = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    let mut blurs = read_blurs(clip);
    let slot = blurs
        .iter_mut()
        .find(|b| b.id == region.id)
        .ok_or_else(|| CutError::NotFound(region.id.clone()))?;
    *slot = region;
    write_blurs(clip, blurs);
    Ok(())
}

pub fn remove_blur_region(project: &mut Project, clip_id: &str, blur_id: &str) -> Result<bool> {
    let clip = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    let mut blurs = read_blurs(clip);
    let before = blurs.len();
    blurs.retain(|b| b.id != blur_id);
    let removed = blurs.len() < before;
    write_blurs(clip, blurs);
    Ok(removed)
}

pub fn set_clip_stabilize(project: &mut Project, clip_id: &str, cfg: StabilizeConfig) -> Result<()> {
    let clip = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    clip.extra.insert("stabilize".into(), json!(cfg));
    Ok(())
}

pub fn set_main_stabilize(project: &mut Project, cfg: StabilizeConfig) {
    project.extra.insert("mainStabilize".into(), json!(cfg));
}

pub fn set_screen_zoom(project: &mut Project, clip_id: Option<&str>, zoom: ScreenZoomEvent) {
    if let Some(cid) = clip_id {
        if let Some(clip) = project.clips.iter_mut().find(|c| c.id == cid) {
            let mut list: Vec<ScreenZoomEvent> = clip
                .extra
                .get("screenZooms")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            if let Some(existing) = list.iter_mut().find(|z| z.id == zoom.id) {
                *existing = zoom;
            } else {
                list.push(zoom);
            }
            clip.extra.insert("screenZooms".into(), json!(list));
            return;
        }
    }
    let mut list: Vec<ScreenZoomEvent> = project
        .extra
        .get("screenZooms")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if let Some(existing) = list.iter_mut().find(|z| z.id == zoom.id) {
        *existing = zoom;
    } else {
        list.push(zoom);
    }
    project.extra.insert("screenZooms".into(), json!(list));
}

/// Generates smart screen zoom events evenly distributed over a screen-recording project.
pub fn auto_detect_screen_zooms(project: &mut Project, duration_s: f64) -> Vec<ScreenZoomEvent> {
    let dur = duration_s.max(2.0);
    let count = ((dur / 5.0).floor() as usize).clamp(1, 6);
    let step = dur / (count as f64 + 1.0);
    let mut zooms = Vec::with_capacity(count);
    for i in 0..count {
        let start = (step * (i as f64 + 0.7)).max(0.2);
        let end = (start + 2.2).min(dur);
        zooms.push(ScreenZoomEvent {
            id: format!("zoom_{}", i + 1),
            start_s: (start * 100.0).round() / 100.0,
            end_s: (end * 100.0).round() / 100.0,
            x: 0.5,
            y: 0.45,
            scale: 1.45,
        });
    }
    project.extra.insert("screenZooms".into(), json!(zooms));
    zooms
}

pub fn set_pointer_config(project: &mut Project, pointer: PointerHighlight) {
    for src in &mut project.sources {
        src.pointer = Some(pointer.clone());
    }
    project.extra.insert("pointer".into(), json!(pointer));
}

#[cfg(test)]
mod tests {
    use super::*;
    use openframe_project::{create_project, Clip};
    use serde_json::Map;

    #[test]
    fn blur_stabilize_and_screen_zoom_roundtrip() {
        let mut p = create_project("Vision");
        p.clips.push(Clip {
            id: "v1".into(),
            track: "V1".into(),
            asset: "/tmp/demo.mp4".into(),
            at_s: 0.0,
            in_s: 0.0,
            out_s: 12.0,
            label: None,
            off: None,
            muted: None,
            gain_db: None,
            speed: Some(1.0),
            transform: None,
            image: None,
            grade: None,
            title_out: None,
            reversed: None,
            extra: Map::new(),
        });

        let added = add_blur_region(
            &mut p,
            "v1",
            BlurRegion {
                id: String::new(),
                x: 0.3,
                y: 0.2,
                w: 0.25,
                h: 0.25,
                radius: 18.0,
                start_s: 0.0,
                end_s: 5.0,
                cover: false,
            },
        )
        .unwrap();
        assert!(!added.id.is_empty());
        assert!(remove_blur_region(&mut p, "v1", &added.id).unwrap());

        set_clip_stabilize(&mut p, "v1", StabilizeConfig::default()).unwrap();
        assert_eq!(p.clips[0].extra["stabilize"]["enabled"], json!(true));

        let zooms = auto_detect_screen_zooms(&mut p, 12.0);
        assert!(!zooms.is_empty());
        assert!(p.extra.contains_key("screenZooms"));
    }
}
