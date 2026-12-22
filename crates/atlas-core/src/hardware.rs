//! Read-only Windows Storage health observations. Free space is never a health signal.
//! A missing counter remains unknown; this module never derives a health percentage.
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskHealth {
    /// Windows Storage provider identity, distinct from a volume or drive letter.
    pub storage_device_id: String,
    pub unique_id: Option<String>,
    /// Present only when Windows reports the same UniqueId for Get-Disk.
    pub physical_disk_ids: Vec<String>,
    pub name: String,
    pub media_type: String,
    pub bus_type: Option<String>,
    /// Windows's reported status, not an independent diagnosis by Atlas.
    pub health_status: String,
    pub operational_status: Vec<String>,
    pub temperature_celsius: Option<u32>,
    /// Percentage of estimated rated endurance consumed, as reported by Windows.
    /// This is not a percentage of remaining health and is not always available.
    pub wear_percent_used: Option<u32>,
    pub power_on_hours: Option<u64>,
    pub read_errors_uncorrected: Option<u64>,
    pub write_errors_uncorrected: Option<u64>,
    pub counter_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareReport {
    pub supported: bool,
    pub sampled_unix: u64,
    pub source: String,
    pub devices: Vec<DiskHealth>,
    pub warnings: Vec<String>,
    pub cancelled: bool,
    pub timed_out: bool,
}

fn empty_report(supported: bool) -> HardwareReport {
    HardwareReport {
        supported,
        sampled_unix: crate::unix_now(),
        source: "windows_storage_provider".into(),
        devices: vec![],
        warnings: vec![],
        cancelled: false,
        timed_out: false,
    }
}

/// No elevation and no changing any device settings. Some drivers expose no counters.
pub fn read_health(cancel: &AtomicBool) -> HardwareReport {
    let mut report = empty_report(cfg!(windows));
    if cancel.load(Ordering::Relaxed) {
        report.cancelled = true;
        return report;
    }
    #[cfg(not(windows))]
    report
        .warnings
        .push("Les informations matérielles Windows ne sont disponibles que sous Windows.".into());
    #[cfg(windows)]
    {
        let directory = match crate::windows::system_directory() {
            Ok(directory) => directory,
            Err(error) => {
                report.warnings.push(error);
                return report;
            }
        };
        let executable = directory
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe");
        let mut command = std::process::Command::new(executable);
        command.args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            HEALTH_SCRIPT,
        ]);
        match run_bounded(command, cancel, std::time::Duration::from_secs(12)) {
            Ok(bytes) => match parse_provider_json(&bytes) {
                Ok((devices, warnings)) => {
                    report.devices = devices;
                    report.warnings = warnings;
                }
                Err(error) => report.warnings.push(error),
            },
            Err(ProcessFailure::Cancelled) => report.cancelled = true,
            Err(ProcessFailure::TimedOut) => {
                report.timed_out = true;
                report.warnings.push("Windows n’a pas répondu à temps. La santé matérielle reste inconnue ; aucun réglage n’a été modifié.".into());
            }
            Err(ProcessFailure::Message(error)) => report.warnings.push(error),
        }
    }
    report
}

// Only trusted constant code reaches PowerShell. No filenames, IDs, user selections or
// registry values are interpolated into it; no external executable is launched by it.
#[cfg(windows)]
const HEALTH_SCRIPT: &str = r#"
$ErrorActionPreference='Stop';
[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false);
$disks=@(Get-PhysicalDisk -ErrorAction Stop);
$logical=@(); $warnings=@();
try { $logical=@(Get-Disk -ErrorAction Stop) } catch { $warnings+= 'L’association avec les disques physiques n’est pas disponible.' }
$result=@();
foreach($disk in $disks) {
  $counter=$null; $counterWarning=$null;
  try { $counter=$disk | Get-StorageReliabilityCounter -ErrorAction Stop } catch { $counterWarning='Ce pilote ne fournit pas de compteurs de fiabilité accessibles.' }
  $physical=@();
  if($disk.UniqueId) { $physical=@($logical | Where-Object { $_.UniqueId -and $_.UniqueId -eq $disk.UniqueId } | ForEach-Object { 'PhysicalDrive'+[string]$_.Number }) }
  $result+= [pscustomobject]@{
    storageDeviceId=[string]$disk.DeviceId; uniqueId=if($disk.UniqueId){[string]$disk.UniqueId}else{$null};
    physicalDiskIds=@($physical); name=[string]$disk.FriendlyName; mediaType=[string]$disk.MediaType;
    busType=[string]$disk.BusType; healthStatus=[string]$disk.HealthStatus;
    operationalStatus=@($disk.OperationalStatus | ForEach-Object {[string]$_});
    temperatureCelsius=if($null -ne $counter){$counter.Temperature}else{$null};
    wearPercentUsed=if($null -ne $counter){$counter.Wear}else{$null};
    powerOnHours=if($null -ne $counter){$counter.PowerOnHours}else{$null};
    readErrorsUncorrected=if($null -ne $counter){$counter.ReadErrorsUncorrected}else{$null};
    writeErrorsUncorrected=if($null -ne $counter){$counter.WriteErrorsUncorrected}else{$null};
    counterWarning=$counterWarning
  }
}
[pscustomobject]@{ devices=@($result); warnings=@($warnings) } | ConvertTo-Json -Depth 5 -Compress
"#;

