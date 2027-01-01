//! Preloading signierter Ring-3-Treiber-ELFs (`\EFI\FERRUM\DRV\*.elf`) und `FGF v1.0`-Fonts
//! (`\EFI\FERRUM\FONTS\*.fgf`) vor `ExitBootServices()`.
//!
//! Lädt alle vorhandenen `*.elf`- und `*.fgf`-Dateien rein über `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL`
//! (`0 B` USB-/Storage-/FS-Treibercode im Bootloader!) in einen zusammenhängenden
//! `EfiLoaderData`-Block unterhalb von `4 GiB` (`BootInfo` ABI v8).

use core::ffi::c_void;

use ferrum_common::boot_mod::{
    BootModuleDesc, BootModuleTableHeader, BOOT_MODULE_MAGIC, BOOT_MODULE_VERSION,
    BOOT_MOD_FLAG_DRIVER, BOOT_MOD_FLAG_FONT, MAX_BOOT_MODULES,
};

use crate::uefi::{
    allocate_pages_below_4g, free_pages_any, query_boot_partition_hint, BootServices,
    FileInfoHeader, FileProtocol, Handle, LoadedImageProtocol, SimpleFileSystemProtocol,
    EFI_FILE_MODE_READ, EFI_SUCCESS, LOADED_IMAGE_PROTOCOL_GUID, SIMPLE_FILE_SYSTEM_PROTOCOL_GUID,
};

/// UTF-16LE-Pfad `\EFI\FerrumOS\DRV\0` (primärer SSD-Installationspfad, `[UX-14]`).
const DRV_DIR_SSD_UTF16: [u16; 18] = [
    b'\\' as u16,
    b'E' as u16,
    b'F' as u16,
    b'I' as u16,
    b'\\' as u16,
    b'F' as u16,
    b'e' as u16,
    b'r' as u16,
    b'r' as u16,
    b'u' as u16,
    b'm' as u16,
    b'O' as u16,
    b'S' as u16,
    b'\\' as u16,
    b'D' as u16,
    b'R' as u16,
    b'V' as u16,
    0,
];

/// UTF-16LE-Pfad `\EFI\FerrumOS\FONTS\0` (primärer SSD-Installationspfad, `[UX-14]`).
const FONTS_DIR_SSD_UTF16: [u16; 20] = [
    b'\\' as u16,
    b'E' as u16,
    b'F' as u16,
    b'I' as u16,
    b'\\' as u16,
    b'F' as u16,
    b'e' as u16,
    b'r' as u16,
    b'r' as u16,
    b'u' as u16,
    b'm' as u16,
    b'O' as u16,
    b'S' as u16,
    b'\\' as u16,
    b'F' as u16,
    b'O' as u16,
    b'N' as u16,
    b'T' as u16,
    b'S' as u16,
    0,
];

/// UTF-16LE-Pfad `\EFI\FERRUM\DRV\0` (USB-Fallback).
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

/// UTF-16LE-Pfad `\EFI\FERRUM\FONTS\0`.
const FONTS_DIR_UTF16: [u16; 18] = [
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
    b'F' as u16,
    b'O' as u16,
    b'N' as u16,
    b'T' as u16,
    b'S' as u16,
    0,
];

/// Attribut-Bit `EFI_FILE_DIRECTORY`.
const EFI_FILE_DIRECTORY: u64 = 0x10;

/// Maximal akzeptierte Größe eines einzelnen Treiber-ELFs (`4 MiB`).
const MAX_SINGLE_DRV_ELF_BYTES: usize = 4 * 1024 * 1024;

/// Ergebnis von [`preload_driver_modules`].
#[derive(Clone, Copy, Debug, Default)]
pub struct PreloadedBootModules {
    /// Physische Basisadresse der zusammenhängenden Region (`0` = weder Module noch Boot-Hint vorhanden).
    pub addr: u64,
    /// Gesamtgröße der zusammenhängenden Region in Bytes (`0` = keine).
    pub total_bytes: u64,
    /// Anzahl geladener Treiber- und Font-Module.
    pub count: usize,
    /// Ermittelte GPT-`UniquePartitionGUID` der gebooteten ESP (`[0; 16]` = unbekannt).
    pub boot_part_guid: [u8; 16],
    /// Ermittelte GPT-Start-LBA der gebooteten ESP (`0` = unbekannt).
    pub boot_part_start_lba: u64,
}

