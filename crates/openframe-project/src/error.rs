use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProjectError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Invalid project or setting value: {0}")]
    Validation(String),

    #[error("Network/UNC share paths are not permitted: {0}")]
    SharePathRejected(String),

    #[error("Library entry limit reached ({0})")]
    LibraryFull(usize),

    #[error("Duplicate entry name: {0}")]
    NameTaken(String),

    #[error("Font refused: {0}")]
    FontRefused(String),

    #[error("Item not found: {0}")]
    NotFound(String),
}

pub type Result<T> = std::result::Result<T, ProjectError>;