#[cfg(any(windows, test))]
#[derive(Debug)]
enum ProcessFailure {
    Cancelled,
    TimedOut,
    Message(String),
}

/// Drain both pipes concurrently; cap retained bytes so a provider cannot exhaust RAM.
#[cfg(any(windows, test))]
fn run_bounded(
    mut command: std::process::Command,
    cancel: &AtomicBool,
    timeout: std::time::Duration,
) -> std::result::Result<Vec<u8>, ProcessFailure> {
    use std::{io::Read, process::Stdio, thread, time::Instant};
    if cancel.load(Ordering::Relaxed) {
        return Err(ProcessFailure::Cancelled);
    }
    fn drain(mut pipe: impl Read) -> std::io::Result<(Vec<u8>, bool)> {
        const LIMIT: usize = 2 * 1024 * 1024;
        let mut bytes = vec![];
        let mut buffer = [0u8; 4096];
        let mut oversized = false;
        loop {
            let count = pipe.read(&mut buffer)?;
            if count == 0 {
                return Ok((bytes, oversized));
            }
            let retained = count.min(LIMIT.saturating_sub(bytes.len()));
            bytes.extend_from_slice(&buffer[..retained]);
            oversized |= retained != count;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            ProcessFailure::Message(format!(
                "La lecture des informations matérielles ne peut pas démarrer : {error}"
            ))
        })?;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let output = thread::spawn(move || drain(stdout));
    let errors = thread::spawn(move || drain(stderr));
    let started = Instant::now();
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            break Err(ProcessFailure::Cancelled);
        }
        if started.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            break Err(ProcessFailure::TimedOut);
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => thread::sleep(std::time::Duration::from_millis(20)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                break Err(ProcessFailure::Message(format!(
                    "La lecture matérielle a été interrompue : {error}"
                )));
            }
        }
    };
    let output = output.join().map_err(|_| {
        ProcessFailure::Message("La réponse de Windows n’a pas pu être lue.".into())
    })?;
    let errors = errors.join().map_err(|_| {
        ProcessFailure::Message("La réponse de Windows n’a pas pu être lue.".into())
    })?;
    let status = status?;
    let (bytes, oversized) = output.map_err(|error| ProcessFailure::Message(error.to_string()))?;
    let (_, oversized_errors) =
        errors.map_err(|error| ProcessFailure::Message(error.to_string()))?;
    if oversized || oversized_errors {
        return Err(ProcessFailure::Message(
            "La réponse matérielle de Windows dépasse la limite autorisée.".into(),
        ));
    }
    if !status.success() {
        return Err(ProcessFailure::Message("Windows n’a pas pu fournir les informations matérielles. Le pilote ou les permissions peuvent limiter leur lecture ; la santé reste inconnue.".into()));
    }
    Ok(bytes)
}

