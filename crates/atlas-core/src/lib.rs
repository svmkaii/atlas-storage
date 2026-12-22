//! Local storage operations. Analysis is read-only; recovery requires a fresh review.
pub mod applications;
pub mod cleaning;
pub mod duplicates;
pub mod games;
pub mod hardware;
pub mod index;
pub mod models;
pub mod platform;
pub mod recovery;
pub mod reports;
pub mod scanner;
#[cfg(windows)]
pub mod windows;

#[derive(Debug, thiserror::Error)]
pub enum AtlasError {
    #[error("{0}")]
    Invalid(String),
    #[error("Opération annulée")]
    Cancelled,
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Sql(#[from] rusqlite::Error),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
}
pub type Result<T> = std::result::Result<T, AtlasError>;

pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
