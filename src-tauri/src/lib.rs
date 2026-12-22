use atlas_core::{
    applications,
    index::Index,
    models::{
        EntryKind, QueryResult, ScanIssue, ScanOptions, ScanProgress, ScanSummary, SearchQuery,
    },
    platform,
    recovery::RecoveryStore,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tauri::{Emitter, Manager};
use tauri_plugin_dialog::DialogExt;

struct Engine {
    _instance_lock: std::fs::File,
    database: PathBuf,
    busy: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    recovery_cancel: Arc<AtomicBool>,
    recovery: Arc<Mutex<RecoveryStore>>,
}
struct BusyGuard(Arc<AtomicBool>);
impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn list_volumes() -> Result<serde_json::Value, String> {
    blocking(|| {
        let volumes = platform::discover_volumes()?;
        Ok(serde_json::Value::Array(volumes.into_iter().map(|v| serde_json::json!({
            "id":v.id,"name":v.name,"mountPoint":v.mount_point,
            "totalBytes":v.capacity_bytes,"freeBytes":v.available_bytes,"usedBytes":v.used_bytes,"mountPaths":v.mount_paths,
            "fileSystem":v.filesystem.unwrap_or_else(||"Inconnu".into()),
            "physicalDiskId":v.physical_disk_ids.join(", "),"physicalDiskIds":v.physical_disk_ids,
            "mediaType":v.media_kind,"removable":v.removable
        })).collect()))
    })
    .await
}

fn app_dto(a: applications::InstalledApplication) -> serde_json::Value {
    // Scanner paths use Windows extended/canonical paths. Keep navigation into an
    // installed folder in the same namespace without changing historical queries.
    let install_location = a.install_location.map(|path| {
        std::fs::canonicalize(&path)
            .ok()
            .and_then(|canonical| canonical.to_str().map(str::to_owned))
            .unwrap_or(path)
    });
    serde_json::json!({"id":a.id,"name":a.name,"publisher":a.publisher,"version":a.version,
        "installLocation":install_location,"estimatedBytes":a.size_bytes,"sizeSource":a.size_source,
        "source":a.platform,"volumeIds":a.volume_ids,"uninstallAvailable":a.uninstall_available,"uninstallReason":a.uninstall_reason})
}
#[tauri::command]
async fn list_applications() -> Result<serde_json::Value, String> {
    blocking(|| {
        let i = applications::installed_applications()?;
        Ok(serde_json::json!({"applications":i.applications.into_iter().map(app_dto).collect::<Vec<_>>(),
            "games":i.games.into_iter().map(app_dto).collect::<Vec<_>>(),"warnings":i.warnings,"supported":i.supported}))
    }).await
}

#[tauri::command]
async fn list_evidence_applications() -> Result<serde_json::Value, String> {
    blocking(|| {
        Ok(serde_json::Value::Array(
            applications::list_evidence_applications()?
                .into_iter()
                .map(app_dto)
                .collect(),
        ))
    })
    .await
}

#[tauri::command]
async fn start_scan(
    app: tauri::AppHandle,
    state: tauri::State<'_, Engine>,
    volume_id: String,
    root: String,
    exclusions: Vec<String>,
) -> Result<ScanSummary, String> {
    if state
        .busy
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("Une analyse est déjà en cours. Annulez-la ou attendez sa fin.".into());
    }
    state.cancel.store(false, Ordering::SeqCst);
    let guard = BusyGuard(state.busy.clone());
    let db = state.database.clone();
    let cancel = state.cancel.clone();
    blocking(move || {
        let _guard = guard;
        let volumes = platform::discover_volumes()?;
        let volume = volumes
            .iter()
            .find(|v| v.id == volume_id)
            .ok_or("Ce volume n’est plus disponible.")?;
        let canonical_root = std::fs::canonicalize(&root).map_err(|e| e.to_string())?;
        let canonical_mount =
            std::fs::canonicalize(&volume.mount_point).map_err(|e| e.to_string())?;
        if canonical_root != canonical_mount {
            return Err("L’analyse complète doit cibler la racine du volume sélectionné.".into());
        }
        if !canonical_root.is_dir() {
            return Err("Choisissez un dossier accessible.".into());
        }
        let mut options = ScanOptions {
            exclusions,
            ..Default::default()
        };
        if let Some(data) = db.parent() {
            options.exclusions.push(data.to_string_lossy().into_owned());
        }
        // Inventory roots must come from parsed launcher manifests, never from UI assertions.
        if let Ok(games) = applications::discover_games(&volumes) {
            options.verified_game_roots = games
                .into_iter()
                .filter_map(|g| g.install_location)
                .collect();
        }
        let mut index = Index::open(db).map_err(|e| e.to_string())?;
        index
            .scan(
                &volume_id,
                &canonical_root,
                &options,
                &cancel,
                |p: ScanProgress| {
                    let _ = app.emit("scan-progress", p);
                },
            )
            .map_err(|e| e.to_string())
    })
    .await
}
#[tauri::command]
fn cancel_scan(state: tauri::State<'_, Engine>) {
    state.cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
async fn latest_snapshot(
    state: tauri::State<'_, Engine>,
    volume_id: String,
) -> Result<Option<ScanSummary>, String> {
    let db = state.database.clone();
    blocking(move || {
        Index::open(db)
            .and_then(|i| i.latest_scan(&volume_id))
            .map_err(|e| e.to_string())
    })
    .await
}
#[tauri::command]
async fn query_entries(
    state: tauri::State<'_, Engine>,
    scan_id: String,
    query: SearchQuery,
) -> Result<QueryResult, String> {
    let db = state.database.clone();
    blocking(move || {
        Index::open(db)
            .and_then(|i| i.query(&scan_id, &query))
            .map_err(|e| e.to_string())
    })
    .await
}
#[tauri::command]
async fn list_history(
    state: tauri::State<'_, Engine>,
    volume_id: Option<String>,
) -> Result<Vec<ScanSummary>, String> {
    let db = state.database.clone();
    blocking(move || {
        let i = Index::open(db).map_err(|e| e.to_string())?;
        let ids = if let Some(v) = volume_id {
            vec![v]
        } else {
            platform::discover_volumes()?
                .into_iter()
                .map(|v| v.id)
                .collect()
        };
        let mut summaries = Vec::new();
        for v in ids {
            for point in i.history(&v).map_err(|e| e.to_string())? {
                if let Some(s) = i.summary(&point.scan_id).map_err(|e| e.to_string())? {
                    summaries.push(s);
                }
            }
        }
        summaries.sort_by_key(|s| std::cmp::Reverse(s.started_unix));
        Ok(summaries)
    })
    .await
}

#[tauri::command]
async fn compare_scans(
    state: tauri::State<'_, Engine>,
    before_id: String,
    after_id: String,
    offset: usize,
    limit: usize,
) -> Result<atlas_core::models::DiffPage, String> {
    let db = state.database.clone();
    blocking(move || {
        Index::open(db)
            .and_then(|i| i.compare_scans(&before_id, &after_id, offset, limit))
            .map_err(|e| e.to_string())
    })
    .await
}
#[tauri::command]
async fn scan_issues(
    state: tauri::State<'_, Engine>,
    scan_id: String,
    offset: usize,
    limit: usize,
) -> Result<Vec<ScanIssue>, String> {
    let db = state.database.clone();
    blocking(move || {
        Index::open(db)
            .and_then(|i| i.scan_issues(&scan_id, offset, limit))
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn find_duplicates(
    state: tauri::State<'_, Engine>,
    scan_id: String,
    min_bytes: u64,
) -> Result<serde_json::Value, String> {
    if state
        .busy
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("Une autre analyse est en cours.".into());
    }
    state.cancel.store(false, Ordering::SeqCst);
    let guard = BusyGuard(state.busy.clone());
    let db = state.database.clone();
    let cancel = state.cancel.clone();
    blocking(move || {
        let _guard = guard;
        let i = Index::open(db).map_err(|e| e.to_string())?;
        let r = atlas_core::duplicates::find(&i, &scan_id, min_bytes, &cancel, |_| {})
            .map_err(|e| e.to_string())?;
        serde_json::to_value(r).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn cleaning_catalog(
    state: tauri::State<'_, Engine>,
    scan_id: String,
    offset: usize,
    limit: usize,
) -> Result<serde_json::Value, String> {
    let db = state.database.clone();
    blocking(move || {
        let index = Index::open(db).map_err(|e| e.to_string())?;
        let locations = atlas_core::cleaning::CleaningLocations::discover();
        let catalog = atlas_core::cleaning::catalog(&index, &scan_id, &locations, offset, limit)
            .map_err(|e| e.to_string())?;
        serde_json::to_value(catalog).map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn preview_quarantine(
    state: tauri::State<'_, Engine>,
    scan_id: String,
    paths: Vec<String>,
) -> Result<serde_json::Value, String> {
    let db = state.database.clone();
    let recovery = state.recovery.clone();
    blocking(move || {
        if paths.is_empty() || paths.len() > 500 {
            return Err("Sélectionnez entre 1 et 500 fichiers.".into());
        }
        let i = Index::open(db).map_err(|e| e.to_string())?;
        let summary = i
            .summary(&scan_id)
            .map_err(|e| e.to_string())?
            .ok_or("Analyse introuvable.")?;
        for path in &paths {
            let e = i
                .entry(&scan_id, path)
                .map_err(|e| e.to_string())?
                .ok_or("Le fichier ne fait pas partie de cette analyse.")?;
            if e.kind != EntryKind::File {
                return Err(
                    "La mise en quarantaine de dossiers complets n’est pas autorisée.".into(),
                );
            }
        }
        let mut r = recovery
            .lock()
            .map_err(|_| "Le service de récupération est indisponible.")?;
        serde_json::to_value(
            r.preview(&paths, Path::new(&summary.root))
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())
    })
    .await
}
#[tauri::command]
async fn quarantine(
    state: tauri::State<'_, Engine>,
    token: String,
) -> Result<serde_json::Value, String> {
    if state
        .busy
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("Une analyse ou une opération sur les fichiers est déjà en cours.".into());
    }
    let guard = BusyGuard(state.busy.clone());
    state.recovery_cancel.store(false, Ordering::SeqCst);
    let cancel = state.recovery_cancel.clone();
    let recovery = state.recovery.clone();
    blocking(move || {
        let _guard = guard;
        let mut r = recovery.lock().map_err(|_| "Service indisponible.")?;
        serde_json::to_value(
            r.quarantine_with_cancel(&token, &cancel)
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())
    })
    .await
}
#[tauri::command]
async fn list_recovery(state: tauri::State<'_, Engine>) -> Result<serde_json::Value, String> {
    let recovery = state.recovery.clone();
    blocking(move || {
        let r = recovery.lock().map_err(|_| "Service indisponible.")?;
        serde_json::to_value(r.list().map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    })
    .await
}
#[tauri::command]
async fn restore_quarantine(
    state: tauri::State<'_, Engine>,
    id: String,
) -> Result<serde_json::Value, String> {
    if state
        .busy
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("Une analyse ou une opération sur les fichiers est déjà en cours.".into());
    }
    let guard = BusyGuard(state.busy.clone());
    state.recovery_cancel.store(false, Ordering::SeqCst);
    let cancel = state.recovery_cancel.clone();
    let recovery = state.recovery.clone();
    blocking(move || {
        let _guard = guard;
        let mut r = recovery.lock().map_err(|_| "Service indisponible.")?;
        serde_json::to_value(
            r.restore_with_cancel(&id, &cancel)
                .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())
    })
    .await
}
#[tauri::command]
fn cancel_recovery(state: tauri::State<'_, Engine>) {
    state.recovery_cancel.store(true, Ordering::SeqCst);
}
#[tauri::command]
fn capabilities() -> serde_json::Value {
    let supported = cfg!(windows) && atlas_core::recovery::NATIVE_MUTATIONS_ENABLED;
    serde_json::json!({
        "platform":std::env::consts::OS,"quarantine":supported,
        "reason":if supported {None} else {Some(atlas_core::recovery::MUTATION_UNAVAILABLE_REASON)}
    })
}

#[tauri::command]
async fn hardware_health() -> Result<serde_json::Value, String> {
    blocking(|| {
        serde_json::to_value(atlas_core::hardware::read_health(&AtomicBool::new(false)))
            .map_err(|e| e.to_string())
    })
    .await
}

#[tauri::command]
async fn uninstall_history() -> Result<serde_json::Value, String> {
    blocking(|| {
        serde_json::to_value(applications::list_uninstall_history()?).map_err(|e| e.to_string())
    })
    .await
}

fn report_format(format: &str) -> atlas_core::Result<atlas_core::reports::ReportFormat> {
    match format {
        "json" => Ok(atlas_core::reports::ReportFormat::Json),
        "csv" => Ok(atlas_core::reports::ReportFormat::Csv),
        _ => Err(atlas_core::AtlasError::Invalid(
            "Format non pris en charge".into(),
        )),
    }
}
#[tauri::command]
async fn export_report(
    state: tauri::State<'_, Engine>,
    scan_id: String,
    format: String,
) -> Result<String, String> {
    let db = state.database.clone();
    blocking(move || {
        Index::open(db)
            .and_then(|i| atlas_core::reports::export(&i, &scan_id, report_format(&format)?))
            .map_err(|e| e.to_string())
    })
    .await
}
#[tauri::command]
async fn save_report(
    app: tauri::AppHandle,
    state: tauri::State<'_, Engine>,
    scan_id: String,
    format: String,
) -> Result<Option<serde_json::Value>, String> {
    let db = state.database.clone();
    blocking(move||{
        if !matches!(format.as_str(),"json"|"csv"){return Err("Format non pris en charge.".into());}
        let text=Index::open(db).and_then(|i|atlas_core::reports::export(&i,&scan_id,report_format(&format)?)).map_err(|e|e.to_string())?;
        let path=app.dialog().file().set_title("Enregistrer le rapport (nouveau fichier)")
            .add_filter("Rapport",&[&format]).set_file_name(format!("atlas-{scan_id}.{format}"))
            .blocking_save_file();
        let Some(path)=path else{return Ok(None)};
        let path=path.into_path().map_err(|e|e.to_string())?;
        use std::io::Write;
        let mut f=std::fs::OpenOptions::new().create_new(true).write(true).open(&path)
            .map_err(|e|format!("Choisissez un nouveau nom de fichier. Aucun fichier existant ne sera écrasé : {e}"))?;
        f.write_all(text.as_bytes()).map_err(|e|e.to_string())?;f.sync_all().map_err(|e|e.to_string())?;
        Ok(Some(serde_json::json!({"path":path.to_string_lossy(),"bytes":text.len()})))
    }).await
}

#[tauri::command]
async fn open_path(
    state: tauri::State<'_, Engine>,
    scan_id: String,
    path: String,
) -> Result<(), String> {
    let db = state.database.clone();
    blocking(move || {
        let i = Index::open(db).map_err(|e| e.to_string())?;
        if i.entry(&scan_id, &path)
            .map_err(|e| e.to_string())?
            .is_none()
        {
            return Err("Ce chemin n’appartient pas à l’analyse.".into());
        }
        let canonical = std::fs::canonicalize(&path).map_err(|e| e.to_string())?;
        let s = i
            .summary(&scan_id)
            .map_err(|e| e.to_string())?
            .ok_or("Analyse introuvable")?;
        if !canonical.starts_with(std::fs::canonicalize(s.root).map_err(|e| e.to_string())?) {
            return Err("Ce chemin sort de l’emplacement analysé.".into());
        }
        #[cfg(windows)]
        {
            let windows = atlas_core::windows::system_directory()?
                .parent()
                .ok_or("Le dossier Windows n’est pas disponible.")?
                .to_path_buf();
            std::process::Command::new(windows.join("explorer.exe"))
                .arg(format!("/select,{}", canonical.display()))
                .spawn()
                .map_err(|e| e.to_string())?;
            Ok(())
        }
        #[cfg(not(windows))]
        {
            let _ = canonical;
            Err("L’ouverture dans l’Explorateur est disponible sur Windows.".into())
        }
    })
    .await
}

#[tauri::command]
async fn prepare_uninstall(app_id: String) -> Result<serde_json::Value, String> {
    blocking(move||{
        let p=applications::prepare_uninstall(&app_id)?;
        Ok(serde_json::json!({"id":p.id,"appId":p.app_id,"name":p.name,"method":p.method,
            "commandDescription":p.command_description,"warnings":p.warnings,"expiresAt":p.expires_at}))
    }).await
}
#[tauri::command]
async fn launch_uninstall(plan_id: String) -> Result<serde_json::Value, String> {
    blocking(move||{
        let o=applications::launch_uninstall(&plan_id)?;
        Ok(serde_json::json!({"status":o.status,"message":o.message,"restartRequired":o.restart_required,"processId":o.process_id,"exitCode":o.exit_code,"inventoryPresence":o.inventory_presence}))
    }).await
}
#[tauri::command]
async fn inspect_leftovers(app_id: String) -> Result<serde_json::Value, String> {
    blocking(move || {
        serde_json::to_value(applications::inspect_leftovers(&app_id)?).map_err(|e| e.to_string())
    })
    .await
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data = app.path().app_local_data_dir()?;
            atlas_core::recovery::reject_links_in_existing_path(&data)?;
            std::fs::create_dir_all(&data)?;
            atlas_core::recovery::reject_links_in_existing_path(&data.join("instance.lock"))?;
            let instance_lock = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(data.join("instance.lock"))?;
            instance_lock.try_lock().map_err(|_| {
                std::io::Error::other("Une autre instance Atlas utilise déjà cet index.")
            })?;
            let database = data.join("atlas-index.sqlite3");
            atlas_core::recovery::reject_links_in_existing_path(&database)?;
            let index = Index::open(&database)?;
            index.recover_interrupted_scans()?;
            let recovery = RecoveryStore::open(data.join("recovery"))?;
            applications::configure_evidence_store(&data.join("uninstall-evidence.sqlite3"))
                .map_err(std::io::Error::other)?;
            app.manage(Engine {
                _instance_lock: instance_lock,
                database,
                busy: Arc::new(AtomicBool::new(false)),
                cancel: Arc::new(AtomicBool::new(false)),
                recovery_cancel: Arc::new(AtomicBool::new(false)),
                recovery: Arc::new(Mutex::new(recovery)),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_volumes,
            list_applications,
            list_evidence_applications,
            start_scan,
            cancel_scan,
            latest_snapshot,
            query_entries,
            list_history,
            compare_scans,
            scan_issues,
            find_duplicates,
            cleaning_catalog,
            preview_quarantine,
            quarantine,
            list_recovery,
            restore_quarantine,
            cancel_recovery,
            capabilities,
            export_report,
            save_report,
            open_path,
            prepare_uninstall,
            launch_uninstall,
            inspect_leftovers,
            hardware_health,
            uninstall_history
        ])
        .run(tauri::generate_context!())
        .expect("Impossible de lancer Atlas Storage");
}

#[cfg(test)]
mod ipc_tests {
    use super::*;
    use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, INVOKE_KEY};

    fn request(command: &str, args: serde_json::Value) -> tauri::webview::InvokeRequest {
        tauri::webview::InvokeRequest {
            cmd: command.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: if cfg!(windows) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: tauri::ipc::InvokeBody::Json(args),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.into(),
        }
    }

    #[test]
    fn real_index_survives_json_ipc_and_rejects_unknown_selection() {
        let fixtures = tempfile::tempdir().unwrap();
        let root = fixtures.path().join("documents");
        std::fs::create_dir(&root).unwrap();
        let file = root.join("rapport.txt");
        std::fs::write(&file, b"contenu de test isole").unwrap();
        let database = fixtures.path().join("index.sqlite3");
        let mut index = Index::open(&database).unwrap();
        let summary = index
            .scan(
                "fixture-A",
                &root,
                &ScanOptions::default(),
                &AtomicBool::new(false),
                |_| {},
            )
            .unwrap();
        let app = mock_builder()
            .manage(Engine {
                _instance_lock: std::fs::File::create(fixtures.path().join("test.lock")).unwrap(),
                database,
                busy: Arc::new(AtomicBool::new(false)),
                cancel: Arc::new(AtomicBool::new(false)),
                recovery_cancel: Arc::new(AtomicBool::new(false)),
                recovery: Arc::new(Mutex::new(
                    RecoveryStore::open(fixtures.path().join("state")).unwrap(),
                )),
            })
            .invoke_handler(tauri::generate_handler![
                latest_snapshot,
                query_entries,
                preview_quarantine,
                quarantine,
                capabilities,
                export_report,
                cleaning_catalog,
                hardware_health,
                list_recovery,
                cancel_recovery
            ])
            .build(mock_context(noop_assets()))
            .unwrap();
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let result = get_ipc_response(
            &window,
            request(
                "latest_snapshot",
                serde_json::json!({"volumeId":"fixture-A"}),
            ),
        )
        .unwrap()
        .deserialize::<ScanSummary>()
        .unwrap();
        assert_eq!(result.logical_bytes, 21);
        let other = get_ipc_response(
            &window,
            request(
                "latest_snapshot",
                serde_json::json!({"volumeId":"fixture-B"}),
            ),
        )
        .unwrap()
        .deserialize::<Option<ScanSummary>>()
        .unwrap();
        assert!(other.is_none());
        let result = get_ipc_response(&window, request("query_entries", serde_json::json!({"scanId":summary.id,"query":{"text":"rapport","offset":0,"limit":50}})))
            .unwrap().deserialize::<QueryResult>().unwrap();
        assert_eq!(result.total, 1);
        assert_eq!(result.entries[0].name, "rapport.txt");
        let application = app_dto(applications::InstalledApplication {
            id: "fixture-app".into(),
            name: "Application de test".into(),
            publisher: None,
            version: None,
            install_location: Some(root.join(".").to_string_lossy().into_owned()),
            size_bytes: None,
            size_source: None,
            platform: "win32".into(),
            volume_ids: vec!["fixture-A".into()],
            uninstall_available: false,
            uninstall_reason: None,
        });
        let application_files = get_ipc_response(&window, request("query_entries", serde_json::json!({
            "scanId":summary.id,"query":{"parent":application["installLocation"],"offset":0,"limit":50}
        }))).unwrap().deserialize::<QueryResult>().unwrap();
        assert_eq!(application_files.entries[0].name, "rapport.txt");
        let export = get_ipc_response(
            &window,
            request(
                "export_report",
                serde_json::json!({"scanId":summary.id,"format":"json"}),
            ),
        )
        .unwrap()
        .deserialize::<String>()
        .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&export).unwrap()["summary"]["files_seen"],
            1
        );
        assert!(get_ipc_response(&window, request("preview_quarantine", serde_json::json!({"scanId":summary.id,"paths":[fixtures.path().join("not-indexed.txt")]}))).is_err());
        let plan = get_ipc_response(
            &window,
            request(
                "preview_quarantine",
                serde_json::json!({"scanId":summary.id,"paths":[file]}),
            ),
        )
        .unwrap()
        .deserialize::<atlas_core::recovery::ReviewPlan>()
        .unwrap();
        assert!(get_ipc_response(
            &window,
            request("quarantine", serde_json::json!({"token":plan.token}))
        )
        .is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"contenu de test isole");
        let caps = get_ipc_response(&window, request("capabilities", serde_json::json!({})))
            .unwrap()
            .deserialize::<serde_json::Value>()
            .unwrap();
        assert_eq!(caps["quarantine"], false);
        let catalog = get_ipc_response(
            &window,
            request(
                "cleaning_catalog",
                serde_json::json!({"scanId":summary.id,"offset":0,"limit":50}),
            ),
        )
        .unwrap()
        .deserialize::<serde_json::Value>()
        .unwrap();
        assert_eq!(catalog["scan_id"], summary.id);
        assert_eq!(catalog["volume_id"], "fixture-A");
        assert_eq!(catalog["total"], 0);
        assert!(get_ipc_response(
            &window,
            request(
                "cleaning_catalog",
                serde_json::json!({"scanId":"missing","offset":0,"limit":50})
            )
        )
        .is_err());
        let journal = get_ipc_response(&window, request("list_recovery", serde_json::json!({})))
            .unwrap()
            .deserialize::<Vec<atlas_core::recovery::OperationReport>>()
            .unwrap();
        assert!(journal.is_empty());
        get_ipc_response(&window, request("cancel_recovery", serde_json::json!({}))).unwrap();
        assert!(app.state::<Engine>().recovery_cancel.load(Ordering::SeqCst));
        #[cfg(not(windows))]
        {
            let hardware =
                get_ipc_response(&window, request("hardware_health", serde_json::json!({})))
                    .unwrap()
                    .deserialize::<serde_json::Value>()
                    .unwrap();
            assert_eq!(hardware["supported"], false);
            assert!(hardware["devices"].as_array().unwrap().is_empty());
        }
    }
}
