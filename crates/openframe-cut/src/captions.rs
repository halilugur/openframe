use std::fs;
use std::path::Path;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use serde::{Deserialize, Serialize};
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Rect, Transform};

use crate::ops::{CutError, Result};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CaptionWord {
    pub text: String,
    pub start_s: f64,
    pub end_s: f64,
    #[serde(default)]
    pub emphasis: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CaptionCue {
    pub id: String,
    pub start_s: f64,
    pub end_s: f64,
    pub text: String,
    #[serde(default)]
    pub words: Vec<CaptionWord>,
}

/// Composes timed `CaptionCue` lines from word-level transcripts bounded by `max_words` per cue.
pub fn compose_captions(words: &[CaptionWord], max_words: usize) -> Vec<CaptionCue> {
    let limit = max_words.max(1);
    let mut cues = Vec::new();
    for (idx, chunk) in words.chunks(limit).enumerate() {
        let start_s = chunk.first().map(|w| w.start_s).unwrap_or(0.0);
        let end_s = chunk.last().map(|w| w.end_s).unwrap_or(start_s + 0.5);
        let text = chunk
            .iter()
            .map(|w| match &w.emoji {
                Some(em) if !em.is_empty() => format!("{} {em}", w.text),
                _ => w.text.clone(),
            })
            .collect::<Vec<_>>()
            .join(" ");
        cues.push(CaptionCue {
            id: format!("cap_{}", idx + 1),
            start_s,
            end_s: end_s.max(start_s + 0.1),
            text,
            words: chunk.to_vec(),
        });
    }
    cues
}

pub fn edit_caption(
    cues: &mut [CaptionCue],
    cue_id: &str,
    new_text: Option<&str>,
    start_s: Option<f64>,
    end_s: Option<f64>,
) -> Result<()> {
    let cue = cues
        .iter_mut()
        .find(|c| c.id == cue_id)
        .ok_or_else(|| CutError::NotFound(cue_id.to_string()))?;
    if let Some(t) = new_text {
        cue.text = t.to_string();
    }
    if let Some(s) = start_s {
        cue.start_s = s.max(0.0);
    }
    if let Some(e) = end_s {
        cue.end_s = e.max(cue.start_s + 0.05);
    }
    Ok(())
}

fn format_srt_ts(sec: f64, comma: char) -> String {
    let ms_total = (sec.max(0.0) * 1000.0).round() as u64;
    let ms = ms_total % 1000;
    let s_total = ms_total / 1000;
    let s = s_total % 60;
    let m = (s_total / 60) % 60;
    let h = s_total / 3600;
    format!("{h:02}:{m:02}:{s:02}{comma}{ms:03}")
}

fn parse_srt_ts(raw: &str) -> Option<f64> {
    let norm = raw.trim().replace(',', ".");
    let parts: Vec<&str> = norm.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let h: f64 = parts[0].parse().ok()?;
    let m: f64 = parts[1].parse().ok()?;
    let s: f64 = parts[2].parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + s)
}

/// Serializes caption cues into standard SubRip (`.srt`) format.
pub fn export_srt(cues: &[CaptionCue]) -> String {
    let mut out = String::new();
    for (i, c) in cues.iter().enumerate() {
        out.push_str(&format!(
            "{}\n{} --> {}\n{}\n\n",
            i + 1,
            format_srt_ts(c.start_s, ','),
            format_srt_ts(c.end_s, ','),
            c.text.trim()
        ));
    }
    out
}

/// Serializes caption cues into WebVTT (`.vtt`) format.
pub fn export_vtt(cues: &[CaptionCue]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for c in cues {
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            format_srt_ts(c.start_s, '.'),
            format_srt_ts(c.end_s, '.'),
            c.text.trim()
        ));
    }
    out
}

/// Parses an `.srt` string into `CaptionCue` entries.
pub fn import_srt(srt: &str) -> Vec<CaptionCue> {
    let normalized = srt.replace("\r\n", "\n");
    let mut cues = Vec::new();
    for block in normalized.split("\n\n") {
        let lines: Vec<&str> = block.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if lines.len() < 2 {
            continue;
        }
        let ts_idx = if lines[0].contains("-->") { 0 } else { 1 };
        let Some(ts_line) = lines.get(ts_idx) else {
            continue;
        };
        let Some((s_str, e_str)) = ts_line.split_once("-->") else {
            continue;
        };
        let (Some(start_s), Some(end_s)) = (parse_srt_ts(s_str), parse_srt_ts(e_str)) else {
            continue;
        };
        let text = lines[ts_idx + 1..].join("\n");
        let id = format!("cap_{}", cues.len() + 1);
        cues.push(CaptionCue {
            id,
            start_s,
            end_s: end_s.max(start_s + 0.05),
            text,
            words: Vec::new(),
        });
    }
    cues
}

