use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const MAIN_SEQUENCE: &str = "main";
pub const ADJUSTMENT: &str = "adjustment";
pub const NEST: &str = "nest";

pub const SEQUENCE_COLORS: &[&str] = &[
    "orange", "violet", "blue", "teal", "green", "yellow", "rose", "grey",
];

pub const EXTRA_VIDEO: &[&str] = &["VB2", "VB3", "VB4", "VB5", "VB6", "VB7"];
pub const EXTRA_AUDIO: &[&str] = &["A4", "A5", "A6", "A7", "A8", "A9"];
pub const AUDIO_TRACK_IDS: &[&str] = &["A1", "A2", "A3", "A4", "A5", "A6", "A7", "A8", "A9"];
pub const UNDER_TRACK: &str = "VU";

pub fn next_color(used: &[String]) -> String {
    for c in SEQUENCE_COLORS {
        if !used.iter().any(|u| u == c) {
            return (*c).to_string();
        }
    }
    SEQUENCE_COLORS[used.len() % SEQUENCE_COLORS.len()].to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Format {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
}

impl Default for Format {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 30.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaInfo {
    #[serde(default)]
    pub duration_s: f64,
    #[serde(default)]
    pub has_video: bool,
    #[serde(default)]
    pub has_audio: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fps: Option<f64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for MediaInfo {
    fn default() -> Self {
        Self {
            duration_s: 0.0,
            has_video: false,
            has_audio: false,
            width: None,
            height: None,
            fps: None,
            extra: Map::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LinkedPath {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PointerHighlight {
    pub log: String,
    pub on: bool,
    pub color: String,
    pub opacity: f64,
    pub size: f64,
    pub ring: bool,
    pub ring_color: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub id: String,
    pub path: String,
    #[serde(default)]
    pub media: MediaInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_audio: Option<LinkedPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<LinkedPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angles: Option<Vec<LinkedPath>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mics: Option<Vec<LinkedPath>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_audio: Option<LinkedPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer: Option<PointerHighlight>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Removal {
    pub source_id: String,
    pub start_s: f64,
    pub end_s: f64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Edl {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub sources: Vec<Source>,
    #[serde(default)]
    pub removals: Vec<Removal>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Edl {
    fn default() -> Self {
        Self {
            version: 1,
            sources: Vec::new(),
            removals: Vec::new(),
            extra: Map::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Crop {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
}

impl Default for Crop {
    fn default() -> Self {
        Self {
            left: 0.0,
            right: 0.0,
            top: 0.0,
            bottom: 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Transform {
    pub opacity: f64,
    pub scale: f64,
    pub x: f64,
    pub y: f64,
    pub rotation: f64,
    #[serde(default)]
    pub crop: Crop,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flip_x: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flip_y: Option<bool>,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            opacity: 1.0,
            scale: 1.0,
            x: 0.0,
            y: 0.0,
            rotation: 0.0,
            crop: Crop::default(),
            flip_x: None,
            flip_y: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Clip {
    pub id: String,
    pub track: String,
    pub asset: String,
    #[serde(default)]
    pub at_s: f64,
    #[serde(default)]
    pub in_s: f64,
    #[serde(default)]
    pub out_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gain_db: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<Transform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grade: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_out: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reversed: Option<Value>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MediaItem {
    pub id: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaInfo>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Marker {
    pub id: String,
    pub at_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Guides {
    #[serde(default)]
    pub x: Vec<u32>,
    #[serde(default)]
    pub y: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTracks {
    #[serde(default)]
    pub video: Vec<String>,
    #[serde(default)]
    pub audio: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub names: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct TrackState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solo: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    #[serde(default = "default_version")]
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub format: Format,
    #[serde(default)]
    pub sources: Vec<Source>,
    #[serde(default)]
    pub edl: Edl,
    #[serde(default)]
    pub clips: Vec<Clip>,
    #[serde(default = "default_strictness")]
    pub strictness: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<Vec<MediaItem>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub markers: Option<Vec<Marker>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracks: Option<ProjectTracks>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_state: Option<TrackState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guides: Option<Guides>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_transform: Option<Transform>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn default_version() -> u32 {
    1
}

fn default_strictness() -> f64 {
    0.5
}

pub fn create_project(name: impl Into<String>) -> Project {
    Project {
        version: 1,
        name: name.into(),
        format: Format::default(),
        sources: Vec::new(),
        edl: Edl::default(),
        clips: Vec::new(),
        strictness: 0.5,
        media: None,
        markers: None,
        tracks: None,
        track_state: None,
        guides: None,
        volume: None,
        groups: None,
        main_transform: None,
        extra: Map::new(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SequenceEntry {
    pub id: String,
    pub name: String,
    pub color: String,
    pub project: Project,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OpnFile {
    pub format: String,
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<u32>,
    pub id: String,
    pub content_dir: String,
    pub open: String,
    pub sequences: Vec<SequenceEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bin: Option<Vec<MediaItem>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub find_media_off: Option<bool>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Computes the ordered track list for a project (`tracksOf(p)`).
pub fn tracks_of(project: &Project) -> Vec<String> {
    let mut extra_v: Vec<String> = Vec::new();
    let mut extra_a: Vec<String> = Vec::new();
    if let Some(t) = &project.tracks {
        for v in &t.video {
            if EXTRA_VIDEO.contains(&v.as_str()) && !extra_v.contains(v) {
                extra_v.push(v.clone());
            }
        }
        for a in EXTRA_AUDIO {
            if t.audio.iter().any(|x| x == a) {
                extra_a.push((*a).to_string());
            }
        }
    }
    let mut picture_order = vec!["VB".to_string(), "V2".to_string(), "V3".to_string()];
    picture_order.extend(extra_v);
    picture_order.reverse();

    let mut out = picture_order;
    out.push("V1".to_string());
    out.push(UNDER_TRACK.to_string());
    out.push("A1".to_string());
    out.push("A2".to_string());
    out.push("A3".to_string());
    out.extend(extra_a);
    out
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BrandKit {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intro: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outro: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub font: Option<String>,
    #[serde(default)]
    pub colors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_look: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption_font: Option<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_default: Option<bool>,
}
