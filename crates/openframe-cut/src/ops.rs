use std::path::Path;

use serde_json::{json, Map, Value};
use thiserror::Error;
use uuid::Uuid;

use openframe_project::{
    create_project, next_color, tracks_of, Clip, Format, Guides, Marker, MediaInfo, MediaItem,
    OpnFile, Project, ProjectTracks, Removal, SequenceEntry, Source, TrackState, Transform,
    AUDIO_TRACK_IDS, EXTRA_AUDIO, EXTRA_VIDEO, MAIN_SEQUENCE,
};

#[derive(Debug, Error)]
pub enum CutError {
    #[error("Item not found: {0}")]
    NotFound(String),

    #[error("Invalid timeline operation: {0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, CutError>;

#[derive(Debug, Clone)]
pub struct TimelinePiece {
    pub id: String,
    pub source_id: String,
    pub start_s: f64,
    pub end_s: f64,
    pub timeline_start_s: f64,
    pub timeline_end_s: f64,
}

/// Computes placed timeline pieces and total duration from `project.edl` and `project.clips`.
pub fn compute_pieces_and_duration(project: &Project) -> (Vec<TimelinePiece>, f64) {
    let mut pieces = Vec::new();
    let mut cursor = 0.0f64;

    let has_video_edl = project.edl.sources.iter().any(|s| s.media.has_video);
    for src in &project.edl.sources {
        // Audio-only items placed as explicit clips on A1..A9 should not inflate V1 sequential duration
        if has_video_edl && !src.media.has_video {
            continue;
        }
        let dur = src.media.duration_s.max(0.0);
        if dur <= 0.0 {
            continue;
        }
        let mut cuts: Vec<(f64, f64)> = project
            .edl
            .removals
            .iter()
            .filter(|r| r.source_id == src.id)
            .map(|r| (r.start_s.clamp(0.0, dur), r.end_s.clamp(0.0, dur)))
            .filter(|(a, b)| b > a)
            .collect();
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));

        // Merge overlapping removals
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for (s, e) in cuts {
            if let Some(last) = merged.last_mut() {
                if s <= last.1 + 1e-6 {
                    last.1 = last.1.max(e);
                    continue;
                }
            }
            merged.push((s, e));
        }

        let mut pos = 0.0f64;
        let mut idx = 0usize;
        for (rs, re) in merged {
            if rs > pos + 1e-6 {
                let len = rs - pos;
                pieces.push(TimelinePiece {
                    id: format!("{}:{idx}", src.id),
                    source_id: src.id.clone(),
                    start_s: pos,
                    end_s: rs,
                    timeline_start_s: cursor,
                    timeline_end_s: cursor + len,
                });
                cursor += len;
                idx += 1;
            }
            pos = pos.max(re);
        }
        if pos < dur - 1e-6 {
            let len = dur - pos;
            pieces.push(TimelinePiece {
                id: format!("{}:{idx}", src.id),
                source_id: src.id.clone(),
                start_s: pos,
                end_s: dur,
                timeline_start_s: cursor,
                timeline_end_s: cursor + len,
            });
            cursor += len;
        }
    }

    let clips_end = project
        .clips
        .iter()
        .map(|c| c.at_s + ((c.out_s - c.in_s) / c.speed.unwrap_or(1.0).max(0.05)).max(0.0))
        .fold(0.0f64, f64::max);

    (pieces, cursor.max(clips_end))
}

pub fn add_media(project: &mut Project, path: &str, media: MediaInfo, place_on_timeline: bool) -> Source {
    let id = format!("src_{}", &Uuid::new_v4().simple().to_string()[..8]);
    let name = Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("media")
        .to_string();

    let source = Source {
        id: id.clone(),
        path: path.to_string(),
        media: media.clone(),
        external_audio: None,
        camera: None,
        angles: None,
        mics: None,
        system_audio: None,
        pointer: None,
        extra: Map::new(),
    };

    let item = MediaItem {
        id: id.clone(),
        path: path.to_string(),
        name: Some(name),
        image: Some(!media.has_video && !media.has_audio),
        media: Some(media.clone()),
        extra: Map::new(),
    };
    project.media.get_or_insert_with(Vec::new).push(item);

    if place_on_timeline {
        project.sources.push(source.clone());
        project.edl.sources.push(source.clone());
    }
    source
}

pub fn remove_media(project: &mut Project, id_or_path: &str) -> bool {
    let before_sources = project.sources.len();
    project
        .sources
        .retain(|s| s.id != id_or_path && s.path != id_or_path);
    project
        .edl
        .sources
        .retain(|s| s.id != id_or_path && s.path != id_or_path);
    project
        .edl
        .removals
        .retain(|r| r.source_id != id_or_path);
    project
        .clips
        .retain(|c| c.id != id_or_path && c.asset != id_or_path);
    let mut removed_media = false;
    if let Some(m) = &mut project.media {
        let len_before = m.len();
        m.retain(|x| x.id != id_or_path && x.path != id_or_path);
        removed_media = m.len() != len_before;
    }
    removed_media || project.sources.len() != before_sources
}

/// Splits a clip at `at_s` (timeline seconds), creating two adjacent clips.
pub fn razor(project: &mut Project, clip_id: Option<&str>, at_s: f64) -> Result<Vec<String>> {
    let idx = if let Some(cid) = clip_id {
        project
            .clips
            .iter()
            .position(|c| c.id == cid)
            .ok_or_else(|| CutError::NotFound(cid.to_string()))?
    } else {
        project
            .clips
            .iter()
            .position(|c| {
                let speed = c.speed.unwrap_or(1.0).max(0.05);
                let end = c.at_s + (c.out_s - c.in_s) / speed;
                at_s > c.at_s + 1e-4 && at_s < end - 1e-4
            })
            .ok_or_else(|| CutError::Invalid(format!("No clip spans {at_s:.3}s")))?
    };

    let orig = project.clips[idx].clone();
    let speed = orig.speed.unwrap_or(1.0).max(0.05);
    let clip_end = orig.at_s + (orig.out_s - orig.in_s) / speed;
    if at_s <= orig.at_s + 1e-4 || at_s >= clip_end - 1e-4 {
        return Err(CutError::Invalid("Split point outside clip bounds".into()));
    }
    let split_media_offset = (at_s - orig.at_s) * speed;
    let split_media_s = orig.in_s + split_media_offset;

    let left_id = orig.id.clone();
    let right_id = format!("clip_{}", &Uuid::new_v4().simple().to_string()[..8]);

    let mut left = orig.clone();
    left.out_s = split_media_s;

    let mut right = orig;
    right.id = right_id.clone();
    right.at_s = at_s;
    right.in_s = split_media_s;

    project.clips[idx] = left;
    project.clips.insert(idx + 1, right);
    Ok(vec![left_id, right_id])
}