fn load_system_font(mono: bool) -> Result<FontVec> {
    let candidates: &[&str] = if mono {
        &[
            "/System/Library/Fonts/SFNSMono.ttf",
            "/System/Library/Fonts/Menlo.ttc",
            "/System/Library/Fonts/SFNS.ttf",
        ]
    } else {
        &[
            "/System/Library/Fonts/SFNS.ttf",
            "/System/Library/Fonts/Helvetica.ttc",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
        ]
    };
    for p in candidates {
        if let Ok(bytes) = fs::read(p) {
            if let Ok(f) = FontVec::try_from_vec_and_index(bytes, 0) {
                return Ok(f);
            }
        }
    }
    Err(CutError::Invalid("No usable system font found".into()))
}

fn blend_px(buf: &mut [u8], w: u32, h: u32, x: i32, y: i32, rgba: [u8; 4], cov: f32) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 || cov <= 0.001 {
        return;
    }
    let idx = ((y as usize * w as usize) + x as usize) * 4;
    let sa = (cov * (rgba[3] as f32 / 255.0)).clamp(0.0, 1.0);
    let inv = 1.0 - sa;
    buf[idx] = (rgba[0] as f32 * sa + buf[idx] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    buf[idx + 1] = (rgba[1] as f32 * sa + buf[idx + 1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    buf[idx + 2] = (rgba[2] as f32 * sa + buf[idx + 2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    buf[idx + 3] = (sa * 255.0 + buf[idx + 3] as f32 * inv).round().clamp(0.0, 255.0) as u8;
}

fn measure_tracked(font: &FontVec, size: f32, text: &str, tracking: f32) -> f32 {
    let scaled = font.as_scaled(PxScale::from(size));
    let mut w = 0.0f32;
    let mut prev = None;
    let chars: Vec<char> = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    for (i, &ch) in chars.iter().enumerate() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            w += scaled.kern(p, gid);
        }
        w += scaled.h_advance(gid);
        if i + 1 < chars.len() {
            w += tracking;
        }
        prev = Some(gid);
    }
    w
}

fn draw_tracked(
    pm: &mut Pixmap,
    font: &FontVec,
    size: f32,
    text: &str,
    x: f32,
    baseline_y: f32,
    rgba: [u8; 4],
    tracking: f32,
    center: bool,
) {
    let w = pm.width();
    let h = pm.height();
    let scaled = font.as_scaled(PxScale::from(size));
    let total_w = if center {
        measure_tracked(font, size, text, tracking)
    } else {
        0.0
    };
    let mut pen_x = if center { x - total_w * 0.5 } else { x };
    let buf = pm.data_mut();
    let mut prev = None;

    for raw_ch in text.chars() {
        let ch = if raw_ch.is_control() { ' ' } else { raw_ch };
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            pen_x += scaled.kern(p, gid);
        }
        let glyph = gid.with_scale_and_position(PxScale::from(size), ab_glyph::point(pen_x, baseline_y));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            outlined.draw(|gx, gy, cov| {
                blend_px(
                    buf,
                    w,
                    h,
                    bounds.min.x as i32 + gx as i32,
                    bounds.min.y as i32 + gy as i32,
                    rgba,
                    cov,
                );
            });
        }
        pen_x += scaled.h_advance(gid) + tracking;
        prev = Some(gid);
    }
}