/// Legt bei leerer Modul-Liste dennoch eine 1-Seiten-[`BootModuleTableHeader`]-Struktur an,
/// sofern `boot_part_guid` oder `boot_part_start_lba` über UEFI ermittelt werden konnten.
unsafe fn write_header_only_boot_table(
    boot_services: *mut BootServices,
    boot_part_guid: [u8; 16],
    boot_part_start_lba: u64,
) -> PreloadedBootModules {
    if boot_part_guid == [0u8; 16] && boot_part_start_lba == 0 {
        return PreloadedBootModules::default();
    }
    let Some(base_phys) = (unsafe { allocate_pages_below_4g(boot_services, 1) }) else {
        return PreloadedBootModules {
            addr: 0,
            total_bytes: 0,
            count: 0,
            boot_part_guid,
            boot_part_start_lba,
        };
    };
    unsafe {
        core::ptr::write_bytes(base_phys as usize as *mut u8, 0, 4096);
        let hdr_ptr = base_phys as usize as *mut BootModuleTableHeader;
        hdr_ptr.write(BootModuleTableHeader {
            magic: BOOT_MODULE_MAGIC,
            version: BOOT_MODULE_VERSION,
            count: 0,
            total_bytes: 4096,
            boot_part_guid,
            boot_part_start_lba,
        });
    }
    PreloadedBootModules {
        addr: base_phys,
        total_bytes: 4096,
        count: 0,
        boot_part_guid,
        boot_part_start_lba,
    }
}

/// Prüft, ob ein UTF-16LE-Dateiname (nullterminiert) ASCII-kompatibel ist und auf die
/// gewünschte 4-Byte-Endung (z. B. `b".elf"` oder `b".fgf"`) endet.
fn extract_ascii_ext_name(
    utf16_name: &[u16],
    ext_lower: &[u8; 4],
    out: &mut [u8; 24],
) -> Option<usize> {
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
    if ext[0] == ext_lower[0]
        && ext[1].to_ascii_lowercase() == ext_lower[1]
        && ext[2].to_ascii_lowercase() == ext_lower[2]
        && ext[3].to_ascii_lowercase() == ext_lower[3]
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
    flags: u32,
}

impl PendingModEntry {
    const fn empty() -> Self {
        Self {
            name_ascii: [0; 24],
            name_utf16: [0; 24],
            size: 0,
            flags: 0,
        }
    }
}

/// Sammelt alle Dateien mit Endung `ext_lower` aus einem offenen UEFI-Verzeichnis ein.
unsafe fn scan_dir_entries<F: FnMut()>(
    dir_ref: &mut FileProtocol,
    ext_lower: &[u8; 4],
    flags: u32,
    entries: &mut [PendingModEntry; MAX_BOOT_MODULES],
    count: &mut usize,
    on_pump: &mut F,
) {
    let mut info_buf = [0u8; 512];
    while *count < MAX_BOOT_MODULES {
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
        if extract_ascii_ext_name(&name_u16[..u16_len], ext_lower, &mut ascii).is_none() {
            continue;
        }
        entries[*count] = PendingModEntry {
            name_ascii: ascii,
            name_utf16: name_u16,
            size: fsize as u32,
            flags,
        };
        *count += 1;
    }
}

