//! Gemeinsame Dateisystem-Typen, Fehlercodes & `FileSystem`-Interface (`#![no_std]`).

#[cfg(any(feature = "fat32", feature = "exfat"))]
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use ferrum_hal_storage::StorageError;

use crate::part::PartitionIo;

/// Unterstützte Dateisystemtypen in Milestone 9.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsKind {
    Fat32,
    ExFat,
}

impl FsKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fat32 => "FAT32",
            Self::ExFat => "exFAT",
        }
    }
}

/// Knotentyp eines Verzeichniseintrags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsNodeKind {
    File,
    Directory,
}

/// Dateisystem-Zeitstempel (lokale/UTC-Komponenten ohne Zeitzonen-Datenbank).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FsTimestamp {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Ein aufgelöster Verzeichniseintrag (`FAT32` oder `exFAT`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsDirEntry {
    pub name: String,
    pub kind: FsNodeKind,
    pub size: u64,
    pub modified: Option<FsTimestamp>,
    pub read_only_attr: bool,
    pub hidden_attr: bool,
}

/// Eckdaten eines gemounteten Volumes für `mount` / `df`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsVolumeStats {
    pub kind: FsKind,
    pub label: String,
    pub logical_block_size: u32,
    pub cluster_size_bytes: u32,
    pub total_clusters: u32,
    pub free_clusters: Option<u32>,
}

/// Einheitliche Fehlercodes der Dateisystemschicht.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsError {
    Io(StorageError),
    NotRecognized,
    UnsupportedFatVariant,
    CorruptBpbOrHeader,
    ChecksumMismatch,
    CorruptChain,
    NotFound,
    NotADirectory,
    IsADirectory,
    AlreadyExists,
    DirectoryNotEmpty,
    InvalidFileName,
    DiskFull,
    OutOfBounds,
    ReadOnlyMount,
    ReadOnlyFilesystem,
    WriteProtected,
}

impl FsError {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Io(e) => e.as_str(),
            Self::NotRecognized => "not recognized filesystem",
            Self::UnsupportedFatVariant => "unsupported FAT12/FAT16 variant",
            Self::CorruptBpbOrHeader => "corrupt BPB/boot header",
            Self::ChecksumMismatch => "checksum mismatch",
            Self::CorruptChain => "corrupt cluster chain",
            Self::NotFound => "not found",
            Self::NotADirectory => "not a directory",
            Self::IsADirectory => "is a directory",
            Self::AlreadyExists => "already exists",
            Self::DirectoryNotEmpty => "directory not empty",
            Self::InvalidFileName => "invalid filename",
            Self::DiskFull => "disk full",
            Self::OutOfBounds => "out of bounds",
            Self::ReadOnlyMount => "read-only mount",
            Self::ReadOnlyFilesystem => "read-only filesystem (FAT32)",
            Self::WriteProtected => "write-protected",
        }
    }
}

/// Einheitliche Schnittstelle für `FAT32` (Read-Only) und `exFAT` (Read/Write).
pub trait FileSystem {
    fn kind(&self) -> FsKind;
    fn stats(&mut self, io: &mut dyn PartitionIo) -> Result<FsVolumeStats, FsError>;
    fn stat_path(&mut self, path: &str, io: &mut dyn PartitionIo) -> Result<FsDirEntry, FsError>;
    fn read_dir(
        &mut self,
        path: &str,
        io: &mut dyn PartitionIo,
        out: &mut Vec<FsDirEntry>,
    ) -> Result<(), FsError>;
    fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        buf: &mut [u8],
        io: &mut dyn PartitionIo,
    ) -> Result<usize, FsError>;
    fn write_file(
        &mut self,
        path: &str,
        data: &[u8],
        io: &mut dyn PartitionIo,
    ) -> Result<(), FsError>;
    fn create_dir(&mut self, path: &str, io: &mut dyn PartitionIo) -> Result<(), FsError>;
    fn remove_file(&mut self, path: &str, io: &mut dyn PartitionIo) -> Result<(), FsError>;
    fn remove_dir(&mut self, path: &str, io: &mut dyn PartitionIo) -> Result<(), FsError>;
    fn sync(&mut self, io: &mut dyn PartitionIo) -> Result<(), FsError>;
}