fn fill_pill(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color) {
    let mut pb = PathBuilder::new();
    let r = r.min(w * 0.5).min(h * 0.5);
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
    if let Some(path) = pb.finish() {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
    let _ = Rect::from_xywh(x, y, w, h);
}

/// Renders a crisp transparent PNG subtitle/title overlay using adaptive contrast looks:
/// - `"cinema"` / `"editorial"` / `"bold"`: soft translucent obsidian glass pill behind lower-third caption
/// - `"title-dark"`: clean cinema title without background pill on dark scenes
/// - `"light-sky"`: crisp deep charcoal/ink typography with subtle soft light halo for bright morning skies
pub fn render_caption_overlay_png(
    cue: &CaptionCue,
    look_id: &str,
    width: u32,
    height: u32,
    out_png: &Path,
) -> Result<()> {
    if let Some(parent) = out_png.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| CutError::Invalid(format!("Failed to create caption dir: {e}")))?;
    }
    let font_sans = load_system_font(false)?;
    let font_mono = load_system_font(true)?;
    let mut pm = Pixmap::new(width.max(64), height.max(64))
        .ok_or_else(|| CutError::Invalid("Invalid PNG canvas size".into()))?;
    let w_f = width as f32;
    let h_f = height as f32;

    match look_id {
        "light-sky" => {
            // Centered morning-sky finale card: deep ink title + warm sunlit halo + high-contrast eyebrow pill
            let lines: Vec<&str> = cue.text.lines().collect();
            let title = lines.first().copied().unwrap_or(cue.text.as_str());
            let sub = lines.get(1).copied().unwrap_or("");
            // Subtle warm cream radial/soft backing pill only under small sub-tag so thin mono chars stay crisp
            draw_tracked(&mut pm, &font_sans, 108.0, title, w_f * 0.5, h_f * 0.275 + 2.0, [255, 250, 242, 130], 7.0, true);
            draw_tracked(&mut pm, &font_sans, 108.0, title, w_f * 0.5, h_f * 0.275, [22, 27, 38, 248], 7.0, true);
            if !sub.is_empty() {
                let sw = measure_tracked(&font_mono, 21.0, sub, 5.5);
                let pw = sw + 44.0;
                let ph = 38.0;
                fill_pill(
                    &mut pm,
                    (w_f - pw) * 0.5,
                    h_f * 0.308,
                    pw,
                    ph,
                    19.0,
                    Color::from_rgba8(14, 18, 27, 178),
                );
                draw_tracked(
                    &mut pm,
                    &font_mono,
                    21.0,
                    sub,
                    w_f * 0.5,
                    h_f * 0.308 + 26.0,
                    [240, 192, 138, 255],
                    5.5,
                    true,
                );
            }
        }
        "title-dark" => {
            let lines: Vec<&str> = cue.text.lines().collect();
            let main_txt = lines.first().copied().unwrap_or(cue.text.as_str());
            let sub = lines.get(1).copied().unwrap_or("");
            draw_tracked(&mut pm, &font_sans, 104.0, main_txt, 138.0, h_f * 0.76 + 3.0, [4, 6, 10, 165], 6.0, false);
            draw_tracked(&mut pm, &font_sans, 104.0, main_txt, 136.0, h_f * 0.76, [250, 248, 244, 255], 6.0, false);
            if !sub.is_empty() {
                draw_tracked(&mut pm, &font_mono, 21.0, sub, 140.0, h_f * 0.76 + 50.0 + 2.0, [4, 6, 10, 180], 6.5, false);
                draw_tracked(&mut pm, &font_mono, 21.0, sub, 140.0, h_f * 0.76 + 50.0, [238, 178, 118, 255], 6.5, false);
            }
        }
        _ => {
            // Lower-third translucent obsidian pill subtitle
            let text_w = measure_tracked(&font_sans, 38.0, cue.text.trim(), 1.2);
            let pw = (text_w + 56.0).min(w_f - 120.0);
            let ph = 64.0;
            let px = (w_f - pw) * 0.5;
            let py = h_f - 124.0;
            fill_pill(&mut pm, px, py, pw, ph, 14.0, Color::from_rgba8(10, 14, 22, 184));
            draw_tracked(
                &mut pm,
                &font_sans,
                38.0,
                cue.text.trim(),
                w_f * 0.5,
                py + 44.0,
                [248, 249, 252, 255],
                1.2,
                true,
            );
        }
    }

    pm.save_png(out_png)
        .map_err(|e| CutError::Invalid(format!("Failed to write caption PNG: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_srt_vtt_and_renders_png() {
        let words = vec![
            CaptionWord { text: "Bazen".into(), start_s: 0.5, end_s: 1.0, emphasis: false, emoji: None },
            CaptionWord { text: "tek".into(), start_s: 1.0, end_s: 1.4, emphasis: true, emoji: None },
            CaptionWord { text: "kıvılcım".into(), start_s: 1.4, end_s: 2.2, emphasis: true, emoji: None },
        ];
        let mut cues = compose_captions(&words, 3);
        assert_eq!(cues.len(), 1);
        edit_caption(&mut cues, "cap_1", Some("Bazen tek bir kıvılcım"), None, None).unwrap();

        let srt = export_srt(&cues);
        assert!(srt.contains("00:00:00,500 --> 00:00:02,200"));
        let parsed = import_srt(&srt);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].text, "Bazen tek bir kıvılcım");

        let vtt = export_vtt(&cues);
        assert!(vtt.starts_with("WEBVTT"));

        let tmp = tempfile::tempdir().unwrap();
        let png_path = tmp.path().join("cap.png");
        render_caption_overlay_png(&parsed[0], "cinema", 1280, 720, &png_path).unwrap();
        assert!(png_path.is_file());
    }
}
