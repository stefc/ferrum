//! Pfad-Kanonisierung, Mount-Prefix-Auflösung, Error-Mapping und Wire-Konvertierung für `vfs-server`.

use alloc::string::String;
use alloc::vec::Vec;

use ferrum_common::drv_ipc::{
    VFS_ERR_ALREADY_EXISTS, VFS_ERR_DIR_NOT_EMPTY, VFS_ERR_DISK_FULL, VFS_ERR_INVALID_NAME,
    VFS_ERR_IO, VFS_ERR_IS_A_DIR, VFS_ERR_NOT_A_DIR, VFS_ERR_NOT_FOUND, VFS_ERR_OTHER,
    VFS_ERR_READ_ONLY_FS, VFS_ERR_READ_ONLY_MOUNT, VFS_ERR_WRITE_PROTECTED,
};
use ferrum_common::uabi::copy_fixed_str;
use ferrum_common::uabi_wire::{VfsEntryWire, VFS_KIND_DIR, VFS_KIND_FILE};
use ferrum_hal_fs::{FsDirEntry, FsError, FsNodeKind};

pub fn resolve_canonical_path(input: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in input.trim().split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            let _ = parts.pop();
        } else {
            parts.push(seg);
        }
    }
    if parts.is_empty() {
        return String::from("/");
    }
    let mut out = String::new();
    for seg in parts {
        out.push('/');
        out.push_str(seg);
    }
    out
}

pub fn strip_mount_prefix<'a>(path: &'a str, mountpoint: &str) -> Option<&'a str> {
    if mountpoint == "/" {
        return Some(path);
    }
    if path == mountpoint {
        return Some("/");
    }
    let rest = path.strip_prefix(mountpoint)?;
    if rest.starts_with('/') {
        Some(rest)
    } else {
        None
    }
}

pub fn immediate_virtual_child<'a>(dir: &str, mountpoint: &'a str) -> Option<&'a str> {
    let rest = if dir == "/" {
        mountpoint.strip_prefix('/')?
    } else {
        let after = mountpoint.strip_prefix(dir)?;
        after.strip_prefix('/')?
    };
    let child = rest.split('/').next()?;
    if child.is_empty() {
        None
    } else {
        Some(child)
    }
}

pub fn map_fs_error(e: FsError) -> u64 {
    match e {
        FsError::NotFound => VFS_ERR_NOT_FOUND,
        FsError::NotADirectory => VFS_ERR_NOT_A_DIR,
        FsError::IsADirectory => VFS_ERR_IS_A_DIR,
        FsError::ReadOnlyMount => VFS_ERR_READ_ONLY_MOUNT,
        FsError::ReadOnlyFilesystem => VFS_ERR_READ_ONLY_FS,
        FsError::WriteProtected => VFS_ERR_WRITE_PROTECTED,
        FsError::AlreadyExists => VFS_ERR_ALREADY_EXISTS,
        FsError::DirectoryNotEmpty => VFS_ERR_DIR_NOT_EMPTY,
        FsError::InvalidFileName | FsError::OutOfBounds => VFS_ERR_INVALID_NAME,
        FsError::DiskFull => VFS_ERR_DISK_FULL,
        FsError::Io(_) => VFS_ERR_IO,
        _ => VFS_ERR_OTHER,
    }
}

pub fn dir_entry_to_wire(e: &FsDirEntry) -> VfsEntryWire {
    let (has_time, year, month, day, hour, minute) = match e.modified {
        Some(ts) => (1u8, ts.year, ts.month, ts.day, ts.hour, ts.minute),
        None => (0u8, 0, 0, 0, 0, 0),
    };
    VfsEntryWire {
        size: e.size,
        kind: if e.kind == FsNodeKind::Directory {
            VFS_KIND_DIR
        } else {
            VFS_KIND_FILE
        },
        read_only: u8::from(e.read_only_attr),
        hidden: u8::from(e.hidden_attr),
        has_time,
        year,
        month,
        day,
        hour,
        minute,
        name: copy_fixed_str::<64>(&e.name),
    }
}