#[cfg(any(windows, test))]
fn parse_provider_json(
    bytes: &[u8],
) -> std::result::Result<(Vec<DiskHealth>, Vec<String>), String> {
    #[derive(Deserialize)]
    struct ProviderResponse {
        devices: Vec<DiskHealth>,
        warnings: Vec<String>,
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    let mut data: ProviderResponse = serde_json::from_slice(bytes).map_err(|_| {
        "La réponse matérielle de Windows n’est pas exploitable ; aucune santé n’a été déduite."
            .to_string()
    })?;
    if data.devices.len() > 256 {
        return Err("Windows a renvoyé trop de périphériques matériels.".into());
    }
    for device in &mut data.devices {
        device.media_type = match device.media_type.to_ascii_lowercase().as_str() {
            "ssd" => "ssd",
            "hdd" => "hdd",
            _ => "unknown",
        }
        .into();
        device.health_status = match device.health_status.to_ascii_lowercase().as_str() {
            "healthy" => "healthy",
            "warning" => "warning",
            "unhealthy" => "unhealthy",
            _ => "unknown",
        }
        .into();
        // A reported extreme/unsupported counter is not converted into a diagnosis.
        if device.wear_percent_used.is_some_and(|value| value > 100) {
            device.wear_percent_used = None;
            data.warnings.push(format!(
                "Le compteur d’usure de « {} » est hors de la plage documentée ; il reste inconnu.",
                device.name
            ));
        }
        if device.temperature_celsius.is_some_and(|value| value > 200) {
            device.temperature_celsius = None;
            data.warnings.push(format!(
                "La température rapportée par « {} » n’est pas exploitable.",
                device.name
            ));
        }
        device.physical_disk_ids.retain(|id| {
            id.strip_prefix("PhysicalDrive").is_some_and(|number| {
                !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
            })
        });
        device.physical_disk_ids.sort();
        device.physical_disk_ids.dedup();
    }
    Ok((data.devices, data.warnings))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn response(status: &str, wear: &str) -> Vec<u8> {
        format!(r#"{{"devices":[{{"storageDeviceId":"7","uniqueId":"nvme-identity","physicalDiskIds":["PhysicalDrive2","D:","PhysicalDrive2"],"name":"Fixture SSD","mediaType":"SSD","busType":"NVMe","healthStatus":"{status}","operationalStatus":["OK"],"temperatureCelsius":null,"wearPercentUsed":{wear},"powerOnHours":null,"readErrorsUncorrected":0,"writeErrorsUncorrected":null,"counterWarning":null}}],"warnings":[]}}"#).into_bytes()
    }
    #[test]
    fn missing_counters_are_unknown_and_no_drive_letter_is_a_physical_id() {
        let (devices, warnings) = parse_provider_json(&response("Healthy", "null")).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(devices[0].health_status, "healthy");
        assert_eq!(devices[0].temperature_celsius, None);
        assert_eq!(devices[0].wear_percent_used, None);
        assert_eq!(devices[0].physical_disk_ids, vec!["PhysicalDrive2"]);
        assert_eq!(devices[0].read_errors_uncorrected, Some(0));
    }
    #[test]
    fn invalid_or_unrecognized_health_is_never_guessed() {
        let (devices, warnings) = parse_provider_json(&response("Unspecified", "101")).unwrap();
        assert_eq!(devices[0].health_status, "unknown");
        assert_eq!(devices[0].wear_percent_used, None);
        assert_eq!(warnings.len(), 1);
        assert!(parse_provider_json(b"not JSON").is_err());
    }
    #[cfg(unix)]
    #[test]
    fn stalled_provider_is_terminated_and_precancel_never_returns_data() {
        let cancelled = AtomicBool::new(true);
        assert!(read_health(&cancelled).cancelled);
        let mut command = std::process::Command::new("sh");
        command.args(["-c", "exec sleep 5"]);
        let started = std::time::Instant::now();
        assert!(matches!(
            run_bounded(
                command,
                &AtomicBool::new(false),
                std::time::Duration::from_millis(50)
            ),
            Err(ProcessFailure::TimedOut)
        ));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }
    #[cfg(unix)]
    #[test]
    fn cancellation_terminates_running_provider_and_spawn_failures_are_reported() {
        let cancelled = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(40));
                cancelled.store(true, Ordering::Relaxed);
            });
            let mut command = std::process::Command::new("sh");
            command.args(["-c", "exec sleep 5"]);
            assert!(matches!(
                run_bounded(command, &cancelled, std::time::Duration::from_secs(2)),
                Err(ProcessFailure::Cancelled)
            ));
        });
        let error = run_bounded(
            std::process::Command::new("/atlas-fixture-command-does-not-exist"),
            &AtomicBool::new(false),
            std::time::Duration::from_secs(1),
        );
        match error {
            Err(ProcessFailure::Message(message)) => {
                assert!(message.contains("ne peut pas démarrer"))
            }
            _ => panic!("unavailable provider was not reported"),
        }
    }
}
