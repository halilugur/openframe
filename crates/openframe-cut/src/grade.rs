use std::fs;
use std::path::Path;

use openframe_project::Project;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::ops::{CutError, Result};

/// Per-clip or project-level cinema color grading parameters + optional `.cube` 3D LUT.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ColorGrade {
    #[serde(default)]
    pub exposure: f64,
    #[serde(default = "default_one")]
    pub contrast: f64,
    #[serde(default = "default_one")]
    pub saturation: f64,
    /// Warm (>0) / cool (<0) color temperature shift (-1.0..1.0).
    #[serde(default)]
    pub temperature: f64,
    /// Green (<0) / magenta (>0) tint shift (-1.0..1.0).
    #[serde(default)]
    pub tint: f64,
    /// Shadow lift offset (-0.5..0.5).
    #[serde(default)]
    pub shadows: f64,
    /// Midtone lift (-0.5..0.5).
    #[serde(default)]
    pub midtones: f64,
    /// Highlight gain offset (-0.5..0.5).
    #[serde(default)]
    pub highlights: f64,
    /// Optical corner vignette strength (0.0..1.0).
    #[serde(default)]
    pub vignette: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lut_path: Option<String>,
    #[serde(default = "default_one")]
    pub lut_intensity: f64,
}

fn default_one() -> f64 {
    1.0
}

impl Default for ColorGrade {
    fn default() -> Self {
        Self {
            exposure: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            temperature: 0.0,
            tint: 0.0,
            shadows: 0.0,
            midtones: 0.0,
            highlights: 0.0,
            vignette: 0.0,
            lut_path: None,
            lut_intensity: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CubeLut {
    pub title: String,
    pub size: usize,
    pub table: Vec<[f32; 3]>,
}

/// Parses an Adobe/Resolve `.cube` 3D LUT file and validates `LUT_3D_SIZE^3` entries.
pub fn parse_cube_lut(path: &Path) -> Result<CubeLut> {
    let text = fs::read_to_string(path)
        .map_err(|e| CutError::Invalid(format!("Failed to read .cube LUT {}: {e}", path.display())))?;
    let mut title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("LUT")
        .to_string();
    let mut size: Option<usize> = None;
    let mut table: Vec<[f32; 3]> = Vec::new();

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("TITLE") {
            title = rest.trim().trim_matches('"').to_string();
            continue;
        }
        if let Some(rest) = line.strip_prefix("LUT_3D_SIZE") {
            let n: usize = rest
                .trim()
                .parse()
                .map_err(|_| CutError::Invalid(format!("Invalid LUT_3D_SIZE: {rest}")))?;
            if !(2..=65).contains(&n) {
                return Err(CutError::Invalid(format!("Unsupported LUT_3D_SIZE: {n}")));
            }
            size = Some(n);
            table.reserve(n * n * n);
            continue;
        }
        if line.starts_with("DOMAIN_MIN") || line.starts_with("DOMAIN_MAX") || line.starts_with("LUT_1D") {
            continue;
        }
        let mut nums = line.split_whitespace().filter_map(|t| t.parse::<f32>().ok());
        if let (Some(r), Some(g), Some(b)) = (nums.next(), nums.next(), nums.next()) {
            table.push([r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0)]);
        }
    }

    let sz = size.ok_or_else(|| CutError::Invalid("Missing LUT_3D_SIZE in .cube file".into()))?;
    let expected = sz * sz * sz;
    if table.len() != expected {
        return Err(CutError::Invalid(format!(
            "LUT entry count mismatch: expected {expected}, got {}",
            table.len()
        )));
    }
    Ok(CubeLut {
        title,
        size: sz,
        table,
    })
}

fn s_curve(x: f64, strength: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    let smooth = x * x * (3.0 - 2.0 * x);
    x * (1.0 - strength) + smooth * strength
}

/// Generates a real 33×33×33 `.cube` 3D LUT file (`"kodak-2383"`, `"nordic-slate"`, `"golden-hour"`, `"noir-bw"`).
pub fn generate_cinema_lut_cube(out_path: &Path, preset: &str) -> Result<CubeLut> {
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| CutError::Invalid(format!("Failed to create LUT dir: {e}")))?;
    }
    let size = 33usize;
    let title = match preset {
        "kodak-2383" => "Openframe Kodak 2383 Cinema Print",
        "nordic-slate" => "Openframe Nordic Slate",
        "golden-hour" => "Openframe Golden Hour Dawn",
        "noir-bw" => "Openframe Silver Gelatin Noir",
        other => return Err(CutError::Invalid(format!("Unknown LUT preset: {other}"))),
    };

    let mut out = format!("TITLE \"{title}\"\nLUT_3D_SIZE {size}\nDOMAIN_MIN 0.0 0.0 0.0\nDOMAIN_MAX 1.0 1.0 1.0\n");
    let mut table = Vec::with_capacity(size * size * size);

    // Adobe .cube order: B outer, G middle, R inner
    for bi in 0..size {
        for gi in 0..size {
            for ri in 0..size {
                let r = ri as f64 / (size - 1) as f64;
                let g = gi as f64 / (size - 1) as f64;
                let b = bi as f64 / (size - 1) as f64;
                let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;

                let (nr, ng, nb) = match preset {
                    "kodak-2383" => {
                        // Classic film print: subtle teal shadows, rich midtones, warm amber highlights
                        let cr = s_curve(r, 0.24);
                        let cg = s_curve(g, 0.20);
                        let cb = s_curve(b, 0.22);
                        let shadow_w = (1.0 - luma).powf(2.2);
                        let high_w = luma.powf(1.8);
                        (
                            cr - 0.032 * shadow_w + 0.042 * high_w,
                            cg + 0.010 * shadow_w + 0.014 * high_w,
                            cb + 0.046 * shadow_w - 0.048 * high_w,
                        )
                    }
                    "nordic-slate" => {
                        let cr = s_curve(r * 0.92 + luma * 0.06, 0.18);
                        let cg = s_curve(g * 0.97 + luma * 0.03, 0.18);
                        let cb = s_curve((b * 1.04).min(1.0), 0.16);
                        (cr, cg, cb)
                    }
                    "golden-hour" => {
                        let cr = s_curve((r * 1.05 + 0.02).min(1.0), 0.16);
                        let cg = s_curve((g * 1.02 + 0.01).min(1.0), 0.14);
                        let cb = s_curve(b * 0.92, 0.14);
                        (cr, cg, cb)
                    }
                    "noir-bw" => {
                        let v = s_curve(0.28 * r + 0.60 * g + 0.12 * b, 0.40);
                        (v * 1.01, v, v * 0.96)
                    }
                    _ => (r, g, b),
                };

                let entry = [
                    nr.clamp(0.0, 1.0) as f32,
                    ng.clamp(0.0, 1.0) as f32,
                    nb.clamp(0.0, 1.0) as f32,
                ];
                table.push(entry);
                out.push_str(&format!("{:.6} {:.6} {:.6}\n", entry[0], entry[1], entry[2]));
            }
        }
    }

    fs::write(out_path, out)
        .map_err(|e| CutError::Invalid(format!("Failed to write LUT {}: {e}", out_path.display())))?;
    Ok(CubeLut {
        title: title.to_string(),
        size,
        table,
    })
}