/// Statisch typisierter Wrapper um die aktiven Volume-Implementierungen (kein `dyn`-Overhead).
pub enum MountedVolume {
    #[cfg(feature = "fat32")]
    Fat32(Box<crate::fat32::Fat32Volume>),
    #[cfg(feature = "exfat")]
    ExFat(Box<crate::exfat::ExFatVolume>),
}

impl MountedVolume {
    pub fn as_fs(&self) -> FsKind {
        match self {
            #[cfg(feature = "fat32")]
            Self::Fat32(_) => FsKind::Fat32,
            #[cfg(feature = "exfat")]
            Self::ExFat(_) => FsKind::ExFat,
            #[cfg(not(any(feature = "fat32", feature = "exfat")))]
            _ => unreachable!(),
        }
    }

    /// Aktualisiert das Read-Only-Flag für beschreibbare Dateisysteme (`exFAT`).
    /// `FAT32` bleibt strikt Read-Only (`Option A`).
    pub fn set_read_only(&mut self, read_only: bool) {
        match self {
            #[cfg(feature = "fat32")]
            Self::Fat32(_) => {
                let _ = read_only;
            }
            #[cfg(feature = "exfat")]
            Self::ExFat(v) => v.set_read_only(read_only),
            #[cfg(not(any(feature = "fat32", feature = "exfat")))]
            _ => {
                let _ = read_only;
            }
        }
    }

    pub fn stats(&mut self, io: &mut dyn PartitionIo) -> Result<FsVolumeStats, FsError> {
        match self {
            #[cfg(feature = "fat32")]
            Self::Fat32(v) => v.stats(io),
            #[cfg(feature = "exfat")]
            Self::ExFat(v) => v.stats(io),
            #[cfg(not(any(feature = "fat32", feature = "exfat")))]
            _ => {
                let _ = io;
                Err(FsError::NotRecognized)
            }
        }
    }

    pub fn stat_path(
        &mut self,
        path: &str,
        io: &mut dyn PartitionIo,
    ) -> Result<FsDirEntry, FsError> {
        match self {
            #[cfg(feature = "fat32")]
            Self::Fat32(v) => v.stat_path(path, io),
            #[cfg(feature = "exfat")]
            Self::ExFat(v) => v.stat_path(path, io),
            #[cfg(not(any(feature = "fat32", feature = "exfat")))]
            _ => {
                let _ = (path, io);
                Err(FsError::NotRecognized)
            }
        }
    }

    pub fn read_dir(
        &mut self,
        path: &str,
        io: &mut dyn PartitionIo,
        out: &mut Vec<FsDirEntry>,
    ) -> Result<(), FsError> {
        match self {
            #[cfg(feature = "fat32")]
            Self::Fat32(v) => v.read_dir(path, io, out),
            #[cfg(feature = "exfat")]
            Self::ExFat(v) => v.read_dir(path, io, out),
            #[cfg(not(any(feature = "fat32", feature = "exfat")))]
            _ => {
                let _ = (path, io, out);
                Err(FsError::NotRecognized)
            }
        }
    }

    pub fn read_file_range(
        &mut self,
        path: &str,
        offset: u64,
        buf: &mut [u8],
        io: &mut dyn PartitionIo,
    ) -> Result<usize, FsError> {
        match self {
            #[cfg(feature = "fat32")]
            Self::Fat32(v) => v.read_file_range(path, offset, buf, io),
            #[cfg(feature = "exfat")]
            Self::ExFat(v) => v.read_file_range(path, offset, buf, io),
            #[cfg(not(any(feature = "fat32", feature = "exfat")))]
            _ => {
                let _ = (path, offset, buf, io);
                Err(FsError::NotRecognized)
            }
        }
    }

    pub fn write_file(
        &mut self,
        path: &str,
        data: &[u8],
        io: &mut dyn PartitionIo,
    ) -> Result<(), FsError> {
        match self {
            #[cfg(feature = "fat32")]
            Self::Fat32(v) => v.write_file(path, data, io),
            #[cfg(feature = "exfat")]
            Self::ExFat(v) => v.write_file(path, data, io),
            #[cfg(not(any(feature = "fat32", feature = "exfat")))]
            _ => {
                let _ = (path, data, io);
                Err(FsError::NotRecognized)
            }
        }
    }

