//! Additional game discovery from structured GDK installation manifests.
//! File names and executable presence alone are never proof that a directory is a game.
use crate::{applications::InstalledApplication, platform::Volume};
use serde::{Deserialize, Serialize};
#[cfg(any(windows, test))]
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifiedGames {
    pub games: Vec<InstalledApplication>,
    pub warnings: Vec<String>,
    pub supported: bool,
}

/// Discover the standard Xbox/GDK installation location independently for each volume.
/// Older protected WindowsApps installations and custom library paths are not guessed.
pub fn discover_xbox_games(volumes: &[Volume]) -> VerifiedGames {
    #[cfg(windows)]
    {
        let roots: Vec<_> = volumes
            .iter()
            .map(|volume| Path::new(&volume.mount_point).join("XboxGames"))
            .collect();
        let mut report = discover_at_roots(&roots, volumes);
        report.supported = true;
        report
    }
    #[cfg(not(windows))]
    {
        let _ = volumes;
        VerifiedGames {
            games: vec![],
            warnings: vec![],
            supported: false,
        }
    }
}

#[cfg(any(windows, test))]
#[derive(Debug)]
struct GdkManifest {
    identity: String,
    version: String,
    display_name: String,
    publisher: Option<String>,
    executables: Vec<String>,
}

#[cfg(any(windows, test))]
fn parse_gdk_manifest(bytes: &[u8]) -> Result<GdkManifest, String> {
    use quick_xml::{events::Event, Reader, XmlVersion};
    const LIMIT: usize = 1024 * 1024;
    if bytes.len() > LIMIT {
        return Err("Le manifeste Xbox dépasse la taille autorisée.".into());
    }
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(true);
    let mut stack: Vec<String> = vec![];
    let (mut identity, mut version, mut name, mut publisher) = (None, None, None, None);
    let mut executables = vec![];
    let mut root_seen = false;
    let mut root_finished = false;
    loop {
        let event = reader.read_event();
        let empty = matches!(&event, Ok(Event::Empty(_)));
        match event {
            Ok(Event::Start(element)) | Ok(Event::Empty(element)) => {
                let tag = element.name().as_ref().to_owned();
                if stack.is_empty() {
                    if root_seen || tag != "Game" {
                        return Err("Le manifeste ne décrit pas une installation GDK Game.".into());
                    }
                    root_seen = true;
                }
                if stack.len() > 24 {
                    return Err("Le manifeste Xbox est trop profondément imbriqué.".into());
                }
                let mut attributes = std::collections::HashMap::new();
                for attribute in element.attributes() {
                    let attribute = attribute.map_err(|_| "Un attribut Xbox est invalide.")?;
                    let value = attribute
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|_| "Une valeur Xbox est invalide.")?
                        .into_owned();
                    if value.len() > 8192
                        || attributes
                            .insert(attribute.key.as_ref().to_owned(), value)
                            .is_some()
                    {
                        return Err(
                            "Le manifeste Xbox contient un attribut excessif ou dupliqué.".into(),
                        );
                    }
                }
                if stack.as_slice() == ["Game"] && tag == "Identity" {
                    if identity.is_some() {
                        return Err("Le manifeste Xbox contient plusieurs identités.".into());
                    }
                    identity = attributes.remove("Name");
                    version = attributes.remove("Version");
                    publisher = attributes.remove("Publisher");
                } else if stack.as_slice() == ["Game"] && tag == "ShellVisuals" {
                    name = attributes.remove("DefaultDisplayName");
                    if let Some(display_publisher) = attributes.remove("PublisherDisplayName") {
                        publisher = Some(display_publisher);
                    }
                } else if stack.as_slice() == ["Game", "ExecutableList"] && tag == "Executable" {
                    if let Some(executable) = attributes.remove("Name") {
                        if executables.len() >= 64 {
                            return Err("Le manifeste Xbox contient trop d’exécutables.".into());
                        }
                        // Check path shape even when the executable is not present.
                        safe_relative(&executable)?;
                        executables.push(executable);
                    }
                }
                if !empty {
                    stack.push(tag);
                } else if stack.is_empty() {
                    root_finished = true;
                }
            }
            Ok(Event::End(_)) => {
                if stack.pop().is_none() {
                    return Err("Le manifeste Xbox contient une fermeture invalide.".into());
                }
                if stack.is_empty() {
                    root_finished = true;
                }
            }
            Ok(Event::DocType(_)) | Ok(Event::GeneralRef(_)) => {
                return Err(
                    "Les déclarations et références externes XML ne sont pas acceptées.".into(),
                );
            }
            Ok(Event::Eof) => break,
            Ok(Event::Text(text)) => {
                if stack.is_empty() && !text.as_ref().bytes().all(|byte| byte.is_ascii_whitespace())
                {
                    return Err("Le manifeste Xbox contient du texte hors du document.".into());
                }
            }
            Ok(_) => {}
            Err(_) => return Err("Le manifeste Xbox n’est pas un document XML valide.".into()),
        }
    }
    if !root_seen || !root_finished || !stack.is_empty() {
        return Err("Le manifeste Xbox est incomplet.".into());
    }
    let identity = identity
        .filter(|value| !value.trim().is_empty() && value.len() <= 255)
        .ok_or("L’identité de ce jeu Xbox n’est pas vérifiable.")?;
    let version = version
        .filter(|value| valid_version(value))
        .ok_or("La version GDK n’est pas vérifiable.")?;
    if executables.is_empty() {
        return Err("Le manifeste Xbox n’identifie aucun exécutable local.".into());
    }
    let display_name = name
        .filter(|value| !value.trim().is_empty() && !value.starts_with("ms-resource:"))
        .unwrap_or_else(|| identity.clone());
    Ok(GdkManifest {
        identity,
        version,
        display_name,
        publisher,
        executables,
    })
}