/// Lädt alle `*.elf`-Dateien aus `\EFI\FERRUM\DRV\` sowie alle `*.fgf`-Dateien aus
/// `\EFI\FERRUM\FONTS\` vor `ExitBootServices()` in einen zusammenhängenden
/// `EfiLoaderData`-Block `< 4 GiB`.
///
/// Fehlen beide Verzeichnisse oder sind sie leer, wird sauber `PreloadedBootModules::default()`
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
    let (boot_part_guid, boot_part_start_lba) =
        unsafe { query_boot_partition_hint(image_handle, boot_services) };
    let has_boot_hint = boot_part_guid != [0u8; 16] || boot_part_start_lba != 0;

    let mut li_ptr: *mut c_void = core::ptr::null_mut();
    if (bs.handle_protocol)(image_handle, &LOADED_IMAGE_PROTOCOL_GUID, &mut li_ptr) != EFI_SUCCESS
        || li_ptr.is_null()
    {
        return unsafe {
            write_header_only_boot_table(boot_services, boot_part_guid, boot_part_start_lba)
        };
    }
    let li = unsafe { &*(li_ptr as *const LoadedImageProtocol) };
    if li.device_handle.is_null() {
        return unsafe {
            write_header_only_boot_table(boot_services, boot_part_guid, boot_part_start_lba)
        };
    }

    let mut fs_ptr: *mut c_void = core::ptr::null_mut();
    if (bs.handle_protocol)(
        li.device_handle,
        &SIMPLE_FILE_SYSTEM_PROTOCOL_GUID,
        &mut fs_ptr,
    ) != EFI_SUCCESS
        || fs_ptr.is_null()
    {
        return unsafe {
            write_header_only_boot_table(boot_services, boot_part_guid, boot_part_start_lba)
        };
    }
    let fs = unsafe { &mut *(fs_ptr as *mut SimpleFileSystemProtocol) };

    let mut root: *mut FileProtocol = core::ptr::null_mut();
    if (fs.open_volume)(fs, &mut root) != EFI_SUCCESS || root.is_null() {
        return unsafe {
            write_header_only_boot_table(boot_services, boot_part_guid, boot_part_start_lba)
        };
    }
    let root_ref = unsafe { &mut *root };

    let mut drv_dir: *mut FileProtocol = core::ptr::null_mut();
    if (root_ref.open)(
        root_ref,
        &mut drv_dir,
        DRV_DIR_SSD_UTF16.as_ptr(),
        EFI_FILE_MODE_READ,
        0,
    ) != EFI_SUCCESS
    {
        drv_dir = core::ptr::null_mut();
        if (root_ref.open)(
            root_ref,
            &mut drv_dir,
            DRV_DIR_UTF16.as_ptr(),
            EFI_FILE_MODE_READ,
            0,
        ) != EFI_SUCCESS
        {
            drv_dir = core::ptr::null_mut();
        }
    }

    let mut fonts_dir: *mut FileProtocol = core::ptr::null_mut();
    if (root_ref.open)(
        root_ref,
        &mut fonts_dir,
        FONTS_DIR_SSD_UTF16.as_ptr(),
        EFI_FILE_MODE_READ,
        0,
    ) != EFI_SUCCESS
    {
        fonts_dir = core::ptr::null_mut();
        if (root_ref.open)(
            root_ref,
            &mut fonts_dir,
            FONTS_DIR_UTF16.as_ptr(),
            EFI_FILE_MODE_READ,
            0,
        ) != EFI_SUCCESS
        {
            fonts_dir = core::ptr::null_mut();
        }
    }

    let mut entries = [PendingModEntry::empty(); MAX_BOOT_MODULES];
    let mut count = 0usize;

    // Pass 1: Treiber-ELFs (`\EFI\FERRUM\DRV\*.elf`) und FGF-Fonts (`\EFI\FERRUM\FONTS\*.fgf`) einsammeln.
    if !drv_dir.is_null() {
        let dir_ref = unsafe { &mut *drv_dir };
        unsafe {
            scan_dir_entries(
                dir_ref,
                b".elf",
                BOOT_MOD_FLAG_DRIVER,
                &mut entries,
                &mut count,
                &mut on_pump,
            );
        }
    }
    if !fonts_dir.is_null() {
        let dir_ref = unsafe { &mut *fonts_dir };
        unsafe {
            scan_dir_entries(
                dir_ref,
                b".fgf",
                BOOT_MOD_FLAG_FONT,
                &mut entries,
                &mut count,
                &mut on_pump,
            );
        }
    }

    let close_dirs = |drv: *mut FileProtocol, fnt: *mut FileProtocol, rt: &mut FileProtocol| {
        if !drv.is_null() {
            let _ = (unsafe { &mut *drv }.close)(drv);
        }
        if !fnt.is_null() {
            let _ = (unsafe { &mut *fnt }.close)(fnt);
        }
        let _ = (rt.close)(rt);
    };

    if count == 0 {
        close_dirs(drv_dir, fonts_dir, root_ref);
        return unsafe {
            write_header_only_boot_table(boot_services, boot_part_guid, boot_part_start_lba)
        };
    }

    // Stabil sortieren nach (flags, ASCII-Name).
    for i in 1..count {
        let key = entries[i];
        let mut j = i;
        while j > 0
            && (entries[j - 1].flags > key.flags
                || (entries[j - 1].flags == key.flags
                    && entries[j - 1].name_ascii > key.name_ascii))
        {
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
            close_dirs(drv_dir, fonts_dir, root_ref);
            return unsafe {
                write_header_only_boot_table(boot_services, boot_part_guid, boot_part_start_lba)
            };
        };
        total_bytes = next;
    }

    let total_pages = total_bytes.div_ceil(4096);
    let Some(base_phys) = (unsafe { allocate_pages_below_4g(boot_services, total_pages) }) else {
        close_dirs(drv_dir, fonts_dir, root_ref);
        return unsafe {
            write_header_only_boot_table(boot_services, boot_part_guid, boot_part_start_lba)
        };
    };
    unsafe {
        core::ptr::write_bytes(base_phys as usize as *mut u8, 0, total_pages * 4096);
    }

    // Pass 2: Jede Datei aus dem passenden Verzeichnis einlesen und Deskriptor schreiben.
    let hdr_ptr = base_phys as usize as *mut BootModuleTableHeader;
    let desc_base =
        (base_phys as usize + core::mem::size_of::<BootModuleTableHeader>()) as *mut BootModuleDesc;
    let mut data_off = 4096usize;
    let mut loaded_count = 0usize;

    for e in &entries[..count] {
        on_pump();
        let src_dir = if (e.flags & BOOT_MOD_FLAG_FONT) != 0 {
            fonts_dir
        } else {
            drv_dir
        };
        if src_dir.is_null() {
            continue;
        }
        let dir_ref = unsafe { &mut *src_dir };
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
                flags: e.flags,
            };
            unsafe {
                desc_base.add(loaded_count).write(desc);
            }
            loaded_count += 1;
            data_off += target_len.next_multiple_of(4096);
        }
    }

    close_dirs(drv_dir, fonts_dir, root_ref);

    if loaded_count == 0 && !has_boot_hint {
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
            boot_part_guid,
            boot_part_start_lba,
        });
    }

    PreloadedBootModules {
        addr: base_phys,
        total_bytes: final_bytes,
        count: loaded_count,
        boot_part_guid,
        boot_part_start_lba,
    }
}

