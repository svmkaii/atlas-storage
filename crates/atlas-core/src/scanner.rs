//! Streaming directory enumeration with a disk-backed identity set.
//! Does not follow links, reparse points or mounted filesystems outside the root volume.
use crate::{models::*, unix_now, AtlasError, Result};
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File, Metadata, ReadDir},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Instant, UNIX_EPOCH},
};

pub fn is_reparse_point(metadata: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

pub fn physical_identity(path: &Path, metadata: &Metadata) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Some(format!("{}:{}", metadata.dev(), metadata.ino()))
    }
    #[cfg(windows)]
    {
        let _ = metadata;
        win_metadata::identity(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, metadata);
        None
    }
}

pub fn allocated_bytes(path: &Path, metadata: &Metadata) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Some(metadata.blocks().saturating_mul(512))
    }
    #[cfg(windows)]
    {
        let _ = metadata;
        win_metadata::allocated(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, metadata);
        None
    }
}
/// Identity comes from the already-open handle, preventing a separate path lookup race.
pub fn file_physical_identity(file: &File) -> Option<String> {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        win_metadata::identity_handle(file.as_raw_handle())
    }
    #[cfg(not(windows))]
    {
        file.metadata()
            .ok()
            .and_then(|metadata| physical_identity(Path::new(""), &metadata))
    }
}

#[cfg(windows)]
mod win_metadata {
    use std::{ffi::c_void, os::windows::ffi::OsStrExt, path::Path};
    #[repr(C)]
    struct FileIdInfo {
        volume_serial: u64,
        file_id: [u8; 16],
    }
    #[repr(C)]
    struct StandardInfo {
        allocation_size: i64,
        end_of_file: i64,
        links: u32,
        delete_pending: u8,
        directory: u8,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *mut c_void,
            disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn GetFileInformationByHandleEx(
            handle: *mut c_void,
            class: u32,
            info: *mut c_void,
            size: u32,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }
    pub fn identity(path: &Path) -> Option<String> {
        let name = wide(path);
        unsafe {
            let handle = CreateFileW(
                name.as_ptr(),
                0x80,
                7,
                std::ptr::null_mut(),
                3,
                0x02200000,
                std::ptr::null_mut(),
            );
            if handle as isize == -1 {
                return None;
            }
            let identity = identity_handle(handle);
            CloseHandle(handle);
            identity
        }
    }
    pub fn identity_handle(handle: *mut c_void) -> Option<String> {
        unsafe {
            // FILE_ID_128 is required for ReFS; a legacy 64-bit file index is insufficient.
            let mut info: FileIdInfo = std::mem::zeroed();
            if GetFileInformationByHandleEx(
                handle,
                18,
                &mut info as *mut _ as *mut c_void,
                std::mem::size_of::<FileIdInfo>() as u32,
            ) == 0
                || info.file_id == [0; 16]
            {
                None
            } else {
                Some(format!(
                    "{}:{:032x}",
                    info.volume_serial,
                    u128::from_le_bytes(info.file_id)
                ))
            }
        }
    }
    pub fn allocated(path: &Path) -> Option<u64> {
        let name = wide(path);
        unsafe {
            let handle = CreateFileW(
                name.as_ptr(),
                0x80,
                7,
                std::ptr::null_mut(),
                3,
                0x02200000,
                std::ptr::null_mut(),
            );
            if handle as isize == -1 {
                return None;
            }
            let mut info: StandardInfo = std::mem::zeroed();
            let ok = GetFileInformationByHandleEx(
                handle,
                1,
                &mut info as *mut _ as *mut c_void,
                std::mem::size_of::<StandardInfo>() as u32,
            );
            CloseHandle(handle);
            if ok == 0 || info.allocation_size < 0 {
                None
            } else {
                Some(info.allocation_size as u64)
            }
        }
    }
}

pub fn classify(path: &Path, options: &ScanOptions) -> (Category, String) {
    if options
        .verified_game_roots
        .iter()
        .any(|root| path.starts_with(root))
    {
        return (
            Category::Games,
            "Emplacement déclaré par un manifeste de jeu vérifié".into(),
        );
    }
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let category = match extension.as_str() {
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "m4v" | "wmv" => Category::Videos,
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "tiff" | "bmp" | "svg" | "raw" => {
            Category::Images
        }
        "mp3" | "flac" | "wav" | "aac" | "ogg" | "m4a" | "opus" => Category::Audio,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "odt" | "ods"
        | "rtf" => Category::Documents,
        "zip" | "7z" | "rar" | "tar" | "gz" | "bz2" | "xz" | "iso" => Category::Archives,
        "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "c" | "cpp" | "h" | "go" | "java" | "cs"
        | "o" | "obj" => Category::Development,
        _ => Category::Other,
    };
    // Executables are not evidence of an installed application or a game.
    (
        category,
        if category == Category::Other {
            "Aucune attribution fiable disponible".into()
        } else {
            format!("Type de fichier identifié par l'extension .{extension}")
        },
    )
}

struct Frame {
    path: PathBuf,
    metadata: Metadata,
    iterator: ReadDir,
    depth: usize,
    logical_bytes: u64,
    allocated_bytes: u64,
    allocation_known: bool,
    file_count: u64,
}
fn text_path(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| AtlasError::Invalid("Chemin non représentable dans l'index Unicode".into()))
}
fn entry(
    path: &Path,
    metadata: &Metadata,
    kind: EntryKind,
    options: &ScanOptions,
) -> Result<FileEntry> {
    let (category, classification_reason) = classify(path, options);
    Ok(FileEntry {
        path: text_path(path)?,
        parent: path.parent().and_then(Path::to_str).map(str::to_owned),
        name: path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string()),
        kind,
        logical_bytes: if kind == EntryKind::File {
            metadata.len()
        } else {
            0
        },
        allocated_bytes: if kind == EntryKind::File {
            allocated_bytes(path, metadata)
        } else {
            Some(0)
        },
        modified_unix: metadata
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs()),
        category,
        classification_reason,
        file_count: if kind == EntryKind::File { 1 } else { 0 },
        identity: physical_identity(path, metadata),
        accounted: true,
    })
}
fn keep_largest(entries: &mut Vec<FileEntry>, item: &FileEntry) {
    if entries.len() == 50 {
        let last = entries.last().unwrap();
        if item.logical_bytes < last.logical_bytes
            || (item.logical_bytes == last.logical_bytes && item.path >= last.path)
        {
            return;
        }
    }
    entries.push(item.clone());
    entries.sort_unstable_by(|a, b| {
        b.logical_bytes
            .cmp(&a.logical_bytes)
            .then(a.path.cmp(&b.path))
    });
    entries.truncate(50);
}
fn device(identity: &str) -> &str {
    identity.split(':').next().unwrap_or(identity)
}

