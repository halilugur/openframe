pub mod error;
pub mod history;
pub mod opn;
pub mod library;
pub mod paths;
pub mod recent;
pub mod schema;
pub mod settings;
pub mod store;

pub use error::{ProjectError, Result};
pub use history::{History, HistoryEntry, VersionInfo};
pub use opn::{
    content_dir_name, load_opn, map_project_paths, new_opn_file, project_base, save_opn, OPN_READS,
};
pub use library::{
    add_user_font, list_user_fonts, remove_user_font, LibraryEntry, UserFontInfo, UserLibrary,
    FONT_TYPES,
};
pub use paths::{
    absolute_under, cache_rest, foreign_absolute, is_cache_path, is_share_path, pack_project_path,
    relative_to, unpack_project_path, CACHE_MARK, PROJECT_EXT,
};
pub use recent::{forget_recent, load_recent, record_recent, RecentEntry, RecentProjectView};
pub use schema::{
    create_project, next_color, tracks_of, BrandKit, Clip, Crop, Edl, Format, Guides, OpnFile,
    LinkedPath, Marker, MediaInfo, MediaItem, PointerHighlight, Project, ProjectTracks, Removal,
    SequenceEntry, Source, TrackState, Transform, ADJUSTMENT, AUDIO_TRACK_IDS, EXTRA_AUDIO,
    EXTRA_VIDEO, MAIN_SEQUENCE, NEST, SEQUENCE_COLORS, UNDER_TRACK,
};
pub use settings::{load_settings, save_settings, Settings, SettingsPatch, CLOUD_SERVICE_NAMES};
pub use store::{read_json_optional, write_atomic, write_json_atomic};
