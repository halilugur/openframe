use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const VIEW_PROTOCOL: u32 = 2;
const PROJECT_PREFIX: &str = "project.";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ViewChange {
    #[serde(rename = "type")]
    pub kind: String,
    pub protocol: u32,
    pub full: bool,
    pub parts: Map<String, Value>,
    pub gone: Vec<String>,
    pub versions: HashMap<String, u64>,
}

/// Splits a view JSON object into top-level parts and `project.*` parts.
fn parts_of(view: &Value, leave_out: &[&str]) -> Map<String, Value> {
    let mut out = Map::new();
    let Some(obj) = view.as_object() else {
        return out;
    };
    for (k, v) in obj {
        if leave_out.contains(&k.as_str()) {
            continue;
        }
        if k == "project" {
            if let Some(proj_obj) = v.as_object() {
                for (pk, pv) in proj_obj {
                    out.insert(format!("{PROJECT_PREFIX}{pk}"), pv.clone());
                }
            }
        } else {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

/// Stateful incremental view sender for syncing project state updates to the UI.
#[derive(Debug, Default)]
pub struct ViewSender {
    leave_out: Vec<&'static str>,
    last: Option<Map<String, Value>>,
    versions: HashMap<String, u64>,
}

impl ViewSender {
    pub fn new(leave_out: Vec<&'static str>) -> Self {
        Self {
            leave_out,
            last: None,
            versions: HashMap::new(),
        }
    }

    pub fn reset(&mut self) {
        self.last = None;
    }

    pub fn whole(&mut self, view: &Value) -> ViewChange {
        self.reset();
        self.next(view)
    }

    pub fn next(&mut self, view: &Value) -> ViewChange {
        let now = parts_of(view, &self.leave_out);
        let full = self.last.is_none();
        let mut parts = Map::new();
        let mut versions = HashMap::new();

        for (name, value) in &now {
            if let Some(prev) = &self.last {
                if prev.get(name) == Some(value) {
                    continue;
                }
            }
            let next_v = self.versions.get(name).copied().unwrap_or(0) + 1;
            self.versions.insert(name.clone(), next_v);
            parts.insert(name.clone(), value.clone());
            versions.insert(name.clone(), next_v);
        }

        let gone: Vec<String> = if let Some(prev) = &self.last {
            prev.keys()
                .filter(|k| !now.contains_key(*k))
                .cloned()
                .collect()
        } else {
            Vec::new()
        };

        for name in &gone {
            let next_v = self.versions.get(name).copied().unwrap_or(0) + 1;
            self.versions.insert(name.clone(), next_v);
        }

        self.last = Some(now);

        ViewChange {
            kind: "changed".to_string(),
            protocol: VIEW_PROTOCOL,
            full,
            parts,
            gone,
            versions,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn incremental_diff_splits_project_and_tracks_versions() {
        let mut sender = ViewSender::new(vec!["transcribed"]);
        let v1 = json!({
            "canUndo": false,
            "durationS": 10.0,
            "transcribed": { "heavy": true },
            "project": {
                "name": "Demo",
                "clips": [{ "id": "c1" }]
            }
        });
        let c1 = sender.whole(&v1);
        assert!(c1.full);
        assert_eq!(c1.protocol, VIEW_PROTOCOL);
        assert!(!c1.parts.contains_key("transcribed"));
        assert_eq!(c1.parts.get("project.name"), Some(&json!("Demo")));
        assert_eq!(c1.versions.get("project.name"), Some(&1));

        let v2 = json!({
            "canUndo": true,
            "durationS": 10.0,
            "project": {
                "name": "Demo",
                "clips": [{ "id": "c1" }, { "id": "c2" }]
            }
        });
        let c2 = sender.next(&v2);
        assert!(!c2.full);
        assert_eq!(c2.parts.len(), 2);
        assert_eq!(c2.parts.get("canUndo"), Some(&json!(true)));
        assert!(c2.parts.contains_key("project.clips"));
        assert!(!c2.parts.contains_key("project.name"));
        assert_eq!(c2.versions.get("canUndo"), Some(&2));
    }
}
