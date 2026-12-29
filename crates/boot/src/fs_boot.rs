//! Preloading signierter Ring-3-Treiber-ELFs (`\EFI\FERRUM\DRV\*.elf`) vor `ExitBootServices()`.
//!
//! Lädt alle vorhandenen `*.elf`-Dateien rein über `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL`
//! (`0 B` USB-/Storage-/FS-Treibercode im Bootloader!) in einen zusammenhängenden
//! `EfiLoaderData`-Block unterhalb von `4 GiB` (`BootInfo` ABI v8).

use core::ffi::c_void;

use ferrum_common::boot_mod::{
    BootModuleDesc, BootModuleTableHeader, BOOT_MODULE_MAGIC, BOOT_MODULE_VERSION,
    BOOT_MOD_FLAG_DRIVER, MAX_BOOT_MODULES,
};

use crate::uefi::{
    allocate_pages_below_4g, free_pages_any, BootServices, FileInfoHeader, FileProtocol, Handle,
    LoadedImageProtocol, SimpleFileSystemProtocol, EFI_FILE_MODE_READ, EFI_SUCCESS,
    LOADED_IMAGE_PROTOCOL_GUID, SIMPLE_FILE_SYSTEM_PROTOCOL_GUID,
};

/// UTF-16LE-Pfad `\EFI\FERRUM\DRV\0`.
const DRV_DIR_UTF16: [u16; 16] = [
    b'\\' as u16,
    b'E' as u16,
    b'F' as u16,
    b'I' as u16,
    b'\\' as u16,
    b'F' as u16,
    b'E' as u16,
    b'R' as u16,
    b'R' as u16,
    b'U' as u16,
    b'M' as u16,
    b'\\' as u16,
    b'D' as u16,
    b'R' as u16,
    b'V' as u16,
    0,
];

/// Attribut-Bit `EFI_FILE_DIRECTORY`.
const EFI_FILE_DIRECTORY: u64 = 0x10;

/// Maximal akzeptierte Größe eines einzelnen Treiber-ELFs (`4 MiB`).
const MAX_SINGLE_DRV_ELF_BYTES: usize = 4 * 1024 * 1024;

/// Ergebnis von [`preload_driver_modules`].
#[derive(Clone, Copy, Debug, Default)]
pub struct PreloadedBootModules {
    /// Physische Basisadresse der zusammenhängenden Region (`0` = keine Treiber-ELFs vorhanden).
    pub addr: u64,
    /// Gesamtgröße der zusammenhängenden Region in Bytes (`0` = keine Treiber-ELFs vorhanden).
    pub total_bytes: u64,
    /// Anzahl geladener Treiber-Module.
    pub count: usize,
}

/// Prüft, ob ein UTF-16LE-Dateiname (nullterminiert) ASCII-kompatibel ist und auf `.elf` endet.
fn extract_ascii_elf_name(utf16_name: &[u16], out: &mut [u8; 24]) -> Option<usize> {
    let mut len = 0usize;
    for &ch in utf16_name {
        if ch == 0 {
            break;
        }
        if ch > 0x7F || len >= out.len() - 1 {
            return None;
        }
        out[len] = ch as u8;
        len += 1;
    }
    if len < 5 {
        return None;
    }
    let ext = &out[len - 4..len];
    if ext[0] == b'.'
        && (ext[1] == b'e' || ext[1] == b'E')
        && (ext[2] == b'l' || ext[2] == b'L')
        && (ext[3] == b'f' || ext[3] == b'F')
    {
        out[len] = 0;
        Some(len)
    } else {
        None
    }
}

/// Temporärer Eintrag während des ersten Verzeichnis-Scans.
#[derive(Clone, Copy)]
struct PendingModEntry {
    name_ascii: [u8; 24],
    name_utf16: [u16; 24],
    size: u32,
}

impl PendingModEntry {
    const fn empty() -> Self {
        Self {
            name_ascii: [0; 24],
            name_utf16: [0; 24],
            size: 0,
        }
    }
}

