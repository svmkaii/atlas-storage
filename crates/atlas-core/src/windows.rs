//! Native Windows volume discovery. No administrator request and no shell execution.
#![cfg(windows)]
use crate::platform::Volume;
use std::{ffi::c_void, ptr};

type Handle = *mut c_void;
const INVALID_HANDLE: Handle = -1isize as Handle;
const IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS: u32 = 0x0056_0000;
const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002d_1400;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn FindFirstVolumeW(name: *mut u16, length: u32) -> Handle;
    fn FindNextVolumeW(handle: Handle, name: *mut u16, length: u32) -> i32;
    fn FindVolumeClose(handle: Handle) -> i32;
    fn GetVolumePathNamesForVolumeNameW(
        name: *const u16,
        paths: *mut u16,
        length: u32,
        required: *mut u32,
    ) -> i32;
    fn GetVolumeInformationW(
        root: *const u16,
        label: *mut u16,
        label_size: u32,
        serial: *mut u32,
        max_component: *mut u32,
        flags: *mut u32,
        filesystem: *mut u16,
        filesystem_size: u32,
    ) -> i32;
    fn GetDiskFreeSpaceExW(
        root: *const u16,
        available: *mut u64,
        total: *mut u64,
        free: *mut u64,
    ) -> i32;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetLastError() -> u32;
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    fn CreateFileW(
        path: *const u16,
        access: u32,
        share: u32,
        security: *mut c_void,
        creation: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn CloseHandle(handle: Handle) -> i32;
    fn DeviceIoControl(
        handle: Handle,
        code: u32,
        input: *const c_void,
        input_length: u32,
        output: *mut c_void,
        output_length: u32,
        returned: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
}

struct VolumeSearch(Handle);
impl Drop for VolumeSearch {
    fn drop(&mut self) {
        unsafe {
            FindVolumeClose(self.0);
        }
    }
}
struct Device(Handle);
impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}
fn from_wide(value: &[u16]) -> String {
    String::from_utf16_lossy(&value[..value.iter().position(|v| *v == 0).unwrap_or(value.len())])
}

/// Ask Windows itself rather than trusting an environment variable for platform binaries.
pub fn system_directory() -> Result<std::path::PathBuf, String> {
    let mut buffer = vec![0u16; 1024];
    let count = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if count == 0 || count as usize >= buffer.len() {
        return Err("Le dossier système Windows n’a pas pu être identifié.".into());
    }
    Ok(std::path::PathBuf::from(String::from_utf16_lossy(
        &buffer[..count as usize],
    )))
}

pub fn discover_volumes() -> Result<Vec<Volume>, String> {
    let mut name_buffer = vec![0u16; 1024];
    // SAFETY: Every native output points to an owned, suitably sized buffer.
    let handle = unsafe { FindFirstVolumeW(name_buffer.as_mut_ptr(), name_buffer.len() as u32) };
    if handle == INVALID_HANDLE {
        return Err(format!(
            "La liste des volumes Windows est inaccessible ({}).",
            unsafe { GetLastError() }
        ));
    }
    let search = VolumeSearch(handle);
    let mut result = Vec::new();
    loop {
        let id = from_wide(&name_buffer);
        let mut paths = volume_paths(&id);
        // Prefer a drive-letter root, preserving other mount aliases for attribution.
        paths.sort_by_key(|path| path.len());
        // An unmounted system/recovery volume must not become a cleanup target.
        if let Some(mount_point) = paths.first() {
            let root = wide(mount_point);
            let (mut available, mut capacity, mut free) = (0u64, 0u64, 0u64);
            if unsafe {
                GetDiskFreeSpaceExW(root.as_ptr(), &mut available, &mut capacity, &mut free)
            } != 0
            {
                let mut label = vec![0u16; 261];
                let mut filesystem = vec![0u16; 261];
                let info = unsafe {
                    GetVolumeInformationW(
                        root.as_ptr(),
                        label.as_mut_ptr(),
                        label.len() as u32,
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                        filesystem.as_mut_ptr(),
                        filesystem.len() as u32,
                    )
                };
                let disks = disk_extents(&id);
                let media: Vec<_> = disks.iter().map(|n| disk_media(*n)).collect();
                let media_kind = if !media.is_empty() && media.iter().all(|m| *m == "ssd") {
                    "ssd"
                } else if !media.is_empty() && media.iter().all(|m| *m == "hdd") {
                    "hdd"
                } else {
                    "unknown"
                };
                let volume_label = from_wide(&label);
                result.push(Volume {
                    id,
                    name: if volume_label.is_empty() {
                        format!("Volume {}", mount_point.trim_end_matches('\\'))
                    } else {
                        volume_label
                    },
                    mount_point: mount_point.clone(),
                    mount_paths: paths.clone(),
                    filesystem: (info != 0).then(|| from_wide(&filesystem)),
                    capacity_bytes: capacity,
                    available_bytes: available,
                    used_bytes: capacity.saturating_sub(free),
                    physical_disk_ids: disks.iter().map(|n| format!("PhysicalDrive{n}")).collect(),
                    media_kind: media_kind.into(),
                    removable: unsafe { GetDriveTypeW(root.as_ptr()) } == 2,
                });
            }
        }
        if unsafe { FindNextVolumeW(search.0, name_buffer.as_mut_ptr(), name_buffer.len() as u32) }
            == 0
        {
            let error = unsafe { GetLastError() };
            if error != 18 {
                return Err(format!(
                    "La détection des volumes a été interrompue ({error})."
                ));
            }
            break;
        }
    }
    result.sort_by(|a, b| a.mount_point.cmp(&b.mount_point));
    Ok(result)
}