pub fn trim_clip(project: &mut Project, clip_id: &str, in_s: f64, out_s: f64, at_s: Option<f64>) -> Result<()> {
    if out_s <= in_s {
        return Err(CutError::Invalid("outS must be greater than inS".into()));
    }
    let clip = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    clip.in_s = in_s.max(0.0);
    clip.out_s = out_s;
    if let Some(at) = at_s {
        clip.at_s = at.max(0.0);
    }
    Ok(())
}

pub fn trim_piece(project: &mut Project, source_id: &str, trim_start_s: f64, trim_end_s: f64) -> Result<()> {
    let src = project
        .edl
        .sources
        .iter()
        .find(|s| s.id == source_id)
        .ok_or_else(|| CutError::NotFound(source_id.to_string()))?;
    let dur = src.media.duration_s;
    if trim_start_s > 0.0 {
        project.edl.removals.push(Removal {
            source_id: source_id.to_string(),
            start_s: 0.0,
            end_s: trim_start_s.min(dur),
            extra: Map::new(),
        });
    }
    if trim_end_s < dur {
        project.edl.removals.push(Removal {
            source_id: source_id.to_string(),
            start_s: trim_end_s.max(0.0),
            end_s: dur,
            extra: Map::new(),
        });
    }
    Ok(())
}

pub fn move_clip(project: &mut Project, clip_id: &str, at_s: f64, track: Option<&str>) -> Result<()> {
    let clip = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    clip.at_s = at_s.max(0.0);
    if let Some(t) = track {
        clip.track = t.to_string();
    }
    Ok(())
}

pub fn remove_clip(project: &mut Project, clip_id: &str) -> bool {
    let before = project.clips.len();
    project.clips.retain(|c| c.id != clip_id);
    project.clips.len() != before
}

pub fn remove_piece(project: &mut Project, source_id: &str, start_s: f64, end_s: f64) -> Result<()> {
    if end_s <= start_s {
        return Err(CutError::Invalid("Invalid piece range".into()));
    }
    if !project.edl.sources.iter().any(|s| s.id == source_id) {
        return Err(CutError::NotFound(source_id.to_string()));
    }
    project.edl.removals.push(Removal {
        source_id: source_id.to_string(),
        start_s: start_s.max(0.0),
        end_s,
        extra: Map::new(),
    });
    Ok(())
}

/// Closes gaps between clips on every track (`closeAllGaps`).
pub fn close_all_gaps(project: &mut Project, track_filter: Option<&str>) -> usize {
    let mut moved = 0usize;
    let tracks: Vec<String> = if let Some(t) = track_filter {
        vec![t.to_string()]
    } else {
        tracks_of(project)
    };

    for track in tracks {
        let mut indices: Vec<usize> = project
            .clips
            .iter()
            .enumerate()
            .filter(|(_, c)| c.track == track)
            .map(|(i, _)| i)
            .collect();
        indices.sort_by(|&a, &b| project.clips[a].at_s.total_cmp(&project.clips[b].at_s));

        let mut cursor = 0.0f64;
        for idx in indices {
            let c = &mut project.clips[idx];
            if (c.at_s - cursor).abs() > 1e-6 {
                c.at_s = cursor;
                moved += 1;
            }
            let speed = c.speed.unwrap_or(1.0).max(0.05);
            cursor += ((c.out_s - c.in_s) / speed).max(0.0);
        }
    }
    moved
}

pub fn add_marker(
    project: &mut Project,
    at_s: f64,
    label: Option<String>,
    color: Option<String>,
) -> Marker {
    let marker = Marker {
        id: format!("m_{}", &Uuid::new_v4().simple().to_string()[..8]),
        at_s: at_s.max(0.0),
        label,
        color,
        extra: Map::new(),
    };
    project.markers.get_or_insert_with(Vec::new).push(marker.clone());
    marker
}

pub fn set_marker(
    project: &mut Project,
    id: &str,
    at_s: Option<f64>,
    label: Option<String>,
    color: Option<String>,
) -> Result<()> {
    let markers = project
        .markers
        .as_mut()
        .ok_or_else(|| CutError::NotFound(id.to_string()))?;
    let m = markers
        .iter_mut()
        .find(|m| m.id == id)
        .ok_or_else(|| CutError::NotFound(id.to_string()))?;
    if let Some(t) = at_s {
        m.at_s = t.max(0.0);
    }
    if label.is_some() {
        m.label = label;
    }
    if color.is_some() {
        m.color = color;
    }
    Ok(())
}

pub fn clear_markers(project: &mut Project, id: Option<&str>) {
    if let Some(target_id) = id {
        if let Some(markers) = &mut project.markers {
            markers.retain(|m| m.id != target_id);
        }
    } else {
        project.markers = None;
    }
}

