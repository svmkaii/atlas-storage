//! Read-only cleaning observations from one existing scan.
//!
//! A documented cache/temp location identifies a purpose, not permission to delete.
//! Every candidate requires manual review; live processes and application dependencies
//! are not inferred. The catalog never creates a recovery plan or mutates a file.
use crate::{
    index::Index,
    models::{FileEntry, ScanStatus},
    recovery::{protected_reason, reject_links_in_existing_path},
    scanner::{is_reparse_point, physical_identity},
    unix_now, AtlasError, Result,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

const MAX_INSPECTED: usize = 50_000;
const MAX_CANDIDATES: usize = 10_000;
const PAGE_SIZE: usize = 500;
const MAX_MARKER_BYTES: u64 = 1_048_576;
const CARGO_CACHE_SIGNATURE: &str = "Signature: 8a477f597d28d172789f06886806bc55";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CleaningKind {
    Temporary,
    BrowserCache,
    Development,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleaningCandidate {
    pub path: String,
    pub name: String,
    pub logical_bytes: u64,
    pub modified_unix: Option<u64>,
    pub age_seconds: Option<u64>,
    pub kind: CleaningKind,
    pub reason: String,
    pub risk: String,
    pub confidence: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleaningCategory {
    pub kind: CleaningKind,
    pub label: String,
    pub description: String,
    pub logical_bytes: u64,
    pub file_count: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CleaningCatalog {
    pub scan_id: String,
    pub volume_id: String,
    pub root: String,
    pub categories: Vec<CleaningCategory>,
    pub entries: Vec<CleaningCandidate>,
    /// Candidates in this bounded observation, not every potentially removable file.
    pub total: u64,
    pub offset: usize,
    pub limit: usize,
    pub inspected_entries: u64,
    pub truncated: bool,
    pub warnings: Vec<String>,
}

/// Trusted backend locations; never accept these roots directly from an IPC request.
#[derive(Debug, Clone, Default)]
pub struct CleaningLocations {
    temporary_roots: Vec<PathBuf>,
    browser_cache_roots: Vec<PathBuf>,
    warnings: Vec<String>,
}
impl CleaningLocations {
    /// Uses OS user locations and documented browser cache subdirectories. No global
    /// filesystem search or elevated privileges are used to discover these locations.
    pub fn discover() -> Self {
        #[cfg(windows)]
        let mut temporary = Vec::new();
        #[cfg(not(windows))]
        let temporary = Vec::new();
        let mut browsers = Vec::new();
        #[cfg(windows)]
        {
            if let Some(local) = std::env::var_os("LOCALAPPDATA") {
                let local = PathBuf::from(local);
                temporary.push(local.join("Temp"));
                chromium_profiles(&local.join("Google/Chrome/User Data"), &mut browsers);
                chromium_profiles(&local.join("Microsoft/Edge/User Data"), &mut browsers);
                firefox_profiles(&local.join("Mozilla/Firefox/Profiles"), &mut browsers);
            }
            // Windows allows the current user's temporary directory to be relocated.
            temporary.push(std::env::temp_dir());
        }
        #[cfg(not(windows))]
        {
            // A shared Unix /tmp is deliberately excluded. A cloud fixture or a
            // privately configured user location can be supplied by trusted callers.
            if let Some(home) = std::env::var_os("HOME") {
                let home = PathBuf::from(home);
                chromium_profiles(&home.join(".cache/google-chrome"), &mut browsers);
                chromium_profiles(&home.join(".cache/chromium"), &mut browsers);
                firefox_profiles(&home.join(".cache/mozilla/firefox"), &mut browsers);
            }
        }
        Self::from_roots(temporary, browsers)
    }
    /// Explicit locations for isolated tests or trusted backend configuration.
    /// These are purpose labels only, and do not make deletion safe or authorized.
    pub fn from_roots(temporary: Vec<PathBuf>, browser_cache: Vec<PathBuf>) -> Self {
        let mut warnings = Vec::new();
        let temporary_roots = canonical_roots(temporary, &mut warnings);
        let browser_cache_roots = canonical_roots(browser_cache, &mut warnings);
        Self {
            temporary_roots,
            browser_cache_roots,
            warnings,
        }
    }
}

fn canonical_roots(roots: Vec<PathBuf>, warnings: &mut Vec<String>) -> Vec<PathBuf> {
    let mut output = Vec::new();
    if roots.len() > 100 {
        warnings.push("La découverte des emplacements est limitée à 100 dossiers par type.".into());
    }
    for root in roots.into_iter().take(100) {
        // A missing browser/profile is ordinary, not a scan failure.
        if !root.exists() {
            continue;
        }
        let valid = root.is_absolute()
            && root.parent().is_some()
            && reject_links_in_existing_path(&root).is_ok()
            && protected_reason(&root).is_none();
        if !valid {
            warnings.push(format!(
                "Emplacement ignoré car protégé, relatif ou lié : {}",
                root.display()
            ));
            continue;
        }
        if let Ok(canonical) = fs::canonicalize(&root) {
            if canonical.is_dir() && !output.contains(&canonical) {
                output.push(canonical);
            }
        }
    }
    output
}

fn chromium_profiles(root: &Path, output: &mut Vec<PathBuf>) {
    let Ok(profiles) = fs::read_dir(root) else {
        return;
    };
    for profile in profiles.take(100).flatten() {
        let name = profile.file_name().to_string_lossy().into_owned();
        if name == "Default"
            || name
                .strip_prefix("Profile ")
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        {
            output.push(profile.path().join("Cache/Cache_Data"));
            output.push(profile.path().join("Code Cache"));
        }
    }
}
fn firefox_profiles(root: &Path, output: &mut Vec<PathBuf>) {
    let Ok(profiles) = fs::read_dir(root) else {
        return;
    };
    for profile in profiles.take(100).flatten() {
        output.push(profile.path().join("cache2/entries"));
    }
}

/// Bounded, scan/volume-scoped observations. All sizes come from distinct indexed
/// files whose live identity and metadata still match the scan. A fresh recovery
/// preview must independently validate any later manual selection.
pub fn catalog(
    index: &Index,
    scan_id: &str,
    locations: &CleaningLocations,
    offset: usize,
    limit: usize,
) -> Result<CleaningCatalog> {
    let summary = index
        .summary(scan_id)?
        .ok_or_else(|| AtlasError::Invalid("Analyse introuvable ou encore en cours".into()))?;
    if summary.status == ScanStatus::Running {
        return Err(AtlasError::Invalid(
            "Attendez la fin de l'analyse avant d'examiner le nettoyage".into(),
        ));
    }
    let root = PathBuf::from(&summary.root);
    let mut warnings = locations.warnings.clone();
    warnings.push("La détection couvre les emplacements temporaires utilisateur connus, certains caches Chrome/Edge/Firefox et les dossiers Cargo/npm accompagnés de marqueurs vérifiables. D'autres caches ou fichiers temporaires peuvent ne pas figurer dans ce catalogue.".into());
    warnings.push("Ces tailles logiques décrivent les fichiers observés, pas un espace garanti récupérable. Leur présence dans un cache ou un dossier temporaire ne prouve pas qu'ils sont inutilisés.".into());
    warnings.push("Fermez les applications concernées et examinez chaque fichier. Aucun élément n'est sélectionné automatiquement ; sauvegardes, liens, composants système et fichiers modifiés depuis l'analyse sont exclus.".into());
    if summary.status != ScanStatus::Complete || summary.inaccessible_count > 0 {
        warnings.push("L'analyse est partielle ou contient des zones inaccessibles. Ce catalogue ne couvre que les fichiers effectivement indexés.".into());
    }
    let mut observed = 0usize;
    let mut candidates = Vec::new();
    let mut truncated = false;
    let mut changed = 0usize;
    let mut markers = HashMap::new();
    loop {
        let page = index.accounted_files_page(
            scan_id,
            observed,
            PAGE_SIZE.min(MAX_INSPECTED - observed),
        )?;
        if page.entries.is_empty() {
            break;
        }
        for entry in page.entries {
            observed += 1;
            let path = Path::new(&entry.path);
            if !path.starts_with(&root) || protected_reason(path).is_some() {
                continue;
            }
            let purpose = if locations
                .temporary_roots
                .iter()
                .any(|r| path.starts_with(r))
            {
                Some((CleaningKind::Temporary, "Fichier situé dans un emplacement temporaire de l'utilisateur. Son âge ne démontre pas qu'une application a cessé de l'utiliser.".into(), "verified_location"))
            } else if locations
                .browser_cache_roots
                .iter()
                .any(|r| path.starts_with(r))
            {
                Some((CleaningKind::BrowserCache, "Fichier situé dans un sous-dossier de cache documenté du navigateur. Le navigateur peut encore l'utiliser ; son contenu et ses processus n'ont pas été inspectés.".into(), "verified_location"))
            } else {
                development_reason(path, &root, &mut markers)
                    .map(|reason| (CleaningKind::Development, reason, "manifest_verified"))
            };
            let Some((kind, reason, confidence)) = purpose else {
                continue;
            };
            if !still_matches(&entry) {
                changed += 1;
                continue;
            }
            candidates.push(CleaningCandidate {
                path: entry.path,
                name: entry.name,
                logical_bytes: entry.logical_bytes,
                modified_unix: entry.modified_unix,
                age_seconds: entry
                    .modified_unix
                    .and_then(|modified| unix_now().checked_sub(modified)),
                kind,
                reason,
                risk: "review_required".into(),
                confidence: confidence.into(),
            });
            if candidates.len() == MAX_CANDIDATES {
                truncated = true;
                break;
            }
        }
        if candidates.len() == MAX_CANDIDATES {
            break;
        }
        if observed >= MAX_INSPECTED {
            truncated = (observed as u64) < page.total;
            break;
        }
        if (observed as u64) >= page.total {
            break;
        }
    }
    if truncated {
        warnings.push(format!("Catalogue limité à {MAX_INSPECTED} fichiers examinés et {MAX_CANDIDATES} candidats. Les résultats sont partiels ; utilisez l'exploration pour examiner les autres fichiers."));
    }
    if changed > 0 {
        warnings.push(format!("{changed} fichier(s) ont changé, sont devenus inaccessibles ou traversent un lien depuis l'analyse ; ils ne sont pas proposés."));
    }
    let categories = [CleaningKind::Temporary, CleaningKind::BrowserCache, CleaningKind::Development].into_iter().map(|kind| {
        let (label, description) = match kind {
            CleaningKind::Temporary => ("Fichiers temporaires", "Fichiers d'un emplacement temporaire connu. Certains peuvent encore être nécessaires ou ouverts."),
            CleaningKind::BrowserCache => ("Caches de navigateurs", "Copies conservées par le navigateur pour accélérer son fonctionnement. Fermez-le avant toute décision."),
            CleaningKind::Development => ("Fichiers de développement", "Résultats de compilation ou dépendances identifiés par des manifestes. Les recréer peut nécessiter des outils et une connexion."),
        };
        CleaningCategory { kind, label: label.into(), description: description.into(), logical_bytes: candidates.iter().filter(|c| c.kind == kind).map(|c| c.logical_bytes).sum(), file_count: candidates.iter().filter(|c| c.kind == kind).count() as u64 }
    }).collect();
    let total = candidates.len() as u64;
    let limit = limit.clamp(1, 500);
    let entries = candidates.into_iter().skip(offset).take(limit).collect();
    Ok(CleaningCatalog {
        scan_id: summary.id,
        volume_id: summary.volume_id,
        root: summary.root,
        categories,
        entries,
        total,
        offset,
        limit,
        inspected_entries: observed as u64,
        truncated,
        warnings,
    })
}

fn still_matches(entry: &FileEntry) -> bool {
    let path = Path::new(&entry.path);
    if reject_links_in_existing_path(path).is_err() {
        return false;
    }
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    metadata.is_file()
        && !is_reparse_point(&metadata)
        && metadata.len() == entry.logical_bytes
        && entry.identity.is_some()
        && physical_identity(path, &metadata) == entry.identity
        && metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|time| time.as_secs())
            == entry.modified_unix
}

fn marker_text(path: &Path) -> Option<String> {
    if reject_links_in_existing_path(path).is_err() || protected_reason(path).is_some() {
        return None;
    }
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_MARKER_BYTES || is_reparse_point(&metadata) {
        return None;
    }
    fs::read_to_string(path).ok()
}
fn marker_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&marker_text(path)?).ok()
}

fn development_reason(
    path: &Path,
    scan_root: &Path,
    cache: &mut HashMap<PathBuf, Option<String>>,
) -> Option<String> {
    for ancestor in path.ancestors().skip(1).take(512) {
        if !ancestor.starts_with(scan_root) {
            break;
        }
        let name = ancestor
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        if name != "target" && name != "node_modules" {
            continue;
        }
        if let Some(value) = cache.get(ancestor) {
            if value.is_some() {
                return value.clone();
            }
            continue;
        }
        let reason = ancestor.parent().and_then(|project| {
            if !project.starts_with(scan_root) { return None; }
            match name {
                "target" => {
                    let tag = marker_text(&ancestor.join("CACHEDIR.TAG"))?;
                    let manifest = marker_text(&project.join("Cargo.toml"))?;
                    if tag.lines().next().is_none_or(|line| line.trim() != CARGO_CACHE_SIGNATURE) || !manifest.lines().any(|line| matches!(line.trim(), "[package]" | "[workspace]")) { return None; }
                    Some("Fichier d'un dossier target marqué comme cache de compilation Cargo (CACHEDIR.TAG) et associé à un manifeste Cargo.toml. La reconstruction peut être longue et dépend des outils du projet.".into())
                }
                "node_modules" => {
                    let manifest = marker_json(&project.join("package.json"))?;
                    let lock = marker_json(&project.join("package-lock.json"))?;
                    let installed = marker_json(&ancestor.join(".package-lock.json"))?;
                    let name = manifest.get("name")?.as_str()?;
                    if lock.get("name").and_then(|v| v.as_str()).is_none_or(|n| n != name)
                        || !lock.get("lockfileVersion").and_then(|v| v.as_u64()).is_some_and(|v| (1..=3).contains(&v))
                        || !installed.get("lockfileVersion").and_then(|v| v.as_u64()).is_some_and(|v| (2..=3).contains(&v)) { return None; }
                    Some("Fichier de dépendances node_modules rattaché à un package.json et à des fichiers de verrouillage npm identifiables. Le projet peut cesser de fonctionner tant que ses dépendances ne sont pas réinstallées ; une connexion peut être nécessaire.".into())
                }
                _ => None,
            }
        });
        cache.insert(ancestor.to_path_buf(), reason.clone());
        if reason.is_some() {
            return reason;
        }
    }
    None
}
