use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use openframe_core::{
    caption_looks, detect_hardware_encoder, extract_peaks, extract_thumbnail,
    load_sounds_view, load_styles_catalog, probe_media, BundledTools, ViewSender,
};
use openframe_cut::{
    add_marker, add_media, compute_pieces_and_duration, new_sequence, open_sequence,
    run_project_export, set_guides, set_shape, ExportRequest,
};
use openframe_project::{
    load_opn, new_opn_file, save_opn, Clip, Guides, History, MediaInfo, Transform as ClipTransform,
};
use serde_json::{json, Map};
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

/// Premultiplied Porter-Duff source-over blending (works for both opaque scenes and transparent PNGs).
fn blend_pixel(buf: &mut [u8], x: i32, y: i32, r: u8, g: u8, b: u8, a: f32) {
    if x < 0 || y < 0 || x >= W as i32 || y >= H as i32 || a <= 0.001 {
        return;
    }
    let idx = ((y as usize * W as usize) + x as usize) * 4;
    let sa = a.clamp(0.0, 1.0);
    let inv = 1.0 - sa;
    let sr = r as f32 * sa;
    let sg = g as f32 * sa;
    let sb = b as f32 * sa;
    buf[idx] = (sr + buf[idx] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    buf[idx + 1] = (sg + buf[idx + 1] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    buf[idx + 2] = (sb + buf[idx + 2] as f32 * inv).round().clamp(0.0, 255.0) as u8;
    buf[idx + 3] = (sa * 255.0 + buf[idx + 3] as f32 * inv).round().clamp(0.0, 255.0) as u8;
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
    let steps = 14;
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

fn build_bg_pixmap(accent_a: [u8; 3], accent_b: [u8; 3]) -> Pixmap {
    let mut pm = Pixmap::new(W, H).expect("bg pixmap");
    pm.fill(Color::from_rgba8(10, 13, 19, 255));
    draw_glow(&mut pm, W as f32 * 0.25, H as f32 * 0.25, 700.0, accent_a[0], accent_a[1], accent_a[2], 0.55);
    draw_glow(&mut pm, W as f32 * 0.78, H as f32 * 0.78, 660.0, accent_b[0], accent_b[1], accent_b[2], 0.42);

    let mut paint = Paint::default();
    paint.set_color_rgba8(255, 255, 255, 11);
    for x in (0..W).step_by(80) {
        if let Some(rect) = Rect::from_xywh(x as f32, 0.0, 1.0, H as f32) {
            pm.fill_rect(rect, &paint, Transform::identity(), None);
        }
    }
    for y in (0..H).step_by(80) {
        if let Some(rect) = Rect::from_xywh(0.0, y as f32, W as f32, 1.0) {
            pm.fill_rect(rect, &paint, Transform::identity(), None);
        }
    }
    pm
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

/// Draws caption text with one highlighted emphasis word (`kil-lacivert` look).
fn draw_caption_png(
    out_path: &Path,
    font: &FontVec,
    prefix: &str,
    emphasis: &str,
    suffix: &str,
    box_rgba: [u8; 4],
    text_rgb: [u8; 3],
    accent_rgb: [u8; 3],
) -> Result<(), Box<dyn std::error::Error>> {
    let mut pm = Pixmap::new(W, H).ok_or("Caption pixmap alloc failed")?;
    let size = 34.0f32;
    let w1 = measure_text(font, size, prefix);
    let w2 = measure_text(font, size, emphasis);
    let w3 = measure_text(font, size, suffix);
    let total_w = w1 + w2 + w3;

    let pad_x = 34.0;
    let box_w = total_w + pad_x * 2.0;
    let box_h = 66.0;
    let box_x = (W as f32 - box_w) * 0.5;
    let box_y = H as f32 - 122.0;

    fill_round_rect(
        &mut pm,
        box_x,
        box_y,
        box_w,
        box_h,
        16.0,
        Color::from_rgba8(box_rgba[0], box_rgba[1], box_rgba[2], box_rgba[3]),
    );
    stroke_round_rect(
        &mut pm,
        box_x,
        box_y,
        box_w,
        box_h,
        16.0,
        1.5,
        Color::from_rgba8(accent_rgb[0], accent_rgb[1], accent_rgb[2], 180),
    );

    let baseline = box_y + 44.0;
    let mut cur_x = box_x + pad_x;
    draw_text(&mut pm, font, size, prefix, cur_x, baseline, [text_rgb[0], text_rgb[1], text_rgb[2], 255], false);
    cur_x += w1;
    draw_text(&mut pm, font, size, emphasis, cur_x, baseline, [accent_rgb[0], accent_rgb[1], accent_rgb[2], 255], false);
    cur_x += w2;
    draw_text(&mut pm, font, size, suffix, cur_x, baseline, [text_rgb[0], text_rgb[1], text_rgb[2], 255], false);

    pm.save_png(out_path)?;
    Ok(())
}

/// Draws a transparent top-right chapter badge PNG for track V2.
fn draw_badge_png(
    out_path: &Path,
    font_mono: &FontVec,
    text: &str,
    dot_rgb: [u8; 3],
) -> Result<(), Box<dyn std::error::Error>> {
    let mut pm = Pixmap::new(W, H).ok_or("Badge pixmap alloc failed")?;
    let size = 20.0;
    let tw = measure_text(font_mono, size, text);
    let bw = tw + 68.0;
    let bh = 46.0;
    let bx = W as f32 - bw - 56.0;
    let by = 48.0;

    fill_round_rect(&mut pm, bx, by, bw, bh, 23.0, Color::from_rgba8(18, 22, 32, 220));
    stroke_round_rect(&mut pm, bx, by, bw, bh, 23.0, 1.5, Color::from_rgba8(dot_rgb[0], dot_rgb[1], dot_rgb[2], 170));

    let mut pb = PathBuilder::new();
    pb.push_circle(bx + 26.0, by + bh * 0.5, 6.0);
    if let Some(circle) = pb.finish() {
        let mut p = Paint::default();
        p.set_color_rgba8(dot_rgb[0], dot_rgb[1], dot_rgb[2], 255);
        p.anti_alias = true;
        pm.fill_path(&circle, &p, FillRule::Winding, Transform::identity(), None);
    }

    draw_text(&mut pm, font_mono, size, text, bx + 44.0, by + 30.0, [238, 242, 248, 255], false);
    pm.save_png(out_path)?;
    Ok(())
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
        "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", "1920x1080", "-r", "30", "-i", "pipe:0",
        "-c:v", vcodec,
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
    let stderr_task = child.stderr.take().map(|mut err| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = err.read_to_end(&mut buf).await;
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
    let err_buf = match stderr_task {
        Some(h) => h.await.unwrap_or_default(),
        None => Vec::new(),
    };
    if !status.success() {
        return Err(format!("Scene encode failed: {}", String::from_utf8_lossy(&err_buf)).into());
    }
    Ok(())
}

/// Generates a Turkish voiceover segment via macOS `say -v Yelda` + broadcast EQ/loudnorm to 48kHz stereo WAV.
async fn synthesize_turkish_voice(
    ffmpeg_bin: &Path,
    text: &str,
    out_wav: &Path,
) -> Result<bool, Box<dyn std::error::Error>> {
    let tmp_aiff = out_wav.with_extension("aiff");
    let say_res = Command::new("say")
        .args(["-v", "Yelda", "-r", "185", "-o"])
        .arg(&tmp_aiff)
        .arg(text)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await;

    let ok_say = matches!(say_res, Ok(ref o) if o.status.success() && tmp_aiff.is_file());
    if !ok_say {
        return Ok(false);
    }

    let ff = Command::new(ffmpeg_bin)
        .args(["-y", "-i"])
        .arg(&tmp_aiff)
        .args([
            "-af",
            "highpass=f=85,acompressor=threshold=-18dB:ratio=3:attack=10:release=120,loudnorm=I=-16:TP=-1.5",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-c:a",
            "pcm_s16le",
        ])
        .arg(out_wav)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await?;

    let _ = fs::remove_file(&tmp_aiff);
    if !ff.status.success() {
        return Err(format!(
            "Voice WAV convert failed: {}",
            String::from_utf8_lossy(&ff.stderr)
        )
        .into());
    }
    Ok(true)
}

/// Synthesizes a 25s lush stereo ambient soundtrack with automatic ducking around voiceover windows.
fn write_ducked_soundtrack_wav(
    path: &Path,
    duration_s: f64,
    voice_windows: &[(f64, f64)],
) -> Result<(), Box<dyn std::error::Error>> {
    let sr = 48_000u32;
    let total_samples = (duration_s * sr as f64).round() as usize;
    let mut pcm = Vec::with_capacity(total_samples * 2);

    let chords: [[f64; 4]; 6] = [
        [130.81, 196.00, 246.94, 293.66], // Cmaj9
        [110.00, 164.81, 246.94, 261.63], // Am9
        [87.31, 174.61, 220.00, 261.63],  // Fmaj7
        [98.00, 196.00, 246.94, 329.63],  // G6
        [164.81, 246.94, 293.66, 392.00], // Em9
        [130.81, 196.00, 246.94, 329.63], // Cmaj7
    ];
    let chord_len = duration_s / 6.0;
    let tau = std::f64::consts::TAU;

    for i in 0..total_samples {
        let t = i as f64 / sr as f64;
        let chord_idx = ((t / chord_len) as usize).min(5);
        let local_t = t - chord_idx as f64 * chord_len;
        let chord_env = (local_t / 0.35).min(1.0) * ((chord_len - local_t) / 0.4).clamp(0.3, 1.0);
        let freqs = chords[chord_idx];

        let mut left = 0.0f64;
        let mut right = 0.0f64;

        for (vi, &f) in freqs.iter().enumerate() {
            let detune = 1.0 + (vi as f64 - 1.5) * 0.0019;
            let lfo = 1.0 + 0.0014 * (tau * 0.32 * t + vi as f64).sin();
            let s1 = (tau * f * detune * lfo * t).sin();
            let s2 = 0.25 * (tau * f * 2.0 * detune * t).sin();
            let pan = 0.3 + 0.4 * (vi as f64 / 3.0);
            let voice = (s1 + s2) * 0.16;
            left += voice * (1.0 - pan * 0.35);
            right += voice * (0.65 + pan * 0.35);
        }

        // Soft arpeggio pluck every 0.375s (160 eighth-notes feel)
        let arp_step = (t / 0.375).floor() as usize;
        let arp_dt = t % 0.375;
        let arp_freq = freqs[arp_step % 4] * 2.0;
        let arp_env = (arp_dt / 0.015).min(1.0) * (-arp_dt * 6.5).exp();
        let arp = (tau * arp_freq * arp_dt).sin() * arp_env * 0.09;
        if arp_step % 2 == 0 {
            left += arp * 0.85;
            right += arp * 0.55;
        } else {
            left += arp * 0.55;
            right += arp * 0.85;
        }

        // Warm 120 BPM sub pulse
        let beat_t = t % 0.5;
        let pulse_env = (-beat_t * 11.0).exp();
        let sub_freq = 64.0 - 16.0 * (beat_t / 0.12).min(1.0);
        let pulse = (tau * sub_freq * beat_t).sin() * pulse_env * 0.14;
        left += pulse;
        right += pulse;

        // Smooth automatic ducking envelope (-10 dB ~ 0.32x gain during narration)
        let mut duck = 1.0f64;
        for &(vs, ve) in voice_windows {
            let ramp = 0.25;
            if t >= vs - ramp && t <= ve + ramp {
                let d = if t < vs {
                    1.0 - 0.68 * ((t - (vs - ramp)) / ramp)
                } else if t > ve {
                    0.32 + 0.68 * ((t - ve) / ramp)
                } else {
                    0.32
                };
                duck = duck.min(d);
            }
        }

        let master_env = (t / 0.6).min(1.0) * ((duration_s - t) / 1.2).clamp(0.0, 1.0);
        let l = (left * chord_env * duck * master_env * 0.62).clamp(-0.92, 0.92);
        let r = (right * chord_env * duck * master_env * 0.62).clamp(-0.92, 0.92);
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
    f.write_all(&16u32.to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&2u16.to_le_bytes())?;
    f.write_all(&sr.to_le_bytes())?;
    f.write_all(&(sr * 4).to_le_bytes())?;
    f.write_all(&4u16.to_le_bytes())?;
    f.write_all(&16u16.to_le_bytes())?;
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
    let resources_dir = workspace_root.join("resources");
    let out_dir = workspace_root.join("demo_output");
    let scenes_dir = out_dir.join("scenes_master");
    let overlays_dir = out_dir.join("overlays");
    let voice_dir = out_dir.join("voice");
    let thumbs_dir = out_dir.join("thumbs");
    for d in [&scenes_dir, &overlays_dir, &voice_dir, &thumbs_dir] {
        fs::create_dir_all(d)?;
    }

    let tools = BundledTools::discover(Some(resources_dir.clone()));
    let ffmpeg = tools.ffmpeg_cmd();
    let hw = detect_hardware_encoder(&tools).await;
    let use_hw = hw.h264.is_some();

    let styles = load_styles_catalog(tools.styles_dir.as_deref());
    let cap_looks = caption_looks();
    let sounds_view = load_sounds_view(tools.sounds_dir.as_deref());
    let sound_count = sounds_view["sounds"].as_array().map(|a| a.len()).unwrap_or(0);
    println!(
        "Loaded catalogs: styles={}, captionLooks={}, builtinSounds={}, hw={:?}",
        styles.len(),
        cap_looks.len(),
        sound_count,
        hw.h264
    );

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

    // 1. Synthesize 6 Turkish voiceover clips via `say -v Yelda`
    struct SceneSpec {
        id: &'static str,
        label: &'static str,
        dur_s: f32,
        narration: &'static str,
        cap_pre: &'static str,
        cap_emph: &'static str,
        cap_suf: &'static str,
        badge: Option<(&'static str, [u8; 3])>,
        sfx_file: &'static str,
        sfx_offset_s: f64,
    }

    let specs = [
        SceneSpec {
            id: "01_hero",
            label: "Sahne 1 — Açılış",
            dur_s: 4.4,
            narration: "Openframe. Saf Rust ile güçlendirilmiş yeni nesil video motoru.",
            cap_pre: "Saf ",
            cap_emph: "Rust",
            cap_suf: " ile yeni nesil video motoru",
            badge: Some(("SAF RUST • TAURI V2", [230, 145, 86])),
            sfx_file: "impact-cinematic.opus",
            sfx_offset_s: 0.05,
        },
        SceneSpec {
            id: "02_styles",
            label: "Sahne 2 — Stil Kataloğu",
            dur_s: 4.4,
            narration: "Yüz on dokuz hazır görsel stil ve dokuz canlı altyazı şablonu anında hazır.",
            cap_pre: "119+ görsel stil ve ",
            cap_emph: "canlı altyazı",
            cap_suf: " şablonları",
            badge: Some(("STİL KATALOĞU: 119+", [77, 163, 255])),
            sfx_file: "swoosh-snap.opus",
            sfx_offset_s: 0.0,
        },
        SceneSpec {
            id: "03_timeline",
            label: "Sahne 3 — Zaman Çizelgesi",
            dur_s: 4.6,
            narration: "Çok kanallı zaman çizelgesinde milisaniye hassasiyetinde kesim ve hız kontrolü.",
            cap_pre: "Milisaniye hassasiyetinde ",
            cap_emph: "Razor & Hız",
            cap_suf: " kontrolü",
            badge: Some(("RAZOR & HIZ MOTORU", [74, 210, 149])),
            sfx_file: "click-sharp.opus",
            sfx_offset_s: 1.7,
        },
        SceneSpec {
            id: "04_audio",
            label: "Sahne 4 — Ses & Ducking",
            dur_s: 4.4,
            narration: "Konuşma, ambient müzik ve efekt kanalları otomatik ses dengeleme ile mikslenir.",
            cap_pre: "Otomatik ",
            cap_emph: "Ducking & Ses",
            cap_suf: " miksajı",
            badge: Some(("SES MİKSAJ & DUCKING", [196, 132, 252])),
            sfx_file: "pop-soft.opus",
            sfx_offset_s: 0.25,
        },
        SceneSpec {
            id: "05_multi",
            label: "Sahne 5 — Çoklu Platform & GPU",
            dur_s: 4.2,
            narration: "VideoToolbox donanım hızlandırmasıyla tek tıkla her platforma uygun dışa aktarım.",
            cap_pre: "Apple Silicon ",
            cap_emph: "VideoToolbox GPU",
            cap_suf: " hızında export",
            badge: Some(("VIDEOTOOLBOX GPU", [230, 145, 86])),
            sfx_file: "riser-synth-2s.opus",
            sfx_offset_s: 1.8,
        },
        SceneSpec {
            id: "06_outro",
            label: "Sahne 6 — Kapanış",
            dur_s: 4.0,
            narration: "Openframe. Tamamen yerel, açık ve yüksek performanslı.",
            cap_pre: "Tamamen yerel, açık ve ",
            cap_emph: "Saf Rust",
            cap_suf: "!",
            badge: None,
            sfx_file: "ding-triad.opus",
            sfx_offset_s: 0.2,
        },
    ];

    println!("Synthesizing Turkish narration via `say -v Yelda`...");
    let mut voice_files: Vec<(f64, PathBuf, f64)> = Vec::new();
    let mut voice_windows: Vec<(f64, f64)> = Vec::new();
    let mut cursor = 0.0f64;
    let cf = 0.4f64;

    for (idx, sp) in specs.iter().enumerate() {
        let wav_out = voice_dir.join(format!("vo_{}.wav", sp.id));
        if synthesize_turkish_voice(&ffmpeg, sp.narration, &wav_out).await? {
            let vp = probe_media(&tools, &wav_out).await?;
            let start_at = cursor + 0.35;
            voice_windows.push((start_at, start_at + vp.duration_s));
            voice_files.push((start_at, wav_out, vp.duration_s));
        }
        if idx + 1 < specs.len() {
            cursor += sp.dur_s as f64 - cf;
        }
    }
    let total_timeline_s = specs.iter().map(|s| s.dur_s as f64).sum::<f64>() - cf * (specs.len() as f64 - 1.0);
    println!("Total crossfaded timeline duration: {:.2}s ({} voice clips)", total_timeline_s, voice_files.len());

    // 2. Synthesize ducked ambient soundtrack
    let music_wav = out_dir.join("soundtrack_master.wav");
    write_ducked_soundtrack_wav(&music_wav, total_timeline_s, &voice_windows)?;

    // 3. Render 6 1080p animated scenes
    let bg_amber = build_bg_pixmap([230, 145, 86], [77, 163, 255]);
    let bg_blue = build_bg_pixmap([77, 163, 255], [196, 132, 252]);
    let bg_emerald = build_bg_pixmap([74, 210, 149], [77, 163, 255]);

    let mut scene_paths = Vec::with_capacity(6);

    // Scene 1: Hero
    let p1 = scenes_dir.join("scene_01_hero.mp4");
    println!("Rendering Scene 1 (Hero)...");
    render_scene_to_mp4(&ffmpeg, &p1, specs[0].dur_s, use_hw, |pm, _f, _tot, t| {
        pm.data_mut().copy_from_slice(bg_amber.data());
        let e1 = ease_out_cubic(t / 0.85);
        let e2 = ease_out_cubic((t - 0.3) / 0.85);
        let e3 = ease_out_cubic((t - 0.65) / 0.85);
        let a1 = (e1 * 255.0) as u8;
        let a2 = (e2 * 255.0) as u8;
        let a3 = (e3 * 255.0) as u8;

        fill_round_rect(pm, 740.0, 290.0 + (1.0 - e1) * 24.0, 440.0, 44.0, 22.0, Color::from_rgba8(230, 145, 86, (e1 * 38.0) as u8));
        stroke_round_rect(pm, 740.0, 290.0 + (1.0 - e1) * 24.0, 440.0, 44.0, 22.0, 1.5, Color::from_rgba8(230, 145, 86, (e1 * 180.0) as u8));
        draw_text(pm, &font_mono, 19.0, "OPENFRAME  •  RUST STUDIO ENGINE", 960.0, 319.0 + (1.0 - e1) * 24.0, [242, 184, 136, a1], true);

        draw_text(pm, &font_sans, 126.0, "OPENFRAME", 960.0, 480.0 + (1.0 - e1) * 38.0, [246, 248, 252, a1], true);
        draw_text(pm, &font_sans, 40.0, "Saf Rust + Tauri v2 ile Tam Stüdyo Video Motoru", 960.0, 560.0 + (1.0 - e2) * 24.0, [172, 182, 202, a2], true);

        let bar_w = 520.0 * e3;
        fill_round_rect(pm, 960.0 - bar_w * 0.5, 620.0, bar_w.max(6.0), 5.0, 2.5, Color::from_rgba8(230, 145, 86, a3));
        draw_text(pm, &font_mono, 20.0, "6 CRATE  •  VIDEOTOOLBOX GPU  •  CANLI ÖNİZLEME  •  ATOMİK .OPN", 960.0, 690.0, [132, 144, 168, a3], true);
    }).await?;
    scene_paths.push(p1);

    // Scene 2: Real Styles & CaptionLooks Showcase
    let p2 = scenes_dir.join("scene_02_styles.mp4");
    println!("Rendering Scene 2 (Styles & CaptionLooks)...");
    let style_picks: Vec<(String, String, [u8; 3])> = styles
        .iter()
        .take(8)
        .enumerate()
        .map(|(i, s)| {
            let pal = match i % 4 {
                0 => [230, 145, 86],
                1 => [77, 163, 255],
                2 => [74, 210, 149],
                _ => [196, 132, 252],
            };
            (s.id.clone(), format!("{} • {}", s.category, s.palette), pal)
        })
        .collect();
    let style_count_hdr = format!("{} Hazır Görsel Stil & {} Altyazı Görünümü", styles.len(), cap_looks.len());

    render_scene_to_mp4(&ffmpeg, &p2, specs[1].dur_s, use_hw, |pm, _f, _tot, t| {
        pm.data_mut().copy_from_slice(bg_blue.data());
        let eh = ease_out_cubic(t / 0.6);
        let ah = (eh * 255.0) as u8;
        draw_text(pm, &font_mono, 21.0, "KATALOG ENTEGRASYONU", 140.0, 126.0, [77, 163, 255, ah], false);
        draw_text(pm, &font_sans, 54.0, &style_count_hdr, 140.0, 190.0, [244, 247, 252, ah], false);

        for (i, (sid, ssub, col)) in style_picks.iter().enumerate() {
            let ec = ease_out_cubic((t - 0.15 - i as f32 * 0.1) / 0.55);
            if ec <= 0.01 { continue; }
            let col_idx = (i % 4) as f32;
            let row_idx = (i / 4) as f32;
            let cx = 140.0 + col_idx * 415.0;
            let cy = 250.0 + row_idx * 230.0 + (1.0 - ec) * 26.0;
            let ac = (ec * 255.0) as u8;

            fill_round_rect(pm, cx, cy, 390.0, 200.0, 16.0, Color::from_rgba8(20, 25, 36, (ec * 235.0) as u8));
            stroke_round_rect(pm, cx, cy, 390.0, 200.0, 16.0, 1.5, Color::from_rgba8(col[0], col[1], col[2], (ec * 130.0) as u8));
            fill_round_rect(pm, cx + 22.0, cy + 22.0, 346.0, 10.0, 5.0, Color::from_rgba8(col[0], col[1], col[2], ac));
            draw_text(pm, &font_sans, 28.0, sid, cx + 22.0, cy + 88.0, [242, 245, 250, ac], false);
            draw_text(pm, &font_mono, 16.0, ssub, cx + 22.0, cy + 128.0, [152, 165, 190, ac], false);
            fill_round_rect(pm, cx + 22.0, cy + 154.0, 110.0, 24.0, 12.0, Color::from_rgba8(col[0], col[1], col[2], (ec * 45.0) as u8));
            draw_text(pm, &font_mono, 13.0, "KATALOG", cx + 42.0, cy + 171.0, [col[0], col[1], col[2], ac], false);
        }

        // Caption look swatches strip
        let es = ease_out_cubic((t - 0.8) / 0.6);
        if es > 0.01 {
            let asw = (es * 255.0) as u8;
            fill_round_rect(pm, 140.0, 740.0, 1640.0, 110.0, 16.0, Color::from_rgba8(18, 22, 32, (es * 230.0) as u8));
            draw_text(pm, &font_mono, 16.0, "CAPTION LOOKS:", 170.0, 801.0, [155, 168, 192, asw], false);
            let look_names = ["kil-lacivert", "loud", "dinamik", "hap", "karaoke", "daktilo", "sakin", "bant", "editoryal"];
            for (li, lname) in look_names.iter().enumerate() {
                let lx = 340.0 + li as f32 * 158.0;
                fill_round_rect(pm, lx, 772.0, 142.0, 46.0, 10.0, Color::from_rgba8(28, 37, 55, asw));
                draw_text(pm, &font_mono, 15.0, lname, lx + 71.0, 800.0, [239, 232, 221, asw], true);
            }
        }
    }).await?;
    scene_paths.push(p2);

    // Scene 3: Multi-Track NLE Timeline
    let p3 = scenes_dir.join("scene_03_timeline.mp4");
    println!("Rendering Scene 3 (Timeline Engine)...");
    render_scene_to_mp4(&ffmpeg, &p3, specs[2].dur_s, use_hw, |pm, _f, _tot, t| {
        pm.data_mut().copy_from_slice(bg_emerald.data());
        let eh = ease_out_cubic(t / 0.6);
        let ah = (eh * 255.0) as u8;
        draw_text(pm, &font_mono, 21.0, "OPENFRAME-CUT ÇEKİRDEĞİ", 140.0, 126.0, [74, 210, 149, ah], false);
        draw_text(pm, &font_sans, 54.0, "Çok Kanallı Zaman Çizelgesi, Razor & Hız Motoru", 140.0, 190.0, [244, 247, 252, ah], false);

        let tx = 140.0f32;
        let ty = 240.0f32;
        let tw = 1640.0f32;
        let th = 630.0f32;
        fill_round_rect(pm, tx, ty, tw, th, 20.0, Color::from_rgba8(17, 21, 30, 240));
        stroke_round_rect(pm, tx, ty, tw, th, 20.0, 1.5, Color::from_rgba8(62, 76, 102, 220));

        let tracks = [
            ("V3", "Altyazı", [239, 232, 221]),
            ("V2", "Üst Rozet", [77, 163, 255]),
            ("V1", "Ana Video", [230, 145, 86]),
            ("A1", "Yelda Ses", [74, 210, 149]),
            ("A2", "Müzik + A3", [196, 132, 252]),
        ];
        let cut_done = t > 1.7;
        let gap_closed = t > 2.8;
        let shift = if gap_closed { ease_out_cubic((t - 2.8) / 0.55) * 70.0 } else { 0.0 };

        for (idx, (tid, tlbl, col)) in tracks.iter().enumerate() {
            let ry = ty + 48.0 + idx as f32 * 110.0;
            fill_round_rect(pm, tx + 24.0, ry, 170.0, 88.0, 10.0, Color::from_rgba8(26, 31, 44, 255));
            draw_text(pm, &font_mono, 20.0, tid, tx + 42.0, ry + 38.0, [col[0], col[1], col[2], 255], false);
            draw_text(pm, &font_sans, 16.0, tlbl, tx + 42.0, ry + 66.0, [155, 168, 190, 230], false);
            fill_round_rect(pm, tx + 210.0, ry, tw - 236.0, 88.0, 10.0, Color::from_rgba8(22, 26, 37, 255));

            if idx == 1 {
                if !cut_done {
                    fill_round_rect(pm, tx + 230.0, ry + 10.0, 900.0, 68.0, 8.0, Color::from_rgba8(col[0], col[1], col[2], 195));
                    draw_text(pm, &font_sans, 19.0, "V2 Katman Klibi", tx + 252.0, ry + 50.0, [255, 255, 255, 245], false);
                } else {
                    fill_round_rect(pm, tx + 230.0, ry + 10.0, 440.0, 68.0, 8.0, Color::from_rgba8(col[0], col[1], col[2], 205));
                    draw_text(pm, &font_sans, 18.0, "Klip A", tx + 252.0, ry + 50.0, [255, 255, 255, 245], false);
                    let rx = tx + 760.0 - shift;
                    fill_round_rect(pm, rx, ry + 10.0, 420.0, 68.0, 8.0, Color::from_rgba8(col[0], col[1], col[2], 235));
                    draw_text(pm, &font_sans, 18.0, "Klip B (1.5x)", rx + 20.0, ry + 50.0, [255, 255, 255, 245], false);
                }
            } else if idx == 2 {
                for b in 0..6 {
                    let bx = tx + 230.0 + b as f32 * 228.0;
                    fill_round_rect(pm, bx, ry + 10.0, 218.0, 68.0, 8.0, Color::from_rgba8(col[0], col[1], col[2], 190));
                    draw_text(pm, &font_mono, 15.0, &format!("SAHNE_0{}", b + 1), bx + 16.0, ry + 50.0, [14, 17, 24, 245], false);
                }
            } else if idx >= 3 {
                fill_round_rect(pm, tx + 230.0, ry + 10.0, 1360.0, 68.0, 8.0, Color::from_rgba8(col[0], col[1], col[2], 68));
                for k in 0..84 {
                    let wx = tx + 246.0 + k as f32 * 15.8;
                    let amp = ((k as f32 * 0.5 + t * 4.5).sin().abs() * 0.65 + 0.2) * 44.0;
                    fill_round_rect(pm, wx, ry + 44.0 - amp * 0.5, 6.0, amp, 3.0, Color::from_rgba8(col[0], col[1], col[2], 215));
                }
            } else {
                for b in 0..4 {
                    let bx = tx + 240.0 + b as f32 * 330.0;
                    fill_round_rect(pm, bx, ry + 14.0, 290.0, 60.0, 8.0, Color::from_rgba8(28, 37, 55, 235));
                    stroke_round_rect(pm, bx, ry + 14.0, 290.0, 60.0, 8.0, 1.2, Color::from_rgba8(217, 135, 95, 200));
                    draw_text(pm, &font_mono, 15.0, &format!("ALTYAZI #{:02}", b + 1), bx + 20.0, ry + 50.0, [239, 232, 221, 245], false);
                }
            }
        }

        let px = tx + 225.0 + clamp01(t / 4.2) * (tw - 270.0);
        let mut php = Paint::default();
        php.set_color_rgba8(255, 92, 74, 245);
        if let Some(r) = Rect::from_xywh(px - 1.5, ty + 24.0, 3.0, th - 48.0) {
            pm.fill_rect(r, &php, Transform::identity(), None);
        }
    }).await?;
    scene_paths.push(p3);

    // Scene 4: Audio Mixing, Ducking & Spectrum
    let p4 = scenes_dir.join("scene_04_audio.mp4");
    println!("Rendering Scene 4 (Audio Spectrum & Ducking)...");
    render_scene_to_mp4(&ffmpeg, &p4, specs[3].dur_s, use_hw, |pm, _f, _tot, t| {
        pm.data_mut().copy_from_slice(bg_blue.data());
        let eh = ease_out_cubic(t / 0.6);
        let ah = (eh * 255.0) as u8;
        draw_text(pm, &font_mono, 21.0, "SES MİKSAJI & DUCKING", 140.0, 126.0, [196, 132, 252, ah], false);
        draw_text(pm, &font_sans, 54.0, "A1 Seslendirme + A2 Ducked Müzik + A3 SFX", 140.0, 190.0, [244, 247, 252, ah], false);

        // Spectrum analyzer container
        fill_round_rect(pm, 140.0, 250.0, 1640.0, 380.0, 20.0, Color::from_rgba8(18, 22, 32, 235));
        stroke_round_rect(pm, 140.0, 250.0, 1640.0, 380.0, 20.0, 1.5, Color::from_rgba8(196, 132, 252, 130));
        for b in 0..48 {
            let bx = 186.0 + b as f32 * 32.5;
            let wave = ((b as f32 * 0.33 - t * 6.0).sin().abs() * 0.55 + (b as f32 * 0.17 + t * 3.8).cos().abs() * 0.45) * eh;
            let bh = (36.0 + wave * 250.0).min(290.0);
            let by = 590.0 - bh;
            let col = if b < 16 { [74, 210, 149] } else if b < 32 { [77, 163, 255] } else { [196, 132, 252] };
            fill_round_rect(pm, bx, by, 20.0, bh, 6.0, Color::from_rgba8(col[0], col[1], col[2], 220));
        }

        // 3 VU Meter Cards
        let meters = [
            ("A1 • TÜRKÇE SESLENDİRME", "macOS Yelda + Loudnorm -16 LUFS", 0.86f32, [74, 210, 149]),
            ("A2 • AMBIENT MÜZİK", "Otomatik -10 dB Ducking Zarfı", 0.42f32, [196, 132, 252]),
            ("A3 • DAHİLİ EFEKT (SFX)", "40+ Opus Ses Efekti Kütüphanesi", 0.72f32, [230, 145, 86]),
        ];
        for (mi, (mtitle, msub, lvl, col)) in meters.iter().enumerate() {
            let mx = 140.0 + mi as f32 * 560.0;
            fill_round_rect(pm, mx, 670.0, 520.0, 180.0, 16.0, Color::from_rgba8(20, 24, 35, 235));
            stroke_round_rect(pm, mx, 670.0, 520.0, 180.0, 16.0, 1.4, Color::from_rgba8(col[0], col[1], col[2], 140));
            draw_text(pm, &font_mono, 18.0, mtitle, mx + 26.0, 718.0, [col[0], col[1], col[2], 255], false);
            draw_text(pm, &font_sans, 20.0, msub, mx + 26.0, 756.0, [215, 222, 235, 240], false);
            let anim_lvl = (lvl + 0.12 * (t * 5.0 + mi as f32).sin()).clamp(0.15, 0.95) * eh;
            fill_round_rect(pm, mx + 26.0, 796.0, 468.0, 16.0, 8.0, Color::from_rgba8(32, 39, 54, 255));
            fill_round_rect(pm, mx + 26.0, 796.0, 468.0 * anim_lvl, 16.0, 8.0, Color::from_rgba8(col[0], col[1], col[2], 255));
        }
    }).await?;
    scene_paths.push(p4);

    // Scene 5: Multi-Platform Formats + VideoToolbox GPU
    let p5 = scenes_dir.join("scene_05_multi.mp4");
    println!("Rendering Scene 5 (Multi-Platform & GPU)...");
    render_scene_to_mp4(&ffmpeg, &p5, specs[4].dur_s, use_hw, |pm, _f, _tot, t| {
        pm.data_mut().copy_from_slice(bg_amber.data());
        let eh = ease_out_cubic(t / 0.6);
        let ah = (eh * 255.0) as u8;
        draw_text(pm, &font_mono, 21.0, "ÇOKLU FORMAT & DONANIM EXPORT", 140.0, 126.0, [230, 145, 86, ah], false);
        draw_text(pm, &font_sans, 54.0, "Her Platform İçin Optimize Çıktı & VideoToolbox", 140.0, 190.0, [244, 247, 252, ah], false);

        // 3 aspect ratio frames
        let formats = [
            ("16:9 YOUTUBE", "1920 × 1080", 160.0f32, 320.0f32, 540.0f32, 304.0f32, [230, 145, 86]),
            ("9:16 REELS / SHORTS", "1080 × 1920", 800.0f32, 260.0f32, 240.0f32, 426.0f32, [77, 163, 255]),
            ("1:1 KARE", "1080 × 1080", 1140.0f32, 285.0f32, 360.0f32, 360.0f32, [74, 210, 149]),
        ];
        for (fi, (flbl, fdim, fx, fy, fw, fh, col)) in formats.iter().enumerate() {
            let ef = ease_out_cubic((t - 0.15 - fi as f32 * 0.2) / 0.65);
            if ef <= 0.01 { continue; }
            let af = (ef * 255.0) as u8;
            let dy = (1.0 - ef) * 28.0;
            fill_round_rect(pm, *fx, fy + dy, *fw, *fh, 18.0, Color::from_rgba8(19, 24, 35, (ef * 240.0) as u8));
            stroke_round_rect(pm, *fx, fy + dy, *fw, *fh, 18.0, 2.0, Color::from_rgba8(col[0], col[1], col[2], af));
            draw_text(pm, &font_mono, 18.0, flbl, fx + fw * 0.5, fy + dy + fh * 0.45, [col[0], col[1], col[2], af], true);
            draw_text(pm, &font_sans, 28.0, fdim, fx + fw * 0.5, fy + dy + fh * 0.60, [242, 245, 250, af], true);
        }

        // Bottom metrics pill
        fill_round_rect(pm, 160.0, 740.0, 1600.0, 110.0, 18.0, Color::from_rgba8(19, 24, 35, (eh * 235.0) as u8));
        stroke_round_rect(pm, 160.0, 740.0, 1600.0, 110.0, 18.0, 1.5, Color::from_rgba8(230, 145, 86, (eh * 160.0) as u8));
        draw_text(pm, &font_mono, 24.0, "h264_videotoolbox   |   HTTP 206 Range Stream   |   OS Keychain   |   --mcp-stdio", 960.0, 804.0, [238, 242, 248, ah], true);
    }).await?;
    scene_paths.push(p5);

    // Scene 6: Editorial Outro
    let p6 = scenes_dir.join("scene_06_outro.mp4");
    println!("Rendering Scene 6 (Outro)...");
    render_scene_to_mp4(&ffmpeg, &p6, specs[5].dur_s, use_hw, |pm, _f, _tot, t| {
        pm.data_mut().copy_from_slice(bg_amber.data());
        let ein = ease_out_cubic(t / 0.75);
        let eout = if t > 3.1 { 1.0 - clamp01((t - 3.1) / 0.8) } else { 1.0 };
        let a = (ein * eout * 255.0) as u8;

        draw_text(pm, &font_sans, 108.0, "OPENFRAME", 960.0, 440.0 + (1.0 - ein) * 26.0, [246, 248, 252, a], true);
        draw_text(pm, &font_sans, 40.0, "Tamamen Yerel  •  Açık  •  Saf Rust Video Editörü", 960.0, 520.0 + (1.0 - ein) * 18.0, [172, 182, 202, a], true);
        fill_round_rect(pm, 800.0, 576.0, 320.0 * ein, 5.0, 2.5, Color::from_rgba8(230, 145, 86, a));
        draw_text(pm, &font_mono, 21.0, "demo_output/Openframe_Masterpiece.opn", 960.0, 648.0, [230, 145, 86, a], true);
    }).await?;
    scene_paths.push(p6);

    // 4. Generate V2 Transparent Chapter Badges & V3 `kil-lacivert` Captions
    println!("Rendering transparent V2 badges & V3 captions...");
    let mut overlay_clips: Vec<Clip> = Vec::new();
    let mut seq_cursor = 0.0f64;

    for (idx, sp) in specs.iter().enumerate() {
        let end_s = seq_cursor + sp.dur_s as f64 - if idx + 1 < specs.len() { cf * 0.5 } else { 0.0 };

        // V3 bottom caption PNG using `kil-lacivert` colors (#1c2537 box, #efe8dd text, #d9875f accent)
        let cap_png = overlays_dir.join(format!("cap_{}.png", sp.id));
        draw_caption_png(
            &cap_png,
            &font_sans,
            sp.cap_pre,
            sp.cap_emph,
            sp.cap_suf,
            [28, 37, 55, 232],
            [239, 232, 221],
            [217, 135, 95],
        )?;
        overlay_clips.push(Clip {
            id: format!("cap_v3_{}", idx + 1),
            track: "V3".into(),
            asset: cap_png.to_string_lossy().into_owned(),
            at_s: seq_cursor + 0.15,
            in_s: 0.0,
            out_s: (end_s - seq_cursor - 0.25).max(1.0),
            label: Some(format!("Altyazı {}", idx + 1)),
            off: None,
            muted: None,
            gain_db: None,
            speed: Some(1.0),
            transform: Some(ClipTransform { opacity: 0.96, ..Default::default() }),
            image: None,
            grade: None,
            title_out: None,
            reversed: None,
            extra: Map::new(),
        });

        // V2 top-right badge PNG
        if let Some((btext, bcol)) = sp.badge {
            let badge_png = overlays_dir.join(format!("badge_{}.png", sp.id));
            draw_badge_png(&badge_png, &font_mono, btext, bcol)?;
            overlay_clips.push(Clip {
                id: format!("badge_v2_{}", idx + 1),
                track: "V2".into(),
                asset: badge_png.to_string_lossy().into_owned(),
                at_s: seq_cursor + 0.2,
                in_s: 0.0,
                out_s: (end_s - seq_cursor - 0.3).max(1.0),
                label: Some(btext.to_string()),
                off: None,
                muted: None,
                gain_db: None,
                speed: Some(1.0),
                transform: Some(ClipTransform { opacity: 0.95, ..Default::default() }),
                image: None,
                grade: None,
                title_out: None,
                reversed: None,
                extra: Map::new(),
            });
        }

        seq_cursor += sp.dur_s as f64 - cf;
    }

    // 5. Assemble complete .opn project (V1 + V2 + V3 + A1 + A2 + A3 + 2 Sequences + Guides + Markers)
    let mut opn = new_opn_file("Openframe_Masterpiece", "tr");
    let mut project = opn.sequences[0].project.clone();
    set_guides(&mut project, Guides { x: vec![640, 1280], y: vec![360, 720] });

    let mut history = History::new(project.clone(), "New");
    let mut view_sender = ViewSender::new(vec!["transcribed"]);
    let full_view = view_sender.whole(&json!({ "project": &project }));

    let mut v_cursor = 0.0f64;
    for (idx, (sp, path)) in specs.iter().zip(scene_paths.iter()).enumerate() {
        let probed = probe_media(&tools, path).await?;
        let _ = extract_thumbnail(&tools, path, 1.5, &thumbs_dir).await?;
        let src = add_media(
            &mut project,
            path.to_str().unwrap(),
            MediaInfo {
                duration_s: probed.duration_s,
                has_video: true,
                has_audio: false,
                width: probed.width,
                height: probed.height,
                fps: probed.fps,
                extra: Map::new(),
            },
            true,
        );
        project.clips.push(Clip {
            id: format!("v1_{}", idx + 1),
            track: "V1".into(),
            asset: src.path,
            at_s: v_cursor,
            in_s: 0.0,
            out_s: probed.duration_s,
            label: Some(sp.label.to_string()),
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
        add_marker(&mut project, v_cursor, Some(sp.label.to_string()), Some("#e69156".into()));
        v_cursor += probed.duration_s - cf;
    }

    // Add V2/V3 overlays
    project.clips.extend(overlay_clips);

    // Add A1 voice clips
    for (vi, (start_at, vpath, vdur)) in voice_files.iter().enumerate() {
        let src = add_media(
            &mut project,
            vpath.to_str().unwrap(),
            MediaInfo {
                duration_s: *vdur,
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
            id: format!("vo_a1_{}", vi + 1),
            track: "A1".into(),
            asset: src.path,
            at_s: *start_at,
            in_s: 0.0,
            out_s: *vdur,
            label: Some(format!("Yelda Ses {}", vi + 1)),
            off: None,
            muted: None,
            gain_db: Some(1.5),
            speed: Some(1.0),
            transform: None,
            image: None,
            grade: None,
            title_out: None,
            reversed: None,
            extra: Map::new(),
        });
    }

    // Add A2 ducked soundtrack
    let mus_probe = probe_media(&tools, &music_wav).await?;
    let _peaks = extract_peaks(&tools, &music_wav, 64).await?;
    let mus_src = add_media(
        &mut project,
        music_wav.to_str().unwrap(),
        MediaInfo {
            duration_s: mus_probe.duration_s,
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
        id: "music_a2".into(),
        track: "A2".into(),
        asset: mus_src.path,
        at_s: 0.0,
        in_s: 0.0,
        out_s: mus_probe.duration_s,
        label: Some("Ambient Müzik (Ducked)".into()),
        off: None,
        muted: None,
        gain_db: Some(-1.0),
        speed: Some(1.0),
        transform: None,
        image: None,
        grade: None,
        title_out: None,
        reversed: None,
        extra: Map::new(),
    });

    // Add A3 built-in SFX from resources/sounds/builtin/
    let mut sfx_cursor = 0.0f64;
    for (si, sp) in specs.iter().enumerate() {
        let sfx_path = resources_dir.join("sounds/builtin").join(sp.sfx_file);
        if sfx_path.is_file() {
            if let Ok(sp_probe) = probe_media(&tools, &sfx_path).await {
                let s_src = add_media(
                    &mut project,
                    sfx_path.to_str().unwrap(),
                    MediaInfo {
                        duration_s: sp_probe.duration_s,
                        has_video: false,
                        has_audio: true,
                        width: None,
                        height: None,
                        fps: None,
                        extra: Map::new(),
                    },
                    false,
                );
                project.clips.push(Clip {
                    id: format!("sfx_a3_{}", si + 1),
                    track: "A3".into(),
                    asset: s_src.path,
                    at_s: sfx_cursor + sp.sfx_offset_s,
                    in_s: 0.0,
                    out_s: sp_probe.duration_s.max(0.2),
                    label: Some(sp.sfx_file.trim_end_matches(".opus").to_string()),
                    off: None,
                    muted: None,
                    gain_db: Some(-7.5),
                    speed: Some(1.0),
                    transform: None,
                    image: None,
                    grade: None,
                    title_out: None,
                    reversed: None,
                    extra: Map::new(),
                });
            }
        }
        sfx_cursor += sp.dur_s as f64 - cf;
    }

    history.push(project.clone(), "Masterpiece Multi-Track Assembly");
    let delta_view = view_sender.next(&json!({ "project": &project, "canUndo": true }));
    let (pieces, total_dur) = compute_pieces_and_duration(&project);
    opn.sequences[0].project = project.clone();

    // Add second 9:16 Reels sequence and switch back to main
    let reels = new_sequence(&mut opn, "Reels 9:16");
    if let Some(seq2) = opn.sequences.iter_mut().find(|s| s.id == reels.id) {
        let _ = set_shape(&mut seq2.project, 1080, 1920, Some(30.0));
    }
    open_sequence(&mut opn, "main")?;

    let opn_path = out_dir.join("Openframe_Masterpiece.opn");
    save_opn(&opn_path, &opn, None)?;
    let reloaded = load_opn(&opn_path, None)?;

    // 6. Export final composited 1080p MP4 with VideoToolbox
    let export_mp4 = out_dir.join("openframe_masterpiece.mp4");
    println!("Exporting final composited masterpiece MP4...");
    let (exported_file, used_hw_export) = run_project_export(
        &tools,
        &reloaded.sequences[0].project,
        &ExportRequest {
            output_path: export_mp4.clone(),
            codec: None,
            use_hardware: use_hw,
            crf: Some(18),
            audio_bitrate: Some("192k".into()),
            crossfade_s: cf,
        },
    )
    .await?;

    let final_probe = probe_media(&tools, &exported_file).await?;
    println!("\n=== OPENFRAME MASTERPIECE COMPLETE ===");
    println!(
        "Project  : {} (sequences={}, clips={}, pieces={}, durationS={:.2}s)",
        opn_path.display(),
        reloaded.sequences.len(),
        reloaded.sequences[0].project.clips.len(),
        pieces.len(),
        total_dur
    );
    println!(
        "ViewSync : full_parts={}, delta_parts={}",
        full_view.parts.len(),
        delta_view.parts.len()
    );
    println!(
        "Export   : {} ({} bytes, hardware={})",
        exported_file.display(),
        fs::metadata(&exported_file)?.len(),
        used_hw_export
    );
    println!(
        "Probed   : {:.2}s, {}x{} @ {:?}fps, video={:?}, audio={:?}",
        final_probe.duration_s,
        final_probe.width.unwrap_or(0),
        final_probe.height.unwrap_or(0),
        final_probe.fps,
        final_probe.video_codec,
        final_probe.audio_codec
    );

    Ok(())
}
