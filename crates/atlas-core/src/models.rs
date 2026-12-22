use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Games,
    Applications,
    Videos,
    Images,
    Audio,
    Documents,
    Development,
    Archives,
    System,
    Other,
}
impl Category {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Games => "games",
            Self::Applications => "applications",
            Self::Videos => "videos",
            Self::Images => "images",
            Self::Audio => "audio",
            Self::Documents => "documents",
            Self::Development => "development",
            Self::Archives => "archives",
            Self::System => "system",
            Self::Other => "other",
        }
    }
    pub fn from_key(value: &str) -> Self {
        match value {
            "games" => Self::Games,
            "applications" => Self::Applications,
            "videos" => Self::Videos,
            "images" => Self::Images,
            "audio" => Self::Audio,
            "documents" => Self::Documents,
            "development" => Self::Development,
            "archives" => Self::Archives,
            "system" => Self::System,
            _ => Self::Other,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    File,
    Directory,
}
impl EntryKind {
    pub fn as_str(self) -> &'static str {
        if self == Self::File {
            "file"
        } else {
            "directory"
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub parent: Option<String>,
    pub name: String,
    pub kind: EntryKind,
    pub logical_bytes: u64,
    pub allocated_bytes: Option<u64>,
    pub modified_unix: Option<u64>,
    pub category: Category,
    pub classification_reason: String,
    pub file_count: u64,
    pub identity: Option<String>,
    /// A hard-link alias has a visible size but does not add to volume totals.
    pub accounted: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanIssue {
    pub path: String,
    pub kind: String,
    pub message: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScanStatus {
    Running,
    Complete,
    Cancelled,
    Failed,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryTotal {
    pub category: Category,
    pub logical_bytes: u64,
    pub file_count: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanProgress {
    pub scan_id: String,
    pub files_seen: u64,
    pub directories_seen: u64,
    pub logical_bytes: u64,
    pub current_path: String,
    pub status: ScanStatus,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanSummary {
    pub id: String,
    pub volume_id: String,
    pub root: String,
    pub started_unix: u64,
    pub finished_unix: Option<u64>,
    pub status: ScanStatus,
    pub files_seen: u64,
    pub directories_seen: u64,
    pub logical_bytes: u64,
    pub allocated_bytes: Option<u64>,
    pub inaccessible_count: u64,
    pub skipped_links: u64,
    pub categories: Vec<CategoryTotal>,
    pub largest_files: Vec<FileEntry>,
    pub largest_directories: Vec<FileEntry>,
    /// First 100 issues only; the index stores the complete issue log.
    pub errors: Vec<ScanIssue>,
    /// Hash of normalized exclusions and depth limits. None for older stored snapshots.
    #[serde(default)]
    pub scope_signature: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScanOptions {
    pub exclusions: Vec<String>,
    pub max_depth: usize,
    /// Steam library paths verified against an appmanifest by the inventory engine.
    pub verified_game_roots: Vec<String>,
}
impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            exclusions: Vec::new(),
            max_depth: 512,
            verified_game_roots: Vec::new(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchQuery {
    pub text: Option<String>,
    pub parent: Option<String>,
    pub category: Option<Category>,
    pub min_bytes: Option<u64>,
    pub extension: Option<String>,
    pub offset: usize,
    pub limit: usize,
}
impl Default for SearchQuery {
    fn default() -> Self {
        Self {
            text: None,
            parent: None,
            category: None,
            min_bytes: None,
            extension: None,
            offset: 0,
            limit: 100,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueryResult {
    pub entries: Vec<FileEntry>,
    pub total: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryPoint {
    pub scan_id: String,
    pub started_unix: u64,
    pub status: ScanStatus,
    pub logical_bytes: u64,
    pub files_seen: u64,
    pub change_bytes: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffKind {
    Added,
    Removed,
    Grown,
    Shrunk,
    Changed,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffEntry {
    pub path: String,
    pub name: String,
    pub kind: EntryKind,
    pub category: Category,
    pub before_bytes: Option<u64>,
    pub after_bytes: Option<u64>,
    pub change_bytes: i64,
    pub change_kind: DiffKind,
    pub before_file_count: Option<u64>,
    pub after_file_count: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffPage {
    pub before_scan_id: String,
    pub after_scan_id: String,
    pub entries: Vec<DiffEntry>,
    pub total: u64,
    pub added_count: u64,
    pub removed_count: u64,
    pub grown_count: u64,
    pub shrunk_count: u64,
    pub changed_count: u64,
    /// Difference between distinct-file totals, never a sum of overlapping directory rows.
    pub logical_change_bytes: i64,
    pub comparison_limits: Vec<String>,
}
