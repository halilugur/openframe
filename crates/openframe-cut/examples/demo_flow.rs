use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use openframe_core::{
    detect_hardware_encoder, extract_peaks, extract_thumbnail, probe_media, BundledTools,
};
use openframe_cut::{
    add_marker, add_media, compute_pieces_and_duration, run_project_export, ExportRequest,
};
use openframe_project::{load_opn, new_opn_file, save_opn, Clip, MediaInfo};
use serde_json::Map;
use tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Rect, Stroke, Transform};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

const W: u32 = 1920;
const H: u32 = 1080;
const FPS: u32 = 30;

fn clamp01(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - clamp01(t);
    1.0 - u * u * u
}

fn load_font(candidates: &[&str]) -> Result<FontVec, Box<dyn std::error::Error>> {
    for path in candidates {
        if let Ok(bytes) = fs::read(path) {
            if let Ok(font) = FontVec::try_from_vec_and_index(bytes, 0) {
                return Ok(font);
            }
        }
    }
    Err("No usable system font found".into())
}

fn blend_pixel(buf: &mut [u8], x: i32, y: i32, r: u8, g: u8, b: u8, a: f32) {
    if x < 0 || y < 0 || x >= W as i32 || y >= H as i32 || a <= 0.001 {
        return;
    }
    let idx = ((y as usize * W as usize) + x as usize) * 4;
    let inv = 1.0 - a;
    buf[idx] = (r as f32 * a + buf[idx] as f32 * inv).round() as u8;
    buf[idx + 1] = (g as f32 * a + buf[idx + 1] as f32 * inv).round() as u8;
    buf[idx + 2] = (b as f32 * a + buf[idx + 2] as f32 * inv).round() as u8;
    buf[idx + 3] = 255;
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.min(w * 0.5).min(h * 0.5);
    let mut pb = PathBuilder::new();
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
    pb.finish()
}

