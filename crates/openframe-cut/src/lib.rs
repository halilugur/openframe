pub mod audio_dsp;
pub mod captions;
pub mod export;
pub mod grade;
pub mod multicam;
pub mod ops;
pub mod vision;

pub use audio_dsp::{
    cross_correlate_delay, estimate_audio_delay_s, get_ducking, get_track_fx, set_ducking,
    set_track_fx, track_fx_to_ffmpeg_filters, DuckingConfig, TrackFx,
};
pub use captions::{
    compose_captions, edit_caption, export_srt, export_vtt, import_srt,
    render_caption_overlay_png, CaptionCue, CaptionWord,
};
pub use export::{
    build_multi_source_args, export_cover_frame, export_gif, plan_export, run_project_export,
    ExportPlan, ExportRequest,
};
pub use grade::{
    generate_cinema_lut_cube, grade_to_ffmpeg_filters, parse_cube_lut, resolve_clip_grade,
    set_clip_grade, set_project_lut, ColorGrade, CubeLut,
};
pub use multicam::{
    add_angles, add_camera, choose_speaker_switches_from_rms, clear_camera, clear_camera_sections,
    follow_speakers_from_mics, move_camera_change, remove_angle, remove_camera_section, remove_mic,
    set_angle_at, set_angles_on, set_camera_delay, set_camera_framing, set_camera_layout,
    set_camera_section, set_camera_transition, set_mic_angle, set_mic_level, set_multicam_enabled,
    split_camera_section, AngleSwitch, CameraSection,
};
pub use ops::{
    add_adjustment_layer, add_marker, add_media, add_track, break_apart_clip, clear_markers,
    close_all_gaps, close_gap_at, color_sequence, compute_pieces_and_duration, crossfade,
    delete_sequence, find_missing_media, fit_to_end, freeze_frame, link_clips, make_compound,
    move_clip, nest_sequence, new_sequence, open_gap, open_sequence, paste_attributes, paste_clips,
    put_graphic_clip, put_title_clip, razor, remove_clip, remove_clips, remove_cut_ranges,
    remove_media, remove_piece, remove_track, rename_clip, rename_sequence, replace_clip_asset,
    reset_order, restore_recording, reverse_clips, ripple_delete, roll_clip, set_clip_fades,
    set_clip_fit, set_clip_gain, set_clip_keyframes, set_clip_label, set_clip_lane,
    set_clip_layout, set_clip_person_over, set_clip_slow_motion, set_clip_speed,
    set_clip_transform, set_clips_flip, set_clips_muted, set_clips_off, set_guides,
    set_jump_zoom, set_main_transform, set_marker, set_piece_gain, set_piece_speed, set_shape,
    set_track, set_track_gain, set_transition, set_volume, slip_clip, stretch_clip, trim_clip,
    trim_piece, unlink_clip, CutError, Result, TimelinePiece,
};
pub use vision::{
    add_blur_region, ai_auto_grade_clip, auto_detect_screen_zooms, detect_faces_in_image,
    detect_faces_in_video, generate_person_mask, measure_noise_floor_db, remove_blur_region,
    set_clip_stabilize, set_main_stabilize, set_pointer_config, set_screen_zoom,
    update_blur_region, BlurRegion, FaceBox, ScreenZoomEvent, StabilizeConfig,
};