/// Lädt alle `*.elf`-Dateien aus `\EFI\FERRUM\DRV\` vor `ExitBootServices()` in einen
/// zusammenhängenden `EfiLoaderData`-Block `< 4 GiB`.
///
/// Fehlt das Verzeichnis oder ist es leer, wird sauber `PreloadedBootModules::default()`
/// (`addr = 0, total_bytes = 0, count = 0`) zurückgegeben.
///
/// # Safety
/// `image_handle` und `boot_services` müssen gültige UEFI-Handles vor `ExitBootServices()` sein.
pub unsafe fn preload_driver_modules<F: FnMut()>(
    image_handle: Handle,
    boot_services: *mut BootServices,
    mut on_pump: F,
) -> PreloadedBootModules {
    let Some(bs) = (unsafe { boot_services.as_ref() }) else {
        return PreloadedBootModules::default();
    };

    let mut li_ptr: *mut c_void = core::ptr::null_mut();
    if (bs.handle_protocol)(image_handle, &LOADED_IMAGE_PROTOCOL_GUID, &mut li_ptr) != EFI_SUCCESS
        || li_ptr.is_null()
    {
        return PreloadedBootModules::default();
    }
    let li = unsafe { &*(li_ptr as *const LoadedImageProtocol) };
    if li.device_handle.is_null() {
        return PreloadedBootModules::default();
    }

    let mut fs_ptr: *mut c_void = core::ptr::null_mut();
    if (bs.handle_protocol)(
        li.device_handle,
        &SIMPLE_FILE_SYSTEM_PROTOCOL_GUID,
        &mut fs_ptr,
    ) != EFI_SUCCESS
        || fs_ptr.is_null()
    {
        return PreloadedBootModules::default();
    }
    let fs = unsafe { &mut *(fs_ptr as *mut SimpleFileSystemProtocol) };

    let mut root: *mut FileProtocol = core::ptr::null_mut();
    if (fs.open_volume)(fs, &mut root) != EFI_SUCCESS || root.is_null() {
        return PreloadedBootModules::default();
    }
    let root_ref = unsafe { &mut *root };

    let mut dir: *mut FileProtocol = core::ptr::null_mut();
    if (root_ref.open)(
        root_ref,
        &mut dir,
        DRV_DIR_UTF16.as_ptr(),
        EFI_FILE_MODE_READ,
        0,
    ) != EFI_SUCCESS
        || dir.is_null()
    {
        let _ = (root_ref.close)(root_ref);
        return PreloadedBootModules::default();
    }
    let dir_ref = unsafe { &mut *dir };

    // Pass 1: Alle `*.elf`-Einträge im Verzeichnis einsammeln und Gesamtgröße berechnen.
    let mut entries = [PendingModEntry::empty(); MAX_BOOT_MODULES];
    let mut count = 0usize;
    let mut info_buf = [0u8; 512];

    while count < MAX_BOOT_MODULES {
        on_pump();
        let mut req = info_buf.len();
        let st = (dir_ref.read)(dir_ref, &mut req, info_buf.as_mut_ptr() as *mut c_void);
        if st != EFI_SUCCESS || req == 0 {
            break;
        }
        if req < core::mem::size_of::<FileInfoHeader>() + 2 {
            continue;
        }
        let info = unsafe { &*(info_buf.as_ptr() as *const FileInfoHeader) };
        if (info.attribute & EFI_FILE_DIRECTORY) != 0 {
            continue;
        }
        let fsize = info.file_size as usize;
        if !(64..=MAX_SINGLE_DRV_ELF_BYTES).contains(&fsize) {
            continue;
        }
        let name_bytes = &info_buf[core::mem::size_of::<FileInfoHeader>()..req];
        let mut name_u16 = [0u16; 24];
        let mut u16_len = 0usize;
        for &chunk in name_bytes.as_chunks::<2>().0 {
            let ch = u16::from_le_bytes([chunk[0], chunk[1]]);
            if u16_len < name_u16.len() {
                name_u16[u16_len] = ch;
                u16_len += 1;
            }
            if ch == 0 {
                break;
            }
        }
        let mut ascii = [0u8; 24];
        if extract_ascii_elf_name(&name_u16[..u16_len], &mut ascii).is_none() {
            continue;
        }
        entries[count] = PendingModEntry {
            name_ascii: ascii,
            name_utf16: name_u16,
            size: fsize as u32,
        };
        count += 1;
    }

    if count == 0 {
        let _ = (dir_ref.close)(dir_ref);
        let _ = (root_ref.close)(root_ref);
        return PreloadedBootModules::default();
    }

    // Stabil alphabetisch nach ASCII-Namen sortieren (kleines Array <= 16: Insertion-Sort).
    for i in 1..count {
        let key = entries[i];
        let mut j = i;
        while j > 0 && entries[j - 1].name_ascii > key.name_ascii {
            entries[j] = entries[j - 1];
            j -= 1;
        }
        entries[j] = key;
    }

    // Gesamtgröße: 1 Seite (4096 B) für Header + Descriptors + 4-KiB-aligned Modul-Daten.
    let mut total_bytes = 4096usize;
    for e in &entries[..count] {
        let aligned = (e.size as usize).next_multiple_of(4096);
        let Some(next) = total_bytes.checked_add(aligned) else {
            let _ = (dir_ref.close)(dir_ref);
            let _ = (root_ref.close)(root_ref);
            return PreloadedBootModules::default();
        };
        total_bytes = next;
    }

    let total_pages = total_bytes.div_ceil(4096);
    let Some(base_phys) = (unsafe { allocate_pages_below_4g(boot_services, total_pages) }) else {
        let _ = (dir_ref.close)(dir_ref);
        let _ = (root_ref.close)(root_ref);
        return PreloadedBootModules::default();
    };
    unsafe {
        core::ptr::write_bytes(base_phys as usize as *mut u8, 0, total_pages * 4096);
    }

    // Pass 2: Jede Datei aus `\EFI\FERRUM\DRV\` einlesen und Deskriptor schreiben.
    let hdr_ptr = base_phys as usize as *mut BootModuleTableHeader;
    let desc_base =
        (base_phys as usize + core::mem::size_of::<BootModuleTableHeader>()) as *mut BootModuleDesc;
    let mut data_off = 4096usize;
    let mut loaded_count = 0usize;

    for e in &entries[..count] {
        on_pump();
        let mut file: *mut FileProtocol = core::ptr::null_mut();
        if (dir_ref.open)(
            dir_ref,
            &mut file,
            e.name_utf16.as_ptr(),
            EFI_FILE_MODE_READ,
            0,
        ) != EFI_SUCCESS
            || file.is_null()
        {
            continue;
        }
        let file_ref = unsafe { &mut *file };
        let target_len = e.size as usize;
        let dst_phys = base_phys + data_off as u64;
        let mut total_read = 0usize;
        let mut ok = true;
        while total_read < target_len {
            on_pump();
            let mut req = (target_len - total_read).min(256 * 1024);
            let dst = (dst_phys as usize + total_read) as *mut c_void;
            if (file_ref.read)(file_ref, &mut req, dst) != EFI_SUCCESS || req == 0 {
                ok = false;
                break;
            }
            total_read += req;
        }
        let _ = (file_ref.close)(file_ref);

        if ok && total_read == target_len {
            let desc = BootModuleDesc {
                name: e.name_ascii,
                data_phys: dst_phys,
                data_len: e.size,
                flags: BOOT_MOD_FLAG_DRIVER,
            };
            unsafe {
                desc_base.add(loaded_count).write(desc);
            }
            loaded_count += 1;
            data_off += target_len.next_multiple_of(4096);
        }
    }

    let _ = (dir_ref.close)(dir_ref);
    let _ = (root_ref.close)(root_ref);

    if loaded_count == 0 {
        unsafe { free_pages_any(boot_services, base_phys, total_pages) };
        return PreloadedBootModules::default();
    }

    let final_bytes = (total_pages * 4096) as u64;
    unsafe {
        hdr_ptr.write(BootModuleTableHeader {
            magic: BOOT_MODULE_MAGIC,
            version: BOOT_MODULE_VERSION,
            count: loaded_count as u16,
            total_bytes: final_bytes,
        });
    }

    PreloadedBootModules {
        addr: base_phys,
        total_bytes: final_bytes,
        count: loaded_count,
    }
}
