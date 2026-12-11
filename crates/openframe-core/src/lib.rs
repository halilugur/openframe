pub mod bundle;
pub mod catalogs;
pub mod hyperframes;
pub mod jobs;
pub mod media;
pub mod protocol;
pub mod recorder;
pub mod scheme;
pub mod sounds;
pub mod view;

pub use bundle::BundledTools;
pub use catalogs::{
    caption_looks, load_sounds_view, load_styles_catalog, load_transcribe_engines,
    StyleCatalogItem,
};
pub use hyperframes::{
    build_hyperframe_html, list_recipes, render_caption_stage_html, render_hyperframe_card,
    AnimationDraft, RecipeInfo,
};
pub use jobs::{
    detect_scenes, generate_proxy, parse_showinfo_pts_times, JobEntry, JobQueue, JobStatus,
};
pub use media::{
    detect_hardware_encoder, extract_peaks, extract_thumbnail, probe_media, HardwareEncoderInfo,
    MediaError, ProbeResult,
};
pub use protocol::{
    handle_app_asset_request, handle_caption_request, handle_media_request, mime_type_for_path,
    parse_byte_range, ByteRange, MediaAccess, ProtocolResponse,
};
pub use recorder::{
    check_recorder_permissions, list_avfoundation_devices, open_macos_privacy_settings,
    parse_avfoundation_devices, AvDevice, RecorderManager,
};
pub use scheme::{
    caption_file_allowed, caption_page_path, media_path_of, media_url, safe_join_under, APP_HOST,
    APP_ORIGIN, APP_PAGE, APP_SCHEME, CAPTION_HOST, CAPTION_SCHEME, MEDIA_PATH,
};
pub use sounds::{list_builtin_sounds, search_builtin_sounds, synthesize_sfx, SoundEntry};
pub use view::{ViewChange, ViewSender, VIEW_PROTOCOL};
