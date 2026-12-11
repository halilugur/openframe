use std::path::PathBuf;
use std::process::Stdio;

use openframe_core::BundledTools;
use openframe_project::Project;
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::audio_dsp::{get_ducking, get_track_fx, track_fx_to_ffmpeg_filters};
use crate::grade::{grade_to_ffmpeg_filters, resolve_clip_grade};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportRequest {
    pub output_path: PathBuf,
    pub codec: Option<String>,
    pub use_hardware: bool,
    pub crf: Option<u8>,
    pub audio_bitrate: Option<String>,
    #[serde(default = "default_crossfade")]
    pub crossfade_s: f64,
}

fn default_crossfade() -> f64 {
    0.4
}

#[derive(Debug, Clone)]
pub struct ExportPlan {
    pub ffmpeg_bin: PathBuf,
    pub args: Vec<String>,
}

/// Collects V1 video sources, V2/V3 PNG overlay clips, and A1-A9 audio clips into an FFmpeg filtergraph.
pub fn build_multi_source_args(
    project: &Project,
    req: &ExportRequest,
    use_hardware: bool,
) -> Option<Vec<String>> {
    let video_sources: Vec<_> = project
        .sources
        .iter()
        .filter(|s| s.media.has_video)
        .collect();
    let audio_sources: Vec<_> = project
        .sources
        .iter()
        .filter(|s| !s.media.has_video && s.media.has_audio)
        .collect();

    if video_sources.is_empty() {
        return None;
    }

    // Collect active PNG overlays on V2 / V3
    let overlay_clips: Vec<_> = project
        .clips
        .iter()
        .filter(|c| {
            !c.off.unwrap_or(false)
                && (c.track == "V2" || c.track == "V3")
                && c.asset.to_ascii_lowercase().ends_with(".png")
        })
        .collect();

    // Collect active audio clips on A1..A9
    let audio_clips: Vec<_> = project
        .clips
        .iter()
        .filter(|c| {
            !c.off.unwrap_or(false)
                && !c.muted.unwrap_or(false)
                && c.track.starts_with('A')
                && !c.asset.is_empty()
        })
        .collect();

    let w = project.format.width.max(16);
    let h = project.format.height.max(16);
    let fps = project.format.fps.clamp(1.0, 120.0);

    let mut args = vec!["-y".to_string()];
    let mut next_input_idx = 0usize;

    // 1) Base video inputs
    for s in &video_sources {
        args.push("-i".into());
        args.push(s.path.clone());
        next_input_idx += 1;
    }

    // 2) Overlay PNG inputs (matched to project FPS for smooth alpha fade timestamps)
    let overlay_start_idx = next_input_idx;
    for ov in &overlay_clips {
        args.extend([
            "-loop".into(),
            "1".into(),
            "-r".into(),
            format!("{fps:.0}"),
            "-i".into(),
            ov.asset.clone(),
        ]);
        next_input_idx += 1;
    }

    // 3) Audio inputs (prefer explicit audio_clips if present, else audio_sources)
    let audio_start_idx = next_input_idx;
    if !audio_clips.is_empty() {
        for ac in &audio_clips {
            args.push("-i".into());
            args.push(ac.asset.clone());
            next_input_idx += 1;
        }
    } else {
        for s in &audio_sources {
            args.push("-i".into());
            args.push(s.path.clone());
            next_input_idx += 1;
        }
    }
    let _ = next_input_idx;

    let vcodec = if use_hardware {
        req.codec
            .clone()
            .unwrap_or_else(|| "h264_videotoolbox".to_string())
    } else {
        req.codec.clone().unwrap_or_else(|| "libx264".to_string())
    };
    let abitrate = req
        .audio_bitrate
        .clone()
        .unwrap_or_else(|| "192k".to_string());

    let v1_clips_for_sources: Vec<Option<&openframe_project::Clip>> = video_sources
        .iter()
        .map(|s| {
            project
                .clips
                .iter()
                .find(|c| !c.off.unwrap_or(false) && c.track == "V1" && c.asset == s.path)
        })
        .collect();

    let has_v1_fx = v1_clips_for_sources.iter().flatten().any(|c| {
        c.grade.is_some()
            || c.reversed.as_ref().and_then(|v| v.as_bool()).unwrap_or(false)
            || c.extra
                .get("stabilize")
                .and_then(|v| v.get("enabled"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            || c.extra
                .get("blurs")
                .and_then(|v| v.as_array())
                .map_or(false, |a| !a.is_empty())
    }) || project.extra.contains_key("lutPath");

    if video_sources.len() == 1
        && !has_v1_fx
        && overlay_clips.is_empty()
        && audio_clips.is_empty()
        && audio_sources.is_empty()
    {
        args.extend(["-c:v".into(), vcodec]);
        if use_hardware {
            args.extend(["-b:v".into(), "8M".into()]);
        } else {
            args.extend(["-crf".into(), req.crf.unwrap_or(18).to_string()]);
        }
        args.extend([
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-c:a".into(),
            "aac".into(),
            "-b:a".into(),
            abitrate,
            "-movflags".into(),
            "+faststart".into(),
            req.output_path.to_string_lossy().into_owned(),
        ]);
        return Some(args);
    }

    let mut fc_parts: Vec<String> = Vec::new();

    for (i, _) in video_sources.iter().enumerate() {
        let mut vf = vec![
            format!("scale={w}:{h}:force_original_aspect_ratio=decrease"),
            format!("pad={w}:{h}:(ow-iw)/2:(oh-ih)/2"),
            format!("fps={fps:.0}"),
        ];
        if let Some(clip) = v1_clips_for_sources[i] {
            if clip.reversed.as_ref().and_then(|v| v.as_bool()).unwrap_or(false) {
                vf.push("reverse".to_string());
            }
            if clip
                .extra
                .get("stabilize")
                .and_then(|v| v.get("enabled"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                let raw_rx = clip.extra["stabilize"].get("rx").and_then(|v| v.as_u64()).unwrap_or(16).clamp(16, 64);
                let raw_ry = clip.extra["stabilize"].get("ry").and_then(|v| v.as_u64()).unwrap_or(16).clamp(16, 64);
                let rx = ((raw_rx + 8) / 16) * 16;
                let ry = ((raw_ry + 8) / 16) * 16;
                vf.push(format!("deshake=rx={rx}:ry={ry}:edge=mirror"));
            }
            if let Some(blurs) = clip.extra.get("blurs").and_then(|v| v.as_array()) {
                if !blurs.is_empty() {
                    let radius = blurs[0].get("radius").and_then(|v| v.as_f64()).unwrap_or(14.0).clamp(2.0, 40.0);
                    vf.push(format!("boxblur={radius:.0}:1"));
                }
            }
            if let Some(grade) = resolve_clip_grade(project, clip.grade.as_ref()) {
                let g_filters = grade_to_ffmpeg_filters(&grade);
                if !g_filters.is_empty() {
                    vf.extend(g_filters);
                }
            }
        }
        vf.push("format=yuv420p".to_string());
        vf.push("setsar=1".to_string());
        vf.push("settb=AVTB".to_string());
        vf.push("setpts=PTS-STARTPTS".to_string());
        fc_parts.push(format!("[{i}:v]{}[v{i}]", vf.join(",")));
    }

    let mut current_v_label = if video_sources.len() == 1 {
        "[v0]".to_string()
    } else if req.crossfade_s > 0.05 {
        let mut prev_label = "[v0]".to_string();
        let mut acc_dur = video_sources[0].media.duration_s.max(0.5);
        for i in 1..video_sources.len() {
            let tr_obj = v1_clips_for_sources[i].and_then(|c| c.extra.get("transition"));
            let tr_kind = tr_obj
                .and_then(|v| v.get("kind"))
                .and_then(|v| v.as_str())
                .unwrap_or("fade");
            let cf = tr_obj
                .and_then(|v| v.get("durationS"))
                .and_then(|v| v.as_f64())
                .unwrap_or(req.crossfade_s)
                .clamp(0.05, 1.5);
            let tr = if tr_kind == "none" { "fade" } else { tr_kind };
            let cf_eff = if tr_kind == "none" { 0.02 } else { cf };
            let offset = (acc_dur - cf_eff).max(0.0);
            let out_label = format!("[xf{i}]");
            fc_parts.push(format!(
                "{prev_label}[v{i}]xfade=transition={tr}:duration={cf_eff:.3}:offset={offset:.3}{out_label}"
            ));
            acc_dur = offset + video_sources[i].media.duration_s.max(0.5);
            prev_label = out_label;
        }
        prev_label
    } else {
        let inputs: String = (0..video_sources.len()).map(|i| format!("[v{i}]")).collect();
        fc_parts.push(format!("{inputs}concat=n={}:v=1:a=0[vout]", video_sources.len()));
        "[vout]".to_string()
    };

    // Composite V2/V3 transparent PNG overlays with smooth 0.45s alpha fade-in & fade-out
    if !overlay_clips.is_empty() {
        let base_rgba = "[vbase]".to_string();
        fc_parts.push(format!("{current_v_label}format=rgba{base_rgba}"));
        current_v_label = base_rgba;

        for (oi, ov) in overlay_clips.iter().enumerate() {
            let in_idx = overlay_start_idx + oi;
            let ov_prep = format!("[ovp{oi}]");
            let opacity = ov
                .transform
                .as_ref()
                .map(|t| t.opacity.clamp(0.0, 1.0))
                .unwrap_or(1.0);
            let anim = ov
                .extra
                .get("anim")
                .and_then(|v| v.as_str())
                .unwrap_or("slide-up");
            let start_s = ov.at_s.max(0.0);
            let spd = ov.speed.unwrap_or(1.0).max(0.05);
            let dur = ((ov.out_s - ov.in_s) / spd).max(0.1);
            let end_s = start_s + dur;
            let in_d = ov
                .extra
                .get("fadeInS")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.60)
                .clamp(0.0, dur * 0.45);
            let out_d = ov
                .extra
                .get("fadeOutS")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.55)
                .clamp(0.0, dur * 0.45);
            let in_end = start_s + in_d;
            let out_st = (end_s - out_d).max(start_s + 0.05);

            let mut ov_chain = format!("[{in_idx}:v]scale={w}:{h},format=rgba");
            if anim != "none" {
                if in_d > 0.01 {
                    ov_chain.push_str(&format!(",fade=t=in:st={start_s:.3}:d={in_d:.3}:alpha=1"));
                }
                if out_d > 0.01 {
                    ov_chain.push_str(&format!(",fade=t=out:st={out_st:.3}:d={out_d:.3}:alpha=1"));
                }
            }
            if opacity < 0.99 {
                ov_chain.push_str(&format!(",colorchannelmixer=aa={opacity:.3}"));
            }
            ov_chain.push_str(&ov_prep);
            fc_parts.push(ov_chain);

            let xy_expr = if in_d > 0.01 && out_d > 0.01 {
                match anim {
                    "slide-up" => format!(
                        "x=0:y='if(lt(t,{in_end:.3}),36*pow(1-(t-{start_s:.3})/{in_d:.3},3),if(gt(t,{out_st:.3}),-18*pow((t-{out_st:.3})/{out_d:.3},2),0))'"
                    ),
                    "slide-left" => format!(
                        "x='if(lt(t,{in_end:.3}),-54*pow(1-(t-{start_s:.3})/{in_d:.3},3),if(gt(t,{out_st:.3}),24*pow((t-{out_st:.3})/{out_d:.3},2),0))':y=0"
                    ),
                    "zoom-in" => format!(
                        "x=0:y='if(lt(t,{in_end:.3}),18*pow(1-(t-{start_s:.3})/{in_d:.3},3),if(gt(t,{out_st:.3}),-10*pow((t-{out_st:.3})/{out_d:.3},2),0))'"
                    ),
                    _ => "x=0:y=0".to_string(),
                }
            } else {
                "x=0:y=0".to_string()
            };

            let next_label = if oi + 1 == overlay_clips.len() {
                "[vcomp]".to_string()
            } else {
                format!("[vc{oi}]")
            };
            fc_parts.push(format!(
                "{current_v_label}{ov_prep}overlay={xy_expr}:shortest=1:enable='between(t,{start_s:.3},{end_s:.3})'{next_label}"
            ));
            current_v_label = next_label;
        }
        fc_parts.push(format!("{current_v_label}format=yuv420p[vfinal]"));
        current_v_label = "[vfinal]".to_string();
    }

    // Build audio mix (per-track DSP + optional sidechain ducking + broadcast -14 LUFS mastering)
    let audio_map = if !audio_clips.is_empty() {
        let mut a_labels = Vec::with_capacity(audio_clips.len());
        for (ai, ac) in audio_clips.iter().enumerate() {
            let in_idx = audio_start_idx + ai;
            let lbl = format!("[ac{ai}]");
            let mut chain = vec![
                "aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo".to_string(),
            ];
            if let Some(fx) = get_track_fx(project, &ac.track) {
                chain.extend(track_fx_to_ffmpeg_filters(&fx));
            }
            if let Some(db) = ac.gain_db {
                if db.abs() > 0.05 {
                    chain.push(format!("volume={db:.2}dB"));
                }
            }
            if ac.at_s > 0.005 {
                let ms = (ac.at_s * 1000.0).round() as u64;
                chain.push(format!("adelay={ms}|{ms}"));
            }
            fc_parts.push(format!("[{in_idx}:a]{}{lbl}", chain.join(",")));
            a_labels.push(lbl);
        }

        let duck_opt = get_ducking(project);
        let trig_idxs: Vec<usize> = duck_opt
            .as_ref()
            .map(|d| {
                audio_clips
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.track == d.trigger_track)
                    .map(|(idx, _)| idx)
                    .collect()
            })
            .unwrap_or_default();
        let targ_idxs: Vec<usize> = duck_opt
            .as_ref()
            .map(|d| {
                audio_clips
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c.track == d.target_track)
                    .map(|(idx, _)| idx)
                    .collect()
            })
            .unwrap_or_default();

        if let Some(d) = duck_opt.filter(|d| !trig_idxs.is_empty() && !targ_idxs.is_empty() && d.trigger_track != d.target_track) {
            let trig_in = if trig_idxs.len() == 1 {
                a_labels[trig_idxs[0]].clone()
            } else {
                let j: String = trig_idxs.iter().map(|i| a_labels[*i].as_str()).collect();
                fc_parts.push(format!(
                    "{j}amix=inputs={}:duration=longest:dropout_transition=0:normalize=0[trig_raw]",
                    trig_idxs.len()
                ));
                "[trig_raw]".to_string()
            };
            fc_parts.push(format!("{trig_in}asplit=2[trig_mix][trig_sc_raw];[trig_sc_raw]apad=pad_dur=120[trig_sc]"));

            let targ_in = if targ_idxs.len() == 1 {
                a_labels[targ_idxs[0]].clone()
            } else {
                let j: String = targ_idxs.iter().map(|i| a_labels[*i].as_str()).collect();
                fc_parts.push(format!(
                    "{j}amix=inputs={}:duration=longest:dropout_transition=0:normalize=0[targ_raw]",
                    targ_idxs.len()
                ));
                "[targ_raw]".to_string()
            };
            let thresh_lin = 10f64.powf(d.threshold_db.clamp(-60.0, -5.0) / 20.0);
            fc_parts.push(format!(
                "{targ_in}[trig_sc]sidechaincompress=threshold={thresh_lin:.5}:ratio={:.2}:attack={:.1}:release={:.1}[targ_ducked]",
                d.ratio.clamp(1.5, 20.0),
                d.attack_ms.clamp(2.0, 200.0),
                d.release_ms.clamp(20.0, 2000.0)
            ));

            let mut mix_inputs = vec!["[trig_mix]".to_string(), "[targ_ducked]".to_string()];
            for (idx, lbl) in a_labels.iter().enumerate() {
                if !trig_idxs.contains(&idx) && !targ_idxs.contains(&idx) {
                    mix_inputs.push(lbl.clone());
                }
            }
            let joined = mix_inputs.join("");
            fc_parts.push(format!(
                "{joined}amix=inputs={}:duration=longest:dropout_transition=0:normalize=0,loudnorm=I=-14:TP=-1.5:LRA=11,alimiter=limit=0.95[aout]",
                mix_inputs.len()
            ));
            "[aout]".to_string()
        } else if a_labels.len() == 1 {
            fc_parts.push(format!(
                "{}loudnorm=I=-14:TP=-1.5:LRA=11,alimiter=limit=0.95[aout]",
                a_labels[0]
            ));
            "[aout]".to_string()
        } else {
            let joined = a_labels.join("");
            fc_parts.push(format!(
                "{joined}amix=inputs={}:duration=longest:dropout_transition=0:normalize=0,loudnorm=I=-14:TP=-1.5:LRA=11,alimiter=limit=0.95[aout]",
                a_labels.len()
            ));
            "[aout]".to_string()
        }
    } else if !audio_sources.is_empty() {
        if audio_sources.len() == 1 {
            format!("{audio_start_idx}:a")
        } else {
            let inputs: String = (0..audio_sources.len())
                .map(|j| format!("[{}:a]", audio_start_idx + j))
                .collect();
            fc_parts.push(format!(
                "{inputs}amix=inputs={}:duration=longest[aout]",
                audio_sources.len()
            ));
            "[aout]".to_string()
        }
    } else if video_sources.iter().any(|s| s.media.has_audio) {
        "0:a?".to_string()
    } else {
        String::new()
    };

    args.extend(["-filter_complex".into(), fc_parts.join(";")]);
    args.extend(["-map".into(), current_v_label]);
    if !audio_map.is_empty() {
        args.extend(["-map".into(), audio_map]);
        args.extend(["-c:a".into(), "aac".into(), "-b:a".into(), abitrate]);
        args.push("-shortest".into());
    } else {
        args.push("-an".into());
    }

    let gop = (fps * 2.0).round() as u32;
    args.extend(["-r".into(), format!("{fps:.0}"), "-g".into(), gop.to_string()]);
    args.extend(["-c:v".into(), vcodec]);
    if use_hardware {
        args.extend(["-b:v".into(), "18M".into()]);
    } else {
        args.extend(["-crf".into(), req.crf.unwrap_or(17).to_string()]);
    }
    args.extend([
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-movflags".into(),
        "+faststart".into(),
        req.output_path.to_string_lossy().into_owned(),
    ]);

    Some(args)
}