#[cfg(any(windows, test))]
fn valid_version(value: &str) -> bool {
    let components: Vec<_> = value.split('.').collect();
    components.len() == 4
        && components.iter().all(|part| {
            !part.is_empty()
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && part.parse::<u16>().is_ok()
        })
}

#[cfg(any(windows, test))]
fn safe_relative(name: &str) -> Result<PathBuf, String> {
    if name.is_empty() || name.starts_with(['/', '\\']) || name.contains([':', '\0']) {
        return Err("Un exécutable Xbox utilise un chemin non autorisé.".into());
    }
    let mut path = PathBuf::new();
    for component in name.split(['/', '\\']) {
        if component.is_empty()
            || matches!(component, "." | "..")
            || component.ends_with(['.', ' '])
        {
            return Err("Un exécutable Xbox sort de son dossier d’installation.".into());
        }
        path.push(component);
    }
    Ok(path)
}

#[cfg(any(windows, test))]
fn plain_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_dir() && !crate::scanner::is_reparse_point(&metadata))
}

#[cfg(any(windows, test))]
fn verified_executable(content: &Path, relative: &str) -> bool {
    let Ok(relative) = safe_relative(relative) else {
        return false;
    };
    let mut path = content.to_path_buf();
    let count = relative.components().count();
    for (index, component) in relative.components().enumerate() {
        path.push(component);
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            return false;
        };
        if crate::scanner::is_reparse_point(&metadata)
            || (index + 1 == count && !metadata.is_file())
            || (index + 1 < count && !metadata.is_dir())
        {
            return false;
        }
    }
    true
}

#[cfg(any(windows, test))]
fn discover_at_roots(roots: &[PathBuf], volumes: &[Volume]) -> VerifiedGames {
    use std::io::Read;
    let mut report = VerifiedGames {
        games: vec![],
        warnings: vec![],
        supported: true,
    };
    let mut seen = HashSet::new();
    for root in roots {
        match std::fs::symlink_metadata(root) {
            Ok(metadata) if !metadata.is_dir() || crate::scanner::is_reparse_point(&metadata) => {
                push_warning(&mut report, format!("La bibliothèque Xbox « {} » est un lien ou n’est pas un dossier ; elle n’a pas été suivie.", root.display()));
                continue;
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                push_warning(
                    &mut report,
                    format!(
                        "La bibliothèque Xbox « {} » ne peut pas être vérifiée.",
                        root.display()
                    ),
                );
                continue;
            }
        }
        let entries = match std::fs::read_dir(root) {
            Ok(entries) => entries,
            Err(_) => {
                push_warning(
                    &mut report,
                    format!(
                        "La bibliothèque Xbox « {} » n’est pas accessible.",
                        root.display()
                    ),
                );
                continue;
            }
        };
        for (count, entry) in entries.enumerate() {
            if count >= 5000 {
                push_warning(&mut report, format!("La bibliothèque Xbox « {} » dépasse la limite de 5 000 dossiers ; l’inventaire est partiel.", root.display()));
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    push_warning(
                        &mut report,
                        format!(
                            "Un dossier Xbox de « {} » n’a pas pu être examiné.",
                            root.display()
                        ),
                    );
                    continue;
                }
            };
            let directory = entry.path();
            let content = directory.join("Content");
            if !plain_directory(&directory) || !plain_directory(&content) {
                continue;
            }
            let manifest = content.join("MicrosoftGame.config");
            let Ok(metadata) = std::fs::symlink_metadata(&manifest) else {
                continue;
            };
            if !metadata.is_file() || crate::scanner::is_reparse_point(&metadata) {
                continue;
            }
            let parsed = (|| {
                let file = std::fs::File::open(&manifest)
                    .map_err(|_| "Le manifeste est inaccessible.".to_string())?;
                let mut bytes = vec![];
                file.take(1024 * 1024 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(|_| "Le manifeste ne peut pas être lu.".to_string())?;
                parse_gdk_manifest(&bytes)
            })();
            let parsed = match parsed {
                Ok(parsed) => parsed,
                Err(error) => {
                    push_warning(&mut report, format!("{} : {error}", manifest.display()));
                    continue;
                }
            };
            if !parsed
                .executables
                .iter()
                .any(|executable| verified_executable(&content, executable))
            {
                push_warning(&mut report, format!("Le manifeste « {} » n’a plus d’exécutable local vérifiable ; il n’est pas présenté comme un jeu installé.", manifest.display()));
                continue;
            }
            let Ok(canonical) = content.canonicalize() else {
                continue;
            };
            if !seen.insert(canonical.clone()) {
                continue;
            }
            let location = canonical.to_string_lossy().into_owned();
            let volume_ids = containing_volume(&canonical, volumes);
            let id = format!("xbox:{}:{}", parsed.identity, location);
            report.games.push(InstalledApplication {
                id, name: parsed.display_name, publisher: parsed.publisher,
                version: Some(parsed.version), install_location: Some(location),
                size_bytes: None, size_source: None, platform: "xbox".into(), volume_ids,
                uninstall_available: false,
                uninstall_reason: Some("Utilisez l’application Xbox ou les Paramètres Windows pour désinstaller ce jeu. Atlas identifie son manifeste GDK mais ne dispose pas encore d’une association vérifiée avec son désinstalleur officiel.".into()),
            });
        }
    }
    report
        .games
        .sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    report
}

