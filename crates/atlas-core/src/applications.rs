//! Verified installation metadata and monitored official-uninstaller execution.
//! Registered commands never pass through a shell. MSIX uses a fixed platform script
//! and a strictly validated package identity supplied separately through the environment.
// Private Windows command/manifest helpers are compiled on Linux for portable fixture
// tests, while the public non-Windows inventory deliberately reports unsupported.
#![cfg_attr(not(windows), allow(dead_code))]
use crate::platform::Volume;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledApplication {
    pub id: String,
    pub name: String,
    pub publisher: Option<String>,
    pub version: Option<String>,
    pub install_location: Option<String>,
    pub size_bytes: Option<u64>,
    pub size_source: Option<String>,
    pub platform: String,
    pub volume_ids: Vec<String>,
    pub uninstall_available: bool,
    pub uninstall_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Inventory {
    pub applications: Vec<InstalledApplication>,
    pub games: Vec<InstalledApplication>,
    pub warnings: Vec<String>,
    pub supported: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UninstallPlan {
    pub id: String,
    pub app_id: String,
    pub name: String,
    pub method: String,
    pub command_description: String,
    pub warnings: Vec<String>,
    pub expires_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UninstallOutcome {
    pub status: String,
    pub message: String,
    /// Unknown until the official uninstaller has finished and reported its result.
    pub restart_required: Option<bool>,
    pub process_id: Option<u32>,
    pub exit_code: Option<i32>,
    /// Absence from accessible inventory is evidence, not proof that all traces vanished.
    pub inventory_presence: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UninstallReport {
    pub id: String,
    pub app_id: String,
    pub name: String,
    pub started_at: u64,
    pub finished_at: Option<u64>,
    pub outcome: UninstallOutcome,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeftoverCandidate {
    pub path: String,
    pub association: String,
    pub evidence: Vec<String>,
    pub risk: String,
    pub deletable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum UninstallAction {
    Executable {
        executable: PathBuf,
        arguments: Vec<String>,
    },
    Msi {
        product_code: String,
    },
    Steam {
        app_id: u64,
        executable: PathBuf,
    },
    Msix {
        package_full_name: String,
    },
}
#[derive(Clone)]
struct Record {
    app: InstalledApplication,
    action: Option<UninstallAction>,
}
struct PendingPlan {
    app_id: String,
    action: UninstallAction,
    expires_at: u64,
}
static PLANS: OnceLock<Mutex<HashMap<String, PendingPlan>>> = OnceLock::new();
static EVIDENCE_DATABASE: OnceLock<PathBuf> = OnceLock::new();
static PROCESS_SESSION: OnceLock<String> = OnceLock::new();
static ACTIVE_UNINSTALLS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

struct ActiveUninstall(String);
impl ActiveUninstall {
    fn acquire(app_id: &str) -> Result<Self, String> {
        let mut active = ACTIVE_UNINSTALLS
            .get_or_init(|| Mutex::new(HashSet::new()))
            .lock()
            .map_err(|_| "Le suivi des désinstallations est indisponible.".to_string())?;
        if !active.insert(app_id.to_owned()) {
            return Err("Une désinstallation de ce logiciel est déjà en cours. Terminez sa procédure officielle avant de recommencer.".into());
        }
        Ok(Self(app_id.to_owned()))
    }
}
impl Drop for ActiveUninstall {
    fn drop(&mut self) {
        if let Ok(mut active) = ACTIVE_UNINSTALLS
            .get_or_init(|| Mutex::new(HashSet::new()))
            .lock()
        {
            active.remove(&self.0);
        }
    }
}

fn process_session() -> &'static str {
    PROCESS_SESSION.get_or_init(|| uuid::Uuid::new_v4().to_string())
}

/// Only non-secret installation metadata and exact directory identity are saved.
/// No uninstall command, credential, personal-file enumeration or ownership inference.
pub struct EvidenceStore {
    connection: Connection,
}

impl EvidenceStore {
    pub fn open(path: &Path) -> Result<Self, String> {
        let connection = Connection::open(path)
            .map_err(|e| format!("L’historique de désinstallation est inaccessible : {e}"))?;
        connection
            .busy_timeout(std::time::Duration::from_secs(3))
            .map_err(|e| e.to_string())?;
        connection
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS installation_evidence (
            app_id TEXT PRIMARY KEY, app_json TEXT NOT NULL, canonical_directory TEXT,
            directory_identity TEXT, captured_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS installation_additional_evidence (
            app_id TEXT NOT NULL, canonical_directory TEXT NOT NULL,
            directory_identity TEXT NOT NULL, evidence_json TEXT NOT NULL,
            risk TEXT NOT NULL, captured_at INTEGER NOT NULL,
            PRIMARY KEY(app_id, canonical_directory)
        );
        CREATE TABLE IF NOT EXISTS uninstall_history (
            id TEXT PRIMARY KEY, session_id TEXT NOT NULL,
            started_at INTEGER NOT NULL, finished_at INTEGER, report_json TEXT NOT NULL
        );",
            )
            .map_err(|e| {
                format!("L’historique de désinstallation ne peut pas être préparé : {e}")
            })?;
        Ok(Self { connection })
    }

    pub fn capture(&self, app: &InstalledApplication) -> Result<(), String> {
        let (directory, identity) = if let Some(location) = &app.install_location {
            let supplied = Path::new(location);
            if supplied.is_absolute() && supplied.is_dir() {
                let (canonical, identity) = evidence_directory(supplied)?;
                let directory = canonical.to_str().ok_or_else(|| {
                    "Le chemin d’installation n’est pas représentable dans l’historique."
                        .to_string()
                })?;
                (Some(directory.to_owned()), Some(identity))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };
        let json = serde_json::to_string(app).map_err(|e| e.to_string())?;
        self.connection.execute("INSERT INTO installation_evidence
            (app_id, app_json, canonical_directory, directory_identity, captured_at) VALUES (?1, ?2, ?3, ?4, ?5)
            ON CONFLICT(app_id) DO UPDATE SET app_json=excluded.app_json,
            canonical_directory=excluded.canonical_directory, directory_identity=excluded.directory_identity,
            captured_at=excluded.captured_at", params![app.id, json, directory, identity, now()])
            .map_err(|e| format!("L’état précédant la désinstallation n’a pas pu être enregistré : {e}"))?;
        self.connection
            .execute(
                "DELETE FROM installation_additional_evidence WHERE app_id=?1",
                params![app.id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn capture_metadata_only(&self, app: &InstalledApplication) -> Result<(), String> {
        let json = serde_json::to_string(app).map_err(|e| e.to_string())?;
        self.connection.execute("INSERT INTO installation_evidence (app_id,app_json,canonical_directory,directory_identity,captured_at) VALUES (?1,?2,NULL,NULL,?3) ON CONFLICT(app_id) DO UPDATE SET app_json=excluded.app_json,canonical_directory=NULL,directory_identity=NULL,captured_at=excluded.captured_at", params![app.id,json,now()]).map_err(|e| format!("Les métadonnées précédant la désinstallation n’ont pas pu être enregistrées : {e}"))?;
        self.connection
            .execute(
                "DELETE FROM installation_additional_evidence WHERE app_id=?1",
                params![app.id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Accepts only paths derived from separately verified platform identities.
    /// This private writer is never exposed to frontend-supplied path attribution.
    fn capture_attributed_directory(
        &self,
        app_id: &str,
        path: &Path,
        evidence: &[String],
        risk: &str,
    ) -> Result<(), String> {
        let (canonical, identity) = evidence_directory(path)?;
        let path = canonical
            .to_str()
            .ok_or_else(|| "Le chemin associé n’est pas représentable.".to_string())?;
        let json = serde_json::to_string(evidence).map_err(|e| e.to_string())?;
        self.connection.execute("INSERT OR REPLACE INTO installation_additional_evidence (app_id, canonical_directory, directory_identity, evidence_json, risk, captured_at) VALUES (?1,?2,?3,?4,?5,?6)", params![app_id,path,identity,json,risk,now()]).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn applications(&self) -> Result<Vec<InstalledApplication>, String> {
        let mut statement = self
            .connection
            .prepare("SELECT app_json FROM installation_evidence ORDER BY captured_at DESC")
            .map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        rows.map(|json| {
            serde_json::from_str(&json.map_err(|e| e.to_string())?).map_err(|e| e.to_string())
        })
        .collect()
    }

    fn record_uninstall(&self, report: &UninstallReport) -> Result<(), String> {
        let json = serde_json::to_string(report).map_err(|e| e.to_string())?;
        self.connection.execute("INSERT INTO uninstall_history (id,session_id,started_at,finished_at,report_json) VALUES (?1,?2,?3,?4,?5) ON CONFLICT(id) DO UPDATE SET finished_at=excluded.finished_at,report_json=excluded.report_json", params![report.id, process_session(),report.started_at, report.finished_at, json]).map_err(|e| format!("Le rapport de désinstallation n’a pas pu être enregistré : {e}"))?;
        Ok(())
    }

    pub fn uninstall_history(&self) -> Result<Vec<UninstallReport>, String> {
        let mut statement = self.connection.prepare("SELECT session_id,report_json FROM uninstall_history ORDER BY started_at DESC,id DESC LIMIT 200").map_err(|e| e.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;
        rows.map(|row| {
            let (session, json) = row.map_err(|e| e.to_string())?;
            let mut report: UninstallReport = serde_json::from_str(&json).map_err(|e| e.to_string())?;
            if report.finished_at.is_none() && session != process_session() {
                report.outcome.status = "interrupted".into();
                report.outcome.message = "ATLAS a été arrêté avant de lire le résultat. Le désinstalleur peut avoir continué séparément ; son résultat reste inconnu. Actualisez l’inventaire avant toute nouvelle tentative.".into();
                report.outcome.restart_required = None;
            }
            Ok(report)
        }).collect()
    }

    pub fn candidates(
        &self,
        app_id: &str,
        still_installed: bool,
    ) -> Result<Vec<LeftoverCandidate>, String> {
        let evidence: Option<(Option<String>, Option<String>, u64)> = self.connection
            .query_row("SELECT canonical_directory, directory_identity, captured_at FROM installation_evidence WHERE app_id=?1",
                params![app_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .optional().map_err(|e| e.to_string())?;
        let mut candidates = Vec::new();
        if let Some((Some(directory), Some(saved_identity), _captured_at)) = evidence {
            if evidence_still_matches(&directory, &saved_identity)? {
                candidates.push(LeftoverCandidate { path: directory, association: "review_required".into(),
                    evidence: vec!["Emplacement exact enregistré lors de la préparation de la désinstallation.".into(),
                        "Le dossier conserve la même identité physique que lors de cette préparation.".into(),
                        if still_installed { "Le logiciel est encore détecté : ce dossier ne constitue pas un résidu confirmé.".into() }
                        else { "Cette entrée d’installation n’est plus détectée dans l’inventaire accessible. Cela ne confirme ni une désinstallation complète ni la propriété exclusive des fichiers.".into() }],
                    risk: "Ce dossier peut contenir des préférences, des sauvegardes ou des données utilisées par d’autres logiciels. Son contenu n’est jamais supprimé automatiquement.".into(),
                    deletable: false });
            }
        }
        let mut statement = self.connection.prepare("SELECT canonical_directory, directory_identity, evidence_json, risk FROM installation_additional_evidence WHERE app_id=?1 ORDER BY canonical_directory LIMIT 64").map_err(|e| e.to_string())?;
        let rows = statement
            .query_map(params![app_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (directory, identity, json, risk) = row.map_err(|e| e.to_string())?;
            if !evidence_still_matches(&directory, &identity)? {
                continue;
            }
            let mut evidence: Vec<String> =
                serde_json::from_str(&json).map_err(|e| e.to_string())?;
            evidence.push(
                "Le dossier conserve l’identité physique enregistrée avant la désinstallation."
                    .into(),
            );
            evidence.push(if still_installed { "Le logiciel est encore détecté : cet élément n’est pas un résidu confirmé.".into() } else { "L’entrée d’installation n’est plus détectée. Cette observation ne prouve pas que le contenu est inutile.".into() });
            candidates.push(LeftoverCandidate {
                path: directory,
                association: "review_required".into(),
                evidence,
                risk,
                deletable: false,
            });
        }
        Ok(candidates)
    }
}

fn evidence_directory(path: &Path) -> Result<(PathBuf, String), String> {
    if !path.is_absolute() {
        return Err("Un chemin associé doit être absolu.".into());
    }
    // Check the submitted namespace before canonicalisation, which alone hides links.
    for component in path.ancestors() {
        let metadata = std::fs::symlink_metadata(component).map_err(|e| e.to_string())?;
        if crate::scanner::is_reparse_point(&metadata) {
            return Err(
                "Un lien ou une jonction ne peut pas servir de preuve d’association à un logiciel."
                    .into(),
            );
        }
    }
    let canonical = path.canonicalize().map_err(|e| e.to_string())?;
    if canonical.parent().is_none() {
        return Err("La racine d’un volume n’est pas un dossier attribuable à un logiciel.".into());
    }
    let metadata = std::fs::symlink_metadata(&canonical).map_err(|e| e.to_string())?;
    if !metadata.is_dir() || crate::scanner::is_reparse_point(&metadata) {
        return Err("L’emplacement associé doit être un dossier ordinaire.".into());
    }
    let identity = crate::scanner::physical_identity(&canonical, &metadata)
        .ok_or_else(|| "L’identité du dossier associé n’a pas pu être vérifiée.".to_string())?;
    Ok((canonical, identity))
}

fn evidence_still_matches(directory: &str, saved_identity: &str) -> Result<bool, String> {
    let path = Path::new(directory);
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(format!(
                "Le dossier conservé dans l’historique n’est pas accessible : {error}"
            ))
        }
    };
    if !metadata.is_dir() || crate::scanner::is_reparse_point(&metadata) {
        return Err("L’ancien emplacement a été remplacé par un fichier ou un lien. Son association au logiciel n’est plus établie.".into());
    }
    let (_, current_identity) = evidence_directory(path)?;
    if current_identity != saved_identity {
        return Err("L’identité de l’ancien dossier d’installation a changé. ATLAS ne l’attribue pas au logiciel désinstallé.".into());
    }
    Ok(true)
}

pub fn configure_evidence_store(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("Le chemin de l’historique doit être absolu.".into());
    }
    let _ = EvidenceStore::open(path)?;
    if let Some(existing) = EVIDENCE_DATABASE.get() {
        return if existing == path {
            Ok(())
        } else {
            Err("L’historique de désinstallation est déjà configuré ailleurs.".into())
        };
    }
    EVIDENCE_DATABASE
        .set(path.to_owned())
        .map_err(|_| "L’historique a été configuré simultanément.".into())
}

fn evidence_store() -> Result<EvidenceStore, String> {
    let path = EVIDENCE_DATABASE.get().ok_or_else(|| {
        "L’historique précédant la désinstallation n’est pas configuré.".to_string()
    })?;
    EvidenceStore::open(path)
}

pub fn list_evidence_applications() -> Result<Vec<InstalledApplication>, String> {
    evidence_store()?.applications()
}
pub fn list_uninstall_history() -> Result<Vec<UninstallReport>, String> {
    evidence_store()?.uninstall_history()
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn installed_applications() -> Result<Inventory, String> {
    #[cfg(windows)]
    {
        let (records, mut warnings) = windows_records()?;
        let mut applications = Vec::new();
        let mut games = Vec::new();
        for record in records {
            if matches!(record.app.platform.as_str(), "steam" | "epic" | "xbox") {
                games.push(record.app);
            } else {
                applications.push(record.app);
            }
        }
        warnings.push("Les tailles déclarées par les installateurs sont des estimations. La présence d’un logiciel ne prouve pas sa dernière utilisation.".into());
        Ok(Inventory {
            applications,
            games,
            warnings,
            supported: true,
        })
    }
    #[cfg(not(windows))]
    {
        Ok(Inventory { applications: vec![], games: vec![], supported: false,
            warnings: vec!["L’inventaire des applications Windows nécessite une exécution sous Windows. Aucun logiciel simulé n’est affiché.".into()] })
    }
}

pub fn discover_games(volumes: &[Volume]) -> Result<Vec<InstalledApplication>, String> {
    #[cfg(windows)]
    {
        // A storage scan needs launcher identities, not a fresh registry/Store scan.
        let mut warnings = Vec::new();
        let mut records = steam_records(volumes, &mut warnings);
        records.extend(epic_records(volumes, &mut warnings));
        let mut games: Vec<_> = records.into_iter().map(|record| record.app).collect();
        games.extend(crate::games::discover_xbox_games(volumes).games);
        Ok(games)
    }
    #[cfg(not(windows))]
    {
        let _ = volumes;
        Ok(vec![])
    }
}

pub fn prepare_uninstall(app_id: &str) -> Result<UninstallPlan, String> {
    let record = lookup_record(app_id)?;
    let action = record.action.ok_or_else(|| {
        record.app.uninstall_reason.clone().unwrap_or_else(|| {
            "Aucune procédure de désinstallation vérifiée n’est disponible.".into()
        })
    })?;
    // Save the original directory before exposing the confirmation token. After the
    // official uninstaller removes its registry/launcher entry this proof remains.
    let store = evidence_store()?;
    let mut evidence_warnings = Vec::new();
    if let Err(error) = store.capture(&record.app) {
        // Protected Microsoft Store directories can be unreadable without elevation.
        // Official package removal is still possible; no directory attribution is saved.
        store.capture_metadata_only(&record.app)?;
        evidence_warnings.push(format!("L’identité du dossier d’installation n’a pas pu être enregistrée : {error}. Cet emplacement ne sera pas proposé comme résidu attribué."));
    }
    evidence_warnings.extend(capture_verified_data_locations(&store, &record.app));
    let (method, description) = match &action {
        UninstallAction::Executable { executable, .. } => (
            "official_executable",
            format!(
                "Lancer le désinstalleur officiel : {}",
                executable.display()
            ),
        ),
        UninstallAction::Msi { .. } => (
            "windows_installer",
            "Demander à Windows Installer de désinstaller ce produit.".into(),
        ),
        UninstallAction::Steam { .. } => (
            "steam",
            "Ouvrir la confirmation de désinstallation dans Steam.".into(),
        ),
        UninstallAction::Msix { .. } => (
            "windows_package_manager",
            "Demander à Windows de retirer cette application Microsoft Store pour votre compte."
                .into(),
        ),
    };
    let id = uuid::Uuid::new_v4().to_string();
    let expires_at = now().saturating_add(600);
    let mut plans = PLANS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map_err(|_| "Le registre des confirmations est indisponible.".to_string())?;
    plans.retain(|_, plan| plan.expires_at > now());
    plans.insert(
        id.clone(),
        PendingPlan {
            app_id: app_id.into(),
            action,
            expires_at,
        },
    );
    evidence_warnings.extend(["La procédure officielle peut demander votre confirmation ou des droits administrateur.".into(),
            "ATLAS n’efface pas le dossier du logiciel et ne touche pas aux sauvegardes de jeux.".into(),
            "ATLAS attend la fin du processus officiel. Certains lanceurs confient toutefois l’opération à un autre processus : leur résultat restera indiqué comme inconnu.".into()]);
    Ok(UninstallPlan {
        id,
        app_id: app_id.into(),
        name: record.app.name,
        method: method.into(),
        command_description: description,
        warnings: evidence_warnings,
        expires_at,
    })
}

pub fn launch_uninstall(plan_id: &str) -> Result<UninstallOutcome, String> {
    let plan = PLANS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map_err(|_| "Les confirmations sont indisponibles.".to_string())?
        .remove(plan_id)
        .ok_or_else(|| "Confirmation absente, déjà utilisée ou inconnue.".to_string())?;
    if plan.expires_at <= now() {
        return Err("Cette confirmation a expiré. Préparez à nouveau la désinstallation.".into());
    }
    let current = lookup_record(&plan.app_id)?;
    if current.action.as_ref() != Some(&plan.action) {
        return Err("La procédure de désinstallation a changé depuis votre vérification. Aucune commande n’a été lancée.".into());
    }
    #[cfg(windows)]
    {
        use std::process::Command;
        let _active = ActiveUninstall::acquire(&plan.app_id)?;
        let mut command = match &plan.action {
            UninstallAction::Executable {
                executable,
                arguments,
            } => {
                validate_executable(executable)?;
                let mut command = Command::new(executable);
                command.args(arguments);
                command
            }
            UninstallAction::Msi { product_code } => {
                let executable = system_executable("msiexec.exe")?;
                let mut command = Command::new(executable);
                command.arg("/x").arg(product_code);
                command
            }
            UninstallAction::Steam { app_id, executable } => {
                validate_executable(executable)?;
                let mut command = Command::new(executable);
                command.arg(format!("steam://uninstall/{app_id}"));
                command
            }
            UninstallAction::Msix { package_full_name } => {
                if !valid_msix_identity(package_full_name) {
                    return Err("L’identité Microsoft Store n’est pas vérifiable.".into());
                }
                let mut command = Command::new(msix_powershell_executable()?);
                command.args([
                    "-NoLogo",
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    MSIX_UNINSTALL_SCRIPT,
                ]);
                // Metadata is never interpolated into executable PowerShell text.
                command.env("ATLAS_APPX_PACKAGE_FULL_NAME", package_full_name);
                command.env("PSModulePath", msix_system_module_directory()?);
                command
            }
        };
        command.stdin(std::process::Stdio::null());
        // The fixed MSIX script reports a documented result through its exit status.
        // Suppress inherited console output; no unbounded output buffer is retained.
        if matches!(plan.action, UninstallAction::Msix { .. }) {
            use std::os::windows::process::CommandExt;
            command
                .creation_flags(0x08000000)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
        }
        // Durable intent precedes launching. A crash can therefore never be presented
        // as a successful uninstall merely because the confirmation token was consumed.
        let store = evidence_store()?;
        let mut report = UninstallReport {
            id: uuid::Uuid::new_v4().to_string(),
            app_id: plan.app_id.clone(),
            name: current.app.name,
            started_at: now(),
            finished_at: None,
            outcome: UninstallOutcome {
                status: "running".into(),
                message: "ATLAS attend le résultat de la procédure officielle.".into(),
                restart_required: None,
                process_id: None,
                exit_code: None,
                inventory_presence: None,
            },
        };
        store.record_uninstall(&report)?;
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                report.finished_at = Some(now());
                report.outcome.status = "failed".into();
                report.outcome.message = format!("Le désinstalleur n’a pas pu être lancé : {error}. Aucun résidu n’a été supprimé par ATLAS.");
                return Ok(persist_outcome(&store, report));
            }
        };
        let process_id = child.id();
        report.outcome.process_id = Some(process_id);
        let intermediate_error = store.record_uninstall(&report).err();
        let status = match child.wait() {
            Ok(status) => status,
            Err(error) => {
                report.outcome.status = "unknown".into();
                report.outcome.message = format!("La procédure a démarré (processus {process_id}), mais son résultat n’a pas pu être lu : {error}. Actualisez l’inventaire avant toute nouvelle tentative.");
                return Ok(persist_outcome(&store, report));
            }
        };
        let inventory_presence = windows_records().ok().and_then(|(records, warnings)| {
            // A partial inventory cannot establish absence. Preserve only positive evidence.
            let present = records.iter().any(|record| record.app.id == plan.app_id);
            if present || warnings.is_empty() {
                Some(present)
            } else {
                None
            }
        });
        report.finished_at = Some(now());
        report.outcome = completed_outcome(
            &plan.action,
            status.code(),
            Some(process_id),
            inventory_presence,
        );
        if let Some(error) = intermediate_error {
            report.outcome.message.push_str(&format!(
                " Le suivi intermédiaire n’a pas pu être enregistré : {error}."
            ));
        }
        Ok(persist_outcome(&store, report))
    }
    #[cfg(not(windows))]
    {
        Err("La désinstallation Windows ne peut pas être exécutée dans cet environnement.".into())
    }
}

fn persist_outcome(store: &EvidenceStore, report: UninstallReport) -> UninstallOutcome {
    let mut outcome = report.outcome.clone();
    if let Err(error) = store.record_uninstall(&report) {
        outcome.message.push_str(&format!(
            " {error}. Le résultat affiché doit être conservé avant de quitter ATLAS."
        ));
    }
    outcome
}

fn completed_outcome(
    action: &UninstallAction,
    exit_code: Option<i32>,
    process_id: Option<u32>,
    inventory_presence: Option<bool>,
) -> UninstallOutcome {
    let (status, message, restart_required) = match (action, exit_code) {
        (UninstallAction::Msi { .. }, Some(3010)) => ("restart_needed", "Windows Installer a terminé la désinstallation et demande un redémarrage. Aucun résidu n’a été supprimé par ATLAS.", Some(true)),
        (UninstallAction::Msi { .. }, Some(1641)) => ("restart_needed", "Windows Installer a terminé la désinstallation et a demandé le redémarrage de Windows. Aucun résidu n’a été supprimé par ATLAS.", Some(true)),
        (UninstallAction::Msi { .. } | UninstallAction::Msix { .. }, Some(1602)) => ("cancelled", "La procédure officielle indique que la désinstallation a été annulée. Certains changements ont pu être effectués avant l’annulation ; actualisez l’inventaire. ATLAS n’a supprimé aucun résidu.", None),
        (UninstallAction::Msi { .. }, Some(0)) => ("succeeded", "Windows Installer a signalé la réussite de la désinstallation. Ce résultat ne garantit pas l’absence de fichiers ou de réglages restants.", Some(false)),
        (UninstallAction::Msix { .. }, Some(0)) => ("succeeded", "Windows a retiré le package Microsoft Store de votre compte et le script officiel a vérifié son absence. Des données personnelles peuvent subsister ; aucun autre compte n’a été modifié.", None),
        (UninstallAction::Steam { .. }, Some(0)) => ("unknown", "Steam a reçu la demande. Le processus lancé ne permet pas de vérifier la fin de la désinstallation dans le client Steam. Suivez les instructions de Steam puis actualisez l’inventaire.", None),
        (UninstallAction::Executable { .. }, Some(0)) if inventory_presence == Some(false) => ("succeeded", "Le processus officiel s’est terminé sans erreur signalée et son entrée n’est plus détectée dans l’inventaire accessible. Cela ne prouve pas que tous ses fichiers ou réglages ont disparu.", None),
        (_, Some(0)) => ("unknown", "Le processus officiel s’est terminé sans erreur signalée, mais ATLAS ne peut pas confirmer la désinstallation. Le programme peut déléguer l’opération à un autre processus ; actualisez l’inventaire.", None),
        (_, Some(_)) => ("failed", "Le processus officiel a renvoyé un code d’erreur. Des changements peuvent avoir eu lieu avant l’échec ; actualisez l’inventaire avant de réessayer. Aucun résidu n’a été supprimé par ATLAS.", None),
        (_, None) => ("unknown", "Le processus officiel s’est terminé sans code de résultat exploitable. ATLAS ne peut pas confirmer la désinstallation. Actualisez l’inventaire.", None),
    };
    UninstallOutcome {
        status: status.into(),
        message: message.into(),
        restart_required,
        process_id,
        exit_code,
        inventory_presence,
    }
}

/// Windows package full names have five components. Strict validation intentionally
/// refuses unusual identities rather than allowing arbitrary interpreter input.
fn valid_msix_identity(identity: &str) -> bool {
    if identity.len() > 255 || !identity.is_ascii() {
        return false;
    }
    let parts: Vec<_> = identity.split('_').collect();
    if parts.len() != 5 {
        return false;
    }
    let valid_name = !parts[0].is_empty()
        && parts[0].len() <= 50
        && parts[0]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
    let versions: Vec<_> = parts[1].split('.').collect();
    let valid_version = versions.len() == 4
        && versions.iter().all(|v| {
            !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) && v.parse::<u16>().is_ok()
        });
    valid_name
        && valid_version
        && matches!(parts[2], "x86" | "x64" | "arm" | "arm64" | "neutral")
        && parts[3].len() <= 30
        && parts[3]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        && parts[4].len() == 13
        && parts[4].bytes().all(|b| b.is_ascii_alphanumeric())
}

const MSIX_UNINSTALL_SCRIPT: &str = r#"$ErrorActionPreference='Stop'; $identity=$env:ATLAS_APPX_PACKAGE_FULL_NAME; try { $packages=@(Get-AppxPackage -ErrorAction Stop | Where-Object { $_.PackageFullName -ceq $identity }); if($packages.Count -ne 1){exit 4}; $package=$packages[0]; if($package.IsFramework -or $package.IsResourcePackage -or $package.NonRemovable -or $package.IsPartOfSystem){exit 5}; Remove-AppxPackage -Package $package.PackageFullName -ErrorAction Stop; $remaining=@(Get-AppxPackage -ErrorAction Stop | Where-Object { $_.PackageFullName -ceq $identity }); if($remaining.Count -eq 0){exit 0}else{exit 2} } catch { if($_.Exception.HResult -eq -2147023673){exit 1602}; exit 3 }"#;

#[cfg(windows)]
fn msix_powershell_executable() -> Result<PathBuf, String> {
    let path = crate::windows::system_directory()?.join("WindowsPowerShell\\v1.0\\powershell.exe");
    if !path.is_file() {
        return Err(
            "Windows PowerShell est absent : le gestionnaire de packages n’est pas accessible."
                .into(),
        );
    }
    Ok(path)
}

#[cfg(windows)]
fn msix_system_module_directory() -> Result<PathBuf, String> {
    let path = crate::windows::system_directory()?.join("WindowsPowerShell\\v1.0\\Modules");
    if !path.join("Appx\\Appx.psd1").is_file() {
        return Err("Le module Windows de gestion des packages Microsoft Store est absent.".into());
    }
    Ok(path)
}

/// Only an exact, formerly registered installation location is returned for review.
/// Names alone, AppData matches and registry substring matches are never deletion evidence.
pub fn inspect_leftovers(app_id: &str) -> Result<Vec<LeftoverCandidate>, String> {
    #[cfg(windows)]
    {
        // An inventory read error must not be interpreted as proof of removal.
        let (records, inventory_warnings) = windows_records()?;
        let store = evidence_store()?;
        let family = app_id.strip_prefix("msix:").and_then(msix_family_name);
        let still_installed = records.iter().any(|record| {
            record.app.id == app_id
                || family.as_ref().is_some_and(|family| {
                    record
                        .app
                        .id
                        .strip_prefix("msix:")
                        .and_then(msix_family_name)
                        .as_ref()
                        == Some(family)
                })
        });
        if !still_installed && !inventory_warnings.is_empty() {
            return Err(format!("L’inventaire est partiel : ATLAS ne peut pas établir que ce logiciel a disparu. Aucun résidu n’a été supprimé. Actualisez l’inventaire après avoir résolu ces accès : {}", inventory_warnings.join(" ")));
        }
        let current = records.into_iter().find(|record| record.app.id == app_id);
        if let Some(record) = &current {
            let saved = store
                .applications()?
                .into_iter()
                .any(|app| app.id == app_id);
            if !saved {
                store.capture(&record.app)?;
                let warnings = capture_verified_data_locations(&store, &record.app);
                if !warnings.is_empty() {
                    return Err(format!("L’ancien emplacement est enregistré, mais certaines associations supplémentaires n’ont pas pu être vérifiées : {}", warnings.join(" ")));
                }
            }
        }
        store.candidates(app_id, still_installed)
    }
    #[cfg(not(windows))]
    {
        let _ = app_id;
        Err("La recherche des résidus de logiciels Windows nécessite Windows.".into())
    }
}

fn msix_family_name(identity: &str) -> Option<String> {
    if !valid_msix_identity(identity) {
        return None;
    }
    let parts: Vec<_> = identity.split('_').collect();
    Some(format!("{}_{}", parts[0], parts[4]))
}

/// Only documented platform paths linked to a verified installation identity are
/// captured. A display-name match under AppData/ProgramData is never used.
fn capture_verified_data_locations(
    store: &EvidenceStore,
    app: &InstalledApplication,
) -> Vec<String> {
    #[cfg(windows)]
    {
        let mut warnings = Vec::new();
        if let Some(identity) = app.id.strip_prefix("msix:").and_then(msix_family_name) {
            if let Some(local) = std::env::var_os("LOCALAPPDATA") {
                let path = PathBuf::from(local).join("Packages").join(&identity);
                if path.is_dir() {
                    let evidence = vec![format!("Identité complète du package enregistrée dans l’inventaire Windows : {}.", app.id), format!("Emplacement de données Windows correspondant exactement à la famille de package {identity}. Aucun rapprochement fondé sur le nom affiché n’est utilisé.")];
                    if let Err(error) = store.capture_attributed_directory(&app.id,&path,&evidence,"Données personnelles du package : réglages, fichiers locaux et éventuellement sauvegardes. Elles restent à conserver ou à examiner ; aucune suppression automatique n’est proposée.") { warnings.push(format!("Les données Microsoft Store n’ont pas pu être associées avec certitude : {error}")); }
                }
            }
        }
        if let (Some(app_id), Some(location)) = (
            app.id
                .strip_prefix("steam:")
                .and_then(|id| id.parse::<u64>().ok()),
            app.install_location.as_deref(),
        ) {
            let installed = Path::new(location);
            if let Some(common) = installed.parent().filter(|p| {
                p.file_name()
                    .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("common"))
            }) {
                if let Some(steamapps) = common.parent().filter(|p| {
                    p.file_name().is_some_and(|name| {
                        name.to_string_lossy().eq_ignore_ascii_case("steamapps")
                    })
                }) {
                    let manifest = steamapps.join(format!("appmanifest_{app_id}.acf"));
                    let verified = bounded_text(&manifest)
                        .ok()
                        .and_then(|text| parse_vdf(&text).ok())
                        .is_some_and(|data| {
                            vdf_object(&data, "AppState").is_some_and(|state| {
                                vdf_text(state, "appid").and_then(|id| id.parse::<u64>().ok())
                                    == Some(app_id)
                                    && vdf_text(state, "installdir")
                                        .and_then(|dir| safe_install_directory(common, dir))
                                        .as_deref()
                                        == Some(installed)
                            })
                        });
                    let path = steamapps.join("shadercache").join(app_id.to_string());
                    if verified && path.is_dir() {
                        let evidence = vec![format!("Le manifeste Steam {app_id} désigne exactement l’ancien dossier d’installation."), format!("Cache de shaders situé dans le dossier Steam documenté shadercache/{app_id}, associé au même identifiant de jeu.")];
                        if let Err(error) = store.capture_attributed_directory(&app.id,&path,&evidence,"Cache lié au jeu selon son identifiant Steam. L’association n’établit pas la propriété exclusive de chaque fichier ; aucun fichier n’est supprimé automatiquement.") { warnings.push(format!("Le cache Steam n’a pas pu être associé avec certitude : {error}")); }
                    }
                }
            }
        }
        warnings
    }
    #[cfg(not(windows))]
    {
        let _ = (store, app);
        Vec::new()
    }
}

fn lookup_record(app_id: &str) -> Result<Record, String> {
    #[cfg(windows)]
    {
        windows_records()?
            .0
            .into_iter()
            .find(|r| r.app.id == app_id)
            .ok_or_else(|| "Ce logiciel n’est plus présent dans l’inventaire vérifié.".into())
    }
    #[cfg(not(windows))]
    {
        let _ = app_id;
        Err("Cette opération nécessite Windows.".into())
    }
}

fn is_product_code(value: &str) -> bool {
    let value = value
        .strip_prefix('{')
        .and_then(|v| v.strip_suffix('}'))
        .unwrap_or("");
    value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn msi_product_code(arguments: &[String]) -> Result<String, String> {
    let mut product = None;
    let mut cursor = 0;
    while cursor < arguments.len() {
        let argument = &arguments[cursor];
        let prefix = argument.get(..2).unwrap_or("");
        if prefix.eq_ignore_ascii_case("/f")
            || prefix.eq_ignore_ascii_case("/j")
            || ["/a", "/p", "/update", "/uninstall", "/package"]
                .iter()
                .any(|operation| argument.eq_ignore_ascii_case(operation))
        {
            return Err("La commande Windows Installer mêle une autre opération à la désinstallation attendue. ATLAS ne choisit pas une cible ambiguë.".into());
        }
        if prefix.eq_ignore_ascii_case("/x") || prefix.eq_ignore_ascii_case("/i") {
            if product.is_some() {
                return Err("La commande Windows Installer déclare plusieurs opérations ou produits. Aucune cible unique n’est vérifiable.".into());
            }
            let candidate = if argument.len() == 2 {
                cursor += 1;
                arguments.get(cursor).map(String::as_str).ok_or_else(|| {
                    "Le code produit suivant l’action Windows Installer est absent.".to_string()
                })?
            } else {
                &argument[2..]
            };
            if !is_product_code(candidate) {
                return Err(
                    "Le code produit associé à l’action Windows Installer n’est pas vérifiable."
                        .into(),
                );
            }
            product = Some(candidate.to_ascii_uppercase());
        }
        cursor += 1;
    }
    product.ok_or_else(|| {
        "Aucune action Windows Installer /x ou /i avec un code produit vérifié n’est déclarée."
            .into()
    })
}

/// Windows command-line quoting; returns separate executable/arguments for Command.
/// Reject malformed quoting, NUL and line breaks instead of trying a shell fallback.
fn split_windows_command_line(input: &str) -> Result<Vec<String>, String> {
    if input.chars().any(|c| c == '\0' || c == '\n' || c == '\r') {
        return Err("Commande contenant des caractères de contrôle.".into());
    }
    let chars: Vec<char> = input.chars().collect();
    let mut arguments = Vec::new();
    let mut cursor = 0;
    while cursor < chars.len() {
        while cursor < chars.len() && chars[cursor].is_whitespace() {
            cursor += 1;
        }
        if cursor == chars.len() {
            break;
        }
        let mut argument = String::new();
        let mut quoted = false;
        while cursor < chars.len() && (quoted || !chars[cursor].is_whitespace()) {
            let mut slashes = 0;
            while cursor < chars.len() && chars[cursor] == '\\' {
                slashes += 1;
                cursor += 1;
            }
            if cursor < chars.len() && chars[cursor] == '"' {
                argument.extend(std::iter::repeat_n('\\', slashes / 2));
                if slashes % 2 == 1 {
                    argument.push('"');
                    cursor += 1;
                } else if quoted && chars.get(cursor + 1) == Some(&'"') {
                    argument.push('"');
                    cursor += 2;
                } else {
                    quoted = !quoted;
                    cursor += 1;
                }
            } else {
                argument.extend(std::iter::repeat_n('\\', slashes));
                if cursor < chars.len() && (quoted || !chars[cursor].is_whitespace()) {
                    argument.push(chars[cursor]);
                    cursor += 1;
                }
            }
        }
        if quoted {
            return Err("Les guillemets de la commande sont incomplets.".into());
        }
        arguments.push(argument);
    }
    if arguments.is_empty() {
        return Err("Commande vide.".into());
    }
    Ok(arguments)
}

fn allowed_executable_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.ends_with(".exe")
        && !matches!(
            name.as_str(),
            "cmd.exe"
                | "powershell.exe"
                | "pwsh.exe"
                | "wscript.exe"
                | "cscript.exe"
                | "rundll32.exe"
                | "regsvr32.exe"
                | "mshta.exe"
                | "python.exe"
                | "pythonw.exe"
                | "python3.exe"
                | "node.exe"
                | "java.exe"
                | "javaw.exe"
                | "perl.exe"
                | "ruby.exe"
                | "bash.exe"
                | "sh.exe"
        )
}

/// Normalize local extended Windows paths, without accepting UNC/network/device paths.
fn local_windows_path(value: &str) -> Option<String> {
    let normalized = value.replace('/', "\\");
    let local = normalized.strip_prefix("\\\\?\\").unwrap_or(&normalized);
    let bytes = local.as_bytes();
    if bytes.len() < 3
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || bytes[2] != b'\\'
        || local[2..].contains(':')
    {
        return None;
    }
    Some(local.to_ascii_lowercase())
}

#[cfg(windows)]
fn validate_executable(path: &Path) -> Result<(), String> {
    let text = path.to_string_lossy();
    if !path.is_absolute()
        || local_windows_path(&text).is_none()
        || text.contains('%')
        || !path
            .file_name()
            .is_some_and(|n| allowed_executable_name(&n.to_string_lossy()))
    {
        return Err("La commande nécessite un exécutable local explicite ; les lanceurs de scripts identifiés et chemins réseau sont refusés.".into());
    }
    if !path.is_file() {
        return Err("L’exécutable officiel est introuvable.".into());
    }
    Ok(())
}

#[cfg(windows)]
fn system_executable(name: &str) -> Result<PathBuf, String> {
    let path = crate::windows::system_directory()?.join(name);
    validate_executable(&path)?;
    Ok(path)
}

#[derive(Debug, Clone)]
enum VdfValue {
    Text(String),
    Object(BTreeMap<String, VdfValue>),
}
fn parse_vdf(text: &str) -> Result<BTreeMap<String, VdfValue>, String> {
    // Steam manifests are bounded before reading; cap parser nesting as well.
    fn tokens(text: &str) -> Result<Vec<String>, String> {
        let mut tokens = Vec::new();
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            if c.is_whitespace() {
                continue;
            }
            if c == '/' && chars.peek() == Some(&'/') {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
                continue;
            }
            if c == '{' || c == '}' {
                tokens.push(c.to_string());
                continue;
            }
            if c != '"' {
                return Err("Un manifeste Steam contient un jeton inattendu.".into());
            }
            let mut value = String::new();
            let mut closed = false;
            while let Some(c) = chars.next() {
                if c == '"' {
                    closed = true;
                    break;
                }
                if c == '\\' && matches!(chars.peek(), Some('"' | '\\')) {
                    value.push(chars.next().unwrap());
                } else {
                    value.push(c);
                }
            }
            if !closed {
                return Err("Un manifeste Steam contient une chaîne incomplète.".into());
            }
            tokens.push(value);
            if tokens.len() > 100_000 {
                return Err("Le manifeste Steam est trop volumineux.".into());
            }
        }
        Ok(tokens)
    }
    fn object(
        tokens: &[String],
        cursor: &mut usize,
        depth: usize,
        nested: bool,
    ) -> Result<BTreeMap<String, VdfValue>, String> {
        if depth > 16 {
            return Err("Le manifeste Steam est trop profondément imbriqué.".into());
        }
        let mut result = BTreeMap::new();
        while *cursor < tokens.len() {
            if tokens[*cursor] == "}" {
                if !nested {
                    return Err("Accolade inattendue dans le manifeste Steam.".into());
                }
                *cursor += 1;
                return Ok(result);
            }
            let key = tokens[*cursor].clone();
            *cursor += 1;
            if key == "{" || *cursor >= tokens.len() {
                return Err("Manifeste Steam incomplet.".into());
            }
            let value = tokens[*cursor].clone();
            *cursor += 1;
            let value = if value == "{" {
                VdfValue::Object(object(tokens, cursor, depth + 1, true)?)
            } else if value == "}" {
                return Err("Valeur manquante dans le manifeste Steam.".into());
            } else {
                VdfValue::Text(value)
            };
            if result.insert(key, value).is_some() {
                return Err("Clé dupliquée dans le manifeste Steam.".into());
            }
        }
        if nested {
            return Err("Objet incomplet dans le manifeste Steam.".into());
        }
        Ok(result)
    }
    let tokens = tokens(text)?;
    object(&tokens, &mut 0, 0, false)
}
fn vdf_text<'a>(values: &'a BTreeMap<String, VdfValue>, key: &str) -> Option<&'a str> {
    match values.get(key) {
        Some(VdfValue::Text(text)) => Some(text),
        _ => None,
    }
}
fn vdf_object<'a>(
    values: &'a BTreeMap<String, VdfValue>,
    key: &str,
) -> Option<&'a BTreeMap<String, VdfValue>> {
    match values.get(key) {
        Some(VdfValue::Object(object)) => Some(object),
        _ => None,
    }
}

fn safe_install_directory(common: &Path, directory: &str) -> Option<PathBuf> {
    // Reject either platform separator, dot traversal, devices, and stream syntax.
    if directory.is_empty()
        || directory == "."
        || directory == ".."
        || directory.contains(['/', '\\', ':'])
    {
        return None;
    }
    let canonical_common = common.canonicalize().ok()?;
    let location = common.join(directory).canonicalize().ok()?;
    (location.is_dir() && location.starts_with(&canonical_common)).then_some(location)
}

fn volume_ids(location: Option<&str>, volumes: &[Volume]) -> Vec<String> {
    let Some(location) = location else {
        return vec![];
    };
    let Some(location) = local_windows_path(location) else {
        return vec![];
    };
    let mut matches = Vec::new();
    for volume in volumes {
        for alias in std::iter::once(&volume.mount_point).chain(volume.mount_paths.iter()) {
            let Some(root) = local_windows_path(alias) else {
                continue;
            };
            let root = root.trim_end_matches('\\');
            if location == root || location.starts_with(&format!("{root}\\")) {
                matches.push((root.len(), volume.id.clone()));
            }
        }
    }
    // A directory-mounted volume owns this path, not its containing C: volume.
    let Some(longest) = matches.iter().map(|(length, _)| *length).max() else {
        return vec![];
    };
    let mut ids: Vec<_> = matches
        .into_iter()
        .filter(|(length, _)| *length == longest)
        .map(|(_, id)| id)
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

#[cfg(windows)]
fn windows_records() -> Result<(Vec<Record>, Vec<String>), String> {
    use winreg::{enums::*, RegKey};
    let volumes = crate::platform::discover_volumes().unwrap_or_default();
    let mut records = Vec::new();
    let mut warnings = Vec::new();
    for (hive, label) in [(HKEY_CURRENT_USER, "HKCU"), (HKEY_LOCAL_MACHINE, "HKLM")] {
        for (view, view_name) in [(KEY_WOW64_64KEY, "64"), (KEY_WOW64_32KEY, "32")] {
            let parent = RegKey::predef(hive);
            let base = match parent.open_subkey_with_flags(
                "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
                KEY_READ | view,
            ) {
                Ok(key) => key,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => {
                    warnings.push(format!("Une partie de l’inventaire {label} ({view_name} bits) n’est pas accessible."));
                    continue;
                }
            };
            for subkey in base.enum_keys().flatten() {
                let Ok(key) = base.open_subkey_with_flags(&subkey, KEY_READ | view) else {
                    continue;
                };
                let Ok(name) = key.get_value::<String, _>("DisplayName") else {
                    continue;
                };
                if name.trim().is_empty()
                    || key.get_value::<u32, _>("SystemComponent").unwrap_or(0) == 1
                {
                    continue;
                }
                let get = |name: &str| {
                    key.get_value::<String, _>(name)
                        .ok()
                        .filter(|v| !v.trim().is_empty())
                };
                let location = get("InstallLocation");
                let msi = key.get_value::<u32, _>("WindowsInstaller").unwrap_or(0) == 1;
                let command = get("UninstallString");
                let action_result = if msi && is_product_code(&subkey) {
                    Ok(UninstallAction::Msi {
                        product_code: subkey.to_ascii_uppercase(),
                    })
                } else {
                    command
                        .as_deref()
                        .ok_or_else(|| "Le logiciel ne déclare pas de désinstalleur.".to_string())
                        .and_then(official_uninstall_action)
                };
                let uninstall_reason = action_result.as_ref().err().cloned();
                let action = action_result.ok();
                let size = key
                    .get_value::<u32, _>("EstimatedSize")
                    .ok()
                    .map(|kb| u64::from(kb) * 1024);
                records.push(Record {
                    app: InstalledApplication {
                        id: format!("registry:{label}:{view_name}:{subkey}"),
                        name,
                        publisher: get("Publisher"),
                        version: get("DisplayVersion"),
                        volume_ids: volume_ids(location.as_deref(), &volumes),
                        install_location: location,
                        size_bytes: size,
                        size_source: size.map(|_| "installer_estimate".into()),
                        platform: if msi { "msi".into() } else { "win32".into() },
                        uninstall_available: action.is_some(),
                        uninstall_reason,
                    },
                    action,
                });
            }
        }
    }
    records.extend(msix_records(&volumes, &mut warnings));
    records.extend(steam_records(&volumes, &mut warnings));
    records.extend(epic_records(&volumes, &mut warnings));
    let xbox = crate::games::discover_xbox_games(&volumes);
    warnings.extend(xbox.warnings);
    records.extend(
        xbox.games
            .into_iter()
            .map(|app| Record { app, action: None }),
    );
    records.sort_by(|a, b| a.app.name.to_lowercase().cmp(&b.app.name.to_lowercase()));
    // User registry views can refer to the same installation. Preserve distinct versions/locations.
    let mut seen = std::collections::HashSet::new();
    records.retain(|r| {
        seen.insert((
            r.app.name.clone(),
            r.app.version.clone(),
            r.app.install_location.clone(),
            r.app.platform.clone(),
        ))
    });
    Ok((records, warnings))
}

#[cfg(windows)]
fn official_uninstall_action(command: &str) -> Result<UninstallAction, String> {
    let parts = split_windows_command_line(command)?;
    let path = PathBuf::from(&parts[0]);
    let basename = path
        .file_name()
        .map(|s| s.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if basename == "msiexec.exe" || parts[0].eq_ignore_ascii_case("msiexec") {
        return msi_product_code(&parts[1..])
            .map(|product_code| UninstallAction::Msi { product_code });
    }
    validate_executable(&path)?;
    Ok(UninstallAction::Executable {
        executable: path,
        arguments: parts[1..].to_vec(),
    })
}

#[cfg(windows)]
fn msix_records(volumes: &[Volume], warnings: &mut Vec<String>) -> Vec<Record> {
    // Unlike uninstall dispatch, inventory permits this specific platform interpreter
    // with an immutable read-only script. No application metadata is interpolated.
    msix_from_executable(volumes, warnings)
}

#[cfg(windows)]
fn msix_from_executable(volumes: &[Volume], warnings: &mut Vec<String>) -> Vec<Record> {
    use std::{os::windows::process::CommandExt, process::Command};
    let Ok(executable) = msix_powershell_executable() else {
        warnings.push(
            "L’inventaire Microsoft Store n’est pas accessible (Windows PowerShell absent).".into(),
        );
        return vec![];
    };
    let script = "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); @(Get-AppxPackage -ErrorAction Stop | Select-Object Name, PackageFullName, Publisher, Version, InstallLocation, IsFramework, IsResourcePackage, NonRemovable, IsPartOfSystem) | ConvertTo-Json -Depth 3 -Compress";
    let output = match Command::new(executable)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            script,
        ])
        .env(
            "PSModulePath",
            match msix_system_module_directory() {
                Ok(path) => path,
                Err(error) => {
                    warnings.push(error);
                    return vec![];
                }
            },
        )
        .creation_flags(0x08000000)
        .output()
    {
        Ok(output) if output.status.success() => output,
        _ => {
            warnings.push(
                "Les applications Microsoft Store n’ont pas pu être inventoriées pour ce compte."
                    .into(),
            );
            return vec![];
        }
    };
    if output.stdout.len() > 32 * 1024 * 1024 {
        warnings.push("L’inventaire Microsoft Store dépasse la limite de lecture.".into());
        return vec![];
    }
    let Ok(values) = serde_json::from_slice::<Vec<serde_json::Value>>(&output.stdout) else {
        warnings.push("Le format de l’inventaire Microsoft Store est inattendu.".into());
        return vec![];
    };
    values.into_iter().filter_map(|value| {
        if value.get("IsFramework").and_then(|v| v.as_bool()) == Some(true)
            || value.get("IsResourcePackage").and_then(|v| v.as_bool()) == Some(true) { return None; }
        let name = value.get("Name")?.as_str()?.to_owned();
        let identity = value.get("PackageFullName")?.as_str()?.to_owned();
        let get = |field: &str| value.get(field).and_then(|v| v.as_str()).map(str::to_owned);
        let location = get("InstallLocation");
        let removable = valid_msix_identity(&identity)
            && ["IsFramework", "IsResourcePackage", "NonRemovable"].iter().all(|field| value.get(*field).and_then(|v| v.as_bool()) == Some(false))
            && value.get("IsPartOfSystem").and_then(|v| v.as_bool()) != Some(true);
        let action = removable.then(|| UninstallAction::Msix { package_full_name: identity.clone() });
        Some(Record { app: InstalledApplication {
            id: format!("msix:{identity}"), name, publisher: get("Publisher"), version: get("Version"),
            volume_ids: volume_ids(location.as_deref(), volumes), install_location: location,
            size_bytes: None, size_source: None, platform: "msix".into(), uninstall_available: removable,
            uninstall_reason: (!removable).then(|| "Windows indique un package protégé, partagé ou dont l’identité n’est pas suffisamment vérifiable. Consultez Paramètres Windows > Applications ; ATLAS ne supprime jamais son dossier protégé.".into()),
        }, action })
    }).collect()
}

#[cfg(windows)]
fn bounded_text(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err("Manifeste trop volumineux.".into());
    }
    String::from_utf8(bytes).map_err(|_| "Le manifeste n’est pas un texte UTF-8.".into())
}

#[cfg(windows)]
fn steam_records(volumes: &[Volume], warnings: &mut Vec<String>) -> Vec<Record> {
    use winreg::{enums::*, RegKey};
    let mut roots = Vec::new();
    if let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey("Software\\Valve\\Steam") {
        if let Ok(path) = key.get_value::<String, _>("SteamPath") {
            roots.push(PathBuf::from(path));
        }
    }
    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        if let Ok(key) = RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags("Software\\Valve\\Steam", KEY_READ | view)
        {
            if let Ok(path) = key.get_value::<String, _>("InstallPath") {
                roots.push(PathBuf::from(path));
            }
        }
    }
    let mut records = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for root in roots {
        let root = match root.canonicalize() {
            Ok(root) => root,
            Err(_) => continue,
        };
        let steam_executable = root.join("steam.exe");
        let executable_available = validate_executable(&steam_executable).is_ok();
        let mut libraries = vec![root.clone()];
        if let Ok(text) = bounded_text(&root.join("steamapps\\libraryfolders.vdf")) {
            match parse_vdf(&text) {
                Ok(data) => if let Some(values) = vdf_object(&data, "libraryfolders") {
                    for value in values.values() {
                        if let VdfValue::Object(object) = value {
                            if let Some(path) = vdf_text(object, "path") { libraries.push(PathBuf::from(path)); }
                        }
                    }
                },
                Err(_) => warnings.push("Une liste de bibliothèques Steam est illisible ; cette partie n’est pas inventoriée.".into()),
            }
        }
        for library in libraries {
            let steamapps = library.join("steamapps");
            let Ok(entries) = std::fs::read_dir(&steamapps) else {
                continue;
            };
            for entry in entries.flatten() {
                let filename = entry.file_name().to_string_lossy().to_string();
                let Some(expected) = filename
                    .strip_prefix("appmanifest_")
                    .and_then(|v| v.strip_suffix(".acf"))
                    .and_then(|v| v.parse::<u64>().ok())
                else {
                    continue;
                };
                let Ok(text) = bounded_text(&entry.path()) else {
                    continue;
                };
                let Ok(data) = parse_vdf(&text) else { continue };
                let Some(state) = vdf_object(&data, "AppState") else {
                    continue;
                };
                let Some(app_id) = vdf_text(state, "appid").and_then(|v| v.parse::<u64>().ok())
                else {
                    continue;
                };
                if expected != app_id || !seen.insert(app_id) {
                    continue;
                }
                let Some(name) = vdf_text(state, "name").filter(|s| !s.trim().is_empty()) else {
                    continue;
                };
                let Some(location) = vdf_text(state, "installdir")
                    .and_then(|dir| safe_install_directory(&steamapps.join("common"), dir))
                else {
                    continue;
                };
                let location = location.to_string_lossy().to_string();
                let size = vdf_text(state, "SizeOnDisk").and_then(|v| v.parse::<u64>().ok());
                let action = executable_available.then(|| UninstallAction::Steam {
                    app_id,
                    executable: steam_executable.clone(),
                });
                records.push(Record {
                    app: InstalledApplication {
                        id: format!("steam:{app_id}"),
                        name: name.into(),
                        publisher: None,
                        version: vdf_text(state, "buildid").map(str::to_owned),
                        volume_ids: volume_ids(Some(&location), volumes),
                        install_location: Some(location),
                        size_bytes: size,
                        size_source: size.map(|_| "launcher_metadata".into()),
                        platform: "steam".into(),
                        uninstall_available: action.is_some(),
                        uninstall_reason: (!executable_available)
                            .then(|| "L’exécutable Steam est introuvable.".into()),
                    },
                    action,
                });
            }
        }
    }
    records
}

#[cfg(windows)]
fn epic_records(volumes: &[Volume], _warnings: &mut Vec<String>) -> Vec<Record> {
    let Some(program_data) = std::env::var_os("ProgramData") else {
        return vec![];
    };
    let manifests = PathBuf::from(program_data).join("Epic\\EpicGamesLauncher\\Data\\Manifests");
    let Ok(entries) = std::fs::read_dir(manifests) else {
        return vec![];
    };
    entries.flatten().filter_map(|entry| {
        if entry.path().extension()?.to_str()? != "item" { return None; }
        let data: serde_json::Value = serde_json::from_str(&bounded_text(&entry.path()).ok()?).ok()?;
        let name = data.get("DisplayName")?.as_str()?.to_owned();
        let identity = data.get("AppName")?.as_str()?.to_owned();
        let path = PathBuf::from(data.get("InstallLocation")?.as_str()?);
        if !path.is_absolute() || !path.is_dir() { return None; }
        let location = path.canonicalize().ok()?.to_string_lossy().to_string();
        let size = data.get("InstallSize").and_then(|v| v.as_u64());
        Some(Record { app: InstalledApplication {
            id: format!("epic:{identity}"), name, publisher: None,
            version: data.get("AppVersionString").and_then(|v| v.as_str()).map(str::to_owned),
            volume_ids: volume_ids(Some(&location), volumes), install_location: Some(location),
            size_bytes: size, size_source: size.map(|_| "launcher_metadata".into()), platform: "epic".into(),
            uninstall_available: false, uninstall_reason: Some("Désinstallez ce jeu depuis la bibliothèque Epic Games ; ATLAS ne remplace pas cette procédure par une suppression de dossier.".into()),
        }, action: None })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn executable_action() -> UninstallAction {
        UninstallAction::Executable {
            executable: PathBuf::from("fixture-uninstaller.exe"),
            arguments: vec![],
        }
    }
    fn msi_action() -> UninstallAction {
        UninstallAction::Msi {
            product_code: "{12345678-1234-5678-90AB-1234567890AB}".into(),
        }
    }
    fn evidence_app(directory: &Path) -> InstalledApplication {
        InstalledApplication {
            id: "fixture:installation".into(),
            name: "Application de test isolée".into(),
            publisher: None,
            version: Some("1.0".into()),
            install_location: Some(directory.to_string_lossy().into_owned()),
            size_bytes: None,
            size_source: None,
            platform: "win32".into(),
            volume_ids: vec![],
            uninstall_available: true,
            uninstall_reason: None,
        }
    }
    #[test]
    fn installation_evidence_survives_reopen_and_missing_inventory_entry() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("application");
        std::fs::create_dir(&directory).unwrap();
        std::fs::write(directory.join("preferences.txt"), b"Keep user preferences").unwrap();
        let database = temp.path().join("evidence.sqlite");
        let app = evidence_app(&directory);
        {
            let store = EvidenceStore::open(&database).unwrap();
            store.capture(&app).unwrap();
        }
        let reopened = EvidenceStore::open(&database).unwrap();
        assert_eq!(reopened.applications().unwrap()[0].id, app.id);
        let candidates = reopened.candidates(&app.id, false).unwrap();
        assert_eq!(candidates.len(), 1);
        assert!(!candidates[0].deletable);
        assert_eq!(candidates[0].association, "review_required");
        assert!(candidates[0]
            .evidence
            .iter()
            .any(|e| e.contains("ne confirme")));
        assert_eq!(
            std::fs::read(directory.join("preferences.txt")).unwrap(),
            b"Keep user preferences"
        );
    }
    #[test]
    fn additional_verified_directory_survives_removal_of_install_directory() {
        let temp = tempfile::tempdir().unwrap();
        let install = temp.path().join("install");
        let data = temp.path().join("verified-package-family");
        std::fs::create_dir(&install).unwrap();
        std::fs::create_dir(&data).unwrap();
        std::fs::write(data.join("save.dat"), b"personal data, preserve").unwrap();
        let database = temp.path().join("evidence.sqlite");
        let app = evidence_app(&install);
        let store = EvidenceStore::open(&database).unwrap();
        store.capture(&app).unwrap();
        store
            .capture_attributed_directory(
                &app.id,
                &data,
                &["Exact platform identity from isolated fixture".into()],
                "Contains personal data",
            )
            .unwrap();
        std::fs::remove_dir(&install).unwrap();
        drop(store);
        let store = EvidenceStore::open(&database).unwrap();
        let candidates = store.candidates(&app.id, false).unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(
            candidates[0].path,
            data.canonicalize().unwrap().to_string_lossy()
        );
        assert!(!candidates[0].deletable);
        assert_eq!(
            std::fs::read(data.join("save.dat")).unwrap(),
            b"personal data, preserve"
        );
    }
    #[cfg(unix)]
    #[test]
    fn installation_capture_rejects_symlink_ancestors_before_canonicalising() {
        let temp = tempfile::tempdir().unwrap();
        let real = temp.path().join("real");
        std::fs::create_dir_all(real.join("application")).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let app = evidence_app(&alias.join("application"));
        let store = EvidenceStore::open(&temp.path().join("evidence.sqlite")).unwrap();
        assert!(store.capture(&app).unwrap_err().contains("lien"));
    }
    #[test]
    fn official_msi_result_codes_distinguish_success_reboot_cancel_and_failure() {
        let action = msi_action();
        assert_eq!(
            completed_outcome(&action, Some(0), Some(9), None).status,
            "succeeded"
        );
        for code in [3010, 1641] {
            let outcome = completed_outcome(&action, Some(code), Some(9), None);
            assert_eq!(outcome.status, "restart_needed");
            assert_eq!(outcome.restart_required, Some(true));
            assert_eq!(outcome.exit_code, Some(code));
        }
        assert_eq!(
            completed_outcome(&action, Some(1602), Some(9), Some(true)).status,
            "cancelled"
        );
        assert_eq!(
            completed_outcome(&action, Some(1603), Some(9), Some(false)).status,
            "failed"
        );
    }
    #[test]
    fn successful_launcher_exit_alone_cannot_confirm_uninstallation() {
        let executable = executable_action();
        assert_eq!(
            completed_outcome(&executable, Some(0), Some(9), None).status,
            "unknown"
        );
        assert_eq!(
            completed_outcome(&executable, Some(0), Some(9), Some(true)).status,
            "unknown"
        );
        assert_eq!(
            completed_outcome(&executable, Some(0), Some(9), Some(false)).status,
            "succeeded"
        );
        let steam = UninstallAction::Steam {
            app_id: 42,
            executable: PathBuf::from("steam.exe"),
        };
        assert_eq!(
            completed_outcome(&steam, Some(0), Some(9), Some(false)).status,
            "unknown"
        );
        assert_eq!(
            completed_outcome(&executable, None, Some(9), None).status,
            "unknown"
        );
    }
    #[test]
    fn msix_identity_validation_rejects_interpreter_input_and_invalid_versions() {
        let identity = "Example.Application_1.2.3.4_x64__8wekyb3d8bbwe";
        assert!(valid_msix_identity(identity));
        assert_eq!(
            msix_family_name(identity),
            Some("Example.Application_8wekyb3d8bbwe".into())
        );
        for invalid in [
            "Example_1.2.3_x64__8wekyb3d8bbwe",
            "Example_1.2.3.65536_x64__8wekyb3d8bbwe",
            "Example_1.2.3.4_x64__8wekyb3d8bbwe; calc",
            "Example_1.2.3.4_x64__$(calc)",
            "Example_1.2.3.4_x64_..\\escape_8wekyb3d8bbwe",
            "Example_1.2.3.4_other__8wekyb3d8bbwe",
            "Éxample_1.2.3.4_x64__8wekyb3d8bbwe",
        ] {
            assert!(!valid_msix_identity(invalid), "{invalid}");
        }
    }
    #[test]
    fn uninstall_history_persists_real_codes_and_marks_lost_sessions_unknown() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("evidence.sqlite");
        let store = EvidenceStore::open(&path).unwrap();
        let completed = UninstallReport {
            id: "finished".into(),
            app_id: "fixture:app".into(),
            name: "Fixture".into(),
            started_at: 20,
            finished_at: Some(21),
            outcome: completed_outcome(&msi_action(), Some(3010), Some(99), Some(false)),
        };
        store.record_uninstall(&completed).unwrap();
        let mut running = completed.clone();
        running.id = "interrupted".into();
        running.started_at = 22;
        running.finished_at = None;
        running.outcome.status = "running".into();
        running.outcome.exit_code = None;
        running.outcome.restart_required = None;
        store.record_uninstall(&running).unwrap();
        store
            .connection
            .execute(
                "UPDATE uninstall_history SET session_id='earlier-process' WHERE id='interrupted'",
                [],
            )
            .unwrap();
        drop(store);
        let history = EvidenceStore::open(&path)
            .unwrap()
            .uninstall_history()
            .unwrap();
        assert_eq!(history[0].outcome.status, "interrupted");
        assert_eq!(history[0].finished_at, None);
        assert_eq!(history[0].outcome.exit_code, None);
        assert_eq!(history[1].outcome.exit_code, Some(3010));
        assert_eq!(history[1].outcome.restart_required, Some(true));
    }
    #[test]
    fn concurrent_same_application_uninstalls_are_rejected_until_monitor_finishes() {
        let app_id = "fixture:concurrent-execution";
        let active = ActiveUninstall::acquire(app_id).unwrap();
        assert!(ActiveUninstall::acquire(app_id).is_err());
        drop(active);
        assert!(ActiveUninstall::acquire(app_id).is_ok());
    }
    #[test]
    fn official_process_fixture() {
        if let Ok(code) = std::env::var("ATLAS_ISOLATED_TEST_UNINSTALL_EXIT") {
            std::process::exit(code.parse::<i32>().unwrap());
        }
    }
    #[test]
    fn actual_child_exit_is_observed_without_a_shell() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "applications::tests::official_process_fixture",
                "--nocapture",
            ])
            .env("ATLAS_ISOLATED_TEST_UNINSTALL_EXIT", "7")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let status = child.wait().unwrap();
        assert_eq!(status.code(), Some(7));
        let outcome = completed_outcome(&executable_action(), status.code(), Some(pid), None);
        assert_eq!(outcome.status, "failed");
        assert_eq!(outcome.exit_code, Some(7));
    }
    #[test]
    fn replacing_original_directory_invalidates_saved_attribution() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("application");
        std::fs::create_dir(&directory).unwrap();
        let store = EvidenceStore::open(&temp.path().join("evidence.sqlite")).unwrap();
        let app = evidence_app(&directory);
        store.capture(&app).unwrap();
        // Keep the original inode/file identity alive, avoiding filesystem reuse.
        std::fs::rename(&directory, temp.path().join("original-kept")).unwrap();
        std::fs::create_dir(&directory).unwrap();
        assert!(store
            .candidates(&app.id, false)
            .unwrap_err()
            .contains("identité"));
        assert!(directory.is_dir());
    }
    #[test]
    fn removed_install_directory_produces_no_name_based_candidates() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("application");
        std::fs::create_dir(&directory).unwrap();
        let store = EvidenceStore::open(&temp.path().join("evidence.sqlite")).unwrap();
        let app = evidence_app(&directory);
        store.capture(&app).unwrap();
        std::fs::remove_dir(&directory).unwrap();
        std::fs::create_dir(temp.path().join("application-copy")).unwrap();
        assert!(store.candidates(&app.id, false).unwrap().is_empty());
        assert!(store.candidates("unknown-app", false).unwrap().is_empty());
    }
    #[test]
    fn metadata_only_history_does_not_invent_directory_attribution() {
        let temp = tempfile::tempdir().unwrap();
        let location = temp.path().join("unreadable-or-missing-install");
        let app = evidence_app(&location);
        let store = EvidenceStore::open(&temp.path().join("evidence.sqlite")).unwrap();
        store.capture_metadata_only(&app).unwrap();
        std::fs::create_dir(temp.path().join("Application de test isolée")).unwrap();
        assert_eq!(
            store.applications().unwrap()[0].install_location,
            app.install_location
        );
        assert!(store.candidates(&app.id, false).unwrap().is_empty());
    }
    #[cfg(unix)]
    #[test]
    fn symlink_replacement_does_not_count_as_original_residue() {
        let temp = tempfile::tempdir().unwrap();
        let directory = temp.path().join("application");
        std::fs::create_dir(&directory).unwrap();
        let store = EvidenceStore::open(&temp.path().join("evidence.sqlite")).unwrap();
        let app = evidence_app(&directory);
        store.capture(&app).unwrap();
        let original = temp.path().join("original-kept");
        std::fs::rename(&directory, &original).unwrap();
        std::os::unix::fs::symlink(&original, &directory).unwrap();
        assert!(store
            .candidates(&app.id, false)
            .unwrap_err()
            .contains("lien"));
    }
    #[test]
    fn quoted_uninstaller_and_arguments_are_preserved() {
        let args = split_windows_command_line(
            r#""C:\Program Files\Atlas\uninstall.exe" /S "C:\Some Path\data""#,
        )
        .unwrap();
        assert_eq!(
            args,
            vec![
                r"C:\Program Files\Atlas\uninstall.exe",
                "/S",
                r"C:\Some Path\data"
            ]
        );
    }
    #[test]
    fn shell_operators_stay_literal_arguments() {
        let args = split_windows_command_line(r#""C:\Atlas\uninstall.exe" "& calc.exe""#).unwrap();
        assert_eq!(args[1], "& calc.exe");
        assert!(!allowed_executable_name("cmd.exe"));
        assert!(!allowed_executable_name("powershell.exe"));
        assert!(allowed_executable_name("uninstall.exe"));
    }
    #[test]
    fn malformed_commands_are_rejected() {
        assert!(split_windows_command_line("\"unclosed").is_err());
        assert!(split_windows_command_line("test.exe\ncalc.exe").is_err());
        assert!(split_windows_command_line("").is_err());
    }
    #[test]
    fn product_codes_cannot_contain_arguments() {
        assert!(is_product_code("{12345678-1234-5678-90AB-1234567890AB}"));
        assert!(!is_product_code(
            "{12345678-1234-5678-90AB-1234567890AB} /qn"
        ));
        assert!(!is_product_code("{12345678-1234-5678-90AB-1234567890AG}"));
    }
    #[test]
    fn msi_product_identity_is_bound_to_action_not_to_unrelated_guid_arguments() {
        let intended = "{12345678-1234-5678-90AB-1234567890AB}";
        let unrelated = "{87654321-1234-5678-90AB-1234567890AB}";
        let arguments = vec![
            "/x".into(),
            intended.into(),
            "/l*v".into(),
            unrelated.into(),
        ];
        assert_eq!(msi_product_code(&arguments).unwrap(), intended);
        assert_eq!(
            msi_product_code(&[format!("/I{intended}"), "/quiet".into()]).unwrap(),
            intended
        );
        assert!(
            msi_product_code(&["/x".into(), intended.into(), format!("/i{unrelated}")]).is_err()
        );
        assert!(msi_product_code(&["/x".into(), "/quiet".into(), unrelated.into()]).is_err());
        assert!(msi_product_code(&["/l*v".into(), unrelated.into()]).is_err());
        assert!(
            msi_product_code(&[format!("/x{intended}"), "/fomus".into(), unrelated.into()])
                .is_err()
        );
    }
    #[test]
    fn steam_metadata_is_structurally_parsed() {
        let data = parse_vdf(r#""AppState" { "appid" "42" "name" "Example Game" "installdir" "Example Game" "SizeOnDisk" "123456" }"#).unwrap();
        let state = vdf_object(&data, "AppState").unwrap();
        assert_eq!(vdf_text(state, "appid"), Some("42"));
        assert_eq!(vdf_text(state, "name"), Some("Example Game"));
        assert!(parse_vdf(r#""AppState" { "name" "a" "name" "b" }"#).is_err());
        assert!(parse_vdf(r#""AppState" { "name" "a""#).is_err());
    }
    #[test]
    fn steam_libraries_parse_escaped_paths() {
        let data = parse_vdf(r#""libraryfolders" { "0" { "path" "D:\\SteamLibrary" } }"#).unwrap();
        let library = vdf_object(vdf_object(&data, "libraryfolders").unwrap(), "0").unwrap();
        assert_eq!(vdf_text(library, "path"), Some(r"D:\SteamLibrary"));
    }
    #[test]
    fn game_directory_traversal_and_missing_paths_are_rejected() {
        assert!(safe_install_directory(Path::new("/tmp"), "../private").is_none());
        assert!(safe_install_directory(Path::new("/tmp"), r"..\private").is_none());
        assert!(safe_install_directory(Path::new("/tmp"), "C:secret").is_none());
        assert!(
            safe_install_directory(Path::new("/tmp"), "atlas_missing_test_game_9107").is_none()
        );
    }
    #[test]
    fn extended_local_paths_are_accepted_but_network_and_device_paths_rejected() {
        assert_eq!(
            local_windows_path(r"C:\Games\Steam"),
            Some(r"c:\games\steam".into())
        );
        assert_eq!(
            local_windows_path(r"\\?\C:\Games\Steam"),
            Some(r"c:\games\steam".into())
        );
        assert_eq!(local_windows_path(r"\\server\share\app.exe"), None);
        assert_eq!(local_windows_path(r"\\?\UNC\server\share\app.exe"), None);
        assert_eq!(local_windows_path(r"\\.\PhysicalDrive0"), None);
        assert_eq!(local_windows_path(r"C:\app.exe:payload"), None);
    }
    #[test]
    fn nested_volume_mounts_and_aliases_do_not_double_attribute_applications() {
        let volume = |id: &str, mount: &str, aliases: Vec<&str>| Volume {
            id: id.into(),
            name: id.into(),
            mount_point: mount.into(),
            mount_paths: aliases.into_iter().map(str::to_owned).collect(),
            filesystem: Some("NTFS".into()),
            capacity_bytes: 100,
            available_bytes: 20,
            used_bytes: 80,
            physical_disk_ids: vec![],
            media_kind: "unknown".into(),
            removable: false,
        };
        let volumes = vec![
            volume("system", r"C:\", vec![]),
            volume("games", r"D:\", vec![r"C:\GamesDisk\"]),
        ];
        assert_eq!(
            volume_ids(Some(r"\\?\C:\GamesDisk\Game"), &volumes),
            vec!["games"]
        );
        assert_eq!(
            volume_ids(Some(r"C:\GamesDiskOther\Game"), &volumes),
            vec!["system"]
        );
        assert_eq!(volume_ids(Some(r"D:\Game"), &volumes), vec!["games"]);
    }
    #[test]
    fn doubled_quotes_inside_a_quoted_argument_are_preserved() {
        assert_eq!(
            split_windows_command_line(r#"app.exe "a""b""#).unwrap()[1],
            "a\"b"
        );
    }
    #[cfg(windows)]
    #[test]
    fn windows_installer_actions_use_only_a_valid_product_identity() {
        let guid = "{12345678-1234-5678-90AB-1234567890AB}";
        let action = official_uninstall_action(&format!("MsiExec.exe /I{guid} /quiet")).unwrap();
        assert_eq!(
            action,
            UninstallAction::Msi {
                product_code: guid.into()
            }
        );
        assert!(official_uninstall_action("cmd.exe /c calc.exe").is_err());
        assert!(official_uninstall_action("msiexec.exe /x unverified").is_err());
    }
    #[cfg(not(windows))]
    #[test]
    fn linux_inventory_is_explicitly_unsupported_without_fake_data() {
        let inventory = installed_applications().unwrap();
        assert!(!inventory.supported);
        assert!(inventory.applications.is_empty());
        assert!(inventory.games.is_empty());
        assert!(prepare_uninstall("invented").is_err());
        assert!(launch_uninstall("invented").is_err());
    }
}