/// Builds an FFmpeg export command plan.
pub fn plan_export(tools: &BundledTools, project: &Project, req: &ExportRequest) -> Option<ExportPlan> {
    let args = build_multi_source_args(project, req, req.use_hardware)?;
    Some(ExportPlan {
        ffmpeg_bin: tools.ffmpeg_cmd(),
        args,
    })
}

/// Executes project export with VideoToolbox when requested and automatic `libx264` fallback.
pub async fn run_project_export(
    tools: &BundledTools,
    project: &Project,
    req: &ExportRequest,
) -> Result<(PathBuf, bool), String> {
    if let Some(parent) = req.output_path.parent() {
        if !parent.as_os_str().is_empty() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| e.to_string())?;
        }
    }

    let mut used_hw = req.use_hardware;
    let plan = plan_export(tools, project, req)
        .ok_or_else(|| "Project has no video sources to export".to_string())?;

    let mut out = Command::new(&plan.ffmpeg_bin)
        .args(&plan.args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("Failed to spawn ffmpeg: {e}"))?;

    if !out.status.success() && used_hw {
        used_hw = false;
        let fallback_req = ExportRequest {
            output_path: req.output_path.clone(),
            codec: Some("libx264".into()),
            use_hardware: false,
            crf: req.crf,
            audio_bitrate: req.audio_bitrate.clone(),
            crossfade_s: req.crossfade_s,
        };
        let fallback_plan = plan_export(tools, project, &fallback_req)
            .ok_or_else(|| "Failed to build fallback export plan".to_string())?;
        out = Command::new(&fallback_plan.ffmpeg_bin)
            .args(&fallback_plan.args)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .await
            .map_err(|e| format!("Failed to spawn ffmpeg fallback: {e}"))?;
    }

    if !out.status.success() {
        return Err(format!(
            "FFmpeg export failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }

    Ok((req.output_path.clone(), used_hw))
}

/// Converts a rendered video into a palette-optimized animated GIF.
pub async fn export_gif(
    tools: &BundledTools,
    input_video: &std::path::Path,
    out_gif: &std::path::Path,
    fps: u32,
    width: u32,
) -> Result<PathBuf, String> {
    if let Some(p) = out_gif.parent() {
        let _ = tokio::fs::create_dir_all(p).await;
    }
    let vf = format!(
        "fps={},scale={}:-1:flags=lanczos,split[s0][s1];[s0]palettegen[p];[s1][p]paletteuse",
        fps.clamp(5, 30),
        width.clamp(160, 1920)
    );
    let out = Command::new(tools.ffmpeg_cmd())
        .args(["-y", "-i"])
        .arg(input_video)
        .args(["-vf", &vf])
        .arg(out_gif)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("Failed to spawn ffmpeg for GIF: {e}"))?;
    if !out.status.success() {
        return Err(format!("GIF export failed: {}", String::from_utf8_lossy(&out.stderr)));
    }
    Ok(out_gif.to_path_buf())
}

/// Extracts a high-resolution PNG cover frame from a video at `at_s`.
pub async fn export_cover_frame(
    tools: &BundledTools,
    input_video: &std::path::Path,
    at_s: f64,
    out_png: &std::path::Path,
) -> Result<PathBuf, String> {
    if let Some(p) = out_png.parent() {
        let _ = tokio::fs::create_dir_all(p).await;
    }
    let out = Command::new(tools.ffmpeg_cmd())
        .args(["-y", "-ss", &format!("{:.3}", at_s.max(0.0)), "-i"])
        .arg(input_video)
        .args(["-frames:v", "1"])
        .arg(out_png)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("Failed to extract cover frame: {e}"))?;
    if !out.status.success() {
        return Err(format!("Cover frame failed: {}", String::from_utf8_lossy(&out.stderr)));
    }
    Ok(out_png.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use openframe_project::{create_project, Clip, MediaInfo, Source};
    use serde_json::Map;

    #[test]
    fn builds_multi_source_xfade_filtergraph() {
        let mut p = create_project("Multi");
        for (id, path) in [("s1", "/tmp/a.mp4"), ("s2", "/tmp/b.mp4")] {
            p.sources.push(Source {
                id: id.into(),
                path: path.into(),
                media: MediaInfo {
                    duration_s: 4.0,
                    has_video: true,
                    has_audio: false,
                    width: Some(1920),
                    height: Some(1080),
                    fps: Some(30.0),
                    extra: Map::new(),
                },
                external_audio: None,
                camera: None,
                angles: None,
                mics: None,
                system_audio: None,
                pointer: None,
                extra: Map::new(),
            });
        }
        p.sources.push(Source {
            id: "a1".into(),
            path: "/tmp/music.wav".into(),
            media: MediaInfo {
                duration_s: 7.6,
                has_video: false,
                has_audio: true,
                width: None,
                height: None,
                fps: None,
                extra: Map::new(),
            },
            external_audio: None,
            camera: None,
            angles: None,
            mics: None,
            system_audio: None,
            pointer: None,
            extra: Map::new(),
        });

        let args = build_multi_source_args(
            &p,
            &ExportRequest {
                output_path: PathBuf::from("/tmp/out.mp4"),
                codec: None,
                use_hardware: true,
                crf: Some(18),
                audio_bitrate: Some("192k".into()),
                crossfade_s: 0.4,
            },
            true,
        )
        .unwrap();
        let joined = args.join(" ");
        assert!(joined.contains("xfade=transition=fade:duration=0.400:offset=3.600"));
        assert!(joined.contains("h264_videotoolbox"));
        assert!(joined.contains("-map 2:a"));
    }

    #[test]
    fn builds_multitrack_overlay_and_audio_mix_filtergraph() {
        let mut p = create_project("Master");
        p.sources.push(Source {
            id: "s1".into(),
            path: "/tmp/v1.mp4".into(),
            media: MediaInfo {
                duration_s: 5.0,
                has_video: true,
                has_audio: false,
                width: Some(1920),
                height: Some(1080),
                fps: Some(30.0),
                extra: Map::new(),
            },
            external_audio: None,
            camera: None,
            angles: None,
            mics: None,
            system_audio: None,
            pointer: None,
            extra: Map::new(),
        });
        p.clips.push(Clip {
            id: "ov1".into(),
            track: "V2".into(),
            asset: "/tmp/badge.png".into(),
            at_s: 1.0,
            in_s: 0.0,
            out_s: 2.5,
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
        p.clips.push(Clip {
            id: "vo1".into(),
            track: "A1".into(),
            asset: "/tmp/voice.wav".into(),
            at_s: 0.5,
            in_s: 0.0,
            out_s: 2.0,
            label: None,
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
        p.clips.push(Clip {
            id: "sfx1".into(),
            track: "A3".into(),
            asset: "/tmp/whoosh.opus".into(),
            at_s: 2.0,
            in_s: 0.0,
            out_s: 1.0,
            label: None,
            off: None,
            muted: None,
            gain_db: Some(-6.0),
            speed: Some(1.0),
            transform: None,
            image: None,
            grade: None,
            title_out: None,
            reversed: None,
            extra: Map::new(),
        });

        let args = build_multi_source_args(
            &p,
            &ExportRequest {
                output_path: PathBuf::from("/tmp/master.mp4"),
                codec: None,
                use_hardware: true,
                crf: Some(18),
                audio_bitrate: Some("192k".into()),
                crossfade_s: 0.4,
            },
            true,
        )
        .unwrap();
        let joined = args.join(" ");
        assert!(joined.contains("36*pow(1-(t-1.000)/0.600,3)"));
        assert!(joined.contains("shortest=1:enable='between(t,1.000,3.500)'"));
        assert!(joined.contains("adelay=500|500"));
        assert!(joined.contains("adelay=2000|2000"));
        assert!(joined.contains("amix=inputs=2"));
    }
}
