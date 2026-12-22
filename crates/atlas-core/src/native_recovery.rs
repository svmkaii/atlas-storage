//! Windows moves are bound to an already-open file and a locked destination directory.
//! No shell, overwrite, pathname-only rename, or following of a reparse point is allowed.
use super::{Fingerprint, PathIdentity};
use crate::{AtlasError, Result};
use std::{
    ffi::c_void,
    mem,
    os::windows::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
    ptr,
    sync::OnceLock,
};

type Handle = *mut c_void;
const INVALID_HANDLE: Handle = -1isize as Handle;
const READ_ATTRIBUTES: u32 = 0x80;
const READ_DATA_OR_LIST_DIRECTORY: u32 = 1;
const DELETE: u32 = 0x10000;
const SHARE_READ: u32 = 1;
const OPEN_EXISTING: u32 = 3;
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const BACKUP_SEMANTICS: u32 = 0x0200_0000;
const REPARSE_ATTRIBUTE: u32 = 0x400;

#[repr(C)]
struct FileId {
    volume: u64,
    id: [u8; 16],
}
#[repr(C)]
struct BasicInfo {
    creation: i64,
    access: i64,
    write: i64,
    change: i64,
    attributes: u32,
}
#[repr(C)]
struct StandardInfo {
    allocated: i64,
    length: i64,
    links: u32,
    delete_pending: u8,
    directory: u8,
}
#[repr(C)]
struct AttributeTagInfo {
    attributes: u32,
    tag: u32,
}
#[repr(C)]
struct RenameInfo {
    replace: u8,
    root: Handle,
    name_length: u32,
    name: [u16; 1],
}
#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}
#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root: Handle,
    name: *mut UnicodeString,
    attributes: u32,
    security: *mut c_void,
    quality: *mut c_void,
}
#[repr(C)]
struct IoStatusBlock {
    status: usize,
    information: usize,
}
#[repr(C)]
struct Guid {
    first: u32,
    second: u16,
    third: u16,
    fourth: [u8; 8],
}
#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetKnownFolderPath(id: *const Guid, flags: u32, token: Handle, path: *mut *mut u16)
        -> i32;
}
#[link(name = "ole32")]
unsafe extern "system" {
    fn CoTaskMemFree(memory: *mut c_void);
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtCreateFile(
        handle: *mut Handle,
        access: u32,
        attributes: *mut ObjectAttributes,
        status: *mut IoStatusBlock,
        allocation: *const i64,
        file_attributes: u32,
        share: u32,
        disposition: u32,
        options: u32,
        ea: *const c_void,
        ea_length: u32,
    ) -> i32;
    fn RtlNtStatusToDosError(status: i32) -> u32;
    fn NtSetInformationFile(
        handle: Handle,
        status: *mut IoStatusBlock,
        info: *const c_void,
        length: u32,
        class: u32,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(
        path: *const u16,
        access: u32,
        share: u32,
        security: *mut c_void,
        disposition: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn CloseHandle(handle: Handle) -> i32;
    fn GetFileInformationByHandleEx(
        handle: Handle,
        class: u32,
        info: *mut c_void,
        size: u32,
    ) -> i32;
    fn GetCurrentProcess() -> Handle;
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
    fn GetFinalPathNameByHandleW(handle: Handle, path: *mut u16, length: u32, flags: u32) -> u32;
    #[cfg(test)]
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
    #[cfg(test)]
    fn SetFileAttributesW(path: *const u16, attributes: u32) -> i32;
    #[cfg(test)]
    fn DefineDosDeviceW(flags: u32, name: *const u16, target: *const u16) -> i32;
    #[cfg(test)]
    fn GetDriveTypeW(root: *const u16) -> u32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
    fn GetTokenInformation(
        token: Handle,
        class: u32,
        output: *mut c_void,
        length: u32,
        required: *mut u32,
    ) -> i32;
    fn ConvertSidToStringSidW(sid: *mut c_void, string: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        value: *const u16,
        revision: u32,
        descriptor: *mut *mut c_void,
        length: *mut u32,
    ) -> i32;
}

struct PrivateAcl(*mut c_void);
impl Drop for PrivateAcl {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
impl PrivateAcl {
    fn current_user() -> Result<Self> {
        let mut raw_token = ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), 8, &mut raw_token) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let token = OwnedHandle(raw_token);
        let mut needed = 0;
        unsafe {
            GetTokenInformation(token.0, 1, ptr::null_mut(), 0, &mut needed);
        }
        if needed == 0 || needed > 65536 {
            return Err(AtlasError::Invalid(
                "L'identité Windows courante est indisponible".into(),
            ));
        }
        let mut buffer = vec![0usize; (needed as usize).div_ceil(mem::size_of::<usize>())];
        if unsafe {
            GetTokenInformation(
                token.0,
                1,
                buffer.as_mut_ptr() as *mut c_void,
                needed,
                &mut needed,
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        // TOKEN_USER starts with a SID_AND_ATTRIBUTES, whose first field is the SID pointer.
        let sid = unsafe { *(buffer.as_ptr() as *const *mut c_void) };
        let mut sid_string = ptr::null_mut();
        if unsafe { ConvertSidToStringSidW(sid, &mut sid_string) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut length = 0usize;
        while unsafe { *sid_string.add(length) } != 0 {
            length += 1;
        }
        let sid_text =
            String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(sid_string, length) });
        unsafe {
            LocalFree(sid_string as *mut c_void);
        }
        let sddl: Vec<u16> = format!("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;{sid_text})")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let mut descriptor = ptr::null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(Self(descriptor))
    }
}

struct OwnedHandle(Handle);
// Windows kernel file handles are not thread-affine; ownership still closes each handle once.
unsafe impl Send for OwnedHandle {}
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}
fn open(path: &Path, access: u32) -> Result<OwnedHandle> {
    let path = wide(path);
    // Denying write and delete sharing prevents replacement, content changes and reparse changes
    // for the lifetime of this handle. A conflicting existing handle makes preparation fail.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            access,
            SHARE_READ,
            ptr::null_mut(),
            OPEN_EXISTING,
            OPEN_REPARSE_POINT | BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE {
        Err(std::io::Error::last_os_error().into())
    } else {
        Ok(OwnedHandle(handle))
    }
}
fn relative_open(
    parent: Handle,
    name: &std::ffi::OsStr,
    access: u32,
    directory: bool,
    create: bool,
    exclusive_create: bool,
    private_acl: Option<&PrivateAcl>,
) -> Result<OwnedHandle> {
    let mut encoded: Vec<u16> = name.encode_wide().collect();
    if encoded.is_empty()
        || encoded.iter().any(|c| matches!(*c, 0 | 47 | 58 | 92))
        || encoded.len() > 32767
    {
        return Err(AtlasError::Invalid("Nom relatif Windows invalide".into()));
    }
    let mut unicode = UnicodeString {
        length: (encoded.len() * 2) as u16,
        maximum_length: (encoded.len() * 2) as u16,
        buffer: encoded.as_mut_ptr(),
    };
    let mut attributes = ObjectAttributes {
        length: mem::size_of::<ObjectAttributes>() as u32,
        root: parent,
        name: &mut unicode,
        attributes: 0x40,
        security: private_acl.map_or(ptr::null_mut(), |acl| acl.0),
        quality: ptr::null_mut(),
    };
    let mut status = IoStatusBlock {
        status: 0,
        information: 0,
    };
    let mut handle = ptr::null_mut();
    // RootDirectory is the locked parent object. FILE_OPEN_REPARSE_POINT refuses following the
    // child reparse point, including a mount point. FILE_OPEN_IF is directory-only here.
    let result = unsafe {
        NtCreateFile(
            &mut handle,
            access | 0x0010_0000,
            &mut attributes,
            &mut status,
            ptr::null(),
            0,
            SHARE_READ,
            if exclusive_create {
                2
            } else if create {
                3
            } else {
                1
            },
            0x0020_0000 | 0x20 | if directory { 1 } else { 0x40 },
            ptr::null(),
            0,
        )
    };
    if result < 0 {
        return Err(std::io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(result) } as i32
        )
        .into());
    }
    Ok(OwnedHandle(handle))
}
fn info<T>(handle: Handle, class: u32) -> Result<T> {
    let mut output: T = unsafe { mem::zeroed() };
    if unsafe {
        GetFileInformationByHandleEx(
            handle,
            class,
            &mut output as *mut T as *mut c_void,
            mem::size_of::<T>() as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(output)
}
fn identity(handle: Handle) -> Result<String> {
    let value: FileId = info(handle, 18)?;
    if value.id == [0; 16] {
        return Err(AtlasError::Invalid("Identité Windows indisponible".into()));
    }
    Ok(format!(
        "{}:{:032x}",
        value.volume,
        u128::from_le_bytes(value.id)
    ))
}
fn require_physical_volume_root(handle: Handle) -> Result<()> {
    let mut value = vec![0u16; 32768];
    let length =
        unsafe { GetFinalPathNameByHandleW(handle, value.as_mut_ptr(), value.len() as u32, 0) };
    if length == 0 || length as usize >= value.len() {
        return Err(AtlasError::Invalid(
            "La racine physique du volume ne peut pas être établie".into(),
        ));
    }
    let final_path = PathBuf::from(String::from_utf16_lossy(&value[..length as usize]));
    let components: Vec<_> = final_path.components().collect();
    if components.len() != 2
        || !matches!(components[0], Component::Prefix(_))
        || !matches!(components[1], Component::RootDir)
    {
        return Err(AtlasError::Invalid("Ce lecteur est un alias d'un sous-dossier. La quarantaine exige une lettre correspondant à la racine physique du volume".into()));
    }
    Ok(())
}
fn protected_directory_ids() -> &'static std::result::Result<Vec<String>, String> {
    static IDS: OnceLock<std::result::Result<Vec<String>, String>> = OnceLock::new();
    IDS.get_or_init(|| {
        let system = crate::windows::system_directory()?;
        let windows_root = system
            .parent()
            .ok_or_else(|| "Le dossier Windows n'a pas pu être établi".to_owned())?;
        let mut paths = vec![windows_root.to_path_buf()];
        if let Some(volume_root) = windows_root.parent() {
            for name in [
                "Boot",
                "EFI",
                "Recovery",
                "System Volume Information",
                "$Recycle.Bin",
            ] {
                paths.push(volume_root.join(name));
            }
        }
        for id in [
            Guid {
                first: 0x905e63b6,
                second: 0xc1bf,
                third: 0x494e,
                fourth: [0xb2, 0x9c, 0x65, 0xb7, 0x32, 0xd3, 0xd2, 0x1a],
            },
            Guid {
                first: 0x7c5a40ef,
                second: 0xa0fb,
                third: 0x4bfc,
                fourth: [0x87, 0x4a, 0xc0, 0xf2, 0xe0, 0xb9, 0xfa, 0x8e],
            },
            Guid {
                first: 0x62ab5d82,
                second: 0xfdc1,
                third: 0x4dc3,
                fourth: [0xa9, 0xdd, 0x07, 0x0d, 0x1d, 0x49, 0x5d, 0x97],
            },
            Guid {
                first: 0x4c5c32ff,
                second: 0xbb9d,
                third: 0x43b0,
                fourth: [0xb5, 0xb4, 0x2d, 0x72, 0xe5, 0x4e, 0xaa, 0xa4],
            },
        ] {
            let mut value = ptr::null_mut();
            if unsafe { SHGetKnownFolderPath(&id, 0, ptr::null_mut(), &mut value) } >= 0 {
                let mut length = 0;
                while unsafe { *value.add(length) } != 0 {
                    length += 1;
                }
                paths.push(PathBuf::from(String::from_utf16_lossy(unsafe {
                    std::slice::from_raw_parts(value, length)
                })));
                unsafe {
                    CoTaskMemFree(value as *mut c_void);
                }
            }
        }
        let mut ids = Vec::new();
        for (index, path) in paths.into_iter().enumerate() {
            let result = std::fs::canonicalize(path)
                .map_err(AtlasError::from)
                .and_then(|path| {
                    let name = wide(&path);
                    let handle = unsafe {
                        CreateFileW(
                            name.as_ptr(),
                            READ_ATTRIBUTES,
                            7,
                            ptr::null_mut(),
                            OPEN_EXISTING,
                            OPEN_REPARSE_POINT | BACKUP_SEMANTICS,
                            ptr::null_mut(),
                        )
                    };
                    if handle == INVALID_HANDLE {
                        return Err(std::io::Error::last_os_error().into());
                    }
                    let handle = OwnedHandle(handle);
                    identity(handle.0)
                });
            match result {
                Ok(identity) => ids.push(identity),
                Err(error) if index == 0 => {
                    return Err(format!(
                        "L'identité du dossier Windows est indisponible : {error}"
                    ))
                }
                Err(_) => {}
            }
        }
        Ok(ids)
    })
}
fn check_plain(handle: Handle, directory: bool) -> Result<StandardInfo> {
    let tag: AttributeTagInfo = info(handle, 9)?;
    let standard: StandardInfo = info(handle, 1)?;
    if tag.attributes & REPARSE_ATTRIBUTE != 0
        || standard.delete_pending != 0
        || (standard.directory != 0) != directory
    {
        return Err(AtlasError::Invalid(
            "Un lien, une jonction ou un élément en cours de suppression est refusé".into(),
        ));
    }
    if !directory && standard.links != 1 {
        return Err(AtlasError::Invalid(
            "Ce fichier possède plusieurs liens physiques ; il est protégé".into(),
        ));
    }
    Ok(standard)
}
fn check_file(handle: Handle, expected: &Fingerprint) -> Result<()> {
    let standard = check_plain(handle, false)?;
    let basic: BasicInfo = info(handle, 0)?;
    if basic.attributes & 4 != 0 {
        return Err(AtlasError::Invalid(
            "Ce fichier est marqué comme un composant système par Windows ; il est protégé".into(),
        ));
    }
    let ticks = basic
        .write
        .checked_sub(116_444_736_000_000_000)
        .ok_or_else(|| AtlasError::Invalid("Date Windows invalide".into()))?;
    if ticks < 0
        || standard.length < 0
        || identity(handle)? != expected.identity
        || standard.length as u64 != expected.bytes
        || ticks as u64 / 10_000_000 != expected.modified_seconds
        || ((ticks as u64 % 10_000_000) * 100) as u32 != expected.modified_nanos
    {
        return Err(AtlasError::Invalid(
            "Le fichier a changé depuis la préparation ; examinez-le à nouveau".into(),
        ));
    }
    Ok(())
}

struct DirectoryLease {
    paths: Vec<PathIdentity>,
    handles: Vec<OwnedHandle>,
}
impl DirectoryLease {
    fn identity_at(&self, path: &Path) -> Option<&str> {
        self.paths
            .iter()
            .find(|v| Path::new(&v.path) == path)
            .map(|v| v.identity.as_str())
    }
    fn leaf(&self) -> Handle {
        self.handles.last().expect("directory chain is nonempty").0
    }
}

/// Each parent is opened without following its final reparse point while all earlier parents
/// remain locked. Only a local drive path is accepted; UNC/network namespace semantics differ.
fn directories(path: &Path, create: bool, _writable_leaf: bool) -> Result<DirectoryLease> {
    if !path.is_absolute() {
        return Err(AtlasError::Invalid(
            "Un chemin absolu Windows est requis".into(),
        ));
    }
    let mut current = PathBuf::new();
    let mut paths = Vec::new();
    let mut handles: Vec<OwnedHandle> = Vec::new();
    let private_acl = if create {
        Some(PrivateAcl::current_user()?)
    } else {
        None
    };
    let components: Vec<_> = path.components().collect();
    for (index, component) in components.iter().enumerate() {
        match component {
            Component::Prefix(prefix) => {
                use std::path::Prefix;
                if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)) {
                    return Err(AtlasError::Invalid(
                        "La quarantaine exige un volume Windows local".into(),
                    ));
                }
                current.push(component.as_os_str());
                continue;
            }
            Component::RootDir | Component::Normal(_) => current.push(component.as_os_str()),
            _ => {
                return Err(AtlasError::Invalid(
                    "Un chemin contenant une remontée de dossier est refusé".into(),
                ))
            }
        }
        let final_component = index + 1 == components.len();
        // READ_ATTRIBUTES alone does not participate in Windows share-access accounting.
        // LIST_DIRECTORY makes denial of write/delete sharing effective for these parents.
        let access = READ_ATTRIBUTES | READ_DATA_OR_LIST_DIRECTORY;
        let handle = if let Component::Normal(name) = component {
            relative_open(
                handles
                    .last()
                    .ok_or_else(|| AtlasError::Invalid("Parent Windows manquant".into()))?
                    .0,
                name,
                access,
                true,
                create,
                create && final_component,
                private_acl.as_ref(),
            )?
        } else {
            open(&current, access)?
        };
        check_plain(handle.0, true)?;
        if matches!(component, Component::RootDir) {
            require_physical_volume_root(handle.0)?;
        }
        let directory_identity = identity(handle.0)?;
        let protected = protected_directory_ids()
            .as_ref()
            .map_err(|reason| AtlasError::Invalid(reason.clone()))?;
        if protected.contains(&directory_identity) {
            return Err(AtlasError::Invalid("Cet emplacement système, partagé ou contenant des sauvegardes est protégé, y compris lorsqu'il est présenté par un alias de lecteur".into()));
        }
        paths.push(PathIdentity {
            path: current.to_string_lossy().into_owned(),
            identity: directory_identity,
        });
        handles.push(handle);
    }
    if handles.is_empty() {
        return Err(AtlasError::Invalid("Dossier Windows introuvable".into()));
    }
    Ok(DirectoryLease { paths, handles })
}

