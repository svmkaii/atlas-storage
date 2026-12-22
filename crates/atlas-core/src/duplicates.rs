//! Duplicate candidates are indexed by length, fully hashed and compared byte for byte.
//! Hard-link aliases are never reported as reclaimable copies.
use crate::{
    index::{row_entry, Index},
    models::{FileEntry, ScanIssue},
    scanner::{file_physical_identity, is_reparse_point, physical_identity},
    AtlasError, Result,
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata},
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Instant, UNIX_EPOCH},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub id: String,
    pub hash: String,
    pub logical_bytes: u64,
    pub files: Vec<FileEntry>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateProgress {
    pub files_examined: u64,
    pub bytes_hashed: u64,
    pub current_path: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DuplicateReport {
    pub groups: Vec<DuplicateGroup>,
    pub files_examined: u64,
    pub issues: Vec<ScanIssue>,
    pub cancelled: bool,
    /// Display is bounded to 1,000 paths per hash group and 10,000 paths overall.
    pub truncated: bool,
}

fn check_expected(entry: &FileEntry, metadata: &Metadata) -> Result<()> {
    if !metadata.is_file() || is_reparse_point(metadata) || metadata.len() != entry.logical_bytes {
        return Err(AtlasError::Invalid(
            "Le fichier a changé depuis l'analyse".into(),
        ));
    }
    if entry.identity.is_none()
        || physical_identity(Path::new(&entry.path), metadata) != entry.identity
    {
        return Err(AtlasError::Invalid(
            "L'identité physique du fichier n'est plus celle de l'analyse".into(),
        ));
    }
    let modified = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|t| t.as_secs());
    if modified != entry.modified_unix {
        return Err(AtlasError::Invalid(
            "La date de modification a changé depuis l'analyse".into(),
        ));
    }
    Ok(())
}
fn open_checked(entry: &FileEntry) -> Result<File> {
    let path = Path::new(&entry.path);
    // Reject every link ancestor rather than trusting a textual path or just its leaf.
    for ancestor in path.ancestors() {
        let metadata = fs::symlink_metadata(ancestor)?;
        if is_reparse_point(&metadata) || metadata.file_type().is_symlink() {
            return Err(AtlasError::Invalid(
                "Un lien apparaît dans le chemin du fichier".into(),
            ));
        }
    }
    check_expected(entry, &fs::symlink_metadata(path)?)?;
    let file = open_no_follow(path)?;
    let metadata = file.metadata()?;
    if entry.identity.is_none() || file_physical_identity(&file) != entry.identity {
        return Err(AtlasError::Invalid(
            "Le fichier ouvert n'est pas celui de l'analyse".into(),
        ));
    }
    if !metadata.is_file() || is_reparse_point(&metadata) || metadata.len() != entry.logical_bytes {
        return Err(AtlasError::Invalid(
            "Le fichier ouvert a changé depuis l'analyse".into(),
        ));
    }
    Ok(file)
}
fn open_no_follow(path: &Path) -> Result<File> {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000).share_mode(1); // OPEN_REPARSE_POINT; deny writers/deleters while open
    }
    Ok(options.open(path)?)
}
fn unchanged(before: &Metadata, after: &Metadata) -> bool {
    before.len() == after.len() && before.modified().ok() == after.modified().ok()
}

