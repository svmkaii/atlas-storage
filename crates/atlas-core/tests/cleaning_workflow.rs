use atlas_core::{
    cleaning::{self, CleaningKind, CleaningLocations},
    index::Index,
    models::{ScanOptions, ScanSummary},
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
use tempfile::TempDir;

fn fixture() -> (TempDir, TempDir, Index) {
    let files = TempDir::new().unwrap();
    let state = TempDir::new().unwrap();
    let index = Index::open(state.path().join("index.sqlite3")).unwrap();
    (files, state, index)
}
fn scan(index: &mut Index, root: &Path, volume: &str) -> ScanSummary {
    index
        .scan(
            volume,
            root,
            &ScanOptions::default(),
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap()
}
fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}
fn location(root: PathBuf) -> CleaningLocations {
    CleaningLocations::from_roots(vec![root], Vec::new())
}

#[test]
fn known_temporary_location_does_not_classify_similarly_named_folders() {
    let (files, _state, mut index) = fixture();
    let temporary = files.path().join("actual-user-temp");
    write(&temporary.join("old.tmp"), &[3u8; 29]);
    write(&files.path().join("temp/do-not-infer.tmp"), &[4u8; 40]);
    write(
        &files.path().join("actual-user-temp-copy/personal.txt"),
        &[4u8; 80],
    );
    let snapshot = scan(&mut index, files.path(), "volume-a");
    let result =
        cleaning::catalog(&index, &snapshot.id, &location(temporary.clone()), 0, 50).unwrap();
    assert_eq!(result.total, 1);
    assert_eq!(result.entries[0].logical_bytes, 29);
    assert_eq!(result.entries[0].kind, CleaningKind::Temporary);
    assert_eq!(result.entries[0].risk, "review_required");
    assert_eq!(result.entries[0].confidence, "verified_location");
    assert!(result.entries[0].age_seconds.is_some());
    assert_eq!(
        result
            .categories
            .iter()
            .map(|c| c.logical_bytes)
            .sum::<u64>(),
        29
    );
    assert_eq!(fs::read(temporary.join("old.tmp")).unwrap(), vec![3u8; 29]);
}

#[test]
fn browser_cache_root_only_covers_verified_subtree_and_protects_saves() {
    let (files, _state, mut index) = fixture();
    let cache = files.path().join("profile/Cache/Cache_Data");
    write(&cache.join("f_0001"), &[7u8; 20]);
    write(&cache.join("saves/player.dat"), &[2u8; 90]);
    write(&files.path().join("profile/Login Data"), &[1u8; 50]);
    let snapshot = scan(&mut index, files.path(), "volume-a");
    let locations = CleaningLocations::from_roots(Vec::new(), vec![cache]);
    let result = cleaning::catalog(&index, &snapshot.id, &locations, 0, 50).unwrap();
    assert_eq!(result.total, 1);
    assert_eq!(result.entries[0].kind, CleaningKind::BrowserCache);
    assert!(result.entries[0].reason.contains("encore l'utiliser"));
    assert_eq!(
        result.categories.iter().map(|c| c.file_count).sum::<u64>(),
        1
    );
}

#[test]
fn cargo_build_cache_requires_real_manifest_and_standard_marker() {
    let (files, _state, mut index) = fixture();
    let project = files.path().join("rust-project");
    write(
        &project.join("Cargo.toml"),
        b"[package]\nname = 'fixture'\nversion = '0.1.0'\n",
    );
    write(
        &project.join("target/CACHEDIR.TAG"),
        b"Signature: 8a477f597d28d172789f06886806bc55\n# Cache directory\n",
    );
    write(&project.join("target/debug/program.pdb"), &[0u8; 100]);
    write(
        &files.path().join("personal/target/photos.bin"),
        &[0u8; 200],
    );
    write(&files.path().join("invalid/Cargo.toml"), b"[package]\n");
    write(
        &files.path().join("invalid/target/CACHEDIR.TAG"),
        b"not-a-cache-marker\n",
    );
    write(&files.path().join("invalid/target/keep.bin"), &[0u8; 100]);
    let snapshot = scan(&mut index, files.path(), "volume-a");
    let result =
        cleaning::catalog(&index, &snapshot.id, &CleaningLocations::default(), 0, 50).unwrap();
    assert!(result
        .entries
        .iter()
        .any(|c| c.path.ends_with("program.pdb")));
    assert!(result
        .entries
        .iter()
        .all(|c| c.path.contains("rust-project")));
    assert!(result
        .entries
        .iter()
        .all(|c| c.kind == CleaningKind::Development && c.confidence == "manifest_verified"));
}

#[test]
fn npm_dependencies_require_matching_manifest_and_parseable_lockfiles() {
    let (files, _state, mut index) = fixture();
    for (folder, lock_name) in [("validated", "fixture"), ("mismatched", "other")] {
        let project = files.path().join(folder);
        write(
            &project.join("package.json"),
            br#"{"name":"fixture","dependencies":{"module":"1.0.0"}}"#,
        );
        write(
            &project.join("package-lock.json"),
            format!("{{\"name\":\"{lock_name}\",\"lockfileVersion\":3}}").as_bytes(),
        );
        write(
            &project.join("node_modules/.package-lock.json"),
            br#"{"lockfileVersion":3}"#,
        );
        write(&project.join("node_modules/module/index.js"), &[1u8; 101]);
    }
    write(
        &files.path().join("ordinary/node_modules/personal.txt"),
        &[2u8; 102],
    );
    let snapshot = scan(&mut index, files.path(), "volume-a");
    let result =
        cleaning::catalog(&index, &snapshot.id, &CleaningLocations::default(), 0, 50).unwrap();
    assert!(result.entries.iter().any(|c| c.path.ends_with("index.js")));
    assert!(result.entries.iter().all(|c| c.path.contains("validated")));
    assert!(result
        .entries
        .iter()
        .all(|c| c.reason.contains("cesser de fonctionner")));
}

#[test]
fn changed_files_are_omitted_instead_of_reporting_stale_size() {
    let (files, _state, mut index) = fixture();
    let temporary = files.path().join("user-temp");
    let file = temporary.join("changing.tmp");
    write(&file, &[2u8; 10]);
    let snapshot = scan(&mut index, files.path(), "volume-a");
    fs::write(&file, [3u8; 99]).unwrap();
    let result = cleaning::catalog(&index, &snapshot.id, &location(temporary), 0, 50).unwrap();
    assert_eq!(result.total, 0);
    assert!(result
        .warnings
        .iter()
        .any(|w| w.contains("1 fichier(s) ont changé")));
    assert_eq!(fs::metadata(file).unwrap().len(), 99);
}

#[test]
fn file_age_uses_real_modification_time_and_keeps_future_date_unknown() {
    let (files, _state, mut index) = fixture();
    let temp = files.path().join("user-temp");
    let old = temp.join("old.tmp");
    let future = temp.join("future.tmp");
    write(&old, &[1u8; 5]);
    write(&future, &[1u8; 6]);
    let now = atlas_core::unix_now();
    for (file, timestamp) in [(&old, now - 172_800), (&future, now + 172_800)] {
        fs::File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_times(
                fs::FileTimes::new().set_modified(
                    std::time::UNIX_EPOCH + std::time::Duration::from_secs(timestamp),
                ),
            )
            .unwrap();
    }
    let snapshot = scan(&mut index, files.path(), "volume-a");
    let result = cleaning::catalog(&index, &snapshot.id, &location(temp), 0, 50).unwrap();
    let old = result
        .entries
        .iter()
        .find(|entry| entry.name == "old.tmp")
        .unwrap();
    assert!((172_800..=172_810).contains(&old.age_seconds.unwrap()));
    let future = result
        .entries
        .iter()
        .find(|entry| entry.name == "future.tmp")
        .unwrap();
    assert!(future.age_seconds.is_none());
    assert!(result
        .entries
        .iter()
        .all(|entry| entry.risk == "review_required"));
}

#[test]
fn catalog_pagination_preserves_scope_and_distinct_total() {
    let (first, _state, mut index) = fixture();
    let second = TempDir::new().unwrap();
    let temp_a = first.path().join("user-temp");
    let temp_b = second.path().join("user-temp");
    write(&temp_a.join("a.tmp"), &[1u8; 11]);
    write(&temp_a.join("b.tmp"), &[1u8; 22]);
    write(&temp_a.join("c.tmp"), &[1u8; 33]);
    write(&temp_b.join("other.tmp"), &[1u8; 100]);
    let a = scan(&mut index, first.path(), "volume-a");
    let b = scan(&mut index, second.path(), "volume-b");
    let locations = CleaningLocations::from_roots(vec![temp_a, temp_b], Vec::new());
    let page = cleaning::catalog(&index, &a.id, &locations, 1, 1).unwrap();
    assert_eq!(page.total, 3);
    assert_eq!(page.entries.len(), 1);
    assert_eq!(page.entries[0].logical_bytes, 22);
    assert_eq!(
        page.categories.iter().map(|c| c.logical_bytes).sum::<u64>(),
        66
    );
    assert_eq!(page.volume_id, "volume-a");
    let other = cleaning::catalog(&index, &b.id, &locations, 0, 50).unwrap();
    assert_eq!(other.total, 1);
    assert_eq!(other.entries[0].logical_bytes, 100);
    assert_eq!(other.volume_id, "volume-b");
}

#[test]
fn excluded_and_hard_link_alias_files_are_not_added_to_cleaning_totals() {
    let (files, _state, mut index) = fixture();
    let temp = files.path().join("user-temp");
    write(&temp.join("original.tmp"), &[1u8; 55]);
    fs::hard_link(temp.join("original.tmp"), temp.join("alias.tmp")).unwrap();
    write(&temp.join("excluded/private.txt"), &[1u8; 200]);
    let snapshot = index
        .scan(
            "volume-a",
            files.path(),
            &ScanOptions {
                exclusions: vec![temp.join("excluded").to_string_lossy().into_owned()],
                ..ScanOptions::default()
            },
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
    let result = cleaning::catalog(&index, &snapshot.id, &location(temp), 0, 50).unwrap();
    assert_eq!(result.total, 1);
    assert_eq!(
        result
            .categories
            .iter()
            .map(|c| c.logical_bytes)
            .sum::<u64>(),
        55
    );
    assert!(result.entries.iter().all(|c| !c.path.contains("excluded")));
}

#[cfg(unix)]
#[test]
fn replacement_link_and_linked_location_are_refused() {
    use std::os::unix::fs::symlink;
    let (files, _state, mut index) = fixture();
    let temp = files.path().join("user-temp");
    let outside = TempDir::new().unwrap();
    write(&temp.join("candidate.tmp"), &[1u8; 10]);
    write(&outside.path().join("personal.txt"), &[2u8; 10]);
    let snapshot = scan(&mut index, files.path(), "volume-a");
    fs::remove_file(temp.join("candidate.tmp")).unwrap();
    symlink(
        outside.path().join("personal.txt"),
        temp.join("candidate.tmp"),
    )
    .unwrap();
    let result = cleaning::catalog(&index, &snapshot.id, &location(temp.clone()), 0, 50).unwrap();
    assert_eq!(result.total, 0);
    symlink(&temp, files.path().join("linked-temp")).unwrap();
    let linked = location(files.path().join("linked-temp"));
    let result = cleaning::catalog(&index, &snapshot.id, &linked, 0, 50).unwrap();
    assert_eq!(result.total, 0);
    assert!(result.warnings.iter().any(|w| w.contains("lié")));
    assert_eq!(
        fs::read(outside.path().join("personal.txt")).unwrap(),
        vec![2u8; 10]
    );
}

#[test]
fn missing_scan_returns_an_explicit_error() {
    let (_files, _state, index) = fixture();
    let error =
        cleaning::catalog(&index, "missing", &CleaningLocations::default(), 0, 50).unwrap_err();
    assert!(error.to_string().contains("Analyse introuvable"));
}
