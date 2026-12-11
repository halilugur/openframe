use std::path::Path;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::opn::project_base;
use crate::store::{read_json_optional, write_json_atomic};

const MAX_RECENT: usize = 20;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RecentEntry {
    pub file: String,
    pub name: String,
    pub opened_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RecentProjectView {
    pub file: String,
    pub name: String,
    pub opened_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
}

pub fn load_recent(store_file: &Path) -> Vec<RecentEntry> {
    let entries: Vec<RecentEntry> = read_json_optional(store_file).ok().flatten().unwrap_or_default();
    entries
        .into_iter()
        .filter(|e| Path::new(&e.file).exists())
        .collect()
}

pub fn record_recent(store_file: &Path, project_file: &Path) -> Result<Vec<RecentEntry>> {
    let target = project_file.to_string_lossy().into_owned();
    let name = project_base(project_file);
    let mut entries = load_recent(store_file);
    entries.retain(|e| e.file != target);
    entries.insert(
        0,
        RecentEntry {
            file: target,
            name,
            opened_at: Utc::now().to_rfc3339(),
        },
    );
    entries.truncate(MAX_RECENT);
    write_json_atomic(store_file, &entries)?;
    Ok(entries)
}

pub fn forget_recent(store_file: &Path, project_file: &str) -> Result<Vec<RecentEntry>> {
    let mut entries = load_recent(store_file);
    entries.retain(|e| e.file != project_file);
    write_json_atomic(store_file, &entries)?;
    Ok(entries)
}
