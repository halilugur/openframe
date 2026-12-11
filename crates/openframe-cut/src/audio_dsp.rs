use std::path::Path;
use std::process::Stdio;

use openframe_core::BundledTools;
use openframe_project::Project;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map};
use tokio::process::Command;

use crate::ops::{CutError, Result};

/// Per-track Audio DSP parameters rendered directly into FFmpeg filter chains.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct TrackFx {
    /// Sub-bass rumble filter cutoff in Hz (e.g., 80.0 for dialogue, 0.0 off).
    #[serde(default)]
    pub highpass_hz: f64,
    /// Low-shelf EQ trim at 180 Hz (dB).
    #[serde(default)]
    pub low_db: f64,
    /// Midrange presence EQ at 1800 Hz (dB).
    #[serde(default)]
    pub mid_db: f64,
    /// High-shelf air EQ at 8000 Hz (dB).
    #[serde(default)]
    pub high_db: f64,
    /// Enable adaptive FFT denoiser (`afftdn`).
    #[serde(default)]
    pub denoise: bool,
    /// Noise gate threshold in dB (0.0 = off, typical -45.0).
    #[serde(default)]
    pub gate_db: f64,
    /// Gentle broadcast dynamics compressor (`acompressor`).
    #[serde(default)]
    pub compress: bool,
    /// Echo/room-tone reduction flag (highpass + mild mid cut + gentle gate).
    #[serde(default)]
    pub reduce_echo: bool,
    /// Voice isolation bandpass & clarity contour.
    #[serde(default)]
    pub isolate_voice: bool,
}

/// Auto-ducking configuration (`sidechaincompress` from `trigger_track` onto `target_track`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DuckingConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_trigger")]
    pub trigger_track: String,
    #[serde(default = "default_target")]
    pub target_track: String,
    #[serde(default = "default_thresh")]
    pub threshold_db: f64,
    #[serde(default = "default_ratio")]
    pub ratio: f64,
    #[serde(default = "default_attack")]
    pub attack_ms: f64,
    #[serde(default = "default_release")]
    pub release_ms: f64,
}

fn default_trigger() -> String { "A2".into() }
fn default_target() -> String { "A1".into() }
fn default_thresh() -> f64 { -28.0 }
fn default_ratio() -> f64 { 4.5 }
fn default_attack() -> f64 { 25.0 }
fn default_release() -> f64 { 320.0 }

impl Default for DuckingConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            trigger_track: default_trigger(),
            target_track: default_target(),
            threshold_db: default_thresh(),
            ratio: default_ratio(),
            attack_ms: default_attack(),
            release_ms: default_release(),
        }
    }
}

/// Translates `TrackFx` into valid FFmpeg audio filter clauses.
pub fn track_fx_to_ffmpeg_filters(fx: &TrackFx) -> Vec<String> {
    let mut parts = Vec::new();
    let hp = if fx.isolate_voice && fx.highpass_hz < 90.0 {
        95.0
    } else if fx.reduce_echo && fx.highpass_hz < 70.0 {
        75.0
    } else {
        fx.highpass_hz
    };
    if hp > 15.0 {
        parts.push(format!("highpass=f={:.0}", hp.clamp(20.0, 600.0)));
    }
    if fx.isolate_voice {
        parts.push("lowpass=f=7800".into());
    }
    if fx.denoise || fx.isolate_voice {
        parts.push("afftdn=nf=-24".into());
    }
    if fx.low_db.abs() > 0.1 {
        parts.push(format!("equalizer=f=180:t=q:w=1.1:g={:.2}", fx.low_db.clamp(-12.0, 12.0)));
    }
    if fx.mid_db.abs() > 0.1 {
        parts.push(format!("equalizer=f=1800:t=q:w=1.2:g={:.2}", fx.mid_db.clamp(-12.0, 12.0)));
    } else if fx.reduce_echo {
        parts.push("equalizer=f=420:t=q:w=1.4:g=-2.50".into());
    }
    if fx.high_db.abs() > 0.1 {
        parts.push(format!("equalizer=f=8000:t=q:w=1.1:g={:.2}", fx.high_db.clamp(-12.0, 12.0)));
    }
    if fx.gate_db < -1.0 {
        // agate threshold is linear amplitude 0..1
        let lin = 10f64.powf(fx.gate_db.clamp(-80.0, -5.0) / 20.0);
        parts.push(format!("agate=threshold={lin:.5}:ratio=3:attack=8:release=140"));
    }
    if fx.compress {
        parts.push("acompressor=threshold=-20dB:ratio=2.8:attack=18:release=180:makeup=1.5dB".into());
    }
    parts
}

pub fn set_track_fx(project: &mut Project, track: &str, fx: TrackFx) -> Result<()> {
    let map = project
        .extra
        .entry("trackFx")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| CutError::Invalid("trackFx field must be an object".into()))?;
    map.insert(
        track.to_string(),
        serde_json::to_value(fx).map_err(|e| CutError::Invalid(e.to_string()))?,
    );
    Ok(())
}

pub fn get_track_fx(project: &Project, track: &str) -> Option<TrackFx> {
    project
        .extra
        .get("trackFx")
        .and_then(|v| v.as_object())
        .and_then(|m| m.get(track))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
}

pub fn set_ducking(project: &mut Project, cfg: DuckingConfig) -> Result<()> {
    let val = serde_json::to_value(cfg).map_err(|e| CutError::Invalid(e.to_string()))?;
    project.extra.insert("ducking".into(), val);
    Ok(())
}