pub fn find<P>(
    index: &Index,
    scan_id: &str,
    min_bytes: u64,
    cancel: &AtomicBool,
    mut progress: P,
) -> Result<DuplicateReport>
where
    P: FnMut(DuplicateProgress),
{
    let summary = index
        .summary(scan_id)?
        .ok_or_else(|| AtlasError::Invalid("Une analyse enregistrée est nécessaire".into()))?;
    let connection = index.connection();
    // Candidate sizes and hashes stay in a disk-backed temporary database.
    let hashes = rusqlite::Connection::open("")?;
    hashes.execute_batch("PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; CREATE TABLE hashes(hash TEXT NOT NULL,path TEXT NOT NULL,bytes INTEGER NOT NULL,PRIMARY KEY(hash,path)); CREATE INDEX hashes_group ON hashes(hash,bytes);")?;
    let mut report = DuplicateReport {
        groups: Vec::new(),
        files_examined: 0,
        issues: Vec::new(),
        cancelled: false,
        truncated: false,
    };
    let columns = "path,parent,name,kind,logical_bytes,allocated_bytes,modified_unix,category,classification_reason,file_count,identity,accounted";
    let mut statement = connection.prepare(&format!("SELECT {columns} FROM entries WHERE scan_id=? AND kind='file' AND accounted=1 AND identity IS NOT NULL AND logical_bytes>=? AND logical_bytes IN (SELECT logical_bytes FROM entries WHERE scan_id=? AND kind='file' AND accounted=1 AND identity IS NOT NULL AND logical_bytes>=? GROUP BY logical_bytes HAVING count(*)>1) ORDER BY logical_bytes,path"))?;
    let min_bytes = min_bytes.max(1).min(i64::MAX as u64) as i64;
    let mut rows = statement.query(params![scan_id, min_bytes, scan_id, min_bytes])?;
    let mut bytes_hashed = 0u64;
    let mut last_progress = Instant::now();
    while let Some(row) = rows.next()? {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        let entry = row_entry(row)?;
        let hashed: Result<String> = (|| {
            let mut file = open_checked(&entry)?;
            let before = file.metadata()?;
            let mut digest = Sha256::new();
            let mut buffer = [0u8; 65536];
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(AtlasError::Cancelled);
                }
                let read = file.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                digest.update(&buffer[..read]);
                bytes_hashed += read as u64;
                if last_progress.elapsed().as_millis() >= 250 {
                    progress(DuplicateProgress {
                        files_examined: report.files_examined,
                        bytes_hashed,
                        current_path: entry.path.clone(),
                    });
                    last_progress = Instant::now();
                }
            }
            if !unchanged(&before, &file.metadata()?) {
                return Err(AtlasError::Invalid(
                    "Le fichier a été modifié pendant le calcul".into(),
                ));
            }
            check_expected(&entry, &fs::symlink_metadata(&entry.path)?)?;
            Ok(format!("{:x}", digest.finalize()))
        })();
        report.files_examined += 1;
        match hashed {
            Ok(hash) => {
                hashes.execute(
                    "INSERT INTO hashes(hash,path,bytes) VALUES (?,?,?)",
                    params![hash, entry.path, entry.logical_bytes as i64],
                )?;
            }
            Err(AtlasError::Cancelled) => {
                report.cancelled = true;
                break;
            }
            Err(error) => {
                if report.issues.len() < 100 {
                    report.issues.push(ScanIssue {
                        path: entry.path.clone(),
                        kind: "duplicate_check".into(),
                        message: error.to_string(),
                    });
                }
            }
        }
        progress(DuplicateProgress {
            files_examined: report.files_examined,
            bytes_hashed,
            current_path: entry.path,
        });
    }
    if report.cancelled {
        return Ok(report);
    }
    let mut hash_statement = hashes.prepare(
        "SELECT hash,bytes FROM hashes GROUP BY hash,bytes HAVING count(*)>1 ORDER BY bytes DESC",
    )?;
    let mut candidates = hash_statement.query([])?;
    let mut returned_files = 0usize;
    while let Some(candidate) = candidates.next()? {
        let hash: String = candidate.get(0)?;
        let bytes: u64 = candidate.get(1)?;
        if returned_files >= 10_000 {
            report.truncated = true;
            break;
        }
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        let mut path_statement =
            hashes.prepare("SELECT path FROM hashes WHERE hash=? AND bytes=? ORDER BY path")?;
        let mut paths = path_statement
            .query_map(params![hash, bytes], |r| r.get::<_, String>(0))?
            .take(1001)
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if paths.len() > 1000 {
            report.truncated = true;
            paths.truncate(1000);
        }
        let available = 10_000 - returned_files;
        if paths.len() > available {
            report.truncated = true;
            paths.truncate(available);
        }
        // Handle even a hypothetical hash collision: split by byte identity.
        let mut matching: Vec<Vec<FileEntry>> = Vec::new();
        for path in paths {
            let Some(entry) = index.entry(scan_id, &path)? else {
                continue;
            };
            let mut assigned = false;
            for group in &mut matching {
                match identical(&group[0], &entry, cancel) {
                    Ok(true) => {
                        group.push(entry.clone());
                        assigned = true;
                        break;
                    }
                    Ok(false) => {}
                    Err(AtlasError::Cancelled) => {
                        report.cancelled = true;
                        return Ok(report);
                    }
                    Err(error) => {
                        if report.issues.len() < 100 {
                            report.issues.push(ScanIssue {
                                path: entry.path.clone(),
                                kind: "duplicate_compare".into(),
                                message: error.to_string(),
                            });
                        }
                        assigned = true;
                        break;
                    }
                }
            }
            if !assigned {
                matching.push(vec![entry]);
            }
        }
        for files in matching.into_iter().filter(|g| g.len() > 1) {
            returned_files += files.len();
            report.groups.push(DuplicateGroup {
                id: uuid::Uuid::new_v4().to_string(),
                hash: hash.clone(),
                logical_bytes: bytes,
                files,
            });
        }
    }
    if report.truncated {
        if report.issues.len() >= 100 {
            report.issues.pop();
        }
        report.issues.push(ScanIssue {path:summary.root,kind:"result_limit".into(),message:"L'affichage des doublons est limité à 1 000 chemins par groupe et 10 000 chemins au total pour préserver la mémoire. Les chemins omis n'ont pas été présentés comme vérifiés.".into()});
    }
    Ok(report)
}

fn identical(a: &FileEntry, b: &FileEntry, cancel: &AtomicBool) -> Result<bool> {
    if a.identity == b.identity {
        return Ok(false);
    }
    let mut left = open_checked(a)?;
    let mut right = open_checked(b)?;
    let before_left = left.metadata()?;
    let before_right = right.metadata()?;
    // Hashing and verification always use independent handles and fresh metadata.
    left.seek(SeekFrom::Start(0))?;
    right.seek(SeekFrom::Start(0))?;
    let mut lhs = [0u8; 65536];
    let mut rhs = [0u8; 65536];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(AtlasError::Cancelled);
        }
        let l = fill(&mut left, &mut lhs)?;
        let r = fill(&mut right, &mut rhs)?;
        if l != r || lhs[..l] != rhs[..r] {
            return Ok(false);
        }
        if l == 0 {
            break;
        }
    }
    if !unchanged(&before_left, &left.metadata()?) || !unchanged(&before_right, &right.metadata()?)
    {
        return Err(AtlasError::Invalid(
            "Un fichier a changé pendant la comparaison".into(),
        ));
    }
    check_expected(a, &fs::symlink_metadata(&a.path)?)?;
    check_expected(b, &fs::symlink_metadata(&b.path)?)?;
    Ok(true)
}
fn fill(file: &mut File, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut used = 0;
    while used < buffer.len() {
        let n = file.read(&mut buffer[used..])?;
        if n == 0 {
            break;
        }
        used += n;
    }
    Ok(used)
}