pub fn set_track(
    project: &mut Project,
    track: &str,
    hidden: Option<bool>,
    muted: Option<bool>,
    solo: Option<bool>,
    locked: Option<bool>,
) {
    let st = project.track_state.get_or_insert_with(TrackState::default);
    let toggle = |slot: &mut Option<Vec<String>>, flag: Option<bool>| {
        if let Some(on) = flag {
            let list = slot.get_or_insert_with(Vec::new);
            if on {
                if !list.iter().any(|x| x == track) {
                    list.push(track.to_string());
                }
            } else {
                list.retain(|x| x != track);
            }
        }
    };
    toggle(&mut st.hidden, hidden);
    toggle(&mut st.muted, muted);
    toggle(&mut st.solo, solo);
    toggle(&mut st.locked, locked);
}

pub fn add_track(project: &mut Project, kind: &str) -> Result<String> {
    let tracks = project.tracks.get_or_insert_with(ProjectTracks::default);
    match kind {
        "video" => {
            for candidate in EXTRA_VIDEO {
                if !tracks.video.iter().any(|x| x == candidate) {
                    tracks.video.push((*candidate).to_string());
                    return Ok((*candidate).to_string());
                }
            }
            Err(CutError::Invalid("Maximum extra video tracks reached".into()))
        }
        "audio" => {
            for candidate in EXTRA_AUDIO {
                if !tracks.audio.iter().any(|x| x == candidate) {
                    tracks.audio.push((*candidate).to_string());
                    return Ok((*candidate).to_string());
                }
            }
            Err(CutError::Invalid("Maximum extra audio tracks reached".into()))
        }
        _ => Err(CutError::Invalid(format!("Unknown track kind: {kind}"))),
    }
}

pub fn remove_track(project: &mut Project, track: &str) -> bool {
    let Some(tracks) = &mut project.tracks else {
        return false;
    };
    let v_before = tracks.video.len();
    let a_before = tracks.audio.len();
    tracks.video.retain(|t| t != track);
    tracks.audio.retain(|t| t != track);
    let removed = tracks.video.len() != v_before || tracks.audio.len() != a_before;
    if removed {
        project.clips.retain(|c| c.track != track);
    }
    removed
}

pub fn set_volume(project: &mut Project, track: &str, points: Value) -> Result<()> {
    if !AUDIO_TRACK_IDS.contains(&track) {
        return Err(CutError::Invalid(format!("Not an audio track: {track}")));
    }
    let vol = project.volume.get_or_insert_with(Map::new);
    vol.insert(track.to_string(), points);
    Ok(())
}

pub fn set_track_gain(project: &mut Project, track: &str, db: f64) -> Result<()> {
    set_volume(project, track, json!([{ "t": 0.0, "db": db.clamp(-60.0, 24.0) }]))
}

pub fn set_clip_gain(project: &mut Project, clip_id: &str, db: f64) -> Result<()> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    c.gain_db = Some(db.clamp(-60.0, 24.0));
    Ok(())
}

pub fn set_clips_muted(project: &mut Project, clip_ids: &[String], muted: bool) {
    for c in &mut project.clips {
        if clip_ids.iter().any(|id| id == &c.id) {
            c.muted = Some(muted);
        }
    }
}

pub fn set_clip_transform(project: &mut Project, clip_id: &str, transform: Transform) -> Result<()> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    c.transform = Some(transform);
    Ok(())
}

/// Sets per-clip fade durations (`fadeInS`, `fadeOutS`) and motion preset (`anim`) in `clip.extra`.
pub fn set_clip_fades(
    project: &mut Project,
    clip_id: &str,
    fade_in_s: Option<f64>,
    fade_out_s: Option<f64>,
    anim: Option<&str>,
) -> Result<()> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    if let Some(v) = fade_in_s {
        if v.is_finite() {
            c.extra.insert("fadeInS".into(), json!(v.clamp(0.0, 5.0)));
        }
    }
    if let Some(v) = fade_out_s {
        if v.is_finite() {
            c.extra.insert("fadeOutS".into(), json!(v.clamp(0.0, 5.0)));
        }
    }
    if let Some(a) = anim {
        let valid = match a {
            "slide-up" | "slide-left" | "fade" | "zoom-in" | "none" => a,
            other => return Err(CutError::Invalid(format!("Unsupported anim style: {other}"))),
        };
        c.extra.insert("anim".into(), json!(valid));
    }
    Ok(())
}

pub fn set_clip_speed(project: &mut Project, clip_id: &str, speed: f64) -> Result<()> {
    if !speed.is_finite() || !(0.1..=16.0).contains(&speed) {
        return Err(CutError::Invalid("Speed must be in 0.1..=16.0".into()));
    }
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    c.speed = Some(speed);
    Ok(())
}

pub fn set_shape(project: &mut Project, width: u32, height: u32, fps: Option<f64>) -> Result<()> {
    if width < 16 || height < 16 || width > 8192 || height > 8192 {
        return Err(CutError::Invalid("Invalid canvas dimensions".into()));
    }
    project.format = Format {
        width,
        height,
        fps: fps.unwrap_or(project.format.fps).clamp(1.0, 240.0),
    };
    Ok(())
}

pub fn set_guides(project: &mut Project, guides: Guides) {
    project.guides = Some(guides);
}

// --- Advanced NLE Operations ---