pub(super) struct PreparedMove {
    source: OwnedHandle,
    expected: Fingerprint,
    destination_name: Vec<u16>,
    _source_parents: DirectoryLease,
    destination_parents: DirectoryLease,
    pub original_parent_identity: String,
    pub quarantine_parent_identity: String,
}

pub(super) fn prepare_move(
    expected: &Fingerprint,
    source_path: &Path,
    destination: &Path,
    root: &Path,
    root_identity: &str,
    restore_parent_identity: Option<&str>,
    quarantine_parent_identity: Option<&str>,
) -> Result<PreparedMove> {
    let source_parent = source_path
        .parent()
        .ok_or_else(|| AtlasError::Invalid("Le fichier n'a pas de dossier parent".into()))?;
    let destination_parent = destination
        .parent()
        .ok_or_else(|| AtlasError::Invalid("La destination n'a pas de dossier parent".into()))?;
    let source_parents = directories(source_parent, false, false)?;
    if source_parents.identity_at(root) != Some(root_identity) {
        return Err(AtlasError::Invalid(
            "Le volume ou l'emplacement de l'analyse a été remplacé".into(),
        ));
    }
    if quarantine_parent_identity
        .is_some_and(|expected| source_parents.identity_at(source_parent) != Some(expected))
    {
        return Err(AtlasError::Invalid(
            "Le dossier de quarantaine a été remplacé".into(),
        ));
    }
    let source = relative_open(
        source_parents.leaf(),
        source_path
            .file_name()
            .ok_or_else(|| AtlasError::Invalid("Nom de fichier manquant".into()))?,
        READ_ATTRIBUTES | READ_DATA_OR_LIST_DIRECTORY | DELETE,
        false,
        false,
        false,
        None,
    )?;
    check_file(source.0, expected)?;
    let destination_parents =
        directories(destination_parent, restore_parent_identity.is_none(), true)?;
    if destination_parents.identity_at(root) != Some(root_identity) {
        return Err(AtlasError::Invalid(
            "La destination ne se trouve plus dans le volume vérifié".into(),
        ));
    }
    let destination_identity = identity(destination_parents.leaf())?;
    if restore_parent_identity.is_some_and(|expected| expected != destination_identity) {
        return Err(AtlasError::Invalid(
            "Le dossier d'origine a été remplacé ; la restauration est refusée".into(),
        ));
    }
    if identity(source.0)?.split(':').next() != destination_identity.split(':').next() {
        return Err(AtlasError::Invalid(
            "Un déplacement entre deux volumes est refusé".into(),
        ));
    }
    let name = destination
        .file_name()
        .ok_or_else(|| AtlasError::Invalid("Nom de destination invalide".into()))?;
    let destination_name: Vec<u16> = name.encode_wide().collect();
    if destination_name.is_empty()
        || destination_name
            .iter()
            .any(|c| matches!(*c, 0 | 47 | 58 | 92))
    {
        return Err(AtlasError::Invalid("Nom de destination invalide".into()));
    }
    let source_identity = identity(source_parents.leaf())?;
    Ok(PreparedMove {
        source,
        expected: expected.clone(),
        destination_name,
        _source_parents: source_parents,
        destination_parents,
        original_parent_identity: if restore_parent_identity.is_some() {
            destination_identity.clone()
        } else {
            source_identity.clone()
        },
        quarantine_parent_identity: if restore_parent_identity.is_some() {
            source_identity
        } else {
            destination_identity
        },
    })
}