fn volume_paths(id: &str) -> Vec<String> {
    let name = wide(id);
    let mut required = 0;
    let mut buffer = vec![0u16; 4096];
    let mut ok = unsafe {
        GetVolumePathNamesForVolumeNameW(
            name.as_ptr(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            &mut required,
        )
    };
    if ok == 0 && required > buffer.len() as u32 && required <= 131_072 {
        buffer.resize(required as usize, 0);
        ok = unsafe {
            GetVolumePathNamesForVolumeNameW(
                name.as_ptr(),
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                &mut required,
            )
        };
    }
    if ok == 0 {
        return vec![];
    }
    buffer
        .split(|n| *n == 0)
        .take_while(|p| !p.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

fn open_device(path: &str) -> Option<Device> {
    let path = wide(path);
    let handle =
        unsafe { CreateFileW(path.as_ptr(), 0, 3, ptr::null_mut(), 3, 0, ptr::null_mut()) };
    (handle != INVALID_HANDLE).then(|| Device(handle))
}

fn disk_extents(volume: &str) -> Vec<u32> {
    let Some(device) = open_device(volume.trim_end_matches('\\')) else {
        return vec![];
    };
    // VOLUME_DISK_EXTENTS has a 32-bit count, padding, then 24-byte DISK_EXTENTs.
    let mut buffer = vec![0u8; 8 + 24 * 256];
    let mut returned = 0;
    let ok = unsafe {
        DeviceIoControl(
            device.0,
            IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
            ptr::null(),
            0,
            buffer.as_mut_ptr().cast(),
            buffer.len() as u32,
            &mut returned,
            ptr::null_mut(),
        )
    };
    if ok == 0 || returned < 8 {
        return vec![];
    }
    let count = u32::from_le_bytes(buffer[..4].try_into().unwrap()) as usize;
    if count > 256 || 8 + count * 24 > returned as usize {
        return vec![];
    }
    let mut result: Vec<_> = (0..count)
        .map(|i| u32::from_le_bytes(buffer[8 + i * 24..12 + i * 24].try_into().unwrap()))
        .collect();
    result.sort_unstable();
    result.dedup();
    result
}

fn disk_media(number: u32) -> &'static str {
    let Some(device) = open_device(&format!("\\\\.\\PhysicalDrive{number}")) else {
        return "unknown";
    };
    // Avoid presenting an explicitly virtual or pooled device as a physical SSD.
    // STORAGE_DEVICE_DESCRIPTOR has its STORAGE_BUS_TYPE at byte offset 28.
    let device_query = [0u32, 0u32, 0u32];
    let mut device_descriptor = [0u8; 1024];
    let mut returned = 0;
    let ok = unsafe {
        DeviceIoControl(
            device.0,
            IOCTL_STORAGE_QUERY_PROPERTY,
            device_query.as_ptr().cast(),
            std::mem::size_of_val(&device_query) as u32,
            device_descriptor.as_mut_ptr().cast(),
            device_descriptor.len() as u32,
            &mut returned,
            ptr::null_mut(),
        )
    };
    if ok == 0 || returned < 32 {
        return "unknown";
    }
    let bus = u32::from_le_bytes(device_descriptor[28..32].try_into().unwrap());
    // SCSI, ATA, USB, SAS, SATA, NVMe. Unknown/virtual/storage-spaces/flash cards
    // retain an unknown media label, even if a seek-penalty descriptor says false.
    if !matches!(bus, 1 | 3 | 7 | 10 | 11 | 17) {
        return "unknown";
    }
    // STORAGE_PROPERTY_QUERY: StorageDeviceSeekPenaltyProperty=7, PropertyStandardQuery=0.
    let query = [7u32, 0u32, 0u32];
    let mut descriptor = [0u8; 32];
    let mut returned = 0;
    let ok = unsafe {
        DeviceIoControl(
            device.0,
            IOCTL_STORAGE_QUERY_PROPERTY,
            query.as_ptr().cast(),
            std::mem::size_of_val(&query) as u32,
            descriptor.as_mut_ptr().cast(),
            descriptor.len() as u32,
            &mut returned,
            ptr::null_mut(),
        )
    };
    if ok == 0 || returned < 9 {
        return "unknown";
    }
    if descriptor[8] != 0 {
        "hdd"
    } else {
        "ssd"
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn actual_windows_volumes_are_unique_and_have_honest_capacity() {
        let volumes = super::discover_volumes().unwrap();
        let mut ids = std::collections::HashSet::new();
        for volume in volumes {
            assert!(ids.insert(volume.id));
            assert!(volume.capacity_bytes > 0);
            assert!(volume.available_bytes <= volume.capacity_bytes);
            assert!(volume.used_bytes <= volume.capacity_bytes);
            assert!(volume.mount_paths.contains(&volume.mount_point));
            assert!(matches!(
                volume.media_kind.as_str(),
                "ssd" | "hdd" | "unknown"
            ));
        }
    }
}