/// Removes a clip and shifts all subsequent clips on the same track earlier to close the vacated span.
pub fn ripple_delete(project: &mut Project, clip_id: &str) -> Result<usize> {
    let idx = project
        .clips
        .iter()
        .position(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    let removed = project.clips.remove(idx);
    let dur = (removed.out_s - removed.in_s) / removed.speed.unwrap_or(1.0).max(0.05);
    let mut shifted = 0;
    for c in &mut project.clips {
        if c.track == removed.track && c.at_s >= removed.at_s {
            c.at_s = (c.at_s - dur).max(0.0);
            shifted += 1;
        }
    }
    Ok(shifted)
}

/// Inserts an empty gap of `gap_s` seconds on `track` (or all tracks when `None`) from `at_s` onward.
pub fn open_gap(project: &mut Project, track: Option<&str>, at_s: f64, gap_s: f64) -> Result<usize> {
    if !gap_s.is_finite() || gap_s <= 0.0 {
        return Err(CutError::Invalid("gap_s must be positive".into()));
    }
    let mut shifted = 0;
    for c in &mut project.clips {
        if track.map_or(true, |t| c.track == t) && c.at_s >= at_s - 1e-6 {
            c.at_s += gap_s;
            shifted += 1;
        }
    }
    Ok(shifted)
}

/// Rolls an edit point (`at_s` / `in_s` of the selected clip) by `delta_s` along the same track,
/// trimming its immediate predecessor's `out_s` by the same amount if adjacent.
pub fn roll_clip(project: &mut Project, clip_id: &str, delta_s: f64) -> Result<()> {
    let idx = project
        .clips
        .iter()
        .position(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    let track = project.clips[idx].track.clone();
    let old_at = project.clips[idx].at_s;
    let spd = project.clips[idx].speed.unwrap_or(1.0).max(0.05);
    let dur = (project.clips[idx].out_s - project.clips[idx].in_s) / spd;
    let clamped_delta = delta_s.clamp(-project.clips[idx].in_s / spd, dur - 0.05);

    // Adjust adjacent left clip on same track if touching old_at
    for (j, c) in project.clips.iter_mut().enumerate() {
        if j != idx && c.track == track {
            let c_spd = c.speed.unwrap_or(1.0).max(0.05);
            let c_end = c.at_s + (c.out_s - c.in_s) / c_spd;
            if (c_end - old_at).abs() < 0.08 {
                let next_out = (c.out_s + clamped_delta * c_spd).max(c.in_s + 0.05);
                c.out_s = next_out;
            }
        }
    }

    let c = &mut project.clips[idx];
    c.at_s = (old_at + clamped_delta).max(0.0);
    c.in_s = (c.in_s + clamped_delta * spd).max(0.0);
    if c.out_s <= c.in_s {
        c.out_s = c.in_s + 0.05;
    }
    Ok(())
}

/// Slips source `in_s` and `out_s` together by `delta_s` without changing timeline `at_s` or duration.
pub fn slip_clip(project: &mut Project, clip_id: &str, delta_s: f64) -> Result<()> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    let span = (c.out_s - c.in_s).max(0.05);
    let next_in = (c.in_s + delta_s).max(0.0);
    c.in_s = next_in;
    c.out_s = next_in + span;
    Ok(())
}

/// Retimes `clip_id` so its timeline duration matches `target_dur_s`.
pub fn stretch_clip(project: &mut Project, clip_id: &str, target_dur_s: f64) -> Result<f64> {
    if !target_dur_s.is_finite() || target_dur_s < 0.05 {
        return Err(CutError::Invalid("target_dur_s must be >= 0.05".into()));
    }
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    let span = (c.out_s - c.in_s).max(0.05);
    let speed = (span / target_dur_s).clamp(0.1, 16.0);
    c.speed = Some((speed * 1000.0).round() / 1000.0);
    Ok(c.speed.unwrap())
}

/// Toggles playback reversal flag on the specified clips.
pub fn reverse_clips(project: &mut Project, clip_ids: &[String], reversed: bool) -> usize {
    let mut count = 0;
    for c in &mut project.clips {
        if clip_ids.iter().any(|id| id == &c.id) {
            c.reversed = if reversed { Some(json!(true)) } else { None };
            count += 1;
        }
    }
    count
}

/// Splits `clip_id` at `at_s` and inserts a held still-frame clip of `hold_s` seconds, shifting trailing clips.
pub fn freeze_frame(
    project: &mut Project,
    clip_id: &str,
    at_s: f64,
    hold_s: f64,
) -> Result<String> {
    if !hold_s.is_finite() || hold_s < 0.05 {
        return Err(CutError::Invalid("hold_s must be >= 0.05".into()));
    }
    let src = project
        .clips
        .iter()
        .find(|c| c.id == clip_id)
        .cloned()
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    let spd = src.speed.unwrap_or(1.0).max(0.05);
    let src_end = src.at_s + (src.out_s - src.in_s) / spd;
    if at_s < src.at_s || at_s > src_end {
        return Err(CutError::Invalid("at_s outside clip bounds".into()));
    }
    for c in &mut project.clips {
        if c.track == src.track && c.at_s > at_s {
            c.at_s += hold_s;
        }
    }
    let freeze_id = format!("{}_freeze_{}", src.id, &Uuid::new_v4().simple().to_string()[..6]);
    let source_frame_t = src.in_s + (at_s - src.at_s) * spd;
    let mut frozen = src.clone();
    frozen.id = freeze_id.clone();
    frozen.at_s = at_s;
    frozen.in_s = source_frame_t;
    frozen.out_s = source_frame_t + hold_s;
    frozen.speed = Some(1.0);
    frozen.label = Some(format!("{} (Freeze)", src.label.unwrap_or_else(|| src.id.clone())));
    frozen.extra.insert("freeze".into(), json!(true));
    project.clips.push(frozen);
    Ok(freeze_id)
}

/// Sets the transition kind (`"fade"`, `"fadeblack"`, `"dissolve"`, `"wipeleft"`, `"none"`) and duration on a clip.
pub fn set_transition(
    project: &mut Project,
    clip_id: &str,
    kind: &str,
    duration_s: f64,
) -> Result<()> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    c.extra.insert(
        "transition".into(),
        json!({
            "kind": kind,
            "durationS": duration_s.clamp(0.0, 3.0)
        }),
    );
    Ok(())
}

/// Overlaps `clip_b` over the tail of `clip_a` by `overlap_s` seconds and marks an optical crossfade.
pub fn crossfade(
    project: &mut Project,
    clip_a_id: &str,
    clip_b_id: &str,
    overlap_s: f64,
) -> Result<()> {
    let olap = overlap_s.clamp(0.05, 3.0);
    let end_a = {
        let a = project
            .clips
            .iter()
            .find(|c| c.id == clip_a_id)
            .ok_or_else(|| CutError::NotFound(clip_a_id.to_string()))?;
        a.at_s + (a.out_s - a.in_s) / a.speed.unwrap_or(1.0).max(0.05)
    };
    let b = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_b_id)
        .ok_or_else(|| CutError::NotFound(clip_b_id.to_string()))?;
    b.at_s = (end_a - olap).max(0.0);
    b.extra.insert(
        "transition".into(),
        json!({ "kind": "fade", "durationS": olap }),
    );
    Ok(())
}

