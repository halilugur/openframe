use std::fs;
use std::path::Path;

use serde_json::{Map, Value};
use uuid::Uuid;

use crate::error::{ProjectError, Result};
use crate::paths::{pack_project_path, unpack_project_path, PROJECT_EXT};
use crate::schema::{
    create_project, LinkedPath, MediaItem, OpnFile, Project, SequenceEntry, Source, ADJUSTMENT,
    MAIN_SEQUENCE, NEST, SEQUENCE_COLORS,
};
use crate::store::write_json_atomic;

pub const OPN_READS: u32 = 1;

pub fn project_base(file: &Path) -> String {
    let name = file
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Project");
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(PROJECT_EXT) {
        return name[..name.len() - PROJECT_EXT.len()].to_string();
    }
    name.to_string()
}

pub fn content_dir_name(base: &str, lang: &str) -> String {
    if lang == "tr" {
        format!("{base} Dosyaları")
    } else {
        format!("{base} Files")
    }
}

pub fn is_valid_project_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn is_valid_content_dir_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.chars().any(|c| c == '/' || c == '\\' || c == '\0')
        && name != "."
        && name != ".."
}

/// Applies `f` to every path inside a `Project`.
pub fn map_project_paths(project: &mut Project, f: &dyn Fn(&str) -> String) {
    let map_source = |s: &mut Source| {
        s.path = f(&s.path);
        if let Some(ext) = &mut s.external_audio {
            ext.path = f(&ext.path);
        }
        if let Some(cam) = &mut s.camera {
            cam.path = f(&cam.path);
        }
        if let Some(angles) = &mut s.angles {
            for a in angles.iter_mut() {
                a.path = f(&a.path);
            }
        }
        if let Some(mics) = &mut s.mics {
            for m in mics.iter_mut() {
                m.path = f(&m.path);
            }
        }
        if let Some(sys) = &mut s.system_audio {
            sys.path = f(&sys.path);
        }
        if let Some(ptr) = &mut s.pointer {
            ptr.log = f(&ptr.log);
        }
    };

    for s in &mut project.sources {
        map_source(s);
    }
    for s in &mut project.edl.sources {
        let map_lp = |lp: &mut LinkedPath| lp.path = f(&lp.path);
        s.path = f(&s.path);
        if let Some(ext) = &mut s.external_audio {
            map_lp(ext);
        }
        if let Some(cam) = &mut s.camera {
            map_lp(cam);
        }
        if let Some(angles) = &mut s.angles {
            for a in angles.iter_mut() {
                map_lp(a);
            }
        }
    }
    for c in &mut project.clips {
        if let Some(Value::Object(grade_obj)) = &mut c.grade {
            if let Some(Value::String(lut)) = grade_obj.get_mut("lut") {
                *lut = f(lut);
            }
        }
        if c.asset != ADJUSTMENT && c.asset != NEST {
            c.asset = f(&c.asset);
            if let Some(img) = &mut c.image {
                *img = f(img);
            }
            if let Some(Value::Object(title_out)) = &mut c.title_out {
                if let Some(Value::String(a)) = title_out.get_mut("asset") {
                    *a = f(a);
                }
            }
            if let Some(Value::Object(rev)) = &mut c.reversed {
                if let Some(Value::String(a)) = rev.get_mut("asset") {
                    *a = f(a);
                }
            }
        }
    }
    if let Some(media) = &mut project.media {
        for m in media.iter_mut() {
            m.path = f(&m.path);
        }
    }
}

pub fn map_bin_paths(bin: &mut [MediaItem], f: &dyn Fn(&str) -> String) {
    for item in bin.iter_mut() {
        item.path = f(&item.path);
    }
}

pub fn new_opn_file(name: &str, lang: &str) -> OpnFile {
    let id = Uuid::new_v4().to_string();
    let seq_project = create_project(name);
    OpnFile {
        format: "opn".to_string(),
        version: 1,
        needs: Some(1),
        id,
        content_dir: content_dir_name(name, lang),
        open: MAIN_SEQUENCE.to_string(),
        sequences: vec![SequenceEntry {
            id: MAIN_SEQUENCE.to_string(),
            name: name.to_string(),
            color: SEQUENCE_COLORS[0].to_string(),
            project: seq_project,
        }],
        bin: Some(Vec::new()),
        find_media_off: None,
        extra: Map::new(),
    }
}