impl PreparedMove {
    pub(super) fn execute(self) -> Result<()> {
        check_file(self.source.0, &self.expected)?;
        let name_offset = mem::offset_of!(RenameInfo, name);
        let length = name_offset
            .checked_add(self.destination_name.len() * 2)
            .ok_or_else(|| AtlasError::Invalid("Nom de fichier hors limite".into()))?;
        let mut buffer = vec![0usize; length.div_ceil(mem::size_of::<usize>())];
        let rename = buffer.as_mut_ptr() as *mut RenameInfo;
        // The buffer is pointer-aligned, sized for the variable UTF-16 tail, and kept alive
        // throughout the call. ReplaceIfExists is zero. The filename is one validated leaf.
        unsafe {
            ptr::write(ptr::addr_of_mut!((*rename).replace), 0);
            ptr::write(
                ptr::addr_of_mut!((*rename).root),
                self.destination_parents.leaf(),
            );
            ptr::write(
                ptr::addr_of_mut!((*rename).name_length),
                (self.destination_name.len() * 2) as u32,
            );
            ptr::copy_nonoverlapping(
                self.destination_name.as_ptr(),
                (buffer.as_mut_ptr() as *mut u8).add(name_offset) as *mut u16,
                self.destination_name.len(),
            );
            let mut status = IoStatusBlock {
                status: 0,
                information: 0,
            };
            // FILE_RENAME_INFORMATION is the documented native contract for RootDirectory.
            // NtSetInformationFile avoids a Win32 wrapper translating the leaf to a pathname.
            let result = NtSetInformationFile(
                self.source.0,
                &mut status,
                buffer.as_ptr() as *const c_void,
                length as u32,
                10,
            );
            if result < 0 {
                return Err(
                    std::io::Error::from_raw_os_error(RtlNtStatusToDosError(result) as i32).into(),
                );
            }
            // The source was opened with FILE_SYNCHRONOUS_IO_NONALERT, so this call finishes
            // before returning and the IO_STATUS_BLOCK remains alive throughout the operation.
        }
        Ok(())
    }
}