/// UTF-16LE-Pfad `\EFI\FerrumOS\FONTS\boot.fgf\0` (primärer SSD-Installationspfad, `[UX-14]`).
const BOOT_FGF_PATH_SSD_UTF16: [u16; 29] = [
    b'\\' as u16,
    b'E' as u16,
    b'F' as u16,
    b'I' as u16,
    b'\\' as u16,
    b'F' as u16,
    b'e' as u16,
    b'r' as u16,
    b'r' as u16,
    b'u' as u16,
    b'm' as u16,
    b'O' as u16,
    b'S' as u16,
    b'\\' as u16,
    b'F' as u16,
    b'O' as u16,
    b'N' as u16,
    b'T' as u16,
    b'S' as u16,
    b'\\' as u16,
    b'b' as u16,
    b'o' as u16,
    b'o' as u16,
    b't' as u16,
    b'.' as u16,
    b'f' as u16,
    b'g' as u16,
    b'f' as u16,
    0,
];

/// UTF-16LE-Pfad `\EFI\FERRUM\FONTS\boot.fgf\0` (USB-Fallback).
const BOOT_FGF_PATH_UTF16: [u16; 27] = [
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
    b'F' as u16,
    b'O' as u16,
    b'N' as u16,
    b'T' as u16,
    b'S' as u16,
    b'\\' as u16,
    b'b' as u16,
    b'o' as u16,
    b'o' as u16,
    b't' as u16,
    b'.' as u16,
    b'f' as u16,
    b'g' as u16,
    b'f' as u16,
    0,
];

