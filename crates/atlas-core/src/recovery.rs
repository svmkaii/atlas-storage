//! Durable review plans and operation journal contracts.
//!
//! Windows mutation uses locked file/directory handles and a durable per-item intent journal.
use crate::{
    scanner::{is_reparse_point, physical_identity},
    unix_now, AtlasError, Result,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::UNIX_EPOCH,
};

#[cfg(not(windows))]
pub const MUTATION_UNAVAILABLE_REASON: &str = "La quarantaine et la restauration restent désactivées dans cette version jusqu'à validation de leurs protections sur un vrai Windows. Aucun fichier n'a été modifié.";
#[cfg(windows)]
pub const MUTATION_UNAVAILABLE_REASON: &str = "La quarantaine et la restauration sont désactivées : le moteur Windows est implémenté, mais les tests natifs des jonctions, liens symboliques et alias de lecteur doivent encore être validés. Aucun fichier n'a été modifié.";
/// Activation requires the Windows fixture suite and native security review, not a UI flag.
pub const NATIVE_MUTATIONS_ENABLED: bool = false;
#[cfg(windows)]
#[path = "native_recovery.rs"]
mod native;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewItem {
    pub path: String,
    pub logical_bytes: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewPlan {
    pub token: String,
    pub root: String,
    pub items: Vec<ReviewItem>,
    pub total_bytes: u64,
    pub warnings: Vec<String>,
    pub expires_unix: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationItem {
    pub original_path: String,
    pub quarantine_path: Option<String>,
    pub state: String,
    pub error: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OperationReport {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub items: Vec<OperationItem>,
    pub logical_bytes: u64,
    pub space_freed_bytes: u64,
    pub created_unix: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Fingerprint {
    path: String,
    identity: String,
    bytes: u64,
    modified_seconds: u64,
    modified_nanos: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredReview {
    plan: ReviewPlan,
    root_identity: String,
    fingerprints: Vec<Fingerprint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg(windows)]
struct PathIdentity {
    path: String,
    identity: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct JournalItem {
    fingerprint: Fingerprint,
    quarantine_path: String,
    original_parent_identity: Option<String>,
    quarantine_parent_identity: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct OperationJournal {
    root: String,
    root_identity: String,
    source_operation: Option<String>,
    entries: Vec<JournalItem>,
}

pub struct RecoveryStore {
    connection: Connection,
    state_dir: PathBuf,
    #[cfg(windows)]
    _state_lease: native::StateLease,
}
impl RecoveryStore {
    pub fn open(state_dir: impl AsRef<Path>) -> Result<Self> {
        let state_dir = state_dir.as_ref();
        reject_links_in_existing_path(state_dir)?;
        fs::create_dir_all(state_dir)?;
        let state_dir = fs::canonicalize(state_dir)?;
        #[cfg(windows)]
        let state_identity = physical_identity(&state_dir, &fs::symlink_metadata(&state_dir)?)
            .ok_or_else(|| AtlasError::Invalid("Identité des métadonnées indisponible".into()))?;
        #[cfg(windows)]
        let state_lease = native::lock_state(&state_dir, &state_identity)?;
        let database = state_dir.join("recovery.sqlite3");
        if database.exists() {
            reject_links_in_existing_path(&database)?;
        }
        let connection = Connection::open(database)?;
        connection.busy_timeout(std::time::Duration::from_secs(5))?;
        connection.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS reviews(token TEXT PRIMARY KEY,expires_unix INTEGER NOT NULL,consumed INTEGER NOT NULL DEFAULT 0,review_json TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS operations(id TEXT PRIMARY KEY,created_unix INTEGER NOT NULL,status TEXT NOT NULL,report_json TEXT NOT NULL);")?;
        let has_journal: bool = connection
            .prepare("PRAGMA table_info(operations)")?
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<std::result::Result<Vec<_>, _>>()?
            .iter()
            .any(|name| name == "journal_json");
        if !has_journal {
            connection.execute("ALTER TABLE operations ADD COLUMN journal_json TEXT", [])?;
        }
        let mut store = Self {
            connection,
            state_dir,
            #[cfg(windows)]
            _state_lease: state_lease,
        };
        store.reconcile_interrupted()?;
        Ok(store)
    }
    pub fn mutation_supported(&self) -> bool {
        cfg!(windows) && (NATIVE_MUTATIONS_ENABLED || cfg!(test))
    }
    pub fn preview(&mut self, paths: &[String], root: &Path) -> Result<ReviewPlan> {
        if paths.is_empty() || paths.len() > 500 {
            return Err(AtlasError::Invalid(
                "Sélectionnez entre 1 et 500 fichiers".into(),
            ));
        }
        if !root.is_absolute() {
            return Err(AtlasError::Invalid(
                "L'emplacement de l'analyse doit être absolu".into(),
            ));
        }
        reject_links_in_existing_path(root)?;
        let root = fs::canonicalize(root)?;
        let root_metadata = fs::symlink_metadata(&root)?;
        if !root_metadata.is_dir() {
            return Err(AtlasError::Invalid(
                "L'emplacement de l'analyse n'est plus un dossier".into(),
            ));
        }
        let root_identity = physical_identity(&root, &root_metadata)
            .ok_or_else(|| AtlasError::Invalid("Identité du volume indisponible".into()))?;
        let mut seen = HashSet::new();
        let mut items = Vec::new();
        let mut fingerprints = Vec::new();
        let mut total_bytes = 0u64;
        for value in paths {
            let path = Path::new(value);
            if !path.is_absolute() {
                return Err(AtlasError::Invalid(
                    "Un chemin relatif ne peut pas être supprimé".into(),
                ));
            }
            reject_links_in_existing_path(path)?;
            let canonical = fs::canonicalize(path)?;
            if canonical == root || !canonical.starts_with(&root) {
                return Err(AtlasError::Invalid(
                    "Un fichier de la sélection se trouve hors de l'analyse".into(),
                ));
            }
            if canonical.starts_with(&self.state_dir) {
                return Err(AtlasError::Invalid(
                    "Les données de fonctionnement d'Atlas sont protégées".into(),
                ));
            }
            if let Some(reason) = protected_reason(&canonical) {
                return Err(AtlasError::Invalid(reason));
            }
            let path_string = canonical
                .to_str()
                .ok_or_else(|| AtlasError::Invalid("Chemin Unicode requis".into()))?
                .to_owned();
            if !seen.insert(path_string.clone()) {
                continue;
            }
            let fingerprint = fingerprint(&canonical)?;
            #[cfg(windows)]
            native::verify_review_file(&fingerprint, &root, &root_identity)?;
            if root_identity.split(':').next() != fingerprint.identity.split(':').next() {
                return Err(AtlasError::Invalid(
                    "La sélection traverse un autre volume".into(),
                ));
            }
            total_bytes = total_bytes
                .checked_add(fingerprint.bytes)
                .ok_or_else(|| AtlasError::Invalid("Taille totale hors limite".into()))?;
            items.push(ReviewItem {
                path: path_string,
                logical_bytes: fingerprint.bytes,
            });
            fingerprints.push(fingerprint);
        }
        let mut warnings = vec!["Une quarantaine sur le même volume ne libère pas d'espace. Les fichiers restent présents et peuvent être restaurés.".into()];
        if !self.mutation_supported() {
            warnings.push(MUTATION_UNAVAILABLE_REASON.into());
        }
        let plan = ReviewPlan {
            token: uuid::Uuid::new_v4().to_string(),
            root: root.to_string_lossy().into_owned(),
            items,
            total_bytes,
            expires_unix: unix_now() + 300,
            warnings,
        };
        let stored = StoredReview {
            plan: plan.clone(),
            root_identity,
            fingerprints,
        };
        self.connection.execute(
            "INSERT INTO reviews(token,expires_unix,review_json) VALUES (?,?,?)",
            params![
                plan.token,
                plan.expires_unix as i64,
                serde_json::to_string(&stored)?
            ],
        )?;
        self.connection.execute(
            "DELETE FROM reviews WHERE expires_unix < ?",
            params![unix_now().saturating_sub(86400) as i64],
        )?;
        Ok(plan)
    }
    /// Revalidates a short-lived, backend-created plan; callers cannot submit arbitrary moves.
    pub fn validate_review(&self, token: &str) -> Result<ReviewPlan> {
        let json: Option<String> = self
            .connection
            .query_row(
                "SELECT review_json FROM reviews WHERE token=? AND consumed=0",
                params![token],
                |r| r.get(0),
            )
            .optional()?;
        let stored: StoredReview = serde_json::from_str(&json.ok_or_else(|| {
            AtlasError::Invalid("Sélection introuvable ou déjà utilisée".into())
        })?)?;
        if stored.plan.expires_unix < unix_now() {
            return Err(AtlasError::Invalid(
                "La sélection a expiré ; vérifiez-la à nouveau".into(),
            ));
        }
        let root = Path::new(&stored.plan.root);
        reject_links_in_existing_path(root)?;
        if physical_identity(root, &fs::symlink_metadata(root)?).as_deref()
            != Some(stored.root_identity.as_str())
        {
            return Err(AtlasError::Invalid(
                "L'emplacement de l'analyse a changé".into(),
            ));
        }
        for expected in stored.fingerprints {
            let path = Path::new(&expected.path);
            reject_links_in_existing_path(path)?;
            if let Some(reason) = protected_reason(path) {
                return Err(AtlasError::Invalid(reason));
            }
            let actual = fingerprint(path)?;
            #[cfg(windows)]
            native::verify_review_file(&expected, root, &stored.root_identity)?;
            if actual.identity != expected.identity
                || actual.bytes != expected.bytes
                || actual.modified_seconds != expected.modified_seconds
                || actual.modified_nanos != expected.modified_nanos
            {
                return Err(AtlasError::Invalid(format!(
                    "Le fichier {} a changé ; vérifiez la sélection à nouveau",
                    expected.path
                )));
            }
        }
        Ok(stored.plan)
    }
    pub fn quarantine(&mut self, token: &str) -> Result<OperationReport> {
        self.quarantine_with_cancel(token, &AtomicBool::new(false))
    }
    pub fn quarantine_with_cancel(
        &mut self,
        token: &str,
        cancel: &AtomicBool,
    ) -> Result<OperationReport> {
        self.validate_review(token)?;
        if !self.mutation_supported() {
            return Err(AtlasError::Invalid(MUTATION_UNAVAILABLE_REASON.into()));
        }
        let json: String = self.connection.query_row(
            "SELECT review_json FROM reviews WHERE token=? AND consumed=0",
            [token],
            |row| row.get(0),
        )?;
        let stored: StoredReview = serde_json::from_str(&json)?;
        let id = uuid::Uuid::new_v4().to_string();
        let mut report = OperationReport {
            id: id.clone(),
            kind: "quarantine".into(),
            status: "running".into(),
            items: Vec::new(),
            logical_bytes: 0,
            space_freed_bytes: 0,
            created_unix: unix_now(),
        };
        let mut journal = OperationJournal {
            root: stored.plan.root,
            root_identity: stored.root_identity,
            source_operation: None,
            entries: Vec::new(),
        };
        for fingerprint in stored.fingerprints {
            let parent = Path::new(&fingerprint.path)
                .parent()
                .ok_or_else(|| AtlasError::Invalid("Dossier parent manquant".into()))?;
            let destination = parent
                .join(".atlas-quarantine")
                .join(&id)
                .join(uuid::Uuid::new_v4().to_string())
                .join("item.atlas");
            let quarantine_path = destination
                .to_str()
                .ok_or_else(|| AtlasError::Invalid("Chemin Unicode requis".into()))?
                .to_owned();
            report.items.push(OperationItem {
                original_path: fingerprint.path.clone(),
                quarantine_path: Some(quarantine_path.clone()),
                state: "pending".into(),
                error: None,
            });
            journal.entries.push(JournalItem {
                fingerprint,
                quarantine_path,
                original_parent_identity: None,
                quarantine_parent_identity: None,
            });
        }
        let transaction = self.connection.transaction()?;
        if transaction.execute(
            "UPDATE reviews SET consumed=1 WHERE token=? AND consumed=0",
            [token],
        )? != 1
        {
            return Err(AtlasError::Invalid(
                "Cette sélection a déjà été utilisée".into(),
            ));
        }
        transaction.execute("INSERT INTO operations(id,created_unix,status,report_json,journal_json) VALUES (?,?,?,?,?)", params![report.id, report.created_unix as i64, report.status, serde_json::to_string(&report)?, serde_json::to_string(&journal)?])?;
        transaction.commit()?;
        self.execute_journal(&mut report, &mut journal, cancel)?;
        Ok(report)
    }
    pub fn restore(&mut self, id: &str) -> Result<OperationReport> {
        self.restore_with_cancel(id, &AtomicBool::new(false))
    }
    pub fn restore_with_cancel(
        &mut self,
        id: &str,
        cancel: &AtomicBool,
    ) -> Result<OperationReport> {
        if !self.mutation_supported() {
            return Err(AtlasError::Invalid(MUTATION_UNAVAILABLE_REASON.into()));
        }
        let (original, original_journal) = self.read_operation(id)?;
        if original.kind != "quarantine" {
            return Err(AtlasError::Invalid(
                "Cette opération n'est pas une mise en quarantaine".into(),
            ));
        }
        let mut journal = OperationJournal {
            root: original_journal.root,
            root_identity: original_journal.root_identity,
            source_operation: Some(id.into()),
            entries: Vec::new(),
        };
        let mut report = OperationReport {
            id: uuid::Uuid::new_v4().to_string(),
            kind: "restore".into(),
            status: "running".into(),
            items: Vec::new(),
            logical_bytes: 0,
            space_freed_bytes: 0,
            created_unix: unix_now(),
        };
        for (item, entry) in original.items.into_iter().zip(original_journal.entries) {
            if item.state == "quarantined" {
                report.items.push(OperationItem {
                    state: "pending".into(),
                    error: None,
                    ..item
                });
                journal.entries.push(entry);
            }
        }
        if report.items.is_empty() {
            return Err(AtlasError::Invalid(
                "Aucun fichier de cette opération n'est encore en quarantaine".into(),
            ));
        }
        self.connection.execute("INSERT INTO operations(id,created_unix,status,report_json,journal_json) VALUES (?,?,?,?,?)", params![report.id, report.created_unix as i64, report.status, serde_json::to_string(&report)?, serde_json::to_string(&journal)?])?;
        self.execute_journal(&mut report, &mut journal, cancel)?;
        Ok(report)
    }
    pub fn list(&self) -> Result<Vec<OperationReport>> {
        let mut statement = self
            .connection
            .prepare("SELECT report_json FROM operations ORDER BY created_unix DESC LIMIT 500")?;
        let json = statement
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        json.into_iter()
            .map(|s| serde_json::from_str(&s).map_err(AtlasError::from))
            .collect()
    }
    fn read_operation(&self, id: &str) -> Result<(OperationReport, OperationJournal)> {
        let value: Option<(String, Option<String>)> = self
            .connection
            .query_row(
                "SELECT report_json,journal_json FROM operations WHERE id=?",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (report, journal) =
            value.ok_or_else(|| AtlasError::Invalid("Opération introuvable".into()))?;
        let journal = journal.ok_or_else(|| {
            AtlasError::Invalid(
                "Cette ancienne opération ne possède pas de journal sécurisé".into(),
            )
        })?;
        let report: OperationReport = serde_json::from_str(&report)?;
        let journal: OperationJournal = serde_json::from_str(&journal)?;
        if report.items.len() != journal.entries.len() || report.items.len() > 500 {
            return Err(AtlasError::Invalid(
                "Le journal d'opération est incohérent".into(),
            ));
        }
        Ok((report, journal))
    }
    fn persist_operation(
        &self,
        report: &OperationReport,
        journal: &OperationJournal,
    ) -> Result<()> {
        // FULL synchronous + WAL commits persist the intent before the native move is attempted.
        self.connection.execute(
            "UPDATE operations SET status=?,report_json=?,journal_json=? WHERE id=?",
            params![
                report.status,
                serde_json::to_string(report)?,
                serde_json::to_string(journal)?,
                report.id
            ],
        )?;
        Ok(())
    }
    fn execute_journal(
        &mut self,
        report: &mut OperationReport,
        journal: &mut OperationJournal,
        cancel: &AtomicBool,
    ) -> Result<()> {
        for index in 0..journal.entries.len() {
            if cancel.load(Ordering::Relaxed) {
                for item in report.items.iter_mut().skip(index) {
                    item.state = "cancelled".into();
                    item.error =
                        Some("Cet élément n'a pas été déplacé : l'opération a été annulée".into());
                }
                break;
            }
            let outcome = self.execute_item(report, journal, index);
            match outcome {
                Ok(()) => {
                    report.items[index].state = if report.kind == "restore" {
                        "restored"
                    } else {
                        "quarantined"
                    }
                    .into();
                    report.logical_bytes = report
                        .logical_bytes
                        .saturating_add(journal.entries[index].fingerprint.bytes);
                }
                Err(error) => {
                    report.items[index].state = "failed".into();
                    report.items[index].error = Some(error.to_string());
                }
            }
            self.persist_operation(report, journal)?;
        }
        report.status = completion_status(report).into();
        self.persist_with_source(report, journal)?;
        Ok(())
    }
    #[cfg(windows)]
    fn execute_item(
        &self,
        report: &mut OperationReport,
        journal: &mut OperationJournal,
        index: usize,
    ) -> Result<()> {
        let entry = &journal.entries[index];
        let original = Path::new(&entry.fingerprint.path);
        if !original.starts_with(Path::new(&journal.root)) || original.starts_with(&self.state_dir)
        {
            return Err(AtlasError::Invalid(
                "Le chemin d'origine ne respecte plus le périmètre autorisé".into(),
            ));
        }
        if let Some(reason) = protected_reason(original) {
            return Err(AtlasError::Invalid(reason));
        }
        let quarantine_operation = journal.source_operation.as_deref().unwrap_or(&report.id);
        let expected_quarantine_root = original
            .parent()
            .ok_or_else(|| AtlasError::Invalid("Dossier d'origine manquant".into()))?
            .join(".atlas-quarantine")
            .join(quarantine_operation);
        let relative = Path::new(&entry.quarantine_path)
            .strip_prefix(&expected_quarantine_root)
            .map_err(|_| AtlasError::Invalid("Le chemin de quarantaine est incohérent".into()))?;
        let components: Vec<_> = relative.components().collect();
        if uuid::Uuid::parse_str(quarantine_operation).is_err()
            || components.len() != 2
            || uuid::Uuid::parse_str(&components[0].as_os_str().to_string_lossy()).is_err()
            || components[1].as_os_str() != "item.atlas"
        {
            return Err(AtlasError::Invalid(
                "Le journal ne désigne pas un fichier de quarantaine valide".into(),
            ));
        }
        let source = if report.kind == "restore" {
            Path::new(&entry.quarantine_path)
        } else {
            original
        };
        let destination = if report.kind == "restore" {
            original
        } else {
            Path::new(&entry.quarantine_path)
        };
        // Restore requires both parent identities recorded before the original move.
        if report.kind == "restore"
            && (entry.original_parent_identity.is_none()
                || entry.quarantine_parent_identity.is_none())
        {
            return Err(AtlasError::Invalid(
                "L'identité des dossiers de cette quarantaine n'est pas connue".into(),
            ));
        }
        let prepared = native::prepare_move(
            &entry.fingerprint,
            source,
            destination,
            Path::new(&journal.root),
            &journal.root_identity,
            if report.kind == "restore" {
                entry.original_parent_identity.as_deref()
            } else {
                None
            },
            if report.kind == "restore" {
                entry.quarantine_parent_identity.as_deref()
            } else {
                None
            },
        )?;
        journal.entries[index].original_parent_identity =
            Some(prepared.original_parent_identity.clone());
        journal.entries[index].quarantine_parent_identity =
            Some(prepared.quarantine_parent_identity.clone());
        report.items[index].state = "moving".into();
        self.persist_operation(report, journal)?;
        prepared.execute()
    }
    #[cfg(not(windows))]
    fn execute_item(
        &self,
        _report: &mut OperationReport,
        _journal: &mut OperationJournal,
        _index: usize,
    ) -> Result<()> {
        Err(AtlasError::Invalid(MUTATION_UNAVAILABLE_REASON.into()))
    }
    fn persist_with_source(
        &mut self,
        restored: &OperationReport,
        journal: &OperationJournal,
    ) -> Result<()> {
        let Some(id) = journal.source_operation.as_deref() else {
            return self.persist_operation(restored, journal);
        };
        let (mut original, original_journal) = self.read_operation(id)?;
        for restored_item in restored
            .items
            .iter()
            .filter(|item| item.state == "restored")
        {
            if let Some(item) = original.items.iter_mut().find(|item| {
                item.original_path == restored_item.original_path
                    && item.quarantine_path == restored_item.quarantine_path
            }) {
                item.state = "restored".into();
                item.error = None;
            }
        }
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "UPDATE operations SET status=?,report_json=?,journal_json=? WHERE id=?",
            params![
                restored.status,
                serde_json::to_string(restored)?,
                serde_json::to_string(journal)?,
                restored.id
            ],
        )?;
        transaction.execute(
            "UPDATE operations SET status=?,report_json=?,journal_json=? WHERE id=?",
            params![
                original.status,
                serde_json::to_string(&original)?,
                serde_json::to_string(&original_journal)?,
                original.id
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }
    fn reconcile_interrupted(&mut self) -> Result<()> {
        let ids: Vec<String> = self
            .connection
            .prepare(
                "SELECT id FROM operations WHERE status='running' AND journal_json IS NOT NULL",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<std::result::Result<_, _>>()?;
        for id in ids {
            let (mut report, journal) = self.read_operation(&id)?;
            report.logical_bytes = 0;
            for (item, entry) in report.items.iter_mut().zip(&journal.entries) {
                let original = observed_identity(
                    Path::new(&entry.fingerprint.path),
                    &entry.fingerprint,
                    entry.original_parent_identity.as_deref(),
                    &journal,
                );
                let quarantined = observed_identity(
                    Path::new(&entry.quarantine_path),
                    &entry.fingerprint,
                    entry.quarantine_parent_identity.as_deref(),
                    &journal,
                );
                item.state = match (original, quarantined) {
                    (ObservedIdentity::Missing, ObservedIdentity::Matches) => "quarantined",
                    (ObservedIdentity::Matches, ObservedIdentity::Missing)
                        if report.kind == "restore" =>
                    {
                        "restored"
                    }
                    (ObservedIdentity::Matches, ObservedIdentity::Missing) => "failed",
                    _ => "uncertain",
                }
                .into();
                item.error = Some(match item.state.as_str() {
                    "quarantined" => "L'opération a été interrompue ; l'identité du fichier a été retrouvée en quarantaine.",
                    "restored" => "L'opération a été interrompue ; l'identité du fichier a été retrouvée à son emplacement d'origine.",
                    "failed" => "L'opération a été interrompue ; le fichier d'origine est encore présent et n'a pas été déplacé.",
                    _ => "L'opération a été interrompue et l'emplacement du fichier ne peut pas être établi avec certitude. Aucun déplacement automatique n'a été effectué.",
                }.into());
                if item.state == "quarantined" && report.kind == "quarantine"
                    || item.state == "restored" && report.kind == "restore"
                {
                    report.logical_bytes =
                        report.logical_bytes.saturating_add(entry.fingerprint.bytes);
                }
            }
            report.status = "interrupted".into();
            self.persist_with_source(&report, &journal)?;
        }
        Ok(())
    }
}

fn completion_status(report: &OperationReport) -> &'static str {
    let succeeded = report
        .items
        .iter()
        .filter(|item| item.state == "quarantined" || item.state == "restored")
        .count();
    if succeeded == report.items.len() {
        "completed"
    } else if succeeded > 0 {
        "partial"
    } else if report.items.iter().all(|item| item.state == "cancelled") {
        "cancelled"
    } else {
        "failed"
    }
}
enum ObservedIdentity {
    Matches,
    Missing,
    Other,
}
fn observed_identity(
    path: &Path,
    expected: &Fingerprint,
    parent_identity: Option<&str>,
    journal: &OperationJournal,
) -> ObservedIdentity {
    if reject_links_in_existing_path(path).is_err() {
        return ObservedIdentity::Other;
    }
    if fs::symlink_metadata(&journal.root)
        .ok()
        .and_then(|metadata| physical_identity(Path::new(&journal.root), &metadata))
        .as_deref()
        != Some(journal.root_identity.as_str())
    {
        return ObservedIdentity::Other;
    }
    if let Some(expected_parent) = parent_identity {
        if path
            .parent()
            .and_then(|parent| {
                fs::symlink_metadata(parent)
                    .ok()
                    .and_then(|metadata| physical_identity(parent, &metadata))
            })
            .as_deref()
            != Some(expected_parent)
        {
            return ObservedIdentity::Other;
        }
    }
    match fingerprint(path) {
        Ok(actual)
            if actual.identity == expected.identity
                && actual.bytes == expected.bytes
                && actual.modified_seconds == expected.modified_seconds
                && actual.modified_nanos == expected.modified_nanos =>
        {
            ObservedIdentity::Matches
        }
        Err(AtlasError::Io(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            ObservedIdentity::Missing
        }
        _ => ObservedIdentity::Other,
    }
}

fn fingerprint(path: &Path) -> Result<Fingerprint> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || is_reparse_point(&metadata) {
        return Err(AtlasError::Invalid(
            "Seuls les fichiers ordinaires peuvent être examinés ; dossiers et liens sont refusés"
                .into(),
        ));
    }
    let identity = physical_identity(path, &metadata).ok_or_else(|| {
        AtlasError::Invalid("L'identité physique du fichier est indisponible".into())
    })?;
    let modified = metadata
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map_err(|_| AtlasError::Invalid("Date du fichier invalide".into()))?;
    Ok(Fingerprint {
        path: path.to_string_lossy().into_owned(),
        identity,
        bytes: metadata.len(),
        modified_seconds: modified.as_secs(),
        modified_nanos: modified.subsec_nanos(),
    })
}
pub fn reject_links_in_existing_path(path: &Path) -> Result<()> {
    for ancestor in path.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if is_reparse_point(&metadata) || metadata.file_type().is_symlink() => {
                return Err(AtlasError::Invalid(
                    "Un lien ou une jonction dans ce chemin empêche une opération sûre".into(),
                ))
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
pub fn protected_reason(path: &Path) -> Option<String> {
    let blocked = [
        "windows",
        "winnt",
        "system32",
        "syswow64",
        "winsxs",
        "boot",
        "efi",
        "recovery",
        "bootmgr",
        "ntldr",
        "ntdetect.com",
        "boot.ini",
        "pagefile.sys",
        "hiberfil.sys",
        "swapfile.sys",
        "system volume information",
        "$recycle.bin",
        "program files",
        "program files (x86)",
        "programdata",
        ".atlas-quarantine",
        "saved games",
        "savegames",
        "saves",
        "save",
        "backups",
        "backup",
        ".ssh",
        ".gnupg",
    ];
    for component in path.components() {
        let lower = component.as_os_str().to_string_lossy().to_lowercase();
        if blocked.contains(&lower.as_str()) {
            return Some("Cet emplacement contient potentiellement des composants système, des sauvegardes ou des données partagées. Il est protégé.".into());
        }
    }
    #[cfg(windows)]
    {
        static WINDOWS_ROOT: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        let system_root = WINDOWS_ROOT.get_or_init(|| {
            crate::windows::system_directory()
                .ok()
                .and_then(|directory| {
                    directory
                        .parent()
                        .and_then(|parent| fs::canonicalize(parent).ok())
                })
        });
        if let Some(root) = system_root {
            let value = path.to_string_lossy().to_lowercase();
            let root = root.to_string_lossy().to_lowercase();
            if value == root || value.starts_with(&format!("{}\\", root.trim_end_matches('\\'))) {
                return Some("Les fichiers de l'installation Windows sont protégés".into());
            }
        }
    }
    #[cfg(unix)]
    if [
        "/proc", "/sys", "/dev", "/etc", "/boot", "/usr", "/bin", "/sbin", "/lib", "/lib64",
    ]
    .iter()
    .any(|prefix| path.starts_with(prefix))
    {
        return Some("Les composants du système sont protégés".into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn fixture() -> (TempDir, TempDir, PathBuf, RecoveryStore) {
        let files = TempDir::new().unwrap();
        let state = TempDir::new().unwrap();
        let file = files.path().join("reviewed.bin");
        fs::write(&file, b"verified fixture contents").unwrap();
        let store = RecoveryStore::open(state.path().join("recovery")).unwrap();
        (files, state, fs::canonicalize(file).unwrap(), store)
    }
    fn identity_of(path: &Path) -> String {
        physical_identity(path, &fs::symlink_metadata(path).unwrap()).unwrap()
    }
    fn running_intent(
        store: &RecoveryStore,
        root: &Path,
        file: &Path,
        kind: &str,
        source_operation: Option<String>,
    ) -> (OperationReport, OperationJournal) {
        let root = fs::canonicalize(root).unwrap();
        let quarantine_parent = root
            .join(".atlas-quarantine")
            .join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&quarantine_parent).unwrap();
        let quarantine = quarantine_parent
            .join("item.atlas")
            .to_string_lossy()
            .into_owned();
        let fingerprint = fingerprint(file).unwrap();
        let report = OperationReport {
            id: uuid::Uuid::new_v4().to_string(),
            kind: kind.into(),
            status: "running".into(),
            items: vec![OperationItem {
                original_path: fingerprint.path.clone(),
                quarantine_path: Some(quarantine.clone()),
                state: "moving".into(),
                error: None,
            }],
            logical_bytes: 0,
            space_freed_bytes: 0,
            created_unix: unix_now(),
        };
        let journal = OperationJournal {
            root: root.to_string_lossy().into_owned(),
            root_identity: identity_of(&root),
            source_operation,
            entries: vec![JournalItem {
                original_parent_identity: Some(identity_of(file.parent().unwrap())),
                quarantine_parent_identity: Some(identity_of(&quarantine_parent)),
                fingerprint,
                quarantine_path: quarantine,
            }],
        };
        store.connection.execute("INSERT INTO operations(id,created_unix,status,report_json,journal_json) VALUES (?,?,?,?,?)", params![report.id, report.created_unix as i64, report.status, serde_json::to_string(&report).unwrap(), serde_json::to_string(&journal).unwrap()]).unwrap();
        (report, journal)
    }

    #[test]
    fn interrupted_intent_before_move_records_unchanged_file_without_mutation() {
        let (files, state, file, store) = fixture();
        let (report, _) = running_intent(&store, files.path(), &file, "quarantine", None);
        drop(store);
        let store = RecoveryStore::open(state.path().join("recovery")).unwrap();
        let recovered = store
            .list()
            .unwrap()
            .into_iter()
            .find(|value| value.id == report.id)
            .unwrap();
        assert_eq!(recovered.status, "interrupted");
        assert_eq!(recovered.items[0].state, "failed");
        assert_eq!(recovered.logical_bytes, 0);
        assert_eq!(fs::read(&file).unwrap(), b"verified fixture contents");
    }
    #[test]
    fn interrupted_intent_after_move_reconciles_identity_and_reports_zero_freed() {
        let (files, state, file, store) = fixture();
        let (report, journal) = running_intent(&store, files.path(), &file, "quarantine", None);
        fs::rename(&file, &journal.entries[0].quarantine_path).unwrap();
        drop(store);
        let store = RecoveryStore::open(state.path().join("recovery")).unwrap();
        let recovered = store
            .list()
            .unwrap()
            .into_iter()
            .find(|value| value.id == report.id)
            .unwrap();
        assert_eq!(recovered.status, "interrupted");
        assert_eq!(recovered.items[0].state, "quarantined");
        assert_eq!(
            recovered.logical_bytes,
            b"verified fixture contents".len() as u64
        );
        assert_eq!(recovered.space_freed_bytes, 0);
        assert_eq!(
            fs::read(&journal.entries[0].quarantine_path).unwrap(),
            b"verified fixture contents"
        );
    }
    #[test]
    fn interrupted_ambiguous_locations_are_preserved_and_never_moved() {
        let (files, state, file, store) = fixture();
        let (report, journal) = running_intent(&store, files.path(), &file, "quarantine", None);
        fs::rename(&file, &journal.entries[0].quarantine_path).unwrap();
        fs::write(&file, b"replacement must survive").unwrap();
        drop(store);
        let store = RecoveryStore::open(state.path().join("recovery")).unwrap();
        let recovered = store
            .list()
            .unwrap()
            .into_iter()
            .find(|value| value.id == report.id)
            .unwrap();
        assert_eq!(recovered.items[0].state, "uncertain");
        assert_eq!(recovered.logical_bytes, 0);
        assert_eq!(fs::read(&file).unwrap(), b"replacement must survive");
        assert_eq!(
            fs::read(&journal.entries[0].quarantine_path).unwrap(),
            b"verified fixture contents"
        );
    }
    #[test]
    fn interrupted_restore_and_original_report_are_finalized_together() {
        let (files, state, file, store) = fixture();
        let (mut quarantine, journal) =
            running_intent(&store, files.path(), &file, "quarantine", None);
        quarantine.status = "completed".into();
        quarantine.items[0].state = "quarantined".into();
        store.persist_operation(&quarantine, &journal).unwrap();
        let restore = OperationReport {
            id: uuid::Uuid::new_v4().to_string(),
            kind: "restore".into(),
            status: "running".into(),
            items: vec![OperationItem {
                state: "moving".into(),
                ..quarantine.items[0].clone()
            }],
            logical_bytes: 0,
            space_freed_bytes: 0,
            created_unix: unix_now(),
        };
        let restore_journal = OperationJournal {
            source_operation: Some(quarantine.id.clone()),
            ..journal
        };
        store.connection.execute("INSERT INTO operations(id,created_unix,status,report_json,journal_json) VALUES (?,?,?,?,?)", params![restore.id, restore.created_unix as i64, restore.status, serde_json::to_string(&restore).unwrap(), serde_json::to_string(&restore_journal).unwrap()]).unwrap();
        drop(store);
        let store = RecoveryStore::open(state.path().join("recovery")).unwrap();
        let reports = store.list().unwrap();
        assert_eq!(
            reports
                .iter()
                .find(|report| report.id == restore.id)
                .unwrap()
                .items[0]
                .state,
            "restored"
        );
        assert_eq!(
            reports
                .iter()
                .find(|report| report.id == quarantine.id)
                .unwrap()
                .items[0]
                .state,
            "restored"
        );
        assert_eq!(fs::read(file).unwrap(), b"verified fixture contents");
    }
    #[test]
    fn durable_cancelled_plan_cannot_be_reused() {
        let (files, _state, file, mut store) = fixture();
        let plan = store
            .preview(&[file.to_string_lossy().into_owned()], files.path())
            .unwrap();
        // The journal contract consumes a plan exactly once, even when the operation is cancelled.
        store
            .connection
            .execute("UPDATE reviews SET consumed=1 WHERE token=?", [&plan.token])
            .unwrap();
        assert!(store.validate_review(&plan.token).is_err());
        assert_eq!(fs::read(file).unwrap(), b"verified fixture contents");
    }
    #[test]
    fn boot_system_and_personal_saves_are_always_protected() {
        for value in [
            "/disk/Boot/BCD",
            "/disk/EFI/boot/loader.efi",
            "/disk/bootmgr",
            "/disk/hiberfil.sys",
            "/disk/WINNT/System32/core.dll",
            "/disk/saves/player.dat",
            "/disk/backups/archive.zip",
        ] {
            assert!(protected_reason(Path::new(value)).is_some(), "{value}");
        }
        assert!(protected_reason(Path::new("/disk/documents/my-letter.txt")).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn windows_handle_bound_quarantine_restore_roundtrip_is_durable() {
        let (files, state, file, mut store) = fixture();
        let plan = store
            .preview(&[file.to_string_lossy().into_owned()], files.path())
            .unwrap();
        assert!(store.mutation_supported());
        let quarantined = store.quarantine(&plan.token).unwrap();
        assert_eq!(quarantined.status, "completed", "{:?}", quarantined.items);
        assert!(!file.exists());
        assert_eq!(quarantined.space_freed_bytes, 0);
        assert_eq!(
            fs::read(quarantined.items[0].quarantine_path.as_ref().unwrap()).unwrap(),
            b"verified fixture contents"
        );
        assert!(store.quarantine(&plan.token).is_err());
        drop(store);
        let mut store = RecoveryStore::open(state.path().join("recovery")).unwrap();
        let restored = store.restore(&quarantined.id).unwrap();
        assert_eq!(restored.status, "completed", "{:?}", restored.items);
        assert_eq!(fs::read(&file).unwrap(), b"verified fixture contents");
        assert_eq!(
            store.read_operation(&quarantined.id).unwrap().0.items[0].state,
            "restored"
        );
        assert!(store.restore(&quarantined.id).is_err());
    }
    #[cfg(windows)]
    #[test]
    fn windows_restore_never_overwrites_conflict_and_can_be_retried() {
        let (files, _state, file, mut store) = fixture();
        let plan = store
            .preview(&[file.to_string_lossy().into_owned()], files.path())
            .unwrap();
        let quarantined = store.quarantine(&plan.token).unwrap();
        assert_eq!(quarantined.status, "completed", "{:?}", quarantined.items);
        fs::write(&file, b"new document").unwrap();
        let restore = store.restore(&quarantined.id).unwrap();
        assert_eq!(restore.status, "failed");
        assert_eq!(fs::read(&file).unwrap(), b"new document");
        assert_eq!(
            fs::read(quarantined.items[0].quarantine_path.as_ref().unwrap()).unwrap(),
            b"verified fixture contents"
        );
        fs::remove_file(&file).unwrap();
        let retry = store.restore(&quarantined.id).unwrap();
        assert_eq!(retry.status, "completed", "{:?}", retry.items);
        assert_eq!(fs::read(&file).unwrap(), b"verified fixture contents");
    }
    #[cfg(windows)]
    #[test]
    fn windows_review_rejects_hardlinks_and_locked_writer() {
        use std::os::windows::fs::OpenOptionsExt;
        let (files, _state, file, mut store) = fixture();
        fs::hard_link(&file, files.path().join("alias.bin")).unwrap();
        assert!(store
            .preview(&[file.to_string_lossy().into_owned()], files.path())
            .is_err());
        fs::remove_file(files.path().join("alias.bin")).unwrap();
        let writer = fs::OpenOptions::new()
            .write(true)
            .share_mode(1)
            .open(&file)
            .unwrap();
        assert!(store
            .preview(&[file.to_string_lossy().into_owned()], files.path())
            .is_err());
        drop(writer);
        assert!(store
            .preview(&[file.to_string_lossy().into_owned()], files.path())
            .is_ok());
    }
    #[cfg(windows)]
    #[test]
    fn windows_changed_selection_and_cancelled_move_leave_files_untouched() {
        let (files, _state, file, mut store) = fixture();
        let plan = store
            .preview(&[file.to_string_lossy().into_owned()], files.path())
            .unwrap();
        fs::write(&file, b"changed selection").unwrap();
        assert!(store.quarantine(&plan.token).is_err());
        let plan = store
            .preview(&[file.to_string_lossy().into_owned()], files.path())
            .unwrap();
        let cancelled = store
            .quarantine_with_cancel(&plan.token, &AtomicBool::new(true))
            .unwrap();
        assert_eq!(cancelled.status, "cancelled");
        assert_eq!(cancelled.items[0].state, "cancelled");
        assert_eq!(fs::read(file).unwrap(), b"changed selection");
    }
    #[cfg(windows)]
    #[test]
    fn windows_restore_refuses_recreated_original_directory_identity() {
        let (files, _state, _file, mut store) = fixture();
        let parent = files.path().join("documents");
        fs::create_dir(&parent).unwrap();
        let file = parent.join("old.txt");
        fs::write(&file, b"old document").unwrap();
        let plan = store
            .preview(&[file.to_string_lossy().into_owned()], files.path())
            .unwrap();
        let quarantined = store.quarantine(&plan.token).unwrap();
        assert_eq!(quarantined.status, "completed", "{:?}", quarantined.items);
        let old_parent = files.path().join("previous-documents");
        fs::rename(&parent, &old_parent).unwrap();
        fs::create_dir(&parent).unwrap();
        fs::rename(
            old_parent.join(".atlas-quarantine"),
            parent.join(".atlas-quarantine"),
        )
        .unwrap();
        let restored = store.restore(&quarantined.id).unwrap();
        assert_eq!(restored.status, "failed");
        assert!(!file.exists());
        assert_eq!(
            fs::read(quarantined.items[0].quarantine_path.as_ref().unwrap()).unwrap(),
            b"old document"
        );
    }
    #[cfg(windows)]
    #[test]
    fn windows_junction_substitution_is_rejected_before_any_move() {
        let (files, _state, _file, mut store) = fixture();
        let directory = files.path().join("selected-folder");
        fs::create_dir(&directory).unwrap();
        let file = directory.join("choice.bin");
        fs::write(&file, b"selected file").unwrap();
        let plan = store
            .preview(&[file.to_string_lossy().into_owned()], files.path())
            .unwrap();
        let preserved = files.path().join("preserved-folder");
        fs::rename(&directory, &preserved).unwrap();
        fs::create_dir(&directory).unwrap();
        let outside = TempDir::new().unwrap();
        fs::write(outside.path().join("choice.bin"), b"outside file").unwrap();
        native::fixture_junction(&directory, &fs::canonicalize(outside.path()).unwrap()).unwrap();
        assert!(store.quarantine(&plan.token).is_err());
        assert_eq!(
            fs::read(preserved.join("choice.bin")).unwrap(),
            b"selected file"
        );
        assert_eq!(
            fs::read(outside.path().join("choice.bin")).unwrap(),
            b"outside file"
        );
        fs::remove_dir(directory).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn windows_system_attribute_is_protected_independently_of_filename() {
        let (files, _state, file, mut store) = fixture();
        native::fixture_system_attribute(&file, true).unwrap();
        let result = store.preview(&[file.to_string_lossy().into_owned()], files.path());
        native::fixture_system_attribute(&file, false).unwrap();
        assert!(result.is_err());
        assert_eq!(fs::read(file).unwrap(), b"verified fixture contents");
    }
    #[cfg(windows)]
    #[test]
    fn windows_locked_parent_cannot_be_replaced_or_turned_into_a_junction() {
        let (files, _state, _file, _store) = fixture();
        let folder = fs::canonicalize(files.path()).unwrap().join("selected");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("file.txt");
        fs::write(&file, b"pinned fixture").unwrap();
        let expected = fingerprint(&file).unwrap();
        let root = fs::canonicalize(files.path()).unwrap();
        let destination = folder
            .join(".atlas-quarantine")
            .join(uuid::Uuid::new_v4().to_string())
            .join(uuid::Uuid::new_v4().to_string())
            .join("item.atlas");
        let prepared = native::prepare_move(
            &expected,
            &file,
            &destination,
            &root,
            &identity_of(&root),
            None,
            None,
        )
        .unwrap();
        assert!(fs::rename(&folder, root.join("replaced")).is_err());
        let outside = TempDir::new().unwrap();
        let rejected_reparse_write = native::fixture_junction(
            destination.parent().unwrap(),
            &fs::canonicalize(outside.path()).unwrap(),
        )
        .unwrap_err();
        match rejected_reparse_write {
            AtlasError::Io(error) => assert_eq!(
                error.raw_os_error(),
                Some(32),
                "a sharing violation must occur before issuing the reparse IOCTL"
            ),
            other => panic!("unexpected error: {other}"),
        }
        prepared.execute().unwrap();
        assert!(!file.exists());
        assert_eq!(fs::read(destination).unwrap(), b"pinned fixture");
    }
    #[cfg(windows)]
    #[test]
    fn windows_dos_subdirectory_alias_is_rejected_before_preparing_a_move() {
        let (files, _state, file, _store) = fixture();
        let other = TempDir::new().unwrap();
        fs::write(other.path().join("reviewed.bin"), b"other volume namespace").unwrap();
        let alias = native::FixtureDriveAlias::create(files.path()).unwrap();
        let root = alias.root();
        assert_eq!(
            fs::read(root.join("reviewed.bin")).unwrap(),
            b"verified fixture contents",
            "the fixture must establish a functioning DOS alias"
        );
        let relative_destination = PathBuf::from(".atlas-quarantine")
            .join(uuid::Uuid::new_v4().to_string())
            .join(uuid::Uuid::new_v4().to_string())
            .join("item.atlas");
        let destination = root.join(&relative_destination);
        let prepared = native::prepare_move(
            &fingerprint(&file).unwrap(),
            &root.join("reviewed.bin"),
            &destination,
            &root,
            &identity_of(&fs::canonicalize(files.path()).unwrap()),
            None,
            None,
        );
        assert!(prepared.is_err());
        assert_eq!(fs::read(file).unwrap(), b"verified fixture contents");
        assert!(!files.path().join(relative_destination).exists());
        assert_eq!(
            fs::read(other.path().join("reviewed.bin")).unwrap(),
            b"other volume namespace"
        );
    }
    #[cfg(windows)]
    #[test]
    fn windows_symbolic_link_substitution_is_rejected_before_any_move() {
        let (files, _state, _file, mut store) = fixture();
        let folder = files.path().join("selected-folder");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("file.txt");
        fs::write(&file, b"selected contents").unwrap();
        let plan = store
            .preview(&[file.to_string_lossy().into_owned()], files.path())
            .unwrap();
        let preserved = files.path().join("preserved-folder");
        fs::rename(&folder, &preserved).unwrap();
        let outside = TempDir::new().unwrap();
        fs::write(outside.path().join("file.txt"), b"outside contents").unwrap();
        std::os::windows::fs::symlink_dir(outside.path(), &folder).unwrap();
        assert!(
            is_reparse_point(&fs::symlink_metadata(&folder).unwrap()),
            "the fixture must create a genuine reparse point"
        );
        assert!(store.quarantine(&plan.token).is_err());
        assert_eq!(
            fs::read(preserved.join("file.txt")).unwrap(),
            b"selected contents"
        );
        assert_eq!(
            fs::read(outside.path().join("file.txt")).unwrap(),
            b"outside contents"
        );
        fs::remove_dir(folder).unwrap();
    }
}