pub fn scan<E, I, P>(
    volume_id: &str,
    root: &Path,
    options: &ScanOptions,
    cancel: &AtomicBool,
    on_entry: E,
    on_issue: I,
    on_progress: P,
) -> Result<ScanSummary>
where
    E: FnMut(&FileEntry) -> Result<()>,
    I: FnMut(&ScanIssue) -> Result<()>,
    P: FnMut(ScanProgress),
{
    scan_with_id(
        &uuid::Uuid::new_v4().to_string(),
        volume_id,
        root,
        options,
        cancel,
        on_entry,
        on_issue,
        on_progress,
    )
}

// Internal streaming API keeps entry, issue and UI callbacks independent.
#[allow(clippy::too_many_arguments)]
pub(crate) fn scan_with_id<E, I, P>(
    scan_id: &str,
    volume_id: &str,
    root: &Path,
    options: &ScanOptions,
    cancel: &AtomicBool,
    mut on_entry: E,
    mut on_issue: I,
    mut on_progress: P,
) -> Result<ScanSummary>
where
    E: FnMut(&FileEntry) -> Result<()>,
    I: FnMut(&ScanIssue) -> Result<()>,
    P: FnMut(ScanProgress),
{
    if !(1..=4096).contains(&options.max_depth) {
        return Err(AtlasError::Invalid(
            "La profondeur doit être comprise entre 1 et 4096".into(),
        ));
    }
    let root_metadata = fs::symlink_metadata(root)?;
    if !root_metadata.is_dir() || is_reparse_point(&root_metadata) {
        return Err(AtlasError::Invalid(
            "L'emplacement doit être un dossier réel, pas un lien".into(),
        ));
    }
    let root = fs::canonicalize(root)?;
    let normalized_options = ScanOptions {
        verified_game_roots: options
            .verified_game_roots
            .iter()
            .filter_map(|p| fs::canonicalize(p).ok())
            .filter_map(|p| p.to_str().map(str::to_owned))
            .collect(),
        ..options.clone()
    };
    let options = &normalized_options;
    let root_metadata = fs::symlink_metadata(&root)?;
    let root_device = physical_identity(&root, &root_metadata).map(|id| device(&id).to_owned());
    if root_device.is_none() {
        return Err(AtlasError::Invalid(
            "Impossible d'établir l'identité du volume ; l'analyse ne peut garantir ses limites"
                .into(),
        ));
    }
    let exclusions: Vec<PathBuf> = options
        .exclusions
        .iter()
        .map(PathBuf::from)
        .map(|p| if p.is_absolute() { p } else { root.join(p) })
        .map(|p| fs::canonicalize(&p).unwrap_or(p))
        .collect();
    let mut normalized_exclusions: Vec<String> = exclusions
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    normalized_exclusions.sort();
    normalized_exclusions.dedup();
    let scope_signature = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            options.max_depth,
            normalized_exclusions
        ))?)
    );
    // Empty SQLite filename creates a private, disk-backed database removed on close.
    let identities = Connection::open("")?;
    identities.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA temp_store=FILE; CREATE TABLE identities(id TEXT PRIMARY KEY) WITHOUT ROWID;")?;
    if let Some(root_identity) = physical_identity(&root, &root_metadata) {
        identities.execute(
            "INSERT INTO identities(id) VALUES (?)",
            params![root_identity],
        )?;
    }
    let mut summary = ScanSummary {
        id: scan_id.into(),
        volume_id: volume_id.into(),
        root: text_path(&root)?,
        started_unix: unix_now(),
        finished_unix: None,
        status: ScanStatus::Running,
        files_seen: 0,
        directories_seen: 1,
        logical_bytes: 0,
        allocated_bytes: Some(0),
        inaccessible_count: 0,
        skipped_links: 0,
        categories: Vec::new(),
        largest_files: Vec::new(),
        largest_directories: Vec::new(),
        errors: Vec::new(),
        scope_signature: Some(scope_signature),
    };
    let mut categories: HashMap<Category, (u64, u64)> = HashMap::new();
    let mut last_progress = Instant::now();
    let emit = |s: &ScanSummary, path: &Path| ScanProgress {
        scan_id: s.id.clone(),
        files_seen: s.files_seen,
        directories_seen: s.directories_seen,
        logical_bytes: s.logical_bytes,
        current_path: path.display().to_string(),
        status: s.status,
    };
    on_progress(emit(&summary, &root));
    let mut record_issue =
        |s: &mut ScanSummary, path: &Path, kind: &str, message: String| -> Result<()> {
            let issue = ScanIssue {
                path: path.display().to_string(),
                kind: kind.into(),
                message,
            };
            if kind == "link" || kind == "mount" {
                s.skipped_links += 1;
            } else if kind != "excluded" {
                s.inaccessible_count += 1;
            }
            if s.errors.len() < 100 {
                s.errors.push(issue.clone());
            }
            on_issue(&issue)
        };
    let iterator = match fs::read_dir(&root) {
        Ok(iterator) => iterator,
        Err(error) => {
            record_issue(&mut summary, &root, "access", error.to_string())?;
            summary.status = ScanStatus::Failed;
            summary.finished_unix = Some(unix_now());
            on_progress(emit(&summary, &root));
            return Ok(summary);
        }
    };
    let mut stack = vec![Frame {
        path: root.clone(),
        metadata: root_metadata,
        iterator,
        depth: 0,
        logical_bytes: 0,
        allocated_bytes: 0,
        allocation_known: true,
        file_count: 0,
    }];
    while !stack.is_empty() {
        if cancel.load(Ordering::Relaxed) {
            summary.status = ScanStatus::Cancelled;
            break;
        }
        let next = stack.last_mut().unwrap().iterator.next();
        match next {
            Some(Err(error)) => {
                let path = stack.last().unwrap().path.clone();
                record_issue(&mut summary, &path, "access", error.to_string())?;
            }
            Some(Ok(child)) => {
                let path = child.path();
                if exclusions.iter().any(|excluded| path.starts_with(excluded)) {
                    record_issue(
                        &mut summary,
                        &path,
                        "excluded",
                        "Emplacement exclu par les préférences".into(),
                    )?;
                    continue;
                }
                let metadata = match fs::symlink_metadata(&path) {
                    Ok(metadata) => metadata,
                    Err(error) => {
                        record_issue(&mut summary, &path, "access", error.to_string())?;
                        continue;
                    }
                };
                if is_reparse_point(&metadata) || metadata.file_type().is_symlink() {
                    record_issue(
                        &mut summary,
                        &path,
                        "link",
                        "Lien ou point de montage ignoré : sa cible n'est pas parcourue".into(),
                    )?;
                    continue;
                }
                if path.to_str().is_none() {
                    record_issue(
                        &mut summary,
                        &path,
                        "encoding",
                        "Chemin non représentable dans l'index Unicode".into(),
                    )?;
                    continue;
                }
                let identity = physical_identity(&path, &metadata);
                if identity.is_none() {
                    record_issue(&mut summary,&path,"identity","Identité physique indisponible : élément ignoré pour conserver les limites du volume".into())?;
                    continue;
                }
                if let (Some(root_device), Some(identity)) = (&root_device, &identity) {
                    if root_device != device(identity) {
                        record_issue(
                            &mut summary,
                            &path,
                            "mount",
                            "Autre volume ignoré : analysez-le séparément".into(),
                        )?;
                        continue;
                    }
                }
                if metadata.is_dir() {
                    if identities.execute(
                        "INSERT OR IGNORE INTO identities(id) VALUES (?)",
                        params![identity],
                    )? == 0
                    {
                        record_issue(&mut summary,&path,"link","Alias de dossier déjà parcouru ; son contenu n'est pas compté à nouveau".into())?;
                        continue;
                    }
                    let depth = stack.last().unwrap().depth + 1;
                    if depth > options.max_depth {
                        record_issue(
                            &mut summary,
                            &path,
                            "depth",
                            "Limite de profondeur atteinte".into(),
                        )?;
                        continue;
                    }
                    match fs::read_dir(&path) {
                        Ok(iterator) => {
                            summary.directories_seen += 1;
                            stack.push(Frame {
                                path: path.clone(),
                                metadata,
                                iterator,
                                depth,
                                logical_bytes: 0,
                                allocated_bytes: 0,
                                allocation_known: true,
                                file_count: 0,
                            });
                        }
                        Err(error) => {
                            record_issue(&mut summary, &path, "access", error.to_string())?;
                        }
                    }
                } else if metadata.is_file() {
                    let mut item = entry(&path, &metadata, EntryKind::File, options)?;
                    if let Some(identity) = &item.identity {
                        item.accounted = identities.execute(
                            "INSERT OR IGNORE INTO identities(id) VALUES (?)",
                            params![identity],
                        )? == 1;
                    } else {
                        record_issue(&mut summary, &path, "identity", "Identité physique indisponible : les liens matériels ne peuvent pas être dédupliqués pour ce fichier".into())?;
                    }
                    on_entry(&item)?;
                    summary.files_seen += 1;
                    if item.accounted {
                        summary.logical_bytes =
                            summary.logical_bytes.saturating_add(item.logical_bytes);
                        summary.allocated_bytes = summary
                            .allocated_bytes
                            .zip(item.allocated_bytes)
                            .map(|(a, b)| a.saturating_add(b));
                        let total = categories.entry(item.category).or_default();
                        total.0 = total.0.saturating_add(item.logical_bytes);
                        total.1 += 1;
                        let frame = stack.last_mut().unwrap();
                        frame.logical_bytes =
                            frame.logical_bytes.saturating_add(item.logical_bytes);
                        frame.file_count += 1;
                        if let Some(bytes) = item.allocated_bytes {
                            frame.allocated_bytes = frame.allocated_bytes.saturating_add(bytes);
                        } else {
                            frame.allocation_known = false;
                        }
                    }
                    keep_largest(&mut summary.largest_files, &item);
                } else {
                    record_issue(
                        &mut summary,
                        &path,
                        "special",
                        "Élément spécial ignoré ; seuls les fichiers ordinaires sont mesurés"
                            .into(),
                    )?;
                }
                if last_progress.elapsed().as_millis() >= 125 {
                    on_progress(emit(&summary, &path));
                    last_progress = Instant::now();
                }
            }
            None => {
                let frame = stack.pop().unwrap();
                let mut directory =
                    entry(&frame.path, &frame.metadata, EntryKind::Directory, options)?;
                directory.logical_bytes = frame.logical_bytes;
                directory.allocated_bytes = if frame.allocation_known {
                    Some(frame.allocated_bytes)
                } else {
                    None
                };
                directory.file_count = frame.file_count;
                directory.category = Category::Other;
                directory.classification_reason = "Somme des fichiers accessibles ; les liens matériels sont comptés une seule fois".into();
                on_entry(&directory)?;
                if let Some(parent) = stack.last_mut() {
                    parent.logical_bytes = parent.logical_bytes.saturating_add(frame.logical_bytes);
                    parent.allocated_bytes =
                        parent.allocated_bytes.saturating_add(frame.allocated_bytes);
                    parent.allocation_known &= frame.allocation_known;
                    parent.file_count += frame.file_count;
                    keep_largest(&mut summary.largest_directories, &directory);
                }
            }
        }
    }
    if summary.status == ScanStatus::Running {
        summary.status = ScanStatus::Complete;
    }
    summary.categories = categories
        .into_iter()
        .map(|(category, (logical_bytes, file_count))| CategoryTotal {
            category,
            logical_bytes,
            file_count,
        })
        .collect();
    summary
        .categories
        .sort_unstable_by(|a, b| b.logical_bytes.cmp(&a.logical_bytes));
    summary.finished_unix = Some(unix_now());
    on_progress(emit(&summary, &root));
    Ok(summary)
}
