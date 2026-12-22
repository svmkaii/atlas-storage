//! Persistent SQLite index. Every query is scoped to one scan, never all volumes implicitly.
use crate::{models::*, scanner, unix_now, AtlasError, Result};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension};
use std::{cell::RefCell, path::Path, sync::atomic::AtomicBool};

pub struct Index {
    connection: Connection,
}
const ENTRY_COLUMNS: &str = "path,parent,name,kind,logical_bytes,allocated_bytes,modified_unix,category,classification_reason,file_count,identity,accounted";
impl Index {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        if let Some(parent) = path.as_ref().parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let connection = Connection::open(path)?;
        connection.busy_timeout(std::time::Duration::from_secs(10))?;
        connection.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL; PRAGMA temp_store=FILE; PRAGMA cache_size=-16384;")?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version == 0 {
            connection.execute_batch("PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS scans(id TEXT PRIMARY KEY,volume_id TEXT NOT NULL,root TEXT NOT NULL,started_unix INTEGER NOT NULL,status TEXT NOT NULL,summary_json TEXT);
            CREATE INDEX IF NOT EXISTS scans_volume ON scans(volume_id,started_unix);
            CREATE TABLE IF NOT EXISTS entries(scan_id TEXT NOT NULL REFERENCES scans(id) ON DELETE CASCADE,path TEXT NOT NULL,parent TEXT,name TEXT NOT NULL,kind TEXT NOT NULL,logical_bytes INTEGER NOT NULL,allocated_bytes INTEGER,modified_unix INTEGER,category TEXT NOT NULL,classification_reason TEXT NOT NULL,file_count INTEGER NOT NULL,identity TEXT,accounted INTEGER NOT NULL,PRIMARY KEY(scan_id,path));
            CREATE INDEX IF NOT EXISTS entries_parent ON entries(scan_id,parent,logical_bytes DESC);
            CREATE INDEX IF NOT EXISTS entries_size ON entries(scan_id,kind,logical_bytes DESC);
            CREATE INDEX IF NOT EXISTS entries_category ON entries(scan_id,category,logical_bytes DESC);
            CREATE TABLE IF NOT EXISTS scan_issues(scan_id TEXT NOT NULL REFERENCES scans(id) ON DELETE CASCADE,path TEXT NOT NULL,kind TEXT NOT NULL,message TEXT NOT NULL);
            PRAGMA user_version=1;")?;
        } else if version != 1 {
            return Err(AtlasError::Invalid(
                "Version d'index inconnue ; aucune migration destructive ne sera tentée".into(),
            ));
        }
        Ok(Self { connection })
    }
    /// Call once at application startup, before any scan worker starts.
    pub fn recover_interrupted_scans(&self) -> Result<usize> {
        let transaction = self.connection.unchecked_transaction()?;
        transaction.execute(
            "INSERT INTO scan_issues(scan_id,path,kind,message) SELECT id,root,'interrupted',? FROM scans WHERE status='running' AND summary_json IS NULL",
            params!["L'analyse a été interrompue avant l'enregistrement de sa synthèse. Seules les observations déjà enregistrées sont disponibles ; la date de fin est inconnue."],
        )?;
        let recovered = transaction.execute(
            "UPDATE scans SET status='failed' WHERE status='running' AND summary_json IS NULL",
            [],
        )?;
        transaction.commit()?;
        Ok(recovered)
    }
    pub fn scan<P>(
        &mut self,
        volume_id: &str,
        root: &Path,
        options: &ScanOptions,
        cancel: &AtomicBool,
        progress: P,
    ) -> Result<ScanSummary>
    where
        P: FnMut(ScanProgress),
    {
        let id = uuid::Uuid::new_v4().to_string();
        self.scan_with_id(&id, volume_id, root, options, cancel, progress)
    }
    pub fn scan_with_id<P>(
        &mut self,
        id: &str,
        volume_id: &str,
        root: &Path,
        options: &ScanOptions,
        cancel: &AtomicBool,
        progress: P,
    ) -> Result<ScanSummary>
    where
        P: FnMut(ScanProgress),
    {
        self.connection.execute(
            "INSERT INTO scans(id,volume_id,root,started_unix,status) VALUES (?,?,?,?,'running')",
            params![id, volume_id, root.to_string_lossy(), unix_now() as i64],
        )?;
        self.connection.execute_batch("BEGIN IMMEDIATE")?;
        let batched = RefCell::new(0usize);
        let result = scanner::scan_with_id(
            id,
            volume_id,
            root,
            options,
            cancel,
            |item| {
                self.insert_entry(id, item)?;
                let mut count = batched.borrow_mut();
                *count += 1;
                if *count >= 1000 {
                    self.connection.execute_batch("COMMIT; BEGIN IMMEDIATE")?;
                    *count = 0;
                }
                Ok(())
            },
            |issue| {
                self.connection.execute(
                    "INSERT INTO scan_issues(scan_id,path,kind,message) VALUES (?,?,?,?)",
                    params![id, issue.path, issue.kind, issue.message],
                )?;
                Ok(())
            },
            progress,
        );
        match result {
            Ok(summary) => {
                self.connection.execute_batch("COMMIT")?;
                self.connection.execute(
                    "UPDATE scans SET root=?,status=?,summary_json=? WHERE id=?",
                    params![
                        summary.root,
                        status_name(summary.status),
                        serde_json::to_string(&summary)?,
                        id
                    ],
                )?;
                Ok(summary)
            }
            Err(error) => {
                let _ = self.connection.execute_batch("COMMIT");
                self.connection
                    .execute("UPDATE scans SET status='failed' WHERE id=?", params![id])?;
                self.connection.execute(
                    "INSERT INTO scan_issues(scan_id,path,kind,message) VALUES (?,?,?,?)",
                    params![id, root.to_string_lossy(), "fatal", error.to_string()],
                )?;
                Err(error)
            }
        }
    }
    fn insert_entry(&self, scan_id: &str, entry: &FileEntry) -> Result<()> {
        self.connection.prepare_cached("INSERT INTO entries(scan_id,path,parent,name,kind,logical_bytes,allocated_bytes,modified_unix,category,classification_reason,file_count,identity,accounted) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?)")?.execute(params![scan_id,entry.path,entry.parent,entry.name,entry.kind.as_str(),as_sql_u64(entry.logical_bytes)?,entry.allocated_bytes.map(as_sql_u64).transpose()?,entry.modified_unix.map(as_sql_u64).transpose()?,entry.category.as_str(),entry.classification_reason,as_sql_u64(entry.file_count)?,entry.identity,entry.accounted])?;
        Ok(())
    }
    pub fn summary(&self, scan_id: &str) -> Result<Option<ScanSummary>> {
        let record = self
            .connection
            .query_row(
                "SELECT volume_id,root,started_unix,status,summary_json FROM scans WHERE id=?",
                params![scan_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, u64>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((volume_id, root, started_unix, status, json)) = record else {
            return Ok(None);
        };
        if let Some(json) = json {
            return Ok(Some(serde_json::from_str(&json)?));
        }
        // Running scans have an in-memory progress summary. Do not replace it with
        // incomplete committed batches merely because another connection reads here.
        if status != "failed" {
            return Ok(None);
        }
        self.partial_summary(scan_id, volume_id, root, started_unix)
            .map(Some)
    }
    pub fn latest_scan(&self, volume_id: &str) -> Result<Option<ScanSummary>> {
        let scan_id: Option<String> = self.connection.query_row("SELECT id FROM scans WHERE volume_id=? AND (summary_json IS NOT NULL OR status='failed') ORDER BY started_unix DESC,rowid DESC LIMIT 1",params![volume_id],|row| row.get(0)).optional()?;
        match scan_id {
            Some(scan_id) => self.summary(&scan_id),
            None => Ok(None),
        }
    }
    /// Reconstruct observations after a fatal failure, never a completed scan.
    /// Aggregate files only: stored directory totals overlap their descendants.
    fn partial_summary(
        &self,
        scan_id: &str,
        volume_id: String,
        root: String,
        started_unix: u64,
    ) -> Result<ScanSummary> {
        let (files_seen, directories_seen, logical_bytes, allocated_sum, unknown_allocation, accounted_files) = self.connection.query_row(
            "SELECT COALESCE(sum(kind='file'),0),COALESCE(sum(kind='directory'),0),COALESCE(sum(CASE WHEN kind='file' AND accounted THEN logical_bytes ELSE 0 END),0),COALESCE(sum(CASE WHEN kind='file' AND accounted THEN allocated_bytes ELSE 0 END),0),COALESCE(sum(kind='file' AND accounted AND allocated_bytes IS NULL),0),COALESCE(sum(kind='file' AND accounted),0) FROM entries WHERE scan_id=?",
            params![scan_id],
            |row| Ok((row.get::<_,u64>(0)?,row.get::<_,u64>(1)?,row.get::<_,u64>(2)?,row.get::<_,u64>(3)?,row.get::<_,u64>(4)?,row.get::<_,u64>(5)?)),
        )?;
        let mut categories = self.connection.prepare(
            "SELECT category,sum(logical_bytes),count(*) FROM entries WHERE scan_id=? AND kind='file' AND accounted GROUP BY category ORDER BY sum(logical_bytes) DESC,category ASC",
        )?;
        let categories = categories
            .query_map(params![scan_id], |row| {
                let category: String = row.get(0)?;
                Ok(CategoryTotal {
                    category: Category::from_key(&category),
                    logical_bytes: row.get(1)?,
                    file_count: row.get(2)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let largest = |kind: &str| -> Result<Vec<FileEntry>> {
            let mut statement = self.connection.prepare(&format!(
                "SELECT {ENTRY_COLUMNS} FROM entries WHERE scan_id=? AND kind=? AND path!=? ORDER BY logical_bytes DESC,path ASC LIMIT 50"
            ))?;
            let rows = statement
                .query_map(params![scan_id, kind, root], row_entry)?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(rows)
        };
        let (inaccessible_count, skipped_links) = self.connection.query_row(
            "SELECT COALESCE(sum(kind NOT IN ('link','mount','excluded','fatal','interrupted')),0),COALESCE(sum(kind IN ('link','mount')),0) FROM scan_issues WHERE scan_id=?",
            params![scan_id],
            |row| Ok((row.get(0)?,row.get(1)?)),
        )?;
        // Always retain the caveat, even when the persisted issue log exceeds the
        // bounded display sample. The complete log remains queryable separately.
        let mut errors = vec![ScanIssue {
            path: root.clone(),
            kind: "partial_index".into(),
            message: "Résultats partiels : seuls les fichiers, dossiers et erreurs déjà enregistrés sont comptabilisés. Des éléments examinés avant l'arrêt peuvent manquer. Les totaux ne décrivent pas une analyse complète ; la date de fin et le périmètre des exclusions sont inconnus.".into(),
        }];
        let mut issues = self.connection.prepare(
            "SELECT path,kind,message FROM scan_issues WHERE scan_id=? ORDER BY (kind IN ('fatal','interrupted')) DESC,rowid ASC LIMIT 99",
        )?;
        errors.extend(
            issues
                .query_map(params![scan_id], |row| {
                    Ok(ScanIssue {
                        path: row.get(0)?,
                        kind: row.get(1)?,
                        message: row.get(2)?,
                    })
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?,
        );
        Ok(ScanSummary {
            id: scan_id.into(),
            volume_id,
            root: root.clone(),
            started_unix,
            finished_unix: None,
            status: ScanStatus::Failed,
            files_seen,
            directories_seen,
            logical_bytes,
            allocated_bytes: (accounted_files > 0 && unknown_allocation == 0)
                .then_some(allocated_sum),
            inaccessible_count,
            skipped_links,
            categories,
            largest_files: largest("file")?,
            largest_directories: largest("directory")?,
            errors,
            scope_signature: None,
        })
    }
    pub fn query(&self, scan_id: &str, query: &SearchQuery) -> Result<QueryResult> {
        self.require_scan(scan_id)?;
        let mut where_sql = "scan_id=?".to_owned();
        let mut arguments = vec![Value::Text(scan_id.into())];
        if let Some(text) = query.text.as_ref().filter(|s| !s.is_empty()) {
            where_sql.push_str(" AND (name LIKE ? ESCAPE '\\' OR path LIKE ? ESCAPE '\\')");
            let escaped = format!("%{}%", escape_like(text));
            arguments.push(Value::Text(escaped.clone()));
            arguments.push(Value::Text(escaped));
        }
        if let Some(parent) = &query.parent {
            where_sql.push_str(" AND parent=?");
            arguments.push(Value::Text(parent.clone()));
        }
        if let Some(category) = query.category {
            where_sql.push_str(" AND category=? AND kind='file'");
            arguments.push(Value::Text(category.as_str().into()));
        }
        if let Some(bytes) = query.min_bytes {
            where_sql.push_str(" AND logical_bytes>=?");
            arguments.push(Value::Integer(as_sql_u64(bytes)?));
        }
        if let Some(extension) = &query.extension {
            if !extension.chars().all(|c| c.is_ascii_alphanumeric()) {
                return Err(AtlasError::Invalid("Extension de fichier invalide".into()));
            }
            where_sql.push_str(" AND kind='file' AND lower(name) LIKE ? ESCAPE '\\'");
            arguments.push(Value::Text(format!("%.{}", extension.to_ascii_lowercase())));
        }
        let total: u64 = self.connection.query_row(
            &format!("SELECT count(*) FROM entries WHERE {where_sql}"),
            params_from_iter(arguments.iter()),
            |r| r.get(0),
        )?;
        arguments.push(Value::Integer(query.limit.clamp(1, 500) as i64));
        arguments.push(Value::Integer(query.offset.min(i64::MAX as usize) as i64));
        let mut statement = self.connection.prepare(&format!("SELECT {ENTRY_COLUMNS} FROM entries WHERE {where_sql} ORDER BY logical_bytes DESC,path ASC LIMIT ? OFFSET ?"))?;
        let entries = statement
            .query_map(params_from_iter(arguments.iter()), row_entry)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(QueryResult { entries, total })
    }
    pub fn accounted_files_page(
        &self,
        scan_id: &str,
        offset: usize,
        limit: usize,
    ) -> Result<QueryResult> {
        self.require_scan(scan_id)?;
        let total: u64 = self.connection.query_row(
            "SELECT count(*) FROM entries WHERE scan_id=? AND kind='file' AND accounted=1",
            params![scan_id],
            |row| row.get(0),
        )?;
        let mut statement = self.connection.prepare(&format!(
            "SELECT {ENTRY_COLUMNS} FROM entries WHERE scan_id=? AND kind='file' AND accounted=1 ORDER BY logical_bytes DESC,path ASC LIMIT ? OFFSET ?"
        ))?;
        let entries = statement
            .query_map(
                params![
                    scan_id,
                    limit.clamp(1, 500) as i64,
                    offset.min(i64::MAX as usize) as i64
                ],
                row_entry,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(QueryResult { entries, total })
    }
    pub fn entry(&self, scan_id: &str, path: &str) -> Result<Option<FileEntry>> {
        let mut statement = self.connection.prepare(&format!(
            "SELECT {ENTRY_COLUMNS} FROM entries WHERE scan_id=? AND path=?"
        ))?;
        Ok(statement
            .query_row(params![scan_id, path], row_entry)
            .optional()?)
    }
    pub fn history(&self, volume_id: &str) -> Result<Vec<HistoryPoint>> {
        let mut statement = self.connection.prepare("SELECT id,started_unix,status FROM scans WHERE volume_id=? ORDER BY started_unix ASC,rowid ASC")?;
        let records = statement
            .query_map(params![volume_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut result = Vec::new();
        let mut previous: Option<u64> = None;
        for (scan_id, started_unix, status) in records {
            let summary = self.summary(&scan_id)?;
            let logical_bytes = summary.as_ref().map(|s| s.logical_bytes).unwrap_or(0);
            let complete = status == "complete";
            let change_bytes = if complete {
                previous.map(|n| {
                    (logical_bytes as i128 - n as i128).clamp(i64::MIN as i128, i64::MAX as i128)
                        as i64
                })
            } else {
                None
            };
            if complete {
                previous = Some(logical_bytes);
            }
            result.push(HistoryPoint {
                scan_id,
                started_unix,
                status: parse_status(&status),
                logical_bytes,
                files_seen: summary.map(|s| s.files_seen).unwrap_or(0),
                change_bytes,
            });
        }
        Ok(result)
    }
    /// Compares observations from compatible completed scans, not filesystem events.
    pub fn compare_scans(
        &self,
        before_id: &str,
        after_id: &str,
        offset: usize,
        limit: usize,
    ) -> Result<DiffPage> {
        if before_id == after_id {
            return Err(AtlasError::Invalid(
                "Choisissez deux analyses différentes".into(),
            ));
        }
        let before = self
            .summary(before_id)?
            .ok_or_else(|| AtlasError::Invalid("Première analyse introuvable".into()))?;
        let after = self
            .summary(after_id)?
            .ok_or_else(|| AtlasError::Invalid("Seconde analyse introuvable".into()))?;
        if before.volume_id != after.volume_id || before.root != after.root {
            return Err(AtlasError::Invalid(
                "Comparez deux analyses du même volume et du même emplacement".into(),
            ));
        }
        if before.status != ScanStatus::Complete
            || after.status != ScanStatus::Complete
            || before.inaccessible_count > 0
            || after.inaccessible_count > 0
        {
            return Err(AtlasError::Invalid(
                "La comparaison nécessite deux analyses terminées sans zones inaccessibles".into(),
            ));
        }
        if let (Some(a), Some(b)) = (&before.scope_signature, &after.scope_signature) {
            if a != b {
                return Err(AtlasError::Invalid("Les exclusions ou limites de profondeur diffèrent ; les résultats ne sont pas comparables".into()));
            }
        }
        let mut comparison_limits=vec![
            "Ces résultats comparent deux observations. Un chemin absent ne prouve pas que son fichier a été supprimé : il a pu être renommé, déplacé ou remplacé.".into(),
            "Les analyses ne figent pas le disque. Les tailles des dossiers et de leurs fichiers se recouvrent ; elles ne doivent pas être additionnées. L'attribution des liens matériels à un dossier peut varier sans changement de stockage réel.".into(),
        ];
        if before.scope_signature.is_none() || after.scope_signature.is_none() {
            comparison_limits.push("Une ancienne analyse n'a pas enregistré ses exclusions ; l'équivalence des périmètres ne peut pas être vérifiée.".into());
        }
        if before.skipped_links > 0 || after.skipped_links > 0 {
            comparison_limits.push(
                "Les liens et points de montage ignorés ne sont pas inclus dans cette comparaison."
                    .into(),
            );
        }
        const CTE:&str="WITH changes AS (
            SELECT b.path AS path,COALESCE(a.name,b.name) AS name,COALESCE(a.kind,b.kind) AS kind,COALESCE(a.category,b.category) AS category,b.logical_bytes AS before_bytes,a.logical_bytes AS after_bytes,b.file_count AS before_file_count,a.file_count AS after_file_count,
            CASE WHEN a.path IS NULL THEN -b.logical_bytes ELSE a.logical_bytes-b.logical_bytes END AS delta,
            CASE WHEN a.path IS NULL THEN 'removed' WHEN a.kind!=b.kind THEN 'changed' WHEN a.logical_bytes>b.logical_bytes THEN 'grown' ELSE 'shrunk' END AS change_kind
            FROM entries b LEFT JOIN entries a ON a.scan_id=?2 AND a.path=b.path WHERE b.scan_id=?1 AND b.path!=?3 AND (a.path IS NULL OR a.logical_bytes!=b.logical_bytes OR a.kind!=b.kind)
            UNION ALL
            SELECT a.path,a.name,a.kind,a.category,NULL,a.logical_bytes,NULL,a.file_count,a.logical_bytes,'added'
            FROM entries a LEFT JOIN entries b ON b.scan_id=?1 AND b.path=a.path WHERE a.scan_id=?2 AND a.path!=?3 AND b.path IS NULL
        ) ";
        let counts=self.connection.query_row(&format!("{CTE} SELECT count(*),COALESCE(sum(change_kind='added'),0),COALESCE(sum(change_kind='removed'),0),COALESCE(sum(change_kind='grown'),0),COALESCE(sum(change_kind='shrunk'),0),COALESCE(sum(change_kind='changed'),0) FROM changes"),params![before_id,after_id,before.root],|r|Ok((r.get::<_,u64>(0)?,r.get::<_,u64>(1)?,r.get::<_,u64>(2)?,r.get::<_,u64>(3)?,r.get::<_,u64>(4)?,r.get::<_,u64>(5)?)))?;
        let mut statement=self.connection.prepare(&format!("{CTE} SELECT path,name,kind,category,before_bytes,after_bytes,before_file_count,after_file_count,delta,change_kind FROM changes ORDER BY abs(delta) DESC,path ASC LIMIT ?4 OFFSET ?5"))?;
        let entries = statement
            .query_map(
                params![
                    before_id,
                    after_id,
                    before.root,
                    limit.clamp(1, 500) as i64,
                    offset.min(i64::MAX as usize) as i64
                ],
                |row| {
                    let kind: String = row.get(2)?;
                    let category: String = row.get(3)?;
                    let change_kind: String = row.get(9)?;
                    Ok(DiffEntry {
                        path: row.get(0)?,
                        name: row.get(1)?,
                        kind: if kind == "file" {
                            EntryKind::File
                        } else {
                            EntryKind::Directory
                        },
                        category: Category::from_key(&category),
                        before_bytes: row.get(4)?,
                        after_bytes: row.get(5)?,
                        before_file_count: row.get(6)?,
                        after_file_count: row.get(7)?,
                        change_bytes: row.get(8)?,
                        change_kind: match change_kind.as_str() {
                            "added" => DiffKind::Added,
                            "removed" => DiffKind::Removed,
                            "grown" => DiffKind::Grown,
                            "shrunk" => DiffKind::Shrunk,
                            _ => DiffKind::Changed,
                        },
                    })
                },
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(DiffPage {
            before_scan_id: before_id.into(),
            after_scan_id: after_id.into(),
            entries,
            total: counts.0,
            added_count: counts.1,
            removed_count: counts.2,
            grown_count: counts.3,
            shrunk_count: counts.4,
            changed_count: counts.5,
            logical_change_bytes: (after.logical_bytes as i128 - before.logical_bytes as i128)
                .clamp(i64::MIN as i128, i64::MAX as i128) as i64,
            comparison_limits,
        })
    }
    pub fn scan_issues(
        &self,
        scan_id: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Vec<ScanIssue>> {
        let mut statement = self.connection.prepare("SELECT path,kind,message FROM scan_issues WHERE scan_id=? ORDER BY rowid LIMIT ? OFFSET ?")?;
        let result = statement
            .query_map(
                params![
                    scan_id,
                    limit.clamp(1, 500) as i64,
                    offset.min(i64::MAX as usize) as i64
                ],
                |r| {
                    Ok(ScanIssue {
                        path: r.get(0)?,
                        kind: r.get(1)?,
                        message: r.get(2)?,
                    })
                },
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(result)
    }
    pub(crate) fn connection(&self) -> &Connection {
        &self.connection
    }
    fn require_scan(&self, scan_id: &str) -> Result<()> {
        let found: bool = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM scans WHERE id=?)",
            params![scan_id],
            |r| r.get(0),
        )?;
        if found {
            Ok(())
        } else {
            Err(AtlasError::Invalid("Analyse introuvable".into()))
        }
    }
    pub fn prune(&mut self, volume_id: &str, keep: usize) -> Result<usize> {
        if keep == 0 {
            return Err(AtlasError::Invalid("Conservez au moins une analyse".into()));
        }
        Ok(self.connection.execute("DELETE FROM scans WHERE volume_id=? AND id NOT IN (SELECT id FROM scans WHERE volume_id=? ORDER BY started_unix DESC,rowid DESC LIMIT ?)",params![volume_id,volume_id,keep.min(i64::MAX as usize) as i64])?)
    }
}
pub(crate) fn row_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<FileEntry> {
    let kind: String = row.get(3)?;
    let category: String = row.get(7)?;
    Ok(FileEntry {
        path: row.get(0)?,
        parent: row.get(1)?,
        name: row.get(2)?,
        kind: if kind == "directory" {
            EntryKind::Directory
        } else {
            EntryKind::File
        },
        logical_bytes: row.get(4)?,
        allocated_bytes: row.get(5)?,
        modified_unix: row.get(6)?,
        category: Category::from_key(&category),
        classification_reason: row.get(8)?,
        file_count: row.get(9)?,
        identity: row.get(10)?,
        accounted: row.get(11)?,
    })
}
fn escape_like(input: &str) -> String {
    input
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}
fn as_sql_u64(value: u64) -> Result<i64> {
    i64::try_from(value)
        .map_err(|_| AtlasError::Invalid("Taille supérieure à la limite SQLite".into()))
}
fn status_name(status: ScanStatus) -> &'static str {
    match status {
        ScanStatus::Running => "running",
        ScanStatus::Complete => "complete",
        ScanStatus::Cancelled => "cancelled",
        ScanStatus::Failed => "failed",
    }
}
fn parse_status(status: &str) -> ScanStatus {
    match status {
        "running" => ScanStatus::Running,
        "complete" => ScanStatus::Complete,
        "cancelled" => ScanStatus::Cancelled,
        _ => ScanStatus::Failed,
    }
}