/// Groups multiple clip IDs under a shared `linkGroup` identifier.
pub fn link_clips(project: &mut Project, clip_ids: &[String]) -> Result<String> {
    if clip_ids.is_empty() {
        return Err(CutError::Invalid("No clips supplied to link".into()));
    }
    let gid = format!("grp_{}", &Uuid::new_v4().simple().to_string()[..8]);
    let mut matched = 0;
    for c in &mut project.clips {
        if clip_ids.iter().any(|id| id == &c.id) {
            c.extra.insert("linkGroup".into(), json!(gid));
            matched += 1;
        }
    }
    if matched == 0 {
        return Err(CutError::NotFound("Matching clips not found".into()));
    }
    Ok(gid)
}

/// Removes `linkGroup` association from `clip_id`.
pub fn unlink_clip(project: &mut Project, clip_id: &str) -> Result<bool> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == clip_id)
        .ok_or_else(|| CutError::NotFound(clip_id.to_string()))?;
    Ok(c.extra.remove("linkGroup").is_some())
}

/// Duplicates `clip_ids` and places copies starting at `at_s`, preserving relative offsets.
pub fn paste_clips(project: &mut Project, clip_ids: &[String], at_s: f64) -> Result<Vec<String>> {
    let selected: Vec<Clip> = project
        .clips
        .iter()
        .filter(|c| clip_ids.iter().any(|id| id == &c.id))
        .cloned()
        .collect();
    if selected.is_empty() {
        return Err(CutError::NotFound("No matching clips to duplicate".into()));
    }
    let min_at = selected
        .iter()
        .map(|c| c.at_s)
        .fold(f64::INFINITY, f64::min);
    let mut new_ids = Vec::with_capacity(selected.len());
    for mut c in selected {
        let id = format!("{}_copy_{}", c.id, &Uuid::new_v4().simple().to_string()[..6]);
        c.id = id.clone();
        c.at_s = (at_s + (c.at_s - min_at)).max(0.0);
        new_ids.push(id);
        project.clips.push(c);
    }
    Ok(new_ids)
}

/// Copies transform, grade, speed, and fade attributes from `from_id` onto `to_ids`.
pub fn paste_attributes(project: &mut Project, from_id: &str, to_ids: &[String]) -> Result<usize> {
    let src = project
        .clips
        .iter()
        .find(|c| c.id == from_id)
        .cloned()
        .ok_or_else(|| CutError::NotFound(from_id.to_string()))?;
    let mut updated = 0;
    for c in &mut project.clips {
        if to_ids.iter().any(|id| id == &c.id) && c.id != from_id {
            c.transform = src.transform.clone();
            c.grade = src.grade.clone();
            c.speed = src.speed;
            for k in ["anim", "fadeInS", "fadeOutS", "transition"] {
                if let Some(v) = src.extra.get(k) {
                    c.extra.insert(k.to_string(), v.clone());
                }
            }
            updated += 1;
        }
    }
    Ok(updated)
}

/// Packages `clip_ids` into a nested sequence in `opn` and replaces them on the active sequence with a nest clip.
pub fn nest_sequence(
    opn: &mut OpnFile,
    name: &str,
    clip_ids: &[String],
) -> Result<(SequenceEntry, String)> {
    let open_id = opn.open.clone();
    let seq_idx = opn
        .sequences
        .iter()
        .position(|s| s.id == open_id)
        .ok_or_else(|| CutError::NotFound(open_id.clone()))?;
    let active_proj = &mut opn.sequences[seq_idx].project;

    let mut nested_clips = Vec::new();
    let mut keep_clips = Vec::new();
    for c in active_proj.clips.drain(..) {
        if clip_ids.iter().any(|id| id == &c.id) {
            nested_clips.push(c);
        } else {
            keep_clips.push(c);
        }
    }
    if nested_clips.is_empty() {
        active_proj.clips = keep_clips;
        return Err(CutError::NotFound("No matching clips to nest".into()));
    }
    let min_at = nested_clips
        .iter()
        .map(|c| c.at_s)
        .fold(f64::INFINITY, f64::min);
    let mut max_end = min_at;
    for c in &mut nested_clips {
        let dur = (c.out_s - c.in_s) / c.speed.unwrap_or(1.0).max(0.05);
        max_end = max_end.max(c.at_s + dur);
        c.at_s = (c.at_s - min_at).max(0.0);
    }
    let dur = (max_end - min_at).max(0.1);

    let nest_seq_id = format!("nest_{}", &Uuid::new_v4().simple().to_string()[..8]);
    let mut child_proj = create_project(name);
    child_proj.format = active_proj.format.clone();
    child_proj.sources = active_proj.sources.clone();
    child_proj.clips = nested_clips;

    let nest_clip_id = format!("clip_{}", &Uuid::new_v4().simple().to_string()[..8]);
    keep_clips.push(Clip {
        id: nest_clip_id.clone(),
        track: "V1".into(),
        asset: format!("nest://{nest_seq_id}"),
        at_s: min_at,
        in_s: 0.0,
        out_s: dur,
        label: Some(name.to_string()),
        off: None,
        muted: None,
        gain_db: None,
        speed: Some(1.0),
        transform: None,
        image: None,
        grade: None,
        title_out: None,
        reversed: None,
        extra: {
            let mut m = Map::new();
            m.insert("nestSequenceId".into(), json!(nest_seq_id));
            m
        },
    });
    active_proj.clips = keep_clips;

    let used_colors: Vec<String> = opn.sequences.iter().map(|s| s.color.clone()).collect();
    let entry = SequenceEntry {
        id: nest_seq_id,
        name: name.to_string(),
        color: next_color(&used_colors),
        project: child_proj,
    };
    opn.sequences.push(entry.clone());
    Ok((entry, nest_clip_id))
}

