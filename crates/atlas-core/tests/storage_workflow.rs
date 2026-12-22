use atlas_core::{
    duplicates,
    index::Index,
    models::*,
    recovery::RecoveryStore,
    reports::{self, ReportFormat},
    scanner,
};
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use tempfile::TempDir;

fn scan(index: &mut Index, volume: &str, root: &Path) -> ScanSummary {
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
fn fixture() -> (TempDir, TempDir, Index) {
    let files = TempDir::new().unwrap();
    let state = TempDir::new().unwrap();
    let index = Index::open(state.path().join("index.sqlite3")).unwrap();
    (files, state, index)
}

#[test]
fn real_sizes_categories_and_parent_aggregates_are_indexed() {
    let (files, _state, mut index) = fixture();
    fs::create_dir(files.path().join("media")).unwrap();
    fs::write(files.path().join("media/movie.mp4"), vec![1u8; 4097]).unwrap();
    fs::write(files.path().join("readme.pdf"), vec![2u8; 123]).unwrap();
    let summary = scan(&mut index, "volume-a", files.path());
    assert_eq!(summary.status, ScanStatus::Complete);
    assert_eq!(summary.files_seen, 2);
    assert_eq!(summary.logical_bytes, 4220);
    assert_eq!(
        summary
            .categories
            .iter()
            .find(|c| c.category == Category::Videos)
            .unwrap()
            .logical_bytes,
        4097
    );
    let directory = index
        .entry(&summary.id, files.path().join("media").to_str().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(directory.kind, EntryKind::Directory);
    assert_eq!(directory.logical_bytes, 4097);
    assert_eq!(directory.file_count, 1);
    assert_eq!(
        index.latest_scan("volume-a").unwrap().unwrap().id,
        summary.id
    );
    assert!(index.latest_scan("volume-b").unwrap().is_none());
}

#[test]
fn scans_of_two_volumes_stay_independent() {
    let (first, _state, mut index) = fixture();
    let second = TempDir::new().unwrap();
    fs::write(first.path().join("a"), [0u8; 10]).unwrap();
    fs::write(second.path().join("b"), [0u8; 20]).unwrap();
    let a = scan(&mut index, "a", first.path());
    let b = scan(&mut index, "b", second.path());
    assert_eq!(a.logical_bytes, 10);
    assert_eq!(b.logical_bytes, 20);
    assert_eq!(
        index.query(&a.id, &SearchQuery::default()).unwrap().total,
        2
    );
    assert_eq!(index.latest_scan("a").unwrap().unwrap().logical_bytes, 10);
}

#[test]
fn history_measures_only_complete_snapshots() {
    let (files, _state, mut index) = fixture();
    let file = files.path().join("growing.bin");
    fs::write(&file, [0u8; 7]).unwrap();
    scan(&mut index, "disk", files.path());
    fs::write(&file, [0u8; 19]).unwrap();
    scan(&mut index, "disk", files.path());
    let cancelled = index
        .scan(
            "disk",
            files.path(),
            &ScanOptions::default(),
            &AtomicBool::new(true),
            |_| {},
        )
        .unwrap();
    assert_eq!(cancelled.status, ScanStatus::Cancelled);
    let history = index.history("disk").unwrap();
    assert_eq!(history.len(), 3);
    assert_eq!(history[0].change_bytes, None);
    assert_eq!(history[1].change_bytes, Some(12));
    assert_eq!(history[2].change_bytes, None);
}

#[test]
fn historical_path_differences_are_real_paginated_and_do_not_double_count_folders() {
    let (files, _state, mut index) = fixture();
    fs::create_dir(files.path().join("folder")).unwrap();
    for (name, size) in [
        ("folder/grown", 10),
        ("shrunk", 20),
        ("removed", 7),
        ("same", 3),
    ] {
        fs::write(files.path().join(name), vec![0; size]).unwrap();
    }
    let before = scan(&mut index, "disk", files.path());
    fs::write(files.path().join("folder/grown"), [0; 30]).unwrap();
    fs::write(files.path().join("shrunk"), [0; 5]).unwrap();
    fs::remove_file(files.path().join("removed")).unwrap();
    fs::write(files.path().join("added"), [0; 12]).unwrap();
    let after = scan(&mut index, "disk", files.path());
    let diff = index.compare_scans(&before.id, &after.id, 0, 500).unwrap();
    assert_eq!(diff.total, 5);
    assert_eq!(diff.added_count, 1);
    assert_eq!(diff.removed_count, 1);
    assert_eq!(diff.grown_count, 2);
    assert_eq!(diff.shrunk_count, 1);
    assert_eq!(diff.logical_change_bytes, 10); // 20 - 15 - 7 + 12; directory changes not added again.
    let grown = diff.entries.iter().find(|e| e.name == "grown").unwrap();
    assert_eq!(grown.before_bytes, Some(10));
    assert_eq!(grown.after_bytes, Some(30));
    assert_eq!(grown.change_kind, DiffKind::Grown);
    let removed = diff.entries.iter().find(|e| e.name == "removed").unwrap();
    assert_eq!(removed.before_bytes, Some(7));
    assert_eq!(removed.after_bytes, None);
    assert!(!diff.entries.iter().any(|e| e.path == before.root));
    assert!(!diff.comparison_limits.is_empty());
    let second = index.compare_scans(&before.id, &after.id, 1, 1).unwrap();
    assert_eq!(second.entries.len(), 1);
    assert_eq!(second.total, 5);
}

#[test]
fn history_comparison_rejects_incompatible_scopes_and_incomplete_snapshots() {
    let (files, _state, mut index) = fixture();
    fs::write(files.path().join("visible"), [0; 10]).unwrap();
    let before = scan(&mut index, "disk", files.path());
    let another_volume = scan(&mut index, "other-disk", files.path());
    assert!(index
        .compare_scans(&before.id, &another_volume.id, 0, 100)
        .is_err());
    assert!(index.compare_scans(&before.id, &before.id, 0, 100).is_err());
    let options = ScanOptions {
        exclusions: vec![files.path().join("visible").to_str().unwrap().into()],
        ..ScanOptions::default()
    };
    let excluded = index
        .scan(
            "disk",
            files.path(),
            &options,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
    assert!(index
        .compare_scans(&before.id, &excluded.id, 0, 100)
        .is_err());
    let cancelled = index
        .scan(
            "disk",
            files.path(),
            &ScanOptions::default(),
            &AtomicBool::new(true),
            |_| {},
        )
        .unwrap();
    assert!(index
        .compare_scans(&before.id, &cancelled.id, 0, 100)
        .is_err());
    let nested = TempDir::new().unwrap();
    let different_root = scan(&mut index, "disk", nested.path());
    assert!(index
        .compare_scans(&before.id, &different_root.id, 0, 100)
        .is_err());
}

#[test]
fn comparison_reports_renames_as_observations_and_equal_sizes_as_unchanged() {
    let (files, _state, mut index) = fixture();
    fs::write(files.path().join("old-name"), [4; 9]).unwrap();
    let before = scan(&mut index, "disk", files.path());
    fs::rename(files.path().join("old-name"), files.path().join("new-name")).unwrap();
    let after = scan(&mut index, "disk", files.path());
    let diff = index.compare_scans(&before.id, &after.id, 0, 100).unwrap();
    assert_eq!(diff.total, 2);
    assert_eq!(diff.logical_change_bytes, 0);
    assert_eq!(diff.added_count, 1);
    assert_eq!(diff.removed_count, 1);
    let again = scan(&mut index, "disk", files.path());
    assert_eq!(
        index
            .compare_scans(&after.id, &again.id, 0, 100)
            .unwrap()
            .total,
        0
    );
}

#[test]
fn relative_exclusions_resolve_inside_scan_root() {
    let (files, _state, mut index) = fixture();
    fs::create_dir(files.path().join("ignored")).unwrap();
    fs::write(files.path().join("ignored/file"), [0; 10]).unwrap();
    fs::write(files.path().join("visible"), [0; 4]).unwrap();
    let options = ScanOptions {
        exclusions: vec!["ignored".into()],
        ..ScanOptions::default()
    };
    let summary = index
        .scan(
            "disk",
            files.path(),
            &options,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
    assert_eq!(summary.logical_bytes, 4);
}

#[test]
fn literal_search_filters_pagination_and_parent_are_supported() {
    let (files, _state, mut index) = fixture();
    for (name, size) in [("100%_done.txt", 10), ("other.txt", 20), ("other.mp4", 30)] {
        fs::write(files.path().join(name), vec![0; size]).unwrap();
    }
    let s = scan(&mut index, "disk", files.path());
    let literal = index
        .query(
            &s.id,
            &SearchQuery {
                text: Some("%_".into()),
                ..SearchQuery::default()
            },
        )
        .unwrap();
    assert_eq!(literal.total, 1);
    assert_eq!(literal.entries[0].name, "100%_done.txt");
    let page = index
        .query(
            &s.id,
            &SearchQuery {
                parent: Some(s.root.clone()),
                limit: 1,
                offset: 1,
                ..SearchQuery::default()
            },
        )
        .unwrap();
    assert_eq!(page.total, 3);
    assert_eq!(page.entries[0].logical_bytes, 20);
    let filtered = index
        .query(
            &s.id,
            &SearchQuery {
                extension: Some("TXT".into()),
                min_bytes: Some(15),
                ..SearchQuery::default()
            },
        )
        .unwrap();
    assert_eq!(filtered.total, 1);
    assert_eq!(filtered.entries[0].name, "other.txt");
    assert!(index
        .query(
            &s.id,
            &SearchQuery {
                extension: Some("txt%' OR 1=1".into()),
                ..SearchQuery::default()
            }
        )
        .is_err());
}

#[test]
fn exclusions_and_depth_limits_are_honestly_reported() {
    let (files, _state, mut index) = fixture();
    fs::create_dir_all(files.path().join("excluded")).unwrap();
    fs::write(files.path().join("excluded/private"), [0; 20]).unwrap();
    fs::create_dir_all(files.path().join("one/two/three")).unwrap();
    fs::write(files.path().join("one/two/three/deep"), [0; 50]).unwrap();
    fs::write(files.path().join("visible"), [0; 10]).unwrap();
    let options = ScanOptions {
        exclusions: vec![files.path().join("excluded").to_str().unwrap().into()],
        max_depth: 2,
        ..ScanOptions::default()
    };
    let s = index
        .scan(
            "disk",
            files.path(),
            &options,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
    assert_eq!(s.logical_bytes, 10);
    assert_eq!(s.inaccessible_count, 1);
    let issues = index.scan_issues(&s.id, 0, 100).unwrap();
    assert!(issues.iter().any(|e| e.kind == "excluded"));
    assert!(issues.iter().any(|e| e.kind == "depth"));
}

#[test]
fn cancellation_keeps_real_partial_results_and_can_restart() {
    let (files, _state, mut index) = fixture();
    for n in 0..20 {
        fs::write(files.path().join(format!("{n}.bin")), [0u8; 50]).unwrap();
    }
    let cancellation = AtomicBool::new(false);
    let mut count = 0;
    let s = scanner::scan(
        "disk",
        files.path(),
        &ScanOptions::default(),
        &cancellation,
        |_| {
            count += 1;
            if count == 3 {
                cancellation.store(true, Ordering::Relaxed);
            }
            Ok(())
        },
        |_| Ok(()),
        |_| {},
    )
    .unwrap();
    assert_eq!(s.status, ScanStatus::Cancelled);
    assert_eq!(s.files_seen, 3);
    assert_eq!(s.logical_bytes, 150);
    assert_eq!(scan(&mut index, "disk", files.path()).files_seen, 20);
}

#[test]
#[cfg(unix)]
fn large_sparse_file_preserves_logical_vs_allocated_distinction() {
    let (files, _state, mut index) = fixture();
    let file = fs::File::create(files.path().join("sparse.bin")).unwrap();
    file.set_len(5 * 1024 * 1024 * 1024).unwrap();
    drop(file);
    let summary = scan(&mut index, "disk", files.path());
    assert_eq!(summary.logical_bytes, 5 * 1024 * 1024 * 1024);
    #[cfg(unix)]
    assert!(summary.allocated_bytes.unwrap() < summary.logical_bytes);
}

#[test]
fn arbitrary_executables_are_not_invented_games_or_apps() {
    let options = ScanOptions::default();
    assert_eq!(
        scanner::classify(Path::new("unknown.exe"), &options).0,
        Category::Other
    );
    assert_eq!(
        scanner::classify(Path::new("song.flac"), &options).0,
        Category::Audio
    );
}

#[test]
fn only_verified_game_roots_override_extension_classification() {
    let (files, _state, mut index) = fixture();
    fs::create_dir(files.path().join("verified-game")).unwrap();
    fs::write(files.path().join("verified-game/movie.mp4"), [1; 3]).unwrap();
    let options = ScanOptions {
        verified_game_roots: vec![files.path().join("verified-game").to_str().unwrap().into()],
        ..ScanOptions::default()
    };
    let summary = index
        .scan(
            "disk",
            files.path(),
            &options,
            &AtomicBool::new(false),
            |_| {},
        )
        .unwrap();
    assert_eq!(summary.categories[0].category, Category::Games);
}

#[test]
fn duplicates_use_content_and_exclude_hardlink_aliases() {
    let (files, _state, mut index) = fixture();
    let content = vec![42u8; 100_000];
    fs::write(files.path().join("first.bin"), &content).unwrap();
    fs::write(files.path().join("copy.bin"), &content).unwrap();
    fs::write(files.path().join("same-length.bin"), vec![41; 100_000]).unwrap();
    fs::hard_link(
        files.path().join("first.bin"),
        files.path().join("alias.bin"),
    )
    .unwrap();
    let summary = scan(&mut index, "disk", files.path());
    assert_eq!(summary.files_seen, 4);
    assert_eq!(summary.logical_bytes, 300_000);
    let report = duplicates::find(&index, &summary.id, 1, &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(report.groups.len(), 1);
    assert_eq!(report.groups[0].files.len(), 2);
    assert_eq!(report.groups[0].logical_bytes, 100_000);
    assert_ne!(
        report.groups[0].files[0].identity,
        report.groups[0].files[1].identity
    );
}

#[test]
fn changed_files_are_excluded_from_duplicate_results() {
    let (files, _state, mut index) = fixture();
    fs::write(files.path().join("a"), [1; 64]).unwrap();
    fs::write(files.path().join("b"), [1; 64]).unwrap();
    let summary = scan(&mut index, "disk", files.path());
    fs::write(files.path().join("b"), [1; 80]).unwrap();
    let report = duplicates::find(&index, &summary.id, 1, &AtomicBool::new(false), |_| {}).unwrap();
    assert!(report.groups.is_empty());
    assert_eq!(report.issues.len(), 1);
}

#[test]
fn duplicate_search_cancellation_does_not_claim_no_results() {
    let (files, _state, mut index) = fixture();
    fs::write(files.path().join("a"), [1; 32]).unwrap();
    fs::write(files.path().join("b"), [1; 32]).unwrap();
    let summary = scan(&mut index, "disk", files.path());
    let report = duplicates::find(&index, &summary.id, 1, &AtomicBool::new(true), |_| {}).unwrap();
    assert!(report.cancelled);
    assert_eq!(report.files_examined, 0);
}

#[test]
fn duplicate_display_limit_is_explicit_and_never_claims_exhaustive_results() {
    let (files, _state, mut index) = fixture();
    for n in 0..1002 {
        fs::write(files.path().join(format!("copy-{n:04}")), [7; 3]).unwrap();
    }
    let summary = scan(&mut index, "disk", files.path());
    let report = duplicates::find(&index, &summary.id, 1, &AtomicBool::new(false), |_| {}).unwrap();
    assert_eq!(report.files_examined, 1002);
    assert!(report.truncated);
    assert_eq!(report.groups.len(), 1);
    assert_eq!(report.groups[0].files.len(), 1000);
    assert!(report.issues.iter().any(|i| i.kind == "result_limit"));
}

#[test]
fn review_is_durable_backend_bound_and_no_mutation_is_available() {
    let (files, state, _index) = fixture();
    let path = files.path().join("ordinary.bin");
    fs::write(&path, [9; 13]).unwrap();
    let token = {
        let mut recovery = RecoveryStore::open(state.path().join("recovery")).unwrap();
        let plan = recovery
            .preview(&[path.to_str().unwrap().into()], files.path())
            .unwrap();
        assert_eq!(plan.total_bytes, 13);
        plan.token
    };
    let mut recovery = RecoveryStore::open(state.path().join("recovery")).unwrap();
    assert_eq!(recovery.validate_review(&token).unwrap().items.len(), 1);
    assert!(!recovery.mutation_supported());
    assert!(recovery.quarantine(&token).is_err());
    assert!(recovery.restore("invented").is_err());
    assert!(recovery.list().unwrap().is_empty());
    assert_eq!(fs::read(path).unwrap(), [9; 13]);
    assert!(recovery.validate_review("invented-token").is_err());
}

#[test]
fn review_rejects_outside_paths_directories_saves_and_replacements() {
    let (files, state, _index) = fixture();
    let outside = TempDir::new().unwrap();
    let outside_file = outside.path().join("outside");
    fs::write(&outside_file, [1; 3]).unwrap();
    let mut recovery = RecoveryStore::open(state.path().join("recovery")).unwrap();
    assert!(recovery
        .preview(&[outside_file.to_str().unwrap().into()], files.path())
        .is_err());
    assert!(recovery
        .preview(&["relative.bin".into()], files.path())
        .is_err());
    assert!(recovery
        .preview(&[files.path().to_str().unwrap().into()], files.path())
        .is_err());
    fs::create_dir(files.path().join("saves")).unwrap();
    let saved = files.path().join("saves/player.dat");
    fs::write(&saved, [1; 5]).unwrap();
    assert!(recovery
        .preview(&[saved.to_str().unwrap().into()], files.path())
        .is_err());
    let ordinary = files.path().join("ordinary");
    fs::write(&ordinary, [1; 5]).unwrap();
    let plan = recovery
        .preview(&[ordinary.to_str().unwrap().into()], files.path())
        .unwrap();
    fs::rename(&ordinary, files.path().join("old")).unwrap();
    fs::write(&ordinary, [1; 5]).unwrap();
    assert!(recovery.validate_review(&plan.token).is_err());
}

#[test]
fn json_and_csv_reports_use_real_values_and_escape_paths() {
    let (files, _state, mut index) = fixture();
    #[cfg(unix)]
    let name = "quotes,\"and\nnewline.txt";
    #[cfg(not(unix))]
    let name = "commas,and.txt";
    fs::write(files.path().join(name), [3; 17]).unwrap();
    let summary = scan(&mut index, "disk", files.path());
    let json = reports::export(&index, &summary.id, ReportFormat::Json).unwrap();
    let decoded: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded["summary"]["logical_bytes"], 17);
    assert_eq!(decoded["snapshot_is_atomic"], false);
    let csv = reports::export(&index, &summary.id, ReportFormat::Csv).unwrap();
    #[cfg(unix)]
    assert!(csv.contains("quotes,\"\"and\nnewline.txt"));
    #[cfg(not(unix))]
    assert!(csv.contains("commas,and.txt\""));
    assert!(csv.contains(",file,17,"));
    assert!(csv.starts_with("path,kind,logical_bytes,allocated_bytes,category,file_count,accounted,scan_status,scan_finished_unix\r\n"));
    assert!(csv.contains(&format!(",complete,{}\r\n", summary.finished_unix.unwrap())));
}

#[test]
fn invalid_scan_and_sink_errors_are_returned() {
    let (_files, _state, mut index) = fixture();
    assert!(index
        .scan(
            "disk",
            Path::new("/definitely-missing-atlas-test"),
            &ScanOptions::default(),
            &AtomicBool::new(false),
            |_| {}
        )
        .is_err());
    let files = TempDir::new().unwrap();
    fs::write(files.path().join("a"), [0; 1]).unwrap();
    let result = scanner::scan(
        "disk",
        files.path(),
        &ScanOptions::default(),
        &AtomicBool::new(false),
        |_| Err(atlas_core::AtlasError::Invalid("sink failed".into())),
        |_| Ok(()),
        |_| {},
    );
    assert!(result.is_err());
}

#[cfg(unix)]
#[test]
fn symbolic_links_and_link_roots_are_never_followed() {
    use std::os::unix::fs::symlink;
    let (files, state, mut index) = fixture();
    let outside = TempDir::new().unwrap();
    fs::write(outside.path().join("private"), [1; 100]).unwrap();
    symlink(outside.path(), files.path().join("outside-link")).unwrap();
    fs::write(files.path().join("local"), [0; 10]).unwrap();
    let summary = scan(&mut index, "disk", files.path());
    assert_eq!(summary.logical_bytes, 10);
    assert_eq!(summary.skipped_links, 1);
    assert!(index
        .scan(
            "disk",
            &files.path().join("outside-link"),
            &ScanOptions::default(),
            &AtomicBool::new(false),
            |_| {}
        )
        .is_err());
    let mut recovery = RecoveryStore::open(state.path().join("recovery")).unwrap();
    assert!(recovery
        .preview(
            &[files
                .path()
                .join("outside-link/private")
                .to_str()
                .unwrap()
                .into()],
            files.path()
        )
        .is_err());
}

#[cfg(unix)]
#[test]
fn access_errors_are_recorded_without_invented_directory_sizes() {
    use std::os::unix::fs::PermissionsExt;
    let (files, _state, mut index) = fixture();
    let denied = files.path().join("denied");
    fs::create_dir(&denied).unwrap();
    fs::write(denied.join("secret"), [0; 23]).unwrap();
    fs::set_permissions(&denied, fs::Permissions::from_mode(0o0)).unwrap();
    let summary = scan(&mut index, "disk", files.path());
    fs::set_permissions(&denied, fs::Permissions::from_mode(0o700)).unwrap();
    // A root runner can legitimately bypass mode bits; do not invent a permission failure.
    if unsafe { libc::geteuid() } != 0 {
        assert_eq!(summary.logical_bytes, 0);
        assert_eq!(summary.inaccessible_count, 1);
        assert!(index
            .entry(&summary.id, denied.to_str().unwrap())
            .unwrap()
            .is_none());
    }
}

#[test]
fn largest_results_and_query_pages_are_bounded() {
    let (files, _state, mut index) = fixture();
    for n in 0..650 {
        fs::write(files.path().join(format!("{n:04}.bin")), vec![0; n + 1]).unwrap();
    }
    let summary = scan(&mut index, "disk", files.path());
    assert_eq!(summary.largest_files.len(), 50);
    let page = index
        .query(
            &summary.id,
            &SearchQuery {
                limit: usize::MAX,
                ..SearchQuery::default()
            },
        )
        .unwrap();
    assert_eq!(page.entries.len(), 500);
    assert_eq!(page.total, 651);
}

#[test]
fn second_connection_does_not_mark_running_scan_failed() {
    let (files, state, mut index) = fixture();
    fs::write(files.path().join("a"), [0; 1]).unwrap();
    let database = state.path().join("index.sqlite3");
    let mut checked = false;
    let summary = index
        .scan(
            "disk",
            files.path(),
            &ScanOptions::default(),
            &AtomicBool::new(false),
            |progress| {
                if progress.status == ScanStatus::Running && !checked {
                    let reader = Index::open(&database).unwrap();
                    let history = reader.history("disk").unwrap();
                    assert_eq!(history.last().unwrap().status, ScanStatus::Running);
                    checked = true;
                }
            },
        )
        .unwrap();
    assert!(checked);
    assert_eq!(summary.status, ScanStatus::Complete);
}

#[test]
fn restart_recovers_durable_partial_observations_without_rewriting_user_files() {
    let (files, state, mut index) = fixture();
    fs::create_dir(files.path().join("media")).unwrap();
    fs::write(files.path().join("media/movie.mp4"), [7; 17]).unwrap();
    fs::hard_link(
        files.path().join("media/movie.mp4"),
        files.path().join("media/alias.mp4"),
    )
    .unwrap();
    fs::write(files.path().join("notes.pdf"), [3; 5]).unwrap();
    let before = scan(&mut index, "disk", files.path());
    let database = state.path().join("index.sqlite3");
    {
        let writer = rusqlite::Connection::open(&database).unwrap();
        writer
            .execute(
                "INSERT INTO scans(id,volume_id,root,started_unix,status) VALUES ('interrupted','disk',?,?,'running')",
                rusqlite::params![before.root, before.started_unix + 1],
            )
            .unwrap();
        // The finished subtree, two hard-link paths and one ordinary file reached
        // a committed batch. Directory aggregate sizes must not be added again.
        writer
            .execute(
                "INSERT INTO entries SELECT 'interrupted',path,parent,name,kind,logical_bytes,allocated_bytes,modified_unix,category,classification_reason,file_count,identity,accounted FROM entries WHERE scan_id=? AND path!=?",
                rusqlite::params![before.id, before.root],
            )
            .unwrap();
        writer
            .execute(
                "UPDATE entries SET allocated_bytes=NULL WHERE scan_id='interrupted' AND kind='file' AND category='documents'",
                [],
            )
            .unwrap();
        writer.execute_batch("BEGIN IMMEDIATE").unwrap();
        writer
            .execute(
                "INSERT INTO entries SELECT 'interrupted',path,parent,name,kind,logical_bytes,allocated_bytes,modified_unix,category,classification_reason,file_count,identity,accounted FROM entries WHERE scan_id=? AND path=?",
                rusqlite::params![before.id, before.root],
            )
            .unwrap();
        // Closing the interrupted worker rolls back its last, uncommitted batch.
    }
    let reader = Index::open(&database).unwrap();
    assert!(reader.summary("interrupted").unwrap().is_none());
    assert_eq!(reader.latest_scan("disk").unwrap().unwrap().id, before.id);
    assert_eq!(reader.recover_interrupted_scans().unwrap(), 1);
    assert_eq!(reader.recover_interrupted_scans().unwrap(), 0);
    let summary = reader.summary("interrupted").unwrap().unwrap();
    assert_eq!(summary.status, ScanStatus::Failed);
    assert_eq!(summary.root, before.root);
    assert_eq!(summary.started_unix, before.started_unix + 1);
    assert_eq!(summary.finished_unix, None);
    assert_eq!(summary.scope_signature, None);
    assert_eq!(summary.files_seen, 3);
    assert_eq!(summary.directories_seen, 1);
    assert_eq!(summary.logical_bytes, 22);
    assert_eq!(summary.allocated_bytes, None);
    assert_eq!(summary.largest_files.len(), 3);
    assert_eq!(summary.largest_directories.len(), 1);
    assert_eq!(
        summary
            .categories
            .iter()
            .map(|c| c.logical_bytes)
            .sum::<u64>(),
        22
    );
    assert_eq!(
        summary.categories.iter().map(|c| c.file_count).sum::<u64>(),
        2
    );
    assert!(summary.errors.iter().any(|e| e.kind == "partial_index"));
    let issues = reader.scan_issues("interrupted", 0, 100).unwrap();
    assert_eq!(issues.iter().filter(|e| e.kind == "interrupted").count(), 1);
    assert_eq!(
        reader.latest_scan("disk").unwrap().unwrap().id,
        "interrupted"
    );
    assert!(reader.latest_scan("other-volume").unwrap().is_none());
    let history = reader.history("disk").unwrap();
    assert_eq!(history.last().unwrap().logical_bytes, 22);
    assert_eq!(history.last().unwrap().files_seen, 3);
    assert_eq!(history.last().unwrap().change_bytes, None);
    assert!(reader
        .compare_scans(&before.id, "interrupted", 0, 10)
        .is_err());
    let json = reports::export(&reader, "interrupted", ReportFormat::Json).unwrap();
    let report: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(report["summary"]["status"], "failed");
    assert_eq!(report["summary"]["logical_bytes"], 22);
    assert!(report["summary"]["finished_unix"].is_null());
    assert_eq!(
        fs::read(files.path().join("media/movie.mp4")).unwrap(),
        [7; 17]
    );
    assert_eq!(fs::read(files.path().join("notes.pdf")).unwrap(), [3; 5]);
}

#[test]
fn fatal_index_failure_preserves_committed_entries_and_bounded_failed_exports() {
    let (files, state, mut index) = fixture();
    for n in 0..1100 {
        fs::write(files.path().join(format!("{n:04}.bin")), [9; 3]).unwrap();
    }
    let setup = rusqlite::Connection::open(state.path().join("index.sqlite3")).unwrap();
    // Fail after a committed 1,000-entry batch and a real pending observation.
    setup
        .execute_batch(
            "CREATE TRIGGER simulated_storage_failure BEFORE INSERT ON entries WHEN (SELECT count(*) FROM entries WHERE scan_id=NEW.scan_id)>=1001 BEGIN SELECT RAISE(ABORT,'isolated test storage failure'); END;",
        )
        .unwrap();
    assert!(index
        .scan_with_id(
            "failed-batch",
            "disk",
            files.path(),
            &ScanOptions::default(),
            &AtomicBool::new(false),
            |_| {},
        )
        .is_err());
    let summary = index.summary("failed-batch").unwrap().unwrap();
    assert_eq!(summary.status, ScanStatus::Failed);
    assert_eq!(summary.files_seen, 1001);
    assert_eq!(summary.directories_seen, 0);
    assert_eq!(summary.logical_bytes, 3003);
    assert_eq!(summary.finished_unix, None);
    assert_eq!(summary.largest_files.len(), 50);
    assert!(summary.largest_directories.is_empty());
    assert!(summary.errors.iter().any(|e| e.kind == "fatal"));
    let csv = reports::export(&index, "failed-batch", ReportFormat::Csv).unwrap();
    assert_eq!(csv.lines().count(), 1002);
    assert!(csv.lines().skip(1).all(|row| row.ends_with(",failed,")));
    assert_eq!(index.history("disk").unwrap()[0].logical_bytes, 3003);
    for _ in 0..105 {
        setup
            .execute(
                "INSERT INTO scan_issues VALUES ('failed-batch',?,'access','isolated test access error')",
                rusqlite::params![files.path().to_str().unwrap()],
            )
            .unwrap();
    }
    let bounded = index.summary("failed-batch").unwrap().unwrap();
    assert_eq!(bounded.errors.len(), 100);
    assert_eq!(bounded.inaccessible_count, 105);
    assert!(bounded.errors.iter().any(|e| e.kind == "fatal"));
    assert!(bounded.errors.iter().any(|e| e.kind == "partial_index"));
    assert_eq!(fs::read(files.path().join("0000.bin")).unwrap(), [9; 3]);
    assert_eq!(fs::read_dir(files.path()).unwrap().count(), 1100);
}

#[test]
fn failed_missing_root_is_visible_without_claiming_completed_measurements() {
    let (files, _state, mut index) = fixture();
    let missing = files.path().join("not-present");
    assert!(index
        .scan_with_id(
            "missing-root",
            "disk",
            &missing,
            &ScanOptions::default(),
            &AtomicBool::new(false),
            |_| {},
        )
        .is_err());
    let summary = index.latest_scan("disk").unwrap().unwrap();
    assert_eq!(summary.id, "missing-root");
    assert_eq!(summary.status, ScanStatus::Failed);
    assert_eq!(summary.files_seen, 0);
    assert_eq!(summary.logical_bytes, 0); // No persisted observation, not an empty disk.
    assert_eq!(summary.finished_unix, None);
    assert_eq!(summary.allocated_bytes, None);
    assert!(summary.errors.iter().any(|e| e.kind == "fatal"));
    assert!(summary.errors.iter().any(|e| e.kind == "partial_index"));
    assert_eq!(index.history("disk").unwrap()[0].status, ScanStatus::Failed);
    let report = reports::export(&index, "missing-root", ReportFormat::Json).unwrap();
    let report: serde_json::Value = serde_json::from_str(&report).unwrap();
    assert_eq!(report["summary"]["status"], "failed");
    assert!(report["summary"]["finished_unix"].is_null());
    assert!(!missing.exists());
}