fn fill_round_rect(pm: &mut Pixmap, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color) {
    if let Some(path) = rounded_rect_path(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn stroke_round_rect(
    pm: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    width: f32,
    color: Color,
) {
    if let Some(path) = rounded_rect_path(x, y, w, h, r) {
        let mut paint = Paint::default();
        paint.set_color(color);
        paint.anti_alias = true;
        let stroke = Stroke {
            width,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn draw_glow(pm: &mut Pixmap, cx: f32, cy: f32, radius: f32, r: u8, g: u8, b: u8, max_a: f32) {
    let steps = 16;
    for i in (1..=steps).rev() {
        let frac = i as f32 / steps as f32;
        let rad = radius * frac;
        let a = max_a * (1.0 - frac).powi(2) * 0.16;
        let mut pb = PathBuilder::new();
        pb.push_circle(cx, cy, rad);
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color_rgba8(r, g, b, (a * 255.0).clamp(0.0, 255.0) as u8);
            paint.anti_alias = true;
            pm.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }
}

fn build_bg_pixmap() -> Pixmap {
    let mut pm = Pixmap::new(W, H).expect("bg pixmap");
    pm.fill(Color::from_rgba8(11, 14, 20, 255));
    draw_glow(&mut pm, W as f32 * 0.28, H as f32 * 0.28, 680.0, 230, 145, 86, 0.55);
    draw_glow(&mut pm, W as f32 * 0.76, H as f32 * 0.78, 620.0, 77, 163, 255, 0.38);

    let mut paint = Paint::default();
    paint.set_color_rgba8(255, 255, 255, 11);
    let step = 80;
    for x in (0..W).step_by(step) {
        if let Some(rect) = Rect::from_xywh(x as f32, 0.0, 1.0, H as f32) {
            pm.fill_rect(rect, &paint, Transform::identity(), None);
        }
    }
    for y in (0..H).step_by(step) {
        if let Some(rect) = Rect::from_xywh(0.0, y as f32, W as f32, 1.0) {
            pm.fill_rect(rect, &paint, Transform::identity(), None);
        }
    }
    pm
}

fn draw_bg_grid(pm: &mut Pixmap, bg_cache: &Pixmap) {
    pm.data_mut().copy_from_slice(bg_cache.data());
}

fn measure_text(font: &FontVec, size: f32, text: &str) -> f32 {
    let scaled = font.as_scaled(PxScale::from(size));
    let mut width = 0.0f32;
    let mut prev = None;
    for ch in text.chars() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            width += scaled.kern(p, gid);
        }
        width += scaled.h_advance(gid);
        prev = Some(gid);
    }
    width
}

fn draw_text(
    pm: &mut Pixmap,
    font: &FontVec,
    size: f32,
    text: &str,
    x: f32,
    baseline_y: f32,
    rgba: [u8; 4],
    center: bool,
) {
    let scaled = font.as_scaled(PxScale::from(size));
    let total_w = if center {
        measure_text(font, size, text)
    } else {
        0.0
    };
    let mut pen_x = if center { x - total_w * 0.5 } else { x };
    let alpha_scale = rgba[3] as f32 / 255.0;
    let buf = pm.data_mut();
    let mut prev = None;

    for ch in text.chars() {
        let gid = scaled.glyph_id(ch);
        if let Some(p) = prev {
            pen_x += scaled.kern(p, gid);
        }
        let glyph = gid.with_scale_and_position(
            PxScale::from(size),
            ab_glyph::point(pen_x, baseline_y),
        );
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            outlined.draw(|gx, gy, cov| {
                let px = bounds.min.x as i32 + gx as i32;
                let py = bounds.min.y as i32 + gy as i32;
                blend_pixel(buf, px, py, rgba[0], rgba[1], rgba[2], cov * alpha_scale);
            });
        }
        pen_x += scaled.h_advance(gid);
        prev = Some(gid);
    }
}

async fn render_scene_to_mp4<F>(
    ffmpeg_bin: &Path,
    out_path: &Path,
    duration_s: f32,
    use_hw: bool,
    mut draw_frame: F,
) -> Result<(), Box<dyn std::error::Error>>
where
    F: FnMut(&mut Pixmap, usize, usize, f32),
{
    let total_frames = (duration_s * FPS as f32).round() as usize;
    let vcodec = if use_hw { "h264_videotoolbox" } else { "libx264" };
    let mut args = vec![
        "-y",
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgba",
        "-s",
        "1920x1080",
        "-r",
        "30",
        "-i",
        "pipe:0",
        "-c:v",
        vcodec,
    ];
    if use_hw {
        args.extend(["-b:v", "8M"]);
    } else {
        args.extend(["-crf", "18", "-preset", "medium"]);
    }
    args.extend(["-pix_fmt", "yuv420p", "-movflags", "+faststart"]);

    let mut child = Command::new(ffmpeg_bin)
        .args(&args)
        .arg(out_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;

    let mut stdin = child.stdin.take().ok_or("Missing ffmpeg stdin")?;
    let stderr_handle = child.stderr.take().map(|mut err_pipe| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = err_pipe.read_to_end(&mut buf).await;
            buf
        })
    });
    let mut pm = Pixmap::new(W, H).ok_or("Pixmap alloc failed")?;

    for f in 0..total_frames {
        let t = f as f32 / FPS as f32;
        draw_frame(&mut pm, f, total_frames, t);
        stdin.write_all(pm.data()).await?;
    }
    stdin.shutdown().await?;
    drop(stdin);
    let status = child.wait().await?;
    let err_bytes = match stderr_handle {
        Some(h) => h.await.unwrap_or_default(),
        None => Vec::new(),
    };
    if !status.success() {
        return Err(format!(
            "Scene encode failed: {}",
            String::from_utf8_lossy(&err_bytes)
        )
        .into());
    }
    Ok(())
}