/// Alias for `nest_sequence` creating a reusable compound clip.
pub fn make_compound(
    opn: &mut OpnFile,
    name: &str,
    clip_ids: &[String],
) -> Result<(SequenceEntry, String)> {
    nest_sequence(opn, name, clip_ids)
}

/// Returns all source or clip asset paths referenced in `project` that no longer exist on disk.
pub fn find_missing_media(project: &Project) -> Vec<String> {
    let mut missing = Vec::new();
    for s in &project.sources {
        if !s.path.starts_with("nest://") && !Path::new(&s.path).exists() && !missing.contains(&s.path) {
            missing.push(s.path.clone());
        }
    }
    for c in &project.clips {
        if !c.asset.starts_with("nest://") && !Path::new(&c.asset).exists() && !missing.contains(&c.asset) {
            missing.push(c.asset.clone());
        }
    }
    missing
}

// --- Sequence operations on OpnFile ---

pub fn new_sequence(opn: &mut OpnFile, name: &str) -> SequenceEntry {
    let used: Vec<String> = opn.sequences.iter().map(|s| s.color.clone()).collect();
    let seq = SequenceEntry {
        id: format!("seq_{}", &Uuid::new_v4().simple().to_string()[..8]),
        name: name.to_string(),
        color: next_color(&used),
        project: create_project(name),
    };
    opn.open = seq.id.clone();
    opn.sequences.push(seq.clone());
    seq
}

pub fn open_sequence(opn: &mut OpnFile, id: &str) -> Result<()> {
    if !opn.sequences.iter().any(|s| s.id == id) {
        return Err(CutError::NotFound(id.to_string()));
    }
    opn.open = id.to_string();
    Ok(())
}

pub fn rename_sequence(opn: &mut OpnFile, id: &str, name: &str) -> Result<()> {
    let seq = opn
        .sequences
        .iter_mut()
        .find(|s| s.id == id)
        .ok_or_else(|| CutError::NotFound(id.to_string()))?;
    seq.name = name.to_string();
    seq.project.name = name.to_string();
    Ok(())
}

pub fn color_sequence(opn: &mut OpnFile, id: &str, color: &str) -> Result<()> {
    let seq = opn
        .sequences
        .iter_mut()
        .find(|s| s.id == id)
        .ok_or_else(|| CutError::NotFound(id.to_string()))?;
    seq.color = color.to_string();
    Ok(())
}

pub fn delete_sequence(opn: &mut OpnFile, id: &str) -> Result<()> {
    if id == MAIN_SEQUENCE || opn.sequences.len() <= 1 {
        return Err(CutError::Invalid("Cannot delete the main/last sequence".into()));
    }
    let before = opn.sequences.len();
    opn.sequences.retain(|s| s.id != id);
    if opn.sequences.len() == before {
        return Err(CutError::NotFound(id.to_string()));
    }
    if opn.open == id {
        opn.open = opn.sequences[0].id.clone();
    }
    Ok(())
}

// --- Extended Parity Clip & Piece Operations ---

pub fn remove_clips(project: &mut Project, ids: &[String]) -> usize {
    let before = project.clips.len();
    project.clips.retain(|c| !ids.iter().any(|id| id == &c.id));
    before - project.clips.len()
}

pub fn set_clips_off(project: &mut Project, ids: &[String], off: bool) -> usize {
    let mut n = 0usize;
    for c in &mut project.clips {
        if ids.is_empty() || ids.iter().any(|id| id == &c.id) {
            c.off = Some(off);
            n += 1;
        }
    }
    n
}

pub fn set_clip_label(project: &mut Project, id: &str, label: Option<String>) -> Result<()> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| CutError::NotFound(id.to_string()))?;
    c.label = label;
    Ok(())
}

pub fn rename_clip(project: &mut Project, id: &str, name: String) -> Result<()> {
    set_clip_label(project, id, Some(name))
}

pub fn set_clip_fit(project: &mut Project, id: &str, fit: &str) -> Result<()> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| CutError::NotFound(id.to_string()))?;
    c.extra.insert("fit".into(), json!(fit));
    Ok(())
}

pub fn set_clips_flip(
    project: &mut Project,
    ids: &[String],
    flip_x: Option<bool>,
    flip_y: Option<bool>,
) -> usize {
    let mut n = 0usize;
    for c in &mut project.clips {
        if ids.iter().any(|id| id == &c.id) {
            let mut tr = c.transform.clone().unwrap_or_default();
            if let Some(fx) = flip_x {
                tr.flip_x = Some(fx);
            }
            if let Some(fy) = flip_y {
                tr.flip_y = Some(fy);
            }
            c.transform = Some(tr);
            n += 1;
        }
    }
    n
}

pub fn replace_clip_asset(project: &mut Project, id: &str, new_path: String) -> Result<()> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| CutError::NotFound(id.to_string()))?;
    c.asset = new_path;
    Ok(())
}

pub fn set_clip_lane(project: &mut Project, id: &str, track: String) -> Result<()> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| CutError::NotFound(id.to_string()))?;
    c.track = track;
    Ok(())
}

pub fn set_clip_layout(project: &mut Project, id: &str, layout: Value) -> Result<()> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| CutError::NotFound(id.to_string()))?;
    c.extra.insert("layout".into(), layout);
    Ok(())
}

pub fn set_clip_person_over(project: &mut Project, id: &str, enabled: bool) -> Result<()> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| CutError::NotFound(id.to_string()))?;
    c.extra.insert("personOver".into(), json!(enabled));
    Ok(())
}

pub fn set_clip_keyframes(project: &mut Project, id: &str, keys: Value) -> Result<()> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| CutError::NotFound(id.to_string()))?;
    c.extra.insert("keyframes".into(), keys);
    Ok(())
}