    pub fn create_dir(&mut self, path: &str, io: &mut dyn PartitionIo) -> Result<(), FsError> {
        match self {
            #[cfg(feature = "fat32")]
            Self::Fat32(v) => v.create_dir(path, io),
            #[cfg(feature = "exfat")]
            Self::ExFat(v) => v.create_dir(path, io),
            #[cfg(not(any(feature = "fat32", feature = "exfat")))]
            _ => {
                let _ = (path, io);
                Err(FsError::NotRecognized)
            }
        }
    }

    pub fn remove_file(&mut self, path: &str, io: &mut dyn PartitionIo) -> Result<(), FsError> {
        match self {
            #[cfg(feature = "fat32")]
            Self::Fat32(v) => v.remove_file(path, io),
            #[cfg(feature = "exfat")]
            Self::ExFat(v) => v.remove_file(path, io),
            #[cfg(not(any(feature = "fat32", feature = "exfat")))]
            _ => {
                let _ = (path, io);
                Err(FsError::NotRecognized)
            }
        }
    }

    pub fn remove_dir(&mut self, path: &str, io: &mut dyn PartitionIo) -> Result<(), FsError> {
        match self {
            #[cfg(feature = "fat32")]
            Self::Fat32(v) => v.remove_dir(path, io),
            #[cfg(feature = "exfat")]
            Self::ExFat(v) => v.remove_dir(path, io),
            #[cfg(not(any(feature = "fat32", feature = "exfat")))]
            _ => {
                let _ = (path, io);
                Err(FsError::NotRecognized)
            }
        }
    }

    pub fn sync(&mut self, io: &mut dyn PartitionIo) -> Result<(), FsError> {
        match self {
            #[cfg(feature = "fat32")]
            Self::Fat32(v) => v.sync(io),
            #[cfg(feature = "exfat")]
            Self::ExFat(v) => v.sync(io),
            #[cfg(not(any(feature = "fat32", feature = "exfat")))]
            _ => {
                let _ = io;
                Ok(())
            }
        }
    }
}

/// Erkennt das Dateisystem einer Partition (`exFAT` zuerst anhand `"EXFAT   "`, danach `FAT32`).
pub fn probe_and_mount(io: &mut dyn PartitionIo, force_ro: bool) -> Result<MountedVolume, FsError> {
    let _ = force_ro;
    let bs = io.logical_block_size() as usize;
    if bs != 512 && bs != 4096 {
        return Err(FsError::Io(StorageError::UnsupportedBlockSize));
    }
    let mut sector0 = alloc::vec![0u8; bs];
    io.read_blocks(0, &mut sector0)?;

    #[cfg(feature = "exfat")]
    if sector0.len() >= 11 && &sector0[3..11] == b"EXFAT   " {
        let vol = crate::exfat::ExFatVolume::mount(io, force_ro)?;
        return Ok(MountedVolume::ExFat(Box::new(vol)));
    }

    #[cfg(feature = "fat32")]
    {
        let vol = crate::fat32::Fat32Volume::mount(io)?;
        Ok(MountedVolume::Fat32(Box::new(vol)))
    }

    #[cfg(not(feature = "fat32"))]
    Err(FsError::NotRecognized)
}

/// Zerlegt einen relativen/absoluten Subpfad innerhalb eines Volumes in nicht-leere Segmente.
#[cfg(any(feature = "fat32", feature = "exfat"))]
pub(crate) fn split_components(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .collect()
}

/// Zerlegt einen Pfad in `(elternpfad, dateiname)` für `create_dir`/`write_file`/`remove_*`.
#[cfg(feature = "exfat")]
pub(crate) fn split_parent_and_name(path: &str) -> Result<(Vec<&str>, &str), FsError> {
    let comps = split_components(path);
    let Some((last, parent)) = comps.split_last() else {
        return Err(FsError::InvalidFileName);
    };
    if *last == ".." || last.is_empty() {
        return Err(FsError::InvalidFileName);
    }
    Ok((parent.to_vec(), *last))
}

/// Prüft, ob ein UTF-16LE-Name für exFAT gültig ist (keine `/`, `:`, NUL, `..`).
#[cfg(feature = "exfat")]
pub(crate) fn validate_entry_name(name: &str) -> Result<(), FsError> {
    if name.is_empty() || name == "." || name == ".." {
        return Err(FsError::InvalidFileName);
    }
    if name.chars().any(|c| c == '/' || c == '\0' || c == '\\') {
        return Err(FsError::InvalidFileName);
    }
    if name.encode_utf16().count() > 255 {
        return Err(FsError::InvalidFileName);
    }
    Ok(())
}