/// Maximal akzeptierte Größe von `boot.fgf` (`128 KiB`).
const MAX_BOOT_FGF_BYTES: usize = 128 * 1024;

/// Lädt `\EFI\FERRUM\FONTS\boot.fgf` vor dem ersten GOP-Splash-Frame in `EfiLoaderData < 4 GiB`,
/// damit `BootScreenRenderer` den Bootscreen live aus `boot.fgf` (`Tier 1 Small`) rendern kann.
///
/// # Safety
/// `image_handle` und `boot_services` müssen gültige UEFI-Handles vor `ExitBootServices()` sein.
pub unsafe fn load_boot_fgf_bytes(
    image_handle: Handle,
    boot_services: *mut BootServices,
) -> Option<&'static [u8]> {
    let bs = unsafe { boot_services.as_ref() }?;
    let mut li_ptr: *mut c_void = core::ptr::null_mut();
    if (bs.handle_protocol)(image_handle, &LOADED_IMAGE_PROTOCOL_GUID, &mut li_ptr) != EFI_SUCCESS
        || li_ptr.is_null()
    {
        return None;
    }
    let li = unsafe { &*(li_ptr as *const LoadedImageProtocol) };
    if li.device_handle.is_null() {
        return None;
    }
    let mut fs_ptr: *mut c_void = core::ptr::null_mut();
    if (bs.handle_protocol)(
        li.device_handle,
        &SIMPLE_FILE_SYSTEM_PROTOCOL_GUID,
        &mut fs_ptr,
    ) != EFI_SUCCESS
        || fs_ptr.is_null()
    {
        return None;
    }
    let fs = unsafe { &mut *(fs_ptr as *mut SimpleFileSystemProtocol) };
    let mut root: *mut FileProtocol = core::ptr::null_mut();
    if (fs.open_volume)(fs, &mut root) != EFI_SUCCESS || root.is_null() {
        return None;
    }
    let root_ref = unsafe { &mut *root };
    let mut file: *mut FileProtocol = core::ptr::null_mut();
    if (root_ref.open)(
        root_ref,
        &mut file,
        BOOT_FGF_PATH_SSD_UTF16.as_ptr(),
        EFI_FILE_MODE_READ,
        0,
    ) != EFI_SUCCESS
        || file.is_null()
    {
        file = core::ptr::null_mut();
        if (root_ref.open)(
            root_ref,
            &mut file,
            BOOT_FGF_PATH_UTF16.as_ptr(),
            EFI_FILE_MODE_READ,
            0,
        ) != EFI_SUCCESS
            || file.is_null()
        {
            let _ = (root_ref.close)(root_ref);
            return None;
        }
    }
    let file_ref = unsafe { &mut *file };

    let pages = MAX_BOOT_FGF_BYTES.div_ceil(4096);
    let Some(phys) = (unsafe { allocate_pages_below_4g(boot_services, pages) }) else {
        let _ = (file_ref.close)(file_ref);
        let _ = (root_ref.close)(root_ref);
        return None;
    };

    let mut total_read = 0usize;
    while total_read < MAX_BOOT_FGF_BYTES {
        let mut req = MAX_BOOT_FGF_BYTES - total_read;
        let dst = (phys as usize + total_read) as *mut c_void;
        if (file_ref.read)(file_ref, &mut req, dst) != EFI_SUCCESS {
            total_read = 0;
            break;
        }
        if req == 0 {
            break;
        }
        total_read += req;
    }
    let _ = (file_ref.close)(file_ref);
    let _ = (root_ref.close)(root_ref);

    if total_read < 68 {
        unsafe { free_pages_any(boot_services, phys, pages) };
        return None;
    }
    Some(unsafe { core::slice::from_raw_parts(phys as usize as *const u8, total_read) })
}