pub fn set_clip_slow_motion(project: &mut Project, id: &str, speed: f64) -> Result<()> {
    let clamped = speed.clamp(0.1, 4.0);
    set_clip_speed(project, id, clamped)?;
    if let Some(c) = project.clips.iter_mut().find(|c| c.id == id) {
        c.extra.insert("slowMotion".into(), json!(clamped < 1.0));
    }
    Ok(())
}

pub fn set_jump_zoom(project: &mut Project, id: &str, scale: f64, x: f64, y: f64) -> Result<()> {
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| CutError::NotFound(id.to_string()))?;
    let mut tr = c.transform.clone().unwrap_or_default();
    tr.scale = scale.clamp(1.0, 4.0);
    tr.x = x;
    tr.y = y;
    c.transform = Some(tr);
    c.extra.insert("jumpZoom".into(), json!(true));
    Ok(())
}

pub fn add_adjustment_layer(project: &mut Project, at_s: f64, dur_s: f64) -> Clip {
    let c = Clip {
        id: format!("adj_{}", &Uuid::new_v4().simple().to_string()[..8]),
        track: "V3".into(),
        asset: "adjustment://grade".into(),
        at_s: at_s.max(0.0),
        in_s: 0.0,
        out_s: dur_s.max(0.2),
        label: Some("Ayar Katmanı".into()),
        off: None,
        muted: None,
        gain_db: None,
        speed: Some(1.0),
        transform: None,
        image: None,
        grade: None,
        title_out: None,
        reversed: None,
        extra: {
            let mut m = Map::new();
            m.insert("kind".into(), json!("adjustment"));
            m
        },
    };
    project.clips.push(c.clone());
    c
}

pub fn put_title_clip(
    project: &mut Project,
    at_s: f64,
    dur_s: f64,
    text: &str,
    asset_path: Option<String>,
) -> Clip {
    let mut extra = Map::new();
    extra.insert("kind".into(), json!("title"));
    extra.insert("text".into(), json!(text));
    extra.insert("anim".into(), json!("slide-up"));
    extra.insert("fadeInS".into(), json!(0.5));
    extra.insert("fadeOutS".into(), json!(0.5));
    let c = Clip {
        id: format!("title_{}", &Uuid::new_v4().simple().to_string()[..8]),
        track: "V2".into(),
        asset: asset_path.unwrap_or_else(|| format!("title://{text}")),
        at_s: at_s.max(0.0),
        in_s: 0.0,
        out_s: dur_s.max(0.5),
        label: Some(text.to_string()),
        off: None,
        muted: None,
        gain_db: None,
        speed: Some(1.0),
        transform: None,
        image: None,
        grade: None,
        title_out: None,
        reversed: None,
        extra,
    };
    project.clips.push(c.clone());
    c
}

pub fn put_graphic_clip(project: &mut Project, at_s: f64, dur_s: f64, asset_path: String) -> Clip {
    let mut extra = Map::new();
    extra.insert("kind".into(), json!("graphic"));
    extra.insert("anim".into(), json!("zoom-in"));
    let c = Clip {
        id: format!("gfx_{}", &Uuid::new_v4().simple().to_string()[..8]),
        track: "V2".into(),
        asset: asset_path,
        at_s: at_s.max(0.0),
        in_s: 0.0,
        out_s: dur_s.max(0.5),
        label: Some("Grafik".into()),
        off: None,
        muted: None,
        gain_db: None,
        speed: Some(1.0),
        transform: None,
        image: None,
        grade: None,
        title_out: None,
        reversed: None,
        extra,
    };
    project.clips.push(c.clone());
    c
}

pub fn break_apart_clip(opn: &mut OpnFile, nest_clip_id: &str) -> Result<usize> {
    let open_id = opn.open.clone();
    let active_idx = opn
        .sequences
        .iter()
        .position(|s| s.id == open_id)
        .ok_or_else(|| CutError::NotFound(open_id.clone()))?;
    let (nest_seq_id, base_at) = {
        let clip = opn.sequences[active_idx]
            .project
            .clips
            .iter()
            .find(|c| c.id == nest_clip_id)
            .ok_or_else(|| CutError::NotFound(nest_clip_id.to_string()))?;
        let sid = clip
            .extra
            .get("nestSequenceId")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| CutError::Invalid("Clip is not a nested sequence".into()))?;
        (sid, clip.at_s)
    };
    let child_clips = opn
        .sequences
        .iter()
        .find(|s| s.id == nest_seq_id)
        .ok_or_else(|| CutError::NotFound(nest_seq_id.clone()))?
        .project
        .clips
        .clone();
    let count = child_clips.len();
    let active = &mut opn.sequences[active_idx].project;
    active.clips.retain(|c| c.id != nest_clip_id);
    for mut c in child_clips {
        c.at_s += base_at;
        active.clips.push(c);
    }
    Ok(count)
}

pub fn fit_to_end(project: &mut Project, id: &str) -> Result<f64> {
    let (_, total_dur) = compute_pieces_and_duration(project);
    let c = project
        .clips
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| CutError::NotFound(id.to_string()))?;
    let spd = c.speed.unwrap_or(1.0).max(0.05);
    let target = (total_dur - c.at_s).max(0.5);
    c.out_s = c.in_s + target * spd;
    Ok(c.out_s)
}

pub fn set_main_transform(project: &mut Project, tr: Transform) {
    project.main_transform = Some(tr);
}

pub fn remove_cut_ranges(project: &mut Project, source_id: &str, ranges: Vec<(f64, f64)>) {
    for (start_s, end_s) in ranges {
        if end_s > start_s {
            project.edl.removals.push(Removal {
                source_id: source_id.to_string(),
                start_s,
                end_s,
                extra: Map::new(),
            });
        }
    }
}

pub fn restore_recording(project: &mut Project, source_id: Option<&str>) -> usize {
    let before = project.edl.removals.len();
    if let Some(sid) = source_id {
        project.edl.removals.retain(|r| r.source_id != sid);
    } else {
        project.edl.removals.clear();
    }
    before - project.edl.removals.len()
}

