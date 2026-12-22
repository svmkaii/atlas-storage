//! Read-only discovery of the volumes visible to the current account.
//! A volume is not necessarily a physical disk or an SSD.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Volume {
    pub id: String,
    pub name: String,
    pub mount_point: String,
    /// All aliases of this volume. They are not separate volumes to scan twice.
    pub mount_paths: Vec<String>,
    pub filesystem: Option<String>,
    pub capacity_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
    pub physical_disk_ids: Vec<String>,
    pub media_kind: String,
    pub removable: bool,
}

pub fn discover_volumes() -> Result<Vec<Volume>, String> {
    #[cfg(windows)]
    {
        crate::windows::discover_volumes()
    }
    #[cfg(target_os = "linux")]
    {
        discover_linux_volumes()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err("La détection des volumes est disponible sur Windows et Linux.".into())
    }
}

#[cfg(target_os = "linux")]
// libc exposes unsigned-long fields whose width varies between 32/64-bit Linux.
#[allow(clippy::unnecessary_cast)]
fn discover_linux_volumes() -> Result<Vec<Volume>, String> {
    use std::{collections::HashSet, ffi::CString, mem::MaybeUninit};
    let mounts = std::fs::read_to_string("/proc/self/mountinfo")
        .map_err(|e| format!("Impossible de lire les volumes : {e}"))?;
    let mut seen = HashSet::new();
    let mut volumes = Vec::new();
    for line in mounts.lines() {
        let Some((before, after)) = line.split_once(" - ") else {
            continue;
        };
        let fields: Vec<_> = before.split_whitespace().collect();
        let details: Vec<_> = after.split_whitespace().collect();
        if fields.len() < 5 || details.len() < 2 {
            continue;
        }
        let mount_point = unescape_mount(fields[4]);
        let fs = details[0];
        // Ignore virtual pseudo filesystems and file-level container bind mounts.
        if mount_point != "/"
            && (fields[3] != "/"
                || !matches!(
                    fs,
                    "ext2"
                        | "ext3"
                        | "ext4"
                        | "btrfs"
                        | "xfs"
                        | "ntfs"
                        | "ntfs3"
                        | "vfat"
                        | "exfat"
                        | "fuseblk"
                        | "zfs"
                ))
        {
            continue;
        }
        if !seen.insert(mount_point.clone()) {
            continue;
        }
        let Ok(path) = CString::new(mount_point.as_bytes()) else {
            continue;
        };
        let mut stats = MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: CString is terminated; statvfs fills the correctly sized libc structure.
        if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
            continue;
        }
        let stats = unsafe { stats.assume_init() };
        let block = stats.f_frsize as u64;
        let capacity = (stats.f_blocks as u64).saturating_mul(block);
        let available = (stats.f_bavail as u64).saturating_mul(block);
        let free = (stats.f_bfree as u64).saturating_mul(block);
        volumes.push(Volume {
            id: mount_point.clone(),
            name: if mount_point == "/" {
                "Volume de l’environnement Linux".into()
            } else {
                mount_point.clone()
            },
            mount_paths: vec![mount_point.clone()],
            mount_point,
            filesystem: Some(fs.into()),
            capacity_bytes: capacity,
            available_bytes: available,
            used_bytes: capacity.saturating_sub(free),
            // A /dev source may be a partition or logical mapping, not a physical disk.
            physical_disk_ids: vec![],
            media_kind: "unknown".into(),
            removable: false,
        });
    }
    if volumes.is_empty() {
        return Err("Aucun volume accessible n’a été trouvé.".into());
    }
    Ok(volumes)
}

#[cfg(target_os = "linux")]
fn unescape_mount(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\'
            && i + 3 < bytes.len()
            && bytes[i + 1..i + 4]
                .iter()
                .all(|c| (b'0'..=b'7').contains(c))
        {
            let n = (bytes[i + 1] - b'0') * 64 + (bytes[i + 2] - b'0') * 8 + bytes[i + 3] - b'0';
            decoded.push(n);
            i += 4;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn mount_escaping_handles_spaces_and_backslashes() {
        assert_eq!(
            super::unescape_mount("/media/Mon\\040SSD\\134ok"),
            "/media/Mon SSD\\ok"
        );
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn actual_root_volume_has_real_capacity() {
        let volumes = super::discover_volumes().unwrap();
        let root = volumes.iter().find(|v| v.mount_point == "/").unwrap();
        assert!(root.capacity_bytes > 0);
        assert!(root.used_bytes <= root.capacity_bytes);
        assert_eq!(root.media_kind, "unknown");
    }
}
