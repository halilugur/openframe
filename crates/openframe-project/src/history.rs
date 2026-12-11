use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::schema::Project;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    pub label: String,
    pub at: DateTime<Utc>,
    pub project: Project,
}

#[derive(Debug, Clone)]
pub struct History {
    past: Vec<HistoryEntry>,
    pub present: HistoryEntry,
    future: Vec<HistoryEntry>,
    max_entries: usize,
}

impl History {
    pub fn new(initial: Project, label: impl Into<String>) -> Self {
        Self {
            past: Vec::new(),
            present: HistoryEntry {
                id: Uuid::new_v4().to_string(),
                label: label.into(),
                at: Utc::now(),
                project: initial,
            },
            future: Vec::new(),
            max_entries: 120,
        }
    }

    pub fn push(&mut self, next: Project, label: impl Into<String>) {
        let prev = std::mem::replace(
            &mut self.present,
            HistoryEntry {
                id: Uuid::new_v4().to_string(),
                label: label.into(),
                at: Utc::now(),
                project: next,
            },
        );
        self.past.push(prev);
        if self.past.len() > self.max_entries {
            let overflow = self.past.len() - self.max_entries;
            self.past.drain(0..overflow);
        }
        self.future.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        if self.can_undo() {
            Some(&self.present.label)
        } else {
            None
        }
    }

    pub fn undo(&mut self) -> bool {
        if let Some(prev) = self.past.pop() {
            let curr = std::mem::replace(&mut self.present, prev);
            self.future.push(curr);
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some(next) = self.future.pop() {
            let curr = std::mem::replace(&mut self.present, next);
            self.past.push(curr);
            true
        } else {
            false
        }
    }

    /// Steps view for the timeline/history drawer: `(labels, current_index, ids)`.
    pub fn step_info(&self) -> (Vec<String>, usize, Vec<String>) {
        let mut labels = Vec::with_capacity(self.past.len() + 1 + self.future.len());
        let mut ids = Vec::with_capacity(self.past.len() + 1 + self.future.len());
        for e in &self.past {
            labels.push(e.label.clone());
            ids.push(e.id.clone());
        }
        let now = labels.len();
        labels.push(self.present.label.clone());
        ids.push(self.present.id.clone());
        for e in self.future.iter().rev() {
            labels.push(e.label.clone());
            ids.push(e.id.clone());
        }
        (labels, now, ids)
    }

    pub fn go_to_step(&mut self, index: usize) -> bool {
        let total = self.past.len() + 1 + self.future.len();
        if index >= total {
            return false;
        }
        let now = self.past.len();
        if index < now {
            for _ in 0..(now - index) {
                self.undo();
            }
            true
        } else if index > now {
            for _ in 0..(index - now) {
                self.redo();
            }
            true
        } else {
            false
        }
    }

    pub fn list_versions(&self) -> Vec<VersionInfo> {
        self.past
            .iter()
            .chain(std::iter::once(&self.present))
            .map(|e| VersionInfo {
                id: e.id.clone(),
                label: e.label.clone(),
                at: e.at.to_rfc3339(),
            })
            .collect()
    }

    pub fn restore_version(&mut self, id: &str) -> bool {
        if let Some(pos) = self.past.iter().position(|e| e.id == id) {
            let proj = self.past[pos].project.clone();
            let label = format!("Restore: {}", self.past[pos].label);
            self.push(proj, label);
            true
        } else {
            false
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionInfo {
    pub id: String,
    pub label: String,
    pub at: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::create_project;

    #[test]
    fn undo_redo_and_go_to_step() {
        let mut h = History::new(create_project("v0"), "New");
        let mut p1 = create_project("v1");
        p1.strictness = 0.7;
        h.push(p1, "Edit 1");
        let mut p2 = create_project("v2");
        p2.strictness = 0.9;
        h.push(p2, "Edit 2");

        assert!(h.can_undo());
        assert!(!h.can_redo());
        assert_eq!(h.present.project.name, "v2");

        assert!(h.undo());
        assert_eq!(h.present.project.name, "v1");
        assert!(h.can_redo());

        assert!(h.go_to_step(0));
        assert_eq!(h.present.project.name, "v0");

        assert!(h.go_to_step(2));
        assert_eq!(h.present.project.name, "v2");
    }
}