pub fn load_opn(file: &Path, cache_dir: Option<&Path>) -> Result<OpnFile> {
    let text = fs::read_to_string(file)?;
    let mut opn: OpnFile = serde_json::from_str(&text)?;
    if opn.format != "opn" || opn.version != 1 {
        return Err(ProjectError::Validation(format!(
            "Unsupported .opn format/version: {} v{}",
            opn.format, opn.version
        )));
    }
    if let Some(needs) = opn.needs {
        if needs > OPN_READS {
            return Err(ProjectError::Validation(format!(
                "The project file \"{}\" was made by a newer version of Openframe (needs={needs}).",
                file.display()
            )));
        }
    }
    if !is_valid_project_id(&opn.id) {
        return Err(ProjectError::Validation(format!("Invalid project id: {}", opn.id)));
    }
    if !is_valid_content_dir_name(&opn.content_dir) {
        return Err(ProjectError::Validation(format!(
            "Invalid contentDir name: {}",
            opn.content_dir
        )));
    }
    if opn.sequences.is_empty() {
        return Err(ProjectError::Validation("Project file has no sequences".into()));
    }

    let base = file.parent().unwrap_or_else(|| Path::new("."));
    let unpack = |p: &str| unpack_project_path(p, base, cache_dir);
    for seq in &mut opn.sequences {
        map_project_paths(&mut seq.project, &unpack);
    }
    if let Some(bin) = &mut opn.bin {
        map_bin_paths(bin, &unpack);
    }
    Ok(opn)
}

pub fn save_opn(file: &Path, opn: &OpnFile, cache_dir: Option<&Path>) -> Result<()> {
    let mut packed = opn.clone();
    if !is_valid_project_id(&packed.id) {
        return Err(ProjectError::Validation(format!("Invalid project id: {}", packed.id)));
    }
    if !is_valid_content_dir_name(&packed.content_dir) {
        return Err(ProjectError::Validation(format!(
            "Invalid contentDir name: {}",
            packed.content_dir
        )));
    }
    let base = file.parent().unwrap_or_else(|| Path::new("."));
    let pack = |p: &str| pack_project_path(p, base, cache_dir);
    for seq in &mut packed.sequences {
        map_project_paths(&mut seq.project, &pack);
    }
    if let Some(bin) = &mut packed.bin {
        map_bin_paths(bin, &pack);
    }
    write_json_atomic(file, &packed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{MediaInfo, Source};

    #[test]
    fn roundtrips_opn_file_with_relative_and_cache_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let proj_dir = tmp.path().join("MyVideo");
        fs::create_dir_all(&proj_dir).unwrap();
        let opn_path = proj_dir.join("Demo.opn");
        let cache_dir = tmp.path().join("appdata/projects/123/cache");

        let mut opn = new_opn_file("Demo", "en");
        let clip_file = proj_dir.join("raw/a.mp4").to_string_lossy().into_owned();
        let proxy_file = cache_dir.join("proxies/a_proxy.mp4").to_string_lossy().into_owned();

        opn.sequences[0].project.sources.push(Source {
            id: "s1".into(),
            path: clip_file.clone(),
            media: MediaInfo {
                duration_s: 12.5,
                has_video: true,
                has_audio: true,
                width: Some(1920),
                height: Some(1080),
                fps: Some(30.0),
                extra: Map::new(),
            },
            external_audio: Some(LinkedPath {
                path: proxy_file.clone(),
                missing: None,
                extra: Map::new(),
            }),
            camera: None,
            angles: None,
            mics: None,
            system_audio: None,
            pointer: None,
            extra: Map::new(),
        });

        save_opn(&opn_path, &opn, Some(&cache_dir)).unwrap();

        // Check raw JSON on disk uses relative & opn-cache: paths
        let raw = fs::read_to_string(&opn_path).unwrap();
        assert!(raw.contains("raw/a.mp4"));
        assert!(raw.contains("opn-cache:proxies/a_proxy.mp4"));
        assert!(raw.contains("\"format\": \"opn\""));

        // Load back and verify paths restored
        let loaded = load_opn(&opn_path, Some(&cache_dir)).unwrap();
        assert_eq!(loaded.sequences[0].project.sources[0].path, clip_file);
        assert_eq!(
            loaded.sequences[0].project.sources[0]
                .external_audio
                .as_ref()
                .unwrap()
                .path,
            proxy_file
        );
    }
}