pub(super) fn verify_review_file(
    expected: &Fingerprint,
    root: &Path,
    root_identity: &str,
) -> Result<()> {
    let path = Path::new(&expected.path);
    let parents = directories(
        path.parent()
            .ok_or_else(|| AtlasError::Invalid("Dossier parent manquant".into()))?,
        false,
        false,
    )?;
    if parents.identity_at(root) != Some(root_identity) {
        return Err(AtlasError::Invalid(
            "L'emplacement de l'analyse a changé".into(),
        ));
    }
    let file = relative_open(
        parents.leaf(),
        path.file_name()
            .ok_or_else(|| AtlasError::Invalid("Nom de fichier manquant".into()))?,
        READ_ATTRIBUTES | READ_DATA_OR_LIST_DIRECTORY,
        false,
        false,
        false,
        None,
    )?;
    check_file(file.0, expected)
}

pub(super) struct StateLease {
    _directories: DirectoryLease,
}
pub(super) fn lock_state(path: &Path, expected: &str) -> Result<StateLease> {
    let lease = directories(path, false, false)?;
    if identity(lease.leaf())? != expected {
        return Err(AtlasError::Invalid(
            "Les métadonnées d'Atlas ont été déplacées".into(),
        ));
    }
    Ok(StateLease {
        _directories: lease,
    })
}