pub fn get_ducking(project: &Project) -> Option<DuckingConfig> {
    project
        .extra
        .get("ducking")
        .and_then(|v| serde_json::from_value::<DuckingConfig>(v.clone()).ok())
        .filter(|d| d.enabled)
}

/// Computes lag in seconds between two mono sample buffers using normalized cross-correlation.
/// Uses fast coarse-to-fine search on long buffers for millisecond latency while preserving sample accuracy.
/// Positive lag means `b` occurs later than `a` (`lag_s > 0 => offset a by +lag_s`).
pub fn cross_correlate_delay(a: &[f32], b: &[f32], sample_rate: f64, max_lag_s: f64) -> f64 {
    if a.is_empty() || b.is_empty() || sample_rate <= 0.0 {
        return 0.0;
    }
    let max_lag = ((max_lag_s * sample_rate).round() as isize).min(a.len().max(b.len()) as isize);

    let score_lag = |lag: isize, step: usize| -> f64 {
        let mut dot = 0.0f64;
        let mut norm_a = 0.0f64;
        let mut norm_b = 0.0f64;
        for i in (0..a.len()).step_by(step) {
            let j = i as isize + lag;
            if j >= 0 && (j as usize) < b.len() {
                let sa = a[i] as f64;
                let sb = b[j as usize] as f64;
                dot += sa * sb;
                norm_a += sa * sa;
                norm_b += sb * sb;
            }
        }
        let denom = (norm_a * norm_b).sqrt();
        if denom > 1e-9 { dot / denom } else { f64::NEG_INFINITY }
    };

    let (lag_start, lag_end) = if a.len() > 2000 && max_lag > 200 {
        let stride = ((sample_rate / 400.0).round() as isize).clamp(4, 32);
        let mut coarse_best = 0isize;
        let mut coarse_corr = f64::NEG_INFINITY;
        let mut lag = -max_lag;
        while lag <= max_lag {
            let corr = score_lag(lag, stride as usize);
            if corr > coarse_corr {
                coarse_corr = corr;
                coarse_best = lag;
            }
            lag += stride;
        }
        (
            (coarse_best - stride * 2).max(-max_lag),
            (coarse_best + stride * 2).min(max_lag),
        )
    } else {
        (-max_lag, max_lag)
    };

    let mut best_lag = 0isize;
    let mut best_corr = f64::NEG_INFINITY;
    for lag in lag_start..=lag_end {
        let corr = score_lag(lag, 1);
        if corr > best_corr {
            best_corr = corr;
            best_lag = lag;
        }
    }
    (best_lag as f64 / sample_rate * 1000.0).round() / 1000.0
}

async fn decode_8khz_mono(ffmpeg_bin: &Path, file: &Path, max_secs: u32) -> Result<Vec<f32>> {
    let out = Command::new(ffmpeg_bin)
        .args(["-t", &max_secs.to_string(), "-i"])
        .arg(file)
        .args(["-vn", "-ac", "1", "-ar", "8000", "-f", "f32le", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
        .map_err(|e| CutError::Invalid(format!("Failed to decode {} for sync: {e}", file.display())))?;
    if !out.status.success() {
        return Err(CutError::Invalid(format!("ffmpeg audio decode failed for {}", file.display())));
    }
    let samples = out
        .stdout
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    Ok(samples)
}

/// Estimates multicam / clap synchronization offset in seconds between two media files.
pub async fn estimate_audio_delay_s(
    tools: &BundledTools,
    file_a: &Path,
    file_b: &Path,
) -> Result<f64> {
    let ffmpeg = tools.ffmpeg_cmd();
    let a = decode_8khz_mono(&ffmpeg, file_a, 15).await?;
    let b = decode_8khz_mono(&ffmpeg, file_b, 15).await?;
    Ok(cross_correlate_delay(&a, &b, 8000.0, 5.0))
}

#[allow(dead_code)]
fn _unused_map() -> Map<String, serde_json::Value> {
    Map::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use openframe_project::create_project;

    #[test]
    fn builds_track_fx_and_estimates_synthetic_delay() {
        let fx = TrackFx {
            highpass_hz: 80.0,
            low_db: 1.5,
            mid_db: -1.0,
            high_db: 2.0,
            denoise: true,
            gate_db: -42.0,
            compress: true,
            reduce_echo: false,
            isolate_voice: false,
        };
        let filters = track_fx_to_ffmpeg_filters(&fx);
        assert!(filters.iter().any(|f| f == "highpass=f=80"));
        assert!(filters.iter().any(|f| f == "afftdn=nf=-24"));
        assert!(filters.iter().any(|f| f.starts_with("agate=threshold=")));
        assert!(filters.iter().any(|f| f.starts_with("acompressor=")));

        let mut proj = create_project("DSP");
        set_track_fx(&mut proj, "A1", fx.clone()).unwrap();
        assert_eq!(get_track_fx(&proj, "A1"), Some(fx));

        set_ducking(
            &mut proj,
            DuckingConfig {
                enabled: true,
                trigger_track: "A2".into(),
                target_track: "A1".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(get_ducking(&proj).is_some());

        // Cross-correlation test: b is a shifted right by 80 samples at 800 Hz (= 0.100s)
        let mut a = vec![0.0f32; 400];
        let mut b = vec![0.0f32; 400];
        for i in 0..40 {
            let v = (i as f32 * 0.4).sin();
            a[50 + i] = v;
            b[50 + 80 + i] = v;
        }
        let lag = cross_correlate_delay(&a, &b, 800.0, 0.25);
        assert!((lag - 0.1).abs() < 0.005, "expected ~0.1s lag, got {lag}");
    }
}