/// Converts a `ColorGrade` into ordered FFmpeg video filter clauses (`lut3d`, `eq`, `colorbalance`, `vignette`).
pub fn grade_to_ffmpeg_filters(g: &ColorGrade) -> Vec<String> {
    let mut filters = Vec::new();
    if let Some(lut) = &g.lut_path {
        if !lut.trim().is_empty() {
            // Escape single quotes inside FFmpeg filter path
            let escaped = lut.replace('\\', "/").replace('\'', "\\'");
            filters.push(format!("lut3d=file='{escaped}'"));
        }
    }
    if g.exposure.abs() > 0.005 || (g.contrast - 1.0).abs() > 0.005 || (g.saturation - 1.0).abs() > 0.005 {
        let br = g.exposure.clamp(-0.6, 0.6);
        let ct = g.contrast.clamp(0.3, 2.5);
        let st = g.saturation.clamp(0.0, 3.0);
        filters.push(format!("eq=brightness={br:.3}:contrast={ct:.3}:saturation={st:.3}"));
    }
    if g.temperature.abs() > 0.005
        || g.tint.abs() > 0.005
        || g.shadows.abs() > 0.005
        || g.midtones.abs() > 0.005
        || g.highlights.abs() > 0.005
    {
        let rs = (g.shadows + g.temperature * 0.25).clamp(-0.8, 0.8);
        let gs = (g.shadows - g.tint * 0.25).clamp(-0.8, 0.8);
        let bs = (g.shadows - g.temperature * 0.30).clamp(-0.8, 0.8);
        let rm = (g.midtones + g.temperature * 0.20).clamp(-0.8, 0.8);
        let gm = (g.midtones - g.tint * 0.20).clamp(-0.8, 0.8);
        let bm = (g.midtones - g.temperature * 0.20).clamp(-0.8, 0.8);
        let rh = (g.highlights + g.temperature * 0.25).clamp(-0.8, 0.8);
        let gh = (g.highlights - g.tint * 0.15).clamp(-0.8, 0.8);
        let bh = (g.highlights - g.temperature * 0.25).clamp(-0.8, 0.8);
        filters.push(format!(
            "colorbalance=rs={rs:.3}:gs={gs:.3}:bs={bs:.3}:rm={rm:.3}:gm={gm:.3}:bm={bm:.3}:rh={rh:.3}:gh={gh:.3}:bh={bh:.3}"
        ));
    }
    if g.vignette > 0.01 {
        let angle = (std::f64::consts::PI / 3.0 * g.vignette.clamp(0.0, 1.0)).max(0.08);
        filters.push(format!("vignette=angle={angle:.3}"));
    }
    filters
}

