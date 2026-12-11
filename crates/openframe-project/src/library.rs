use std::fs;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{ProjectError, Result};
use crate::store::{read_json_optional, write_json_atomic};

const MAX_LIBRARY_ITEMS: usize = 200;
pub const FONT_TYPES: &[&str] = &["ttf", "otf", "woff", "woff2"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LibraryEntry<T> {
    pub id: String,
    pub name: String,
    pub value: T,
}

pub struct UserLibrary<T> {
    file: PathBuf,
    _marker: std::marker::PhantomData<T>,
}

impl<T> UserLibrary<T>
where
    T: Serialize + DeserializeOwned + Clone,
{
    pub fn new(file: PathBuf) -> Self {
        Self {
            file,
            _marker: std::marker::PhantomData,
        }
    }

    pub fn list(&self) -> Vec<LibraryEntry<T>> {
        read_json_optional::<Vec<LibraryEntry<T>>>(&self.file)
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub fn save(&self, name: &str, value: T) -> Result<LibraryEntry<T>> {
        let mut items = self.list();
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(ProjectError::Validation("Name cannot be empty".into()));
        }
        if items.iter().any(|x| x.name.eq_ignore_ascii_case(trimmed)) {
            return Err(ProjectError::NameTaken(trimmed.to_string()));
        }
        if items.len() >= MAX_LIBRARY_ITEMS {
            return Err(ProjectError::LibraryFull(MAX_LIBRARY_ITEMS));
        }
        let entry = LibraryEntry {
            id: Uuid::new_v4().to_string(),
            name: trimmed.to_string(),
            value,
        };
        items.push(entry.clone());
        write_json_atomic(&self.file, &items)?;
        Ok(entry)
    }

    pub fn rename(&self, id: &str, new_name: &str) -> Result<LibraryEntry<T>> {
        let mut items = self.list();
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(ProjectError::Validation("Name cannot be empty".into()));
        }
        if items
            .iter()
            .any(|x| x.id != id && x.name.eq_ignore_ascii_case(trimmed))
        {
            return Err(ProjectError::NameTaken(trimmed.to_string()));
        }
        let idx = items
            .iter()
            .position(|x| x.id == id)
            .ok_or_else(|| ProjectError::NotFound(id.to_string()))?;
        items[idx].name = trimmed.to_string();
        let updated = items[idx].clone();
        write_json_atomic(&self.file, &items)?;
        Ok(updated)
    }

    pub fn remove(&self, id: &str) -> Result<bool> {
        let mut items = self.list();
        let before = items.len();
        items.retain(|x| x.id != id);
        if items.len() != before {
            write_json_atomic(&self.file, &items)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UserFontInfo {
    pub id: String,
    pub family: String,
    pub file: String,
}

pub fn list_user_fonts(fonts_dir: &Path) -> Vec<UserFontInfo> {
    let Ok(entries) = fs::read_dir(fonts_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if !FONT_TYPES.contains(&ext.as_str()) {
            continue;
        }
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let family = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&file_name)
            .to_string();
        out.push(UserFontInfo {
            id: file_name.clone(),
            family,
            file: path.to_string_lossy().into_owned(),
        });
    }
    out.sort_by(|a, b| a.family.cmp(&b.family));
    out
}

pub fn add_user_font(fonts_dir: &Path, src: &Path) -> Result<UserFontInfo> {
    let ext = src
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if !FONT_TYPES.contains(&ext.as_str()) {
        return Err(ProjectError::FontRefused(format!(
            "Unsupported font type: .{ext}"
        )));
    }
    let file_name = src
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| ProjectError::FontRefused("Invalid font filename".into()))?;
    fs::create_dir_all(fonts_dir)?;
    let dest = fonts_dir.join(file_name);
    fs::copy(src, &dest)?;
    let family = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name)
        .to_string();
    Ok(UserFontInfo {
        id: file_name.to_string(),
        family,
        file: dest.to_string_lossy().into_owned(),
    })
}

pub fn remove_user_font(fonts_dir: &Path, id: &str) -> Result<bool> {
    if id.contains('/') || id.contains('\\') || id == "." || id == ".." {
        return Err(ProjectError::FontRefused("Invalid font id".into()));
    }
    let target = fonts_dir.join(id);
    if target.is_file() {
        fs::remove_file(target)?;
        Ok(true)
    } else {
        Ok(false)
    }
}