pub fn close_gap_at(project: &mut Project, track: &str, at_s: f64) -> usize {
    let mut idx_list: Vec<usize> = project
        .clips
        .iter()
        .enumerate()
        .filter(|(_, c)| c.track == track)
        .map(|(i, _)| i)
        .collect();
    idx_list.sort_by(|&a, &b| project.clips[a].at_s.total_cmp(&project.clips[b].at_s));

    let mut prev_end = 0.0f64;
    let mut shifted = 0usize;
    let mut delta = 0.0f64;
    for idx in idx_list {
        let dur = (project.clips[idx].out_s - project.clips[idx].in_s)
            / project.clips[idx].speed.unwrap_or(1.0).max(0.05);
        if delta == 0.0 && project.clips[idx].at_s > prev_end + 1e-4 && prev_end <= at_s + 1e-4 && project.clips[idx].at_s >= at_s - 1e-4 {
            delta = project.clips[idx].at_s - prev_end;
        }
        if delta > 0.0 {
            project.clips[idx].at_s = (project.clips[idx].at_s - delta).max(0.0);
            shifted += 1;
        }
        prev_end = project.clips[idx].at_s + dur;
    }
    shifted
}

pub fn reset_order(project: &mut Project) {
    let (pieces, _) = compute_pieces_and_duration(project);
    let mut cursor = 0.0f64;
    for pc in pieces {
        cursor += (pc.end_s - pc.start_s).max(0.0);
    }
    let _ = cursor;
    close_all_gaps(project, None);
}

pub fn set_piece_gain(project: &mut Project, source_id: &str, gain_db: f64) -> usize {
    let mut n = 0usize;
    for c in &mut project.clips {
        if c.id == source_id || c.asset.contains(source_id) {
            c.gain_db = Some(gain_db.clamp(-60.0, 24.0));
            n += 1;
        }
    }
    n
}

pub fn set_piece_speed(project: &mut Project, source_id: &str, speed: f64) -> usize {
    let s = speed.clamp(0.1, 8.0);
    let mut n = 0usize;
    for c in &mut project.clips {
        if c.id == source_id || c.asset.contains(source_id) {
            c.speed = Some(s);
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use openframe_project::new_opn_file;

    #[test]
    fn razor_and_close_gaps_and_sequences() {
        let mut p = create_project("Test");
        p.clips.push(Clip {
            id: "c1".into(),
            track: "V2".into(),
            asset: "/tmp/a.mp4".into(),
            at_s: 2.0,
            in_s: 0.0,
            out_s: 6.0,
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

        let ids = razor(&mut p, Some("c1"), 4.0).unwrap();
        assert_eq!(ids.len(), 2);
        assert_eq!(p.clips.len(), 2);
        assert!((p.clips[0].out_s - 2.0).abs() < 1e-6);
        assert!((p.clips[1].at_s - 4.0).abs() < 1e-6);

        let moved = close_all_gaps(&mut p, Some("V2"));
        assert_eq!(moved, 2);
        assert!((p.clips[0].at_s - 0.0).abs() < 1e-6);
        assert!((p.clips[1].at_s - 2.0).abs() < 1e-6);

        let mut opn = new_opn_file("Test", "en");
        let s2 = new_sequence(&mut opn, "Reel");
        assert_eq!(opn.open, s2.id);
        rename_sequence(&mut opn, &s2.id, "Reel v2").unwrap();
        assert_eq!(opn.sequences[1].name, "Reel v2");
        delete_sequence(&mut opn, &s2.id).unwrap();
        assert_eq!(opn.open, MAIN_SEQUENCE);
    }

    #[test]
    fn set_clip_fades_updates_extra_fields() {
        let mut p = create_project("Fades");
        p.clips.push(Clip {
            id: "ov1".into(),
            track: "V2".into(),
            asset: "/tmp/t.png".into(),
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
        set_clip_fades(&mut p, "ov1", Some(0.65), Some(0.5), Some("slide-left")).unwrap();
        assert_eq!(p.clips[0].extra["fadeInS"], json!(0.65));
        assert_eq!(p.clips[0].extra["fadeOutS"], json!(0.5));
        assert_eq!(p.clips[0].extra["anim"], json!("slide-left"));
        assert!(set_clip_fades(&mut p, "ov1", None, None, Some("bogus")).is_err());
    }

    #[test]
    fn extended_cut_ops_ripple_slip_stretch_freeze_crossfade_nest() {
        let mut opn = new_opn_file("Extended", "tr");
        let p = &mut opn.sequences[0].project;
        for (id, at, o) in [("a", 0.0, 3.0), ("b", 3.0, 3.0), ("c", 6.0, 2.0)] {
            p.clips.push(Clip {
                id: id.into(),
                track: "V1".into(),
                asset: "/tmp/nonexistent_media.mp4".into(),
                at_s: at,
                in_s: 0.0,
                out_s: o,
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
        }
        assert_eq!(find_missing_media(p).len(), 1);
        slip_clip(p, "a", 1.0).unwrap();
        assert!((p.clips[0].in_s - 1.0).abs() < 1e-6);
        assert!((p.clips[0].out_s - 4.0).abs() < 1e-6);

        let spd = stretch_clip(p, "b", 6.0).unwrap();
        assert!((spd - 0.5).abs() < 1e-6);

        crossfade(p, "a", "b", 0.5).unwrap();
        assert!((p.clips[1].at_s - 2.5).abs() < 1e-6);

        let frozen_id = freeze_frame(p, "a", 1.5, 1.2).unwrap();
        assert!(p.clips.iter().any(|c| c.id == frozen_id));

        ripple_delete(p, "b").unwrap();
        let (nest_seq, nest_clip) = nest_sequence(&mut opn, "Intro Nest", &["a".into()]).unwrap();
        assert!(!nest_seq.project.clips.is_empty());
        assert!(opn.sequences[0].project.clips.iter().any(|c| c.id == nest_clip));
    }
}