/// Applies a `ColorGrade` struct onto a specific clip (`clip.grade`).
pub fn set_clip_grade(project: &mut Project, clip_id: &str, grade: Option<ColorGrade>) -> Result<()> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    c.grade = match grade {
        Some(g) => Some(serde_json::to_value(g).map_err(|e| CutError::Invalid(e.to_string()))?),
        None => None,
    };
    Ok(())
}

/// Stores a project-wide `.cube` LUT path in `project.extra["lut"]`.
pub fn set_project_lut(project: &mut Project, lut_path: Option<&str>) {
    match lut_path {
        Some(p) if !p.trim().is_empty() => {
            project.extra.insert("lut".into(), json!(p));
        }
        _ => {
            project.extra.remove("lut");
        }
    }
}

/// Extracts typed `ColorGrade` from a clip's `grade` Value or project LUT fallback.
pub fn resolve_clip_grade(project: &Project, grade_val: Option<&serde_json::Value>) -> Option<ColorGrade> {
    let mut g: ColorGrade = grade_val
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if g.lut_path.is_none() {
        g.lut_path = project
            .extra
            .get("lut")
            .and_then(|v| v.as_str())
            .map(str::to_string);
    }
    let has_grade = g.lut_path.is_some()
        || g.exposure.abs() > 0.005
        || (g.contrast - 1.0).abs() > 0.005
        || (g.saturation - 1.0).abs() > 0.005
        || g.temperature.abs() > 0.005
        || g.tint.abs() > 0.005
        || g.shadows.abs() > 0.005
        || g.midtones.abs() > 0.005
        || g.highlights.abs() > 0.005
        || g.vignette > 0.01;
    has_grade.then_some(g)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openframe_project::{create_project, Clip};
    use serde_json::Map;

    #[test]
    fn generates_and_parses_cinema_cube_lut_and_filters() {
        let tmp = tempfile::tempdir().unwrap();
        let lut_path = tmp.path().join("kodak_2383.cube");
        let generated = generate_cinema_lut_cube(&lut_path, "kodak-2383").unwrap();
        assert_eq!(generated.size, 33);
        assert_eq!(generated.table.len(), 33 * 33 * 33);

        let parsed = parse_cube_lut(&lut_path).unwrap();
        assert_eq!(parsed.size, 33);
        assert_eq!(parsed.table.len(), 35937);

        let grade = ColorGrade {
            exposure: 0.04,
            contrast: 1.08,
            saturation: 1.05,
            temperature: 0.12,
            vignette: 0.4,
            lut_path: Some(lut_path.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let filters = grade_to_ffmpeg_filters(&grade);
        assert!(filters.iter().any(|f| f.starts_with("lut3d=file=")));
        assert!(filters.iter().any(|f| f.starts_with("eq=")));
        assert!(filters.iter().any(|f| f.starts_with("colorbalance=")));
        assert!(filters.iter().any(|f| f.starts_with("vignette=")));

        let mut p = create_project("Grade");
        p.clips.push(Clip {
            id: "v1".into(),
            track: "V1".into(),
            asset: "/tmp/a.mp4".into(),
            at_s: 0.0,
            in_s: 0.0,
            out_s: 3.0,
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
        set_clip_grade(&mut p, "v1", Some(grade)).unwrap();
        assert!(resolve_clip_grade(&p, p.clips[0].grade.as_ref()).is_some());
    }
}