#[cfg(any(windows, test))]
fn push_warning(report: &mut VerifiedGames, warning: String) {
    if report.warnings.len() < 100 {
        report.warnings.push(warning);
    } else if report.warnings.len() == 100 {
        report.warnings.push("D’autres dossiers Xbox n’ont pas pu être vérifiés. Les avertissements détaillés sont limités à 100 ; l’inventaire peut être incomplet.".into());
    }
}

#[cfg(any(windows, test))]
fn containing_volume(path: &Path, volumes: &[Volume]) -> Vec<String> {
    // Prefer the deepest actual mount, so a mounted volume is not attributed to both.
    let mut matches = vec![];
    for volume in volumes {
        for mount in std::iter::once(&volume.mount_point).chain(&volume.mount_paths) {
            let Ok(mount) = Path::new(mount).canonicalize() else {
                continue;
            };
            #[cfg(windows)]
            let contains = {
                let location = path.to_string_lossy().to_lowercase();
                let prefix = mount.to_string_lossy().to_lowercase();
                location == prefix
                    || location.starts_with(&format!("{}\\", prefix.trim_end_matches('\\')))
            };
            #[cfg(not(windows))]
            let contains = path.starts_with(&mount);
            if contains {
                matches.push((mount.components().count(), volume.id.clone()));
            }
        }
    }
    let max = matches.iter().map(|(depth, _)| *depth).max();
    let mut ids: Vec<_> = matches
        .into_iter()
        .filter(|(depth, _)| Some(*depth) == max)
        .map(|(_, id)| id)
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    const MANIFEST: &str = r#"<?xml version="1.0" encoding="utf-8"?><Game configVersion="1"><Identity Name="Fixture.Game" Publisher="CN=Fixture" Version="1.2.3.4"/><ExecutableList><Executable Name="bin\game.exe" Id="Game"/></ExecutableList><ShellVisuals DefaultDisplayName="A &amp; B" PublisherDisplayName="Fixture Studios"/></Game>"#;
    fn volume(root: &Path) -> Volume {
        Volume {
            id: "fixture-volume".into(),
            name: "Fixture".into(),
            mount_point: root.to_string_lossy().into_owned(),
            mount_paths: vec![],
            filesystem: None,
            capacity_bytes: 0,
            available_bytes: 0,
            used_bytes: 0,
            physical_disk_ids: vec![],
            media_kind: "unknown".into(),
            removable: false,
        }
    }
    #[test]
    fn structured_gdk_identity_and_entities_are_parsed() {
        let manifest = parse_gdk_manifest(MANIFEST.as_bytes()).unwrap();
        assert_eq!(manifest.identity, "Fixture.Game");
        assert_eq!(manifest.display_name, "A & B");
        assert_eq!(manifest.version, "1.2.3.4");
        assert_eq!(manifest.executables, vec!["bin\\game.exe"]);
    }
    #[test]
    fn malformed_injected_or_non_game_metadata_is_rejected() {
        assert!(parse_gdk_manifest(b"<Game><Identity Name='x' Version='1.2.3.4'/>").is_err());
        assert!(parse_gdk_manifest(
            MANIFEST
                .replace("bin\\game.exe", "..\\outside.exe")
                .as_bytes()
        )
        .is_err());
        assert!(parse_gdk_manifest(MANIFEST.replace("<Game configVersion=\"1\">", "<!DOCTYPE Game [<!ENTITY secret SYSTEM 'file:///private'>]><Game configVersion=\"1\">").as_bytes()).is_err());
        assert!(parse_gdk_manifest(MANIFEST.replace("Fixture.Game", "").as_bytes()).is_err());
        assert!(parse_gdk_manifest(MANIFEST.replace("1.2.3.4", "1.2").as_bytes()).is_err());
        assert!(parse_gdk_manifest(
            MANIFEST
                .replace("<Game configVersion=\"1\">", "<Application>")
                .replace("</Game>", "</Application>")
                .as_bytes()
        )
        .is_err());
        assert!(parse_gdk_manifest(&vec![b'x'; 1024 * 1024 + 1]).is_err());
        assert!(parse_gdk_manifest(format!("{MANIFEST}{MANIFEST}").as_bytes()).is_err());
        assert!(parse_gdk_manifest(
            MANIFEST
                .replace("bin\\game.exe", "C:\\outside.exe")
                .as_bytes()
        )
        .is_err());
        assert!(parse_gdk_manifest(
            MANIFEST
                .replace("bin\\game.exe", "bin\\game.exe:alternate")
                .as_bytes()
        )
        .is_err());
        assert!(parse_gdk_manifest(
            MANIFEST
                .replace("<Identity Name=", "<Identity Name=\"Duplicate\" Name=")
                .as_bytes()
        )
        .is_err());
    }
    #[test]
    fn manifest_must_match_local_installation_and_size_stays_unknown() {
        let fixture = tempfile::tempdir().unwrap();
        let roots = vec![fixture.path().join("XboxGames")];
        let content = roots[0].join("Folder").join("Content");
        std::fs::create_dir_all(content.join("bin")).unwrap();
        std::fs::write(content.join("MicrosoftGame.config"), MANIFEST).unwrap();
        assert!(discover_at_roots(&roots, &[volume(fixture.path())])
            .games
            .is_empty());
        std::fs::write(
            content.join("bin").join("game.exe"),
            b"fixture executable, never run",
        )
        .unwrap();
        let report = discover_at_roots(&roots, &[volume(fixture.path())]);
        assert_eq!(report.games.len(), 1);
        assert_eq!(report.games[0].volume_ids, vec!["fixture-volume"]);
        assert_eq!(report.games[0].size_bytes, None);
        assert!(!report.games[0].uninstall_available);
        // No manifest means an exe-bearing folder is not called a game.
        std::fs::remove_file(content.join("MicrosoftGame.config")).unwrap();
        assert!(discover_at_roots(&roots, &[volume(fixture.path())])
            .games
            .is_empty());
    }
    #[test]
    fn mounted_game_volume_is_not_attributed_to_parent_and_warnings_are_bounded() {
        let fixture = tempfile::tempdir().unwrap();
        let nested = fixture.path().join("mounted-games");
        let content = nested.join("XboxGames").join("Folder").join("Content");
        std::fs::create_dir_all(&content).unwrap();
        let outer = volume(fixture.path());
        let mut inner = volume(&nested);
        inner.id = "nested-volume".into();
        assert_eq!(
            containing_volume(&content.canonicalize().unwrap(), &[outer, inner]),
            vec!["nested-volume"]
        );
        let mut report = VerifiedGames {
            games: vec![],
            warnings: vec![],
            supported: true,
        };
        for _ in 0..200 {
            push_warning(&mut report, "Fixture inaccessible".into());
        }
        assert_eq!(report.warnings.len(), 101);
        assert!(report.warnings.last().unwrap().contains("incomplet"));
    }
    #[cfg(unix)]
    #[test]
    fn linked_executable_is_never_accepted_as_installation_evidence() {
        let fixture = tempfile::tempdir().unwrap();
        let roots = vec![fixture.path().join("XboxGames")];
        let content = roots[0].join("Folder").join("Content");
        std::fs::create_dir_all(content.join("bin")).unwrap();
        std::fs::write(content.join("MicrosoftGame.config"), MANIFEST).unwrap();
        let outside = fixture.path().join("outside.exe");
        std::fs::write(&outside, b"fixture").unwrap();
        std::os::unix::fs::symlink(outside, content.join("bin").join("game.exe")).unwrap();
        assert!(discover_at_roots(&roots, &[volume(fixture.path())])
            .games
            .is_empty());
    }
}