#[cfg(test)]
pub(super) fn fixture_junction(link: &Path, target: &Path) -> Result<()> {
    let target = target.to_string_lossy();
    let target = target.strip_prefix(r"\\?\").unwrap_or(&target);
    let substitute: Vec<u16> = format!(r"\??\{target}").encode_utf16().collect();
    let print: Vec<u16> = target.encode_utf16().collect();
    let data_length = 8 + (substitute.len() + print.len() + 2) * 2;
    let mut bytes = Vec::with_capacity(data_length + 8);
    bytes.extend_from_slice(&0xa0000003u32.to_le_bytes());
    bytes.extend_from_slice(&(data_length as u16).to_le_bytes());
    bytes.extend_from_slice(&0u16.to_le_bytes());
    for value in [
        0u16,
        (substitute.len() * 2) as u16,
        ((substitute.len() + 1) * 2) as u16,
        (print.len() * 2) as u16,
    ] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    for value in substitute
        .into_iter()
        .chain(Some(0))
        .chain(print)
        .chain(Some(0))
    {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    let name = wide(link);
    let raw = unsafe {
        CreateFileW(
            name.as_ptr(),
            0x40000000,
            7,
            ptr::null_mut(),
            OPEN_EXISTING,
            OPEN_REPARSE_POINT | BACKUP_SEMANTICS,
            ptr::null_mut(),
        )
    };
    if raw == INVALID_HANDLE {
        return Err(std::io::Error::last_os_error().into());
    }
    let handle = OwnedHandle(raw);
    let mut returned = 0;
    if unsafe {
        DeviceIoControl(
            handle.0,
            0x000900a4,
            bytes.as_ptr() as *const c_void,
            bytes.len() as u32,
            ptr::null_mut(),
            0,
            &mut returned,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
#[cfg(test)]
pub(super) fn fixture_system_attribute(path: &Path, system: bool) -> Result<()> {
    let name = wide(path);
    if unsafe { SetFileAttributesW(name.as_ptr(), if system { 4 } else { 0x80 }) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}
#[cfg(test)]
pub(super) struct FixtureDriveAlias {
    name: String,
    target: String,
}
#[cfg(test)]
impl FixtureDriveAlias {
    pub(super) fn create(target: &Path) -> Result<Self> {
        let letter = ('P'..='Y')
            .find(|letter| {
                let root: Vec<u16> = format!("{letter}:\\")
                    .encode_utf16()
                    .chain(Some(0))
                    .collect();
                (unsafe { GetDriveTypeW(root.as_ptr()) }) == 1
            })
            .ok_or_else(|| {
                AtlasError::Invalid("Aucune lettre libre pour la fixture de lecteur isolée".into())
            })?;
        let mut alias = Self {
            name: format!("{letter}:"),
            target: String::new(),
        };
        alias.redirect(target)?;
        Ok(alias)
    }
    pub(super) fn root(&self) -> PathBuf {
        PathBuf::from(format!(r"\\?\{}\", self.name))
    }
    pub(super) fn redirect(&mut self, target: &Path) -> Result<()> {
        let name: Vec<u16> = self.name.encode_utf16().chain(Some(0)).collect();
        if !self.target.is_empty() {
            let old: Vec<u16> = self.target.encode_utf16().chain(Some(0)).collect();
            if unsafe { DefineDosDeviceW(1 | 2 | 4 | 8, name.as_ptr(), old.as_ptr()) } == 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        let canonical = std::fs::canonicalize(target)?;
        let canonical = canonical.to_string_lossy();
        let raw = format!(
            r"\??\{}",
            canonical.strip_prefix(r"\\?\").unwrap_or(&canonical)
        );
        let encoded: Vec<u16> = raw.encode_utf16().chain(Some(0)).collect();
        if unsafe { DefineDosDeviceW(1 | 8, name.as_ptr(), encoded.as_ptr()) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        self.target = raw;
        Ok(())
    }
}
#[cfg(test)]
impl Drop for FixtureDriveAlias {
    fn drop(&mut self) {
        let name: Vec<u16> = self.name.encode_utf16().chain(Some(0)).collect();
        let target: Vec<u16> = self.target.encode_utf16().chain(Some(0)).collect();
        if !self.target.is_empty() {
            unsafe {
                DefineDosDeviceW(1 | 2 | 4 | 8, name.as_ptr(), target.as_ptr());
            }
        }
    }
}