/// Synthesizes a warm, pleasant stereo ambient soundtrack (Cmaj9 -> Am9 -> Fmaj7 -> G6) as 48kHz 16-bit PCM WAV.
fn write_ambient_soundtrack_wav(path: &Path, duration_s: f64) -> Result<(), Box<dyn std::error::Error>> {
    let sr = 48_000u32;
    let total_samples = (duration_s * sr as f64).round() as usize;
    let mut pcm = Vec::with_capacity(total_samples * 2);

    // 4 chords spanning ~3.8s each
    let chords: [[f64; 4]; 4] = [
        [130.81, 196.00, 246.94, 293.66], // Cmaj9
        [110.00, 164.81, 246.94, 261.63], // Am9
        [87.31, 174.61, 220.00, 261.63],  // Fmaj7
        [98.00, 196.00, 246.94, 329.63],  // G6
    ];
    let chord_len = duration_s / 4.0;
    let tau = std::f64::consts::TAU;

    for i in 0..total_samples {
        let t = i as f64 / sr as f64;
        let chord_idx = ((t / chord_len) as usize).min(3);
        let local_t = t - chord_idx as f64 * chord_len;
        let chord_env = (local_t / 0.35).min(1.0) * ((chord_len - local_t) / 0.45).clamp(0.25, 1.0);
        let freqs = chords[chord_idx];

        let mut left = 0.0f64;
        let mut right = 0.0f64;

        // Warm detuned pad voices
        for (vi, &f) in freqs.iter().enumerate() {
            let detune = 1.0 + (vi as f64 - 1.5) * 0.0018;
            let lfo = 1.0 + 0.0015 * (tau * 0.35 * t + vi as f64).sin();
            let s1 = (tau * f * detune * lfo * t).sin();
            let s2 = 0.28 * (tau * f * 2.0 * detune * t).sin();
            let pan = 0.35 + 0.3 * (vi as f64 / 3.0);
            let voice = (s1 + s2) * 0.16;
            left += voice * (1.0 - pan * 0.4);
            right += voice * (0.6 + pan * 0.4);
        }

        // Gentle 120 BPM warm sub pulse (every 0.5s)
        let beat_t = t % 0.5;
        let pulse_env = (-beat_t * 11.0).exp();
        let sub_freq = 65.0 - 18.0 * (beat_t / 0.12).min(1.0);
        let pulse = (tau * sub_freq * beat_t).sin() * pulse_env * 0.16;
        left += pulse;
        right += pulse;

        // Soft bell shimmer on scene transitions
        for &mark in &[0.0, 3.6, 7.4, 11.2] {
            if t >= mark {
                let dt = t - mark;
                if dt < 1.8 {
                    let chime_env = (dt / 0.02).min(1.0) * (-dt * 2.8).exp();
                    let chime = (tau * 587.33 * dt).sin() * 0.08 + (tau * 880.0 * dt).sin() * 0.05;
                    left += chime * chime_env * 0.9;
                    right += chime * chime_env * 1.1;
                }
            }
        }

        // Global fade-in (0.8s) and fade-out (1.2s)
        let master_env = (t / 0.8).min(1.0) * ((duration_s - t) / 1.2).clamp(0.0, 1.0);
        let l = (left * chord_env * master_env * 0.65).clamp(-0.92, 0.92);
        let r = (right * chord_env * master_env * 0.65).clamp(-0.92, 0.92);
        pcm.push((l * i16::MAX as f64) as i16);
        pcm.push((r * i16::MAX as f64) as i16);
    }

    let data_bytes = (pcm.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let mut f = File::create(path)?;
    f.write_all(b"RIFF")?;
    f.write_all(&riff_size.to_le_bytes())?;
    f.write_all(b"WAVE")?;
    f.write_all(b"fmt ")?;
    f.write_all(&16u32.to_le_bytes())?; // PCM fmt chunk size
    f.write_all(&1u16.to_le_bytes())?; // PCM format
    f.write_all(&2u16.to_le_bytes())?; // Stereo
    f.write_all(&sr.to_le_bytes())?;
    f.write_all(&(sr * 4).to_le_bytes())?; // Byte rate
    f.write_all(&4u16.to_le_bytes())?; // Block align
    f.write_all(&16u16.to_le_bytes())?; // Bits per sample
    f.write_all(b"data")?;
    f.write_all(&data_bytes.to_le_bytes())?;
    for s in pcm {
        f.write_all(&s.to_le_bytes())?;
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out_dir = workspace_root.join("demo_output");
    let scenes_dir = out_dir.join("scenes");
    let thumbs_dir = out_dir.join("thumbs");
    fs::create_dir_all(&scenes_dir)?;
    fs::create_dir_all(&thumbs_dir)?;

    let tools = BundledTools::discover(None);
    let hw = detect_hardware_encoder(&tools).await;
    let use_hw = hw.h264.is_some();
    println!("Hardware encoder: available={}, h264={:?}", hw.available, hw.h264);

    let font_sans = load_font(&[
        "/System/Library/Fonts/SFNS.ttf",
        "/System/Library/Fonts/Helvetica.ttc",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
    ])?;
    let font_mono = load_font(&[
        "/System/Library/Fonts/SFNSMono.ttf",
        "/System/Library/Fonts/Menlo.ttc",
        "/System/Library/Fonts/SFNS.ttf",
    ])?;

    let ffmpeg = tools.ffmpeg_cmd();
    let bg_cache = build_bg_pixmap();

    // --- Scene 1: Intro (4.0s) ---
    let s1_path = scenes_dir.join("scene_01_intro.mp4");
    println!("Rendering Scene 1 (Intro)...");
    render_scene_to_mp4(&ffmpeg, &s1_path, 4.0, use_hw, |pm, _f, _tot, t| {
        draw_bg_grid(pm, &bg_cache);
        let e1 = ease_out_cubic(t / 0.85);
        let e2 = ease_out_cubic((t - 0.35) / 0.85);
        let e3 = ease_out_cubic((t - 0.65) / 0.85);

        // Pill badge
        let badge_y = 330.0 + (1.0 - e1) * 26.0;
        let a1 = (e1 * 255.0) as u8;
        fill_round_rect(pm, 780.0, badge_y, 360.0, 44.0, 22.0, Color::from_rgba8(230, 145, 86, (e1 * 38.0) as u8));
        stroke_round_rect(pm, 780.0, badge_y, 360.0, 44.0, 22.0, 1.5, Color::from_rgba8(230, 145, 86, (e1 * 165.0) as u8));
        draw_text(pm, &font_mono, 20.0, "RUST + TAURI V2  •  v0.1.1", 960.0, badge_y + 29.0, [242, 180, 130, a1], true);

        // Main Hero Title
        let title_y = 500.0 + (1.0 - e1) * 40.0;
        draw_text(pm, &font_sans, 118.0, "OPENFRAME", 960.0, title_y, [246, 248, 252, a1], true);

        // Subtitle
        let sub_y = 582.0 + (1.0 - e2) * 24.0;
        let a2 = (e2 * 255.0) as u8;
        draw_text(pm, &font_sans, 40.0, "Yerel Non-Lineer Video Motoru & Stüdyo Arayüzü", 960.0, sub_y, [168, 178, 198, a2], true);

        // Accent progress bar
        let bar_w = 420.0 * e3;
        fill_round_rect(pm, 960.0 - bar_w * 0.5, 646.0, bar_w.max(4.0), 5.0, 2.5, Color::from_rgba8(230, 145, 86, (e3 * 245.0) as u8));

        // Bottom caption
        draw_text(pm, &font_mono, 22.0, "APPLE SILICON VIDEOTOOLBOX  |  NATIVE TAURI v2  |  ATOMIC .OPN", 960.0, 740.0, [118, 130, 152, (e3 * 220.0) as u8], true);
    }).await?;

    // --- Scene 2: Modular Architecture Cards (4.2s) ---
    let s2_path = scenes_dir.join("scene_02_architecture.mp4");
    println!("Rendering Scene 2 (Architecture)...");
    let cards = [
        ("01 / PROJECT ENGINE", "openframe-project", "Atomik .opn kaydı, yol normalizasyonu, çoklu sekans & undo/redo geçmişi", 0.94f32, [230, 145, 86]),
        ("02 / MEDIA & PROTOCOL", "openframe-core", "openframe-app:// HTTP 206 byte-range akışı, ffprobe & dalga formu analizi", 0.88f32, [77, 163, 255]),
        ("03 / TIMELINE & EXPORT", "openframe-cut", "Razor, trim, close-gaps, çoklu xfade geçişleri & VideoToolbox GPU", 0.91f32, [74, 210, 149]),
        ("04 / AI & MCP BRIDGE", "openframe-ai + mcp", "OS Keychain anahtar yönetimi & --mcp-stdio JSON-RPC 2.0 köprüsü", 0.85f32, [196, 132, 252]),
    ];
    render_scene_to_mp4(&ffmpeg, &s2_path, 4.2, use_hw, |pm, _f, _tot, t| {
        draw_bg_grid(pm, &bg_cache);
        let eh = ease_out_cubic(t / 0.65);
        let ah = (eh * 255.0) as u8;
        draw_text(pm, &font_mono, 22.0, "MODÜLER MİMARİ", 140.0, 132.0, [230, 145, 86, ah], false);
        draw_text(pm, &font_sans, 58.0, "6 Bağımsız Rust Crate ile Tam Kontrol", 140.0, 200.0, [244, 247, 252, ah], false);

        for (i, (tag, name, desc, pct, accent)) in cards.iter().enumerate() {
            let delay = 0.25 + i as f32 * 0.22;
            let ec = ease_out_cubic((t - delay) / 0.7);
            if ec <= 0.01 {
                continue;
            }
            let col = (i % 2) as f32;
            let row = (i / 2) as f32;
            let cx = 140.0 + col * 840.0;
            let cy = 280.0 + row * 320.0 + (1.0 - ec) * 32.0;
            let cw = 800.0;
            let ch = 280.0;
            let ac = (ec * 255.0) as u8;

            fill_round_rect(pm, cx, cy, cw, ch, 20.0, Color::from_rgba8(21, 25, 36, (ec * 235.0) as u8));
            stroke_round_rect(pm, cx, cy, cw, ch, 20.0, 1.5, Color::from_rgba8(accent[0], accent[1], accent[2], (ec * 120.0) as u8));
            fill_round_rect(pm, cx + 32.0, cy + 32.0, 10.0, 38.0, 5.0, Color::from_rgba8(accent[0], accent[1], accent[2], ac));

            draw_text(pm, &font_mono, 18.0, tag, cx + 58.0, cy + 50.0, [accent[0], accent[1], accent[2], ac], false);
            draw_text(pm, &font_sans, 38.0, name, cx + 32.0, cy + 114.0, [242, 245, 250, ac], false);
            draw_text(pm, &font_sans, 22.0, desc, cx + 32.0, cy + 160.0, [164, 175, 196, ac], false);

            // Metric bar
            fill_round_rect(pm, cx + 32.0, cy + 216.0, cw - 64.0, 12.0, 6.0, Color::from_rgba8(35, 42, 58, ac));
            let fill_w = (cw - 64.0) * pct * ec;
            fill_round_rect(pm, cx + 32.0, cy + 216.0, fill_w.max(6.0), 12.0, 6.0, Color::from_rgba8(accent[0], accent[1], accent[2], ac));
        }
    }).await?;

    // --- Scene 3: Live Multi-Track Timeline Animation (4.2s) ---
    let s3_path = scenes_dir.join("scene_03_timeline.mp4");
    println!("Rendering Scene 3 (Timeline Engine)...");
    render_scene_to_mp4(&ffmpeg, &s3_path, 4.2, use_hw, |pm, _f, _tot, t| {
        draw_bg_grid(pm, &bg_cache);
        let eh = ease_out_cubic(t / 0.6);
        let ah = (eh * 255.0) as u8;
        draw_text(pm, &font_mono, 22.0, "ZAMAN ÇİZELGESİ & KESİM MOTORU", 140.0, 130.0, [77, 163, 255, ah], false);
        draw_text(pm, &font_sans, 56.0, "Gerçek Zamanlı Razor, Gap Kapatma & Hız Kontrolü", 140.0, 196.0, [244, 247, 252, ah], false);

        // Timeline frame container
        let tx = 140.0f32;
        let ty = 260.0f32;
        let tw = 1640.0f32;
        let th = 640.0f32;
        fill_round_rect(pm, tx, ty, tw, th, 22.0, Color::from_rgba8(18, 22, 31, 240));
        stroke_round_rect(pm, tx, ty, tw, th, 22.0, 1.5, Color::from_rgba8(62, 74, 98, 220));

        // Time ruler
        fill_round_rect(pm, tx + 220.0, ty + 20.0, tw - 250.0, 44.0, 8.0, Color::from_rgba8(26, 31, 44, 255));
        for sec in 0..=14 {
            let rx = tx + 230.0 + (sec as f32 / 14.0) * (tw - 270.0);
            let mut p = Paint::default();
            p.set_color_rgba8(110, 125, 150, 160);
            if let Some(r) = Rect::from_xywh(rx, ty + 46.0, 1.5, 16.0) {
                pm.fill_rect(r, &p, Transform::identity(), None);
            }
            if sec % 2 == 0 {
                draw_text(pm, &font_mono, 15.0, &format!("{sec:02}:00"), rx - 18.0, ty + 40.0, [145, 160, 185, 220], false);
            }
        }

        // Tracks
        let tracks = [
            ("V2", "Üst Katman", [77, 163, 255]),
            ("V1", "Ana Video", [230, 145, 86]),
            ("A1", "Konuşma", [74, 210, 149]),
            ("A2", "Müzik / DSP", [196, 132, 252]),
        ];
        let cut_happened = t > 1.75;
        let gap_closed = t > 2.65;
        let shift = if gap_closed { ease_out_cubic((t - 2.65) / 0.55) * 60.0 } else { 0.0 };

        for (idx, (tid, tlabel, col)) in tracks.iter().enumerate() {
            let ry = ty + 90.0 + idx as f32 * 130.0;
            fill_round_rect(pm, tx + 24.0, ry, 176.0, 106.0, 12.0, Color::from_rgba8(26, 31, 44, 255));
            draw_text(pm, &font_mono, 22.0, tid, tx + 44.0, ry + 48.0, [col[0], col[1], col[2], 255], false);
            draw_text(pm, &font_sans, 18.0, tlabel, tx + 44.0, ry + 80.0, [155, 168, 190, 220], false);

            // Track lane
            fill_round_rect(pm, tx + 220.0, ry, tw - 250.0, 106.0, 12.0, Color::from_rgba8(23, 27, 38, 255));

            if idx == 0 {
                // V2 split animation
                if !cut_happened {
                    fill_round_rect(pm, tx + 240.0, ry + 12.0, 880.0, 82.0, 10.0, Color::from_rgba8(col[0], col[1], col[2], 190));
                    draw_text(pm, &font_sans, 20.0, "Sahne Geçiş Katmanı (1.0x)", tx + 264.0, ry + 58.0, [255, 255, 255, 240], false);
                } else {
                    fill_round_rect(pm, tx + 240.0, ry + 12.0, 440.0, 82.0, 10.0, Color::from_rgba8(col[0], col[1], col[2], 200));
                    draw_text(pm, &font_sans, 19.0, "Parça A", tx + 264.0, ry + 58.0, [255, 255, 255, 240], false);
                    let rx_clip = tx + 760.0 - shift;
                    fill_round_rect(pm, rx_clip, ry + 12.0, 420.0, 82.0, 10.0, Color::from_rgba8(col[0], col[1], col[2], 235));
                    draw_text(pm, &font_sans, 19.0, "Parça B (1.5x Hız)", rx_clip + 24.0, ry + 58.0, [255, 255, 255, 245], false);
                }
            } else if idx == 1 {
                for b in 0..4 {
                    let bx = tx + 240.0 + b as f32 * 338.0;
                    fill_round_rect(pm, bx, ry + 12.0, 324.0, 82.0, 10.0, Color::from_rgba8(col[0], col[1], col[2], 185));
                    draw_text(pm, &font_mono, 18.0, &format!("SCENE_0{}.MP4", b + 1), bx + 20.0, ry + 58.0, [14, 17, 24, 245], false);
                }
            } else {
                // Audio waveform clip
                fill_round_rect(pm, tx + 240.0, ry + 12.0, 1340.0, 82.0, 10.0, Color::from_rgba8(col[0], col[1], col[2], 70));
                stroke_round_rect(pm, tx + 240.0, ry + 12.0, 1340.0, 82.0, 10.0, 1.5, Color::from_rgba8(col[0], col[1], col[2], 180));
                for k in 0..84 {
                    let wx = tx + 258.0 + k as f32 * 15.5;
                    let amp = ((k as f32 * 0.45 + t * 4.0).sin().abs() * 0.65 + 0.2) * 56.0;
                    let wy = ry + 53.0 - amp * 0.5;
                    fill_round_rect(pm, wx, wy, 7.0, amp, 3.0, Color::from_rgba8(col[0], col[1], col[2], 220));
                }
            }
        }

        // Animated Playhead sweeping left-to-right
        let play_frac = clamp01(t / 3.9);
        let px = tx + 235.0 + play_frac * (tw - 290.0);
        let mut ph_paint = Paint::default();
        ph_paint.set_color_rgba8(255, 92, 74, 245);
        if let Some(r) = Rect::from_xywh(px - 1.5, ty + 20.0, 3.0, th - 36.0) {
            pm.fill_rect(r, &ph_paint, Transform::identity(), None);
        }
        fill_round_rect(pm, px - 12.0, ty + 14.0, 24.0, 20.0, 5.0, Color::from_rgba8(255, 92, 74, 255));

        // Status pill
        let status = if gap_closed {
            "✓ CLOSE ALL GAPS TAMAMLANDI"
        } else if cut_happened {
            "✂ RAZOR SPLIT @ 01.50s"
        } else {
            "▶ ÖNİZLEME OYNATILIYOR"
        };
        fill_round_rect(pm, 1380.0, 146.0, 400.0, 46.0, 23.0, Color::from_rgba8(32, 39, 54, 240));
        stroke_round_rect(pm, 1380.0, 146.0, 400.0, 46.0, 23.0, 1.5, Color::from_rgba8(230, 145, 86, 200));
        draw_text(pm, &font_mono, 18.0, status, 1580.0, 175.0, [242, 188, 138, 255], true);
    }).await?;

    // --- Scene 4: Outro (3.8s) ---
    let s4_path = scenes_dir.join("scene_04_outro.mp4");
    println!("Rendering Scene 4 (Outro)...");
    render_scene_to_mp4(&ffmpeg, &s4_path, 3.8, use_hw, |pm, _f, _tot, t| {
        draw_bg_grid(pm, &bg_cache);
        let e_in = ease_out_cubic(t / 0.75);
        let e_out = if t > 3.0 { 1.0 - clamp01((t - 3.0) / 0.75) } else { 1.0 };
        let alpha = (e_in * e_out * 255.0) as u8;

        draw_text(pm, &font_sans, 96.0, "SAF RUST. SIFIR LİSANS.", 960.0, 480.0 + (1.0 - e_in) * 28.0, [246, 248, 252, alpha], true);
        draw_text(pm, &font_sans, 38.0, "Openframe ile Açık ve Hızlı Video Prodüksiyonu", 960.0, 560.0 + (1.0 - e_in) * 18.0, [168, 178, 198, alpha], true);
        fill_round_rect(pm, 820.0, 616.0, 280.0 * e_in, 4.0, 2.0, Color::from_rgba8(230, 145, 86, alpha));
        draw_text(pm, &font_mono, 20.0, "demo_output/Openframe_Showcase.opn", 960.0, 680.0, [120, 134, 158, alpha], true);
    }).await?;

    // --- Soundtrack WAV (15.0s ambient progression) ---
    let wav_path = out_dir.join("soundtrack.wav");
    println!("Synthesizing stereo ambient soundtrack...");
    write_ambient_soundtrack_wav(&wav_path, 15.0)?;

    // --- Assemble real .opn project & export final video ---
    let mut opn = new_opn_file("Openframe_Showcase", "tr");
    let mut project = opn.sequences[0].project.clone();

    let scene_files = [
        ("Sahne 1 — Açılış", &s1_path),
        ("Sahne 2 — Mimari", &s2_path),
        ("Sahne 3 — Zaman Çizelgesi", &s3_path),
        ("Sahne 4 — Kapanış", &s4_path),
    ];

    let mut cursor = 0.0f64;
    for (idx, (label, path)) in scene_files.iter().enumerate() {
        let probed = probe_media(&tools, path).await?;
        let _ = extract_thumbnail(&tools, path, 1.5, &thumbs_dir).await?;
        let info = MediaInfo {
            duration_s: probed.duration_s,
            has_video: probed.has_video,
            has_audio: probed.has_audio,
            width: probed.width,
            height: probed.height,
            fps: probed.fps,
            extra: Map::new(),
        };
        let src = add_media(&mut project, path.to_str().unwrap(), info.clone(), true);
        project.clips.push(Clip {
            id: format!("clip_v1_{}", idx + 1),
            track: "V1".into(),
            asset: src.path.clone(),
            at_s: cursor,
            in_s: 0.0,
            out_s: probed.duration_s,
            label: Some((*label).to_string()),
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
        add_marker(
            &mut project,
            cursor,
            Some((*label).to_string()),
            Some("#e69156".into()),
        );
        cursor = (cursor + probed.duration_s - 0.4).max(0.0);
    }

    let wav_probe = probe_media(&tools, &wav_path).await?;
    let peaks = extract_peaks(&tools, &wav_path, 48).await?;
    println!("Soundtrack peaks ({} buckets): {:?}", peaks.len(), &peaks[..8]);

    let audio_src = add_media(
        &mut project,
        wav_path.to_str().unwrap(),
        MediaInfo {
            duration_s: wav_probe.duration_s,
            has_video: false,
            has_audio: true,
            width: None,
            height: None,
            fps: None,
            extra: Map::new(),
        },
        true,
    );
    project.clips.push(Clip {
        id: "clip_a2_music".into(),
        track: "A2".into(),
        asset: audio_src.path,
        at_s: 0.0,
        in_s: 0.0,
        out_s: wav_probe.duration_s,
        label: Some("Ambient Müzik".into()),
        off: None,
        muted: None,
        gain_db: Some(0.0),
        speed: Some(1.0),
        transform: None,
        image: None,
        grade: None,
        title_out: None,
        reversed: None,
        extra: Map::new(),
    });

    let (pieces, total_dur) = compute_pieces_and_duration(&project);
    opn.sequences[0].project = project.clone();

    let opn_path = out_dir.join("Openframe_Showcase.opn");
    save_opn(&opn_path, &opn, None)?;
    let reloaded = load_opn(&opn_path, None)?;

    let export_path = out_dir.join("openframe_showcase.mp4");
    let (exported_file, used_hw_export) = run_project_export(
        &tools,
        &reloaded.sequences[0].project,
        &ExportRequest {
            output_path: export_path.clone(),
            codec: None,
            use_hardware: use_hw,
            crf: Some(18),
            audio_bitrate: Some("192k".into()),
            crossfade_s: 0.4,
        },
    )
    .await?;

    let final_probe = probe_media(&tools, &exported_file).await?;
    println!("\n=== Showcase Export Complete ===");
    println!("Project   : {} (pieces={}, durationS={:.2}s)", opn_path.display(), pieces.len(), total_dur);
    println!(
        "Export MP4: {} ({} bytes, hardware={})",
        exported_file.display(),
        fs::metadata(&exported_file)?.len(),
        used_hw_export
    );
    println!(
        "Probed    : {:.2}s, {}x{} @ {:?}fps, video={:?}, audio={:?}",
        final_probe.duration_s,
        final_probe.width.unwrap_or(0),
        final_probe.height.unwrap_or(0),
        final_probe.fps,
        final_probe.video_codec,
        final_probe.audio_codec
    );

    Ok(())
}
