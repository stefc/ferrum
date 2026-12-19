//! Minimale, abhängigkeitsfreie UEFI-2.x-Bindings (x86_64) für Milestone M1.
//!
//! Umfasst ausschließlich `EFI_TABLE_HEADER`, `EFI_SYSTEM_TABLE` und
//! `EFI_SIMPLE_TEXT_OUTPUT_PROTOCOL` für die Konsolenausgabe vor
//! `ExitBootServices`. Ab Sprint 2/3 (GOP, Memory Map) kann bei Bedarf auf die
//! `uefi`-Crate umgestellt werden.

use core::ffi::c_void;
use core::fmt;
use core::mem::offset_of;

/// Opaque UEFI-Handle.
pub type Handle = *mut c_void;

/// UEFI-Statuscode (`0` = `EFI_SUCCESS`).
pub type Status = usize;

/// Rückgabewert für erfolgreiche UEFI-Aufrufe.
pub const EFI_SUCCESS: Status = 0;

/// Fehlerbit für UEFI-Statuscodes (höchstes Bit der Plattform-Wortbreite).
const EFI_ERROR_BIT: usize = 1usize << (usize::BITS - 1);

/// UEFI-Statuscode `EFI_BUFFER_TOO_SMALL`.
pub const EFI_BUFFER_TOO_SMALL: Status = EFI_ERROR_BIT | 5;

/// UEFI-Speichertyp `EfiLoaderData` (für temporäre Bootloader-Puffer).
pub const EFI_LOADER_DATA: u32 = 2;

/// UEFI-Allokationstyp `AllocateMaxAddress` (für 32-Bit-DMA-Puffer unter 4 GiB).
pub const EFI_ALLOCATE_MAX_ADDRESS: u32 = 1;

/// UEFI-GUID (128 Bit, Little-Endian-Felder).
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Guid {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

/// GUID des Legacy-Protokolls `EFI_CONSOLE_CONTROL_PROTOCOL` (Intel Framework / Apple EFI).
///
/// Auf älteren Intel-Macs (z. B. MacBook Pro A1278) startet die Firmware oft im
/// Grafikmodus (`ScreenGraphics`), sodass Ausgaben auf `con_out` ohne Wechsel
/// nach `ScreenText` unsichtbar bleiben.
pub const CONSOLE_CONTROL_PROTOCOL_GUID: Guid = Guid {
    data1: 0xF42F_7782,
    data2: 0x012E,
    data3: 0x4C12,
    data4: [0x99, 0x56, 0x49, 0xF9, 0x43, 0x04, 0xF7, 0x21],
};

/// GUID der SMBIOS-2.x-Konfigurationstabelle (`_SM_`).
pub const SMBIOS_TABLE_GUID: Guid = Guid {
    data1: 0xEB9D_2D31,
    data2: 0x2D88,
    data3: 0x11D3,
    data4: [0x9A, 0x16, 0x00, 0x90, 0x27, 0x3F, 0xC1, 0x4D],
};

/// GUID der SMBIOS-3.x-Konfigurationstabelle (`_SM3_`).
pub const SMBIOS3_TABLE_GUID: Guid = Guid {
    data1: 0xF2FD_1544,
    data2: 0x9794,
    data3: 0x4A2C,
    data4: [0x99, 0x2E, 0xE5, 0xBB, 0xCF, 0x20, 0xE3, 0x94],
};

/// Bildschirmmodus für `EFI_CONSOLE_CONTROL_PROTOCOL::SetMode`.
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ConsoleControlScreenMode {
    Text = 0,
    Graphics = 1,
}

/// Ergebnis des Versuchs, auf den Textmodus über `EFI_CONSOLE_CONTROL_PROTOCOL` umzuschalten.
#[derive(Clone, Copy, Debug)]
pub enum ConsoleControlResult {
    /// Protokoll nicht vorhanden (z. B. modernes UEFI / OVMF).
    NotPresent,
    /// `SetMode(Text)` erfolgreich ausgeführt.
    SwitchedToText,
    /// Protokoll vorhanden, `SetMode(Text)` lieferte einen Fehlercode.
    SetModeFailed(Status),
    /// `BootServices` nicht verfügbar oder Tabelle zu klein.
    Unavailable,
}

/// Vordergrundfarben für `EFI_SIMPLE_TEXT_OUTPUT_PROTOCOL::SetAttribute`.
pub mod color {
    pub const LIGHT_GRAY: usize = 0x07;
    pub const LIGHT_CYAN: usize = 0x0B;
    pub const WHITE: usize = 0x0F;
    pub const BG_BLACK: usize = 0x00;

    /// Kombiniert Vordergrund- und Hintergrundfarbe zu einem UEFI-Attributbyte.
    #[inline]
    pub const fn attribute(fg: usize, bg: usize) -> usize {
        (bg << 4) | fg
    }
}

/// Standard-Header aller UEFI-Tabellen (`EFI_TABLE_HEADER`, 24 Bytes).
#[repr(C)]
pub struct TableHeader {
    pub signature: u64,
    pub revision: u32,
    pub header_size: u32,
    pub crc32: u32,
    pub reserved: u32,
}

/// UEFI `EFI_CONFIGURATION_TABLE` (x86_64-Layout, 24 Bytes).
#[repr(C)]
pub struct ConfigurationTable {
    pub vendor_guid: Guid,
    pub vendor_table: *mut c_void,
}

/// UEFI `EFI_MEMORY_DESCRIPTOR` (x86_64-Layout, 40 Bytes).
#[repr(C)]
pub struct MemoryDescriptor {
    pub mem_type: u32,
    pub _pad: u32,
    pub physical_start: u64,
    pub virtual_start: u64,
    pub number_of_pages: u64,
    pub attribute: u64,
}

/// Zusammenfassung der nutzbaren RAM-Bereiche laut UEFI-Memory-Map.
#[derive(Clone, Copy, Debug)]
pub struct MemoryStats {
    /// Summe aller System-RAM-Typen (Loader/Boot/Runtime/Conventional), in Bytes.
    pub total_usable_bytes: u64,
    /// Summe der aktuell freien Seiten (`EfiConventionalMemory`), in Bytes.
    pub conventional_free_bytes: u64,
}

/// Minimales `EFI_BOOT_SERVICES`-Layout bis inkl. `LocateProtocol` (Offset `0x140`).
#[repr(C)]
pub struct BootServices {
    pub hdr: TableHeader,
    _reserved_tpl: [usize; 2],
    pub allocate_pages: extern "efiapi" fn(
        alloc_type: u32,
        memory_type: u32,
        pages: usize,
        memory: *mut u64,
    ) -> Status,
    pub free_pages: extern "efiapi" fn(memory: u64, pages: usize) -> Status,
    pub get_memory_map: extern "efiapi" fn(
        memory_map_size: *mut usize,
        memory_map: *mut MemoryDescriptor,
        map_key: *mut usize,
        descriptor_size: *mut usize,
        descriptor_version: *mut u32,
    ) -> Status,
    pub allocate_pool:
        extern "efiapi" fn(pool_type: u32, size: usize, buffer: *mut *mut c_void) -> Status,
    pub free_pool: extern "efiapi" fn(buffer: *mut c_void) -> Status,
    _reserved_events_to_monotonic: [usize; 21],
    pub stall: extern "efiapi" fn(microseconds: usize) -> Status,
    _reserved_after_stall: [usize; 8],
    pub locate_protocol: extern "efiapi" fn(
        protocol: *const Guid,
        registration: *mut c_void,
        interface: *mut *mut c_void,
    ) -> Status,
}

/// `EFI_CONSOLE_CONTROL_PROTOCOL` (Legacy Apple EFI / Intel Framework).
#[repr(C)]
pub struct ConsoleControlProtocol {
    pub get_mode: extern "efiapi" fn(
        this: *mut Self,
        current_mode: *mut ConsoleControlScreenMode,
        uga_exists: *mut bool,
        std_in_locked: *mut bool,
    ) -> Status,
    pub set_mode: extern "efiapi" fn(this: *mut Self, mode: ConsoleControlScreenMode) -> Status,
    pub lock_std_in: extern "efiapi" fn(this: *mut Self, password: *const u16) -> Status,
}

/// UEFI `EFI_SYSTEM_TABLE` (x86_64-Layout, 120 Bytes).
#[repr(C)]
pub struct SystemTable {
    pub hdr: TableHeader,
    pub firmware_vendor: *const u16,
    pub firmware_revision: u32,
    pub console_in_handle: Handle,
    pub con_in: *mut c_void,
    pub console_out_handle: Handle,
    pub con_out: *mut SimpleTextOutputProtocol,
    pub standard_error_handle: Handle,
    pub std_err: *mut SimpleTextOutputProtocol,
    pub runtime_services: *mut c_void,
    pub boot_services: *mut BootServices,
    pub number_of_table_entries: usize,
    pub configuration_table: *mut ConfigurationTable,
}

/// UEFI `EFI_SIMPLE_TEXT_OUTPUT_PROTOCOL` (x86_64-Layout, 80 Bytes).
#[repr(C)]
pub struct SimpleTextOutputProtocol {
    pub reset: extern "efiapi" fn(this: *mut Self, extended_verification: bool) -> Status,
    pub output_string: extern "efiapi" fn(this: *mut Self, string: *const u16) -> Status,
    pub test_string: extern "efiapi" fn(this: *mut Self, string: *const u16) -> Status,
    pub query_mode: *const c_void,
    pub set_mode: *const c_void,
    pub set_attribute: extern "efiapi" fn(this: *mut Self, attribute: usize) -> Status,
    pub clear_screen: extern "efiapi" fn(this: *mut Self) -> Status,
    pub set_cursor_position: *const c_void,
    pub enable_cursor: extern "efiapi" fn(this: *mut Self, visible: bool) -> Status,
    pub mode: *const c_void,
}

// Compile-Time-Prüfung der UEFI-2.x-Offsets für x86_64.
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(core::mem::size_of::<Guid>() == 16);
    assert!(core::mem::size_of::<ConfigurationTable>() == 24);
    assert!(core::mem::size_of::<MemoryDescriptor>() == 40);
    assert!(core::mem::size_of::<TableHeader>() == 24);
    assert!(offset_of!(BootServices, allocate_pages) == 40);
    assert!(offset_of!(BootServices, free_pages) == 48);
    assert!(offset_of!(BootServices, get_memory_map) == 56);
    assert!(offset_of!(BootServices, allocate_pool) == 64);
    assert!(offset_of!(BootServices, free_pool) == 72);
    assert!(offset_of!(BootServices, stall) == 248);
    assert!(offset_of!(BootServices, locate_protocol) == 320);
    assert!(core::mem::size_of::<BootServices>() == 328);

    assert!(offset_of!(ConsoleControlProtocol, get_mode) == 0);
    assert!(offset_of!(ConsoleControlProtocol, set_mode) == 8);
    assert!(offset_of!(ConsoleControlProtocol, lock_std_in) == 16);
    assert!(core::mem::size_of::<ConsoleControlProtocol>() == 24);

    assert!(offset_of!(SystemTable, firmware_vendor) == 24);
    assert!(offset_of!(SystemTable, firmware_revision) == 32);
    assert!(offset_of!(SystemTable, console_in_handle) == 40);
    assert!(offset_of!(SystemTable, con_in) == 48);
    assert!(offset_of!(SystemTable, console_out_handle) == 56);
    assert!(offset_of!(SystemTable, con_out) == 64);
    assert!(offset_of!(SystemTable, standard_error_handle) == 72);
    assert!(offset_of!(SystemTable, std_err) == 80);
    assert!(offset_of!(SystemTable, runtime_services) == 88);
    assert!(offset_of!(SystemTable, boot_services) == 96);
    assert!(offset_of!(SystemTable, number_of_table_entries) == 104);
    assert!(offset_of!(SystemTable, configuration_table) == 112);
    assert!(core::mem::size_of::<SystemTable>() == 120);

    assert!(offset_of!(SimpleTextOutputProtocol, reset) == 0);
    assert!(offset_of!(SimpleTextOutputProtocol, output_string) == 8);
    assert!(offset_of!(SimpleTextOutputProtocol, test_string) == 16);
    assert!(offset_of!(SimpleTextOutputProtocol, set_attribute) == 40);
    assert!(offset_of!(SimpleTextOutputProtocol, clear_screen) == 48);
    assert!(offset_of!(SimpleTextOutputProtocol, enable_cursor) == 64);
    assert!(core::mem::size_of::<SimpleTextOutputProtocol>() == 80);
};

/// Versucht über `EFI_CONSOLE_CONTROL_PROTOCOL` in den Textmodus zu wechseln.
///
/// Auf Apple-EFI-Geräten (z. B. A1278) ist dies nötig, damit Ausgaben über
/// `EFI_SIMPLE_TEXT_OUTPUT_PROTOCOL` sichtbar auf dem Display erscheinen.
///
/// # Safety
/// `boot_services` muss null oder ein gültiger Zeiger auf die aktive
/// `EFI_BOOT_SERVICES`-Tabelle (vor `ExitBootServices`) sein.
pub unsafe fn ensure_text_console(boot_services: *mut BootServices) -> ConsoleControlResult {
    // SAFETY: Aufrufer garantiert Gültigkeit vor `ExitBootServices`.
    let Some(bs) = (unsafe { boot_services.as_ref() }) else {
        return ConsoleControlResult::Unavailable;
    };

    if (bs.hdr.header_size as usize) < core::mem::size_of::<BootServices>() {
        return ConsoleControlResult::Unavailable;
    }

    let mut interface: *mut c_void = core::ptr::null_mut();
    let status = (bs.locate_protocol)(
        &CONSOLE_CONTROL_PROTOCOL_GUID,
        core::ptr::null_mut(),
        &mut interface,
    );
    if status != EFI_SUCCESS || interface.is_null() {
        return ConsoleControlResult::NotPresent;
    }

    // SAFETY: `LocateProtocol` lieferte bei `EFI_SUCCESS` ein gültiges
    // `EFI_CONSOLE_CONTROL_PROTOCOL`-Interface.
    let cc = unsafe { &mut *(interface as *mut ConsoleControlProtocol) };
    let set_status = (cc.set_mode)(cc, ConsoleControlScreenMode::Text);
    if set_status == EFI_SUCCESS {
        ConsoleControlResult::SwitchedToText
    } else {
        ConsoleControlResult::SetModeFailed(set_status)
    }
}

/// Liest die UEFI-Memory-Map über `GetMemoryMap` (mit temporärem Pool-Puffer)
/// und summiert nutzbaren sowie freien System-RAM.
///
/// # Safety
/// `boot_services` muss null oder ein gültiger Zeiger auf die aktive
/// `EFI_BOOT_SERVICES`-Tabelle (vor `ExitBootServices`) sein.
pub unsafe fn query_memory_stats(boot_services: *mut BootServices) -> Option<MemoryStats> {
    // SAFETY: Aufrufer garantiert Gültigkeit vor `ExitBootServices`.
    let bs = unsafe { boot_services.as_ref() }?;
    if (bs.hdr.header_size as usize) < 80 {
        return None;
    }

    let mut map_size: usize = 0;
    let mut map_key: usize = 0;
    let mut desc_size: usize = 0;
    let mut desc_version: u32 = 0;

    let probe = (bs.get_memory_map)(
        &mut map_size,
        core::ptr::null_mut(),
        &mut map_key,
        &mut desc_size,
        &mut desc_version,
    );
    if probe != EFI_BUFFER_TOO_SMALL || desc_size < core::mem::size_of::<MemoryDescriptor>() {
        return None;
    }

    for _ in 0..3 {
        // Sicherheitszuschlag, weil `AllocatePool` die Memory-Map vergrößern kann.
        let alloc_size = map_size.saturating_add(desc_size.saturating_mul(8));
        let mut buf: *mut c_void = core::ptr::null_mut();
        if (bs.allocate_pool)(EFI_LOADER_DATA, alloc_size, &mut buf) != EFI_SUCCESS || buf.is_null()
        {
            return None;
        }

        let mut actual_size = alloc_size;
        let status = (bs.get_memory_map)(
            &mut actual_size,
            buf as *mut MemoryDescriptor,
            &mut map_key,
            &mut desc_size,
            &mut desc_version,
        );

        if status == EFI_BUFFER_TOO_SMALL {
            let _ = (bs.free_pool)(buf);
            map_size = actual_size;
            continue;
        }

        if status != EFI_SUCCESS {
            let _ = (bs.free_pool)(buf);
            return None;
        }

        let mut total_usable_pages: u64 = 0;
        let mut free_pages: u64 = 0;
        let mut offset: usize = 0;

        while offset.saturating_add(desc_size) <= actual_size {
            // SAFETY: `buf` wurde mit `actual_size` Bytes von `GetMemoryMap` befüllt,
            // `desc_size >= size_of::<MemoryDescriptor>()`.
            let desc = unsafe {
                core::ptr::read_unaligned((buf as *const u8).add(offset) as *const MemoryDescriptor)
            };
            // Typen 1..=7 entsprechen physischem System-RAM (Loader/Boot/Runtime/Conventional).
            if (1..=7).contains(&desc.mem_type) {
                total_usable_pages = total_usable_pages.saturating_add(desc.number_of_pages);
            }
            if desc.mem_type == 7 {
                free_pages = free_pages.saturating_add(desc.number_of_pages);
            }
            offset = offset.saturating_add(desc_size);
        }

        let _ = (bs.free_pool)(buf);
        return Some(MemoryStats {
            total_usable_bytes: total_usable_pages.saturating_mul(4096),
            conventional_free_bytes: free_pages.saturating_mul(4096),
        });
    }

    None
}

/// Alloziert `pages` 4-KiB-Seiten unterhalb von 4 GiB für Hardware-DMA-Puffer
/// und nullt den Bereich.
///
/// # Safety
/// `boot_services` muss ein gültiger Zeiger auf die aktive
/// `EFI_BOOT_SERVICES`-Tabelle (vor `ExitBootServices`) sein.
pub unsafe fn allocate_dma_pages(boot_services: *mut BootServices, pages: usize) -> Option<u64> {
    // SAFETY: Aufrufer garantiert Gültigkeit vor `ExitBootServices`.
    let bs = unsafe { boot_services.as_ref() }?;
    if pages == 0 || (bs.hdr.header_size as usize) < 56 {
        return None;
    }

    let mut addr: u64 = 0xFFFF_F000;
    if (bs.allocate_pages)(EFI_ALLOCATE_MAX_ADDRESS, EFI_LOADER_DATA, pages, &mut addr)
        != EFI_SUCCESS
    {
        return None;
    }

    // SAFETY: Die frisch allozierten `pages * 4096` Bytes gehören exklusiv dem Aufrufer.
    unsafe {
        core::ptr::write_bytes(addr as *mut u8, 0, pages.saturating_mul(4096));
    }
    Some(addr)
}

/// Gibt zuvor per `allocate_dma_pages` belegte Seiten wieder frei.
///
/// # Safety
/// `addr` muss von `allocate_dma_pages` mit derselben Seitenanzahl stammen und
/// darf nicht mehr von Hardware-DMA verwendet werden.
pub unsafe fn free_dma_pages(boot_services: *mut BootServices, addr: u64, pages: usize) {
    // SAFETY: Aufrufer garantiert Gültigkeit vor `ExitBootServices`.
    if let Some(bs) = unsafe { boot_services.as_ref() } {
        if (bs.hdr.header_size as usize) >= 56 && addr != 0 && pages > 0 {
            let _ = (bs.free_pages)(addr, pages);
        }
    }
}

/// Wartet mindestens `microseconds` Mikrosekunden über `BootServices::Stall`.
///
/// # Safety
/// `boot_services` muss ein gültiger Zeiger auf die aktive
/// `EFI_BOOT_SERVICES`-Tabelle (vor `ExitBootServices`) sein.
pub unsafe fn stall_us(boot_services: *mut BootServices, microseconds: usize) {
    // SAFETY: Aufrufer garantiert Gültigkeit vor `ExitBootServices`.
    if let Some(bs) = unsafe { boot_services.as_ref() } {
        if (bs.hdr.header_size as usize) >= 256 {
            let _ = (bs.stall)(microseconds);
        }
    }
}

/// Dünner Safe-Wrapper über `EFI_SIMPLE_TEXT_OUTPUT_PROTOCOL` mit `fmt::Write`.
pub struct Console<'a> {
    raw: &'a mut SimpleTextOutputProtocol,
}

impl<'a> Console<'a> {
    /// Erstellt einen Konsolen-Wrapper aus einem gültigen UEFI-Pointer.
    ///
    /// # Safety
    /// `raw` muss ein gültiger, ausgerichteter Zeiger auf das aktive
    /// `EFI_SIMPLE_TEXT_OUTPUT_PROTOCOL` der UEFI-Firmware sein (vor
    /// `ExitBootServices`).
    pub unsafe fn from_raw(raw: *mut SimpleTextOutputProtocol) -> Option<Self> {
        // SAFETY: Aufrufer garantiert Gültigkeit bei Non-Null.
        unsafe { raw.as_mut() }.map(|raw| Self { raw })
    }

    pub fn reset(&mut self, extended_verification: bool) {
        (self.raw.reset)(self.raw, extended_verification);
    }

    pub fn enable_cursor(&mut self, visible: bool) {
        (self.raw.enable_cursor)(self.raw, visible);
    }

    pub fn set_attribute(&mut self, attribute: usize) {
        (self.raw.set_attribute)(self.raw, attribute);
    }

    pub fn clear(&mut self) {
        (self.raw.clear_screen)(self.raw);
    }

    /// Gibt eine bereits nullterminierte UTF-16-Zeichenkette direkt aus
    /// (z. B. `system_table.firmware_vendor`).
    ///
    /// # Safety
    /// `ptr` muss null sein oder auf eine gültige, nullterminierte UTF-16-Zeichenkette zeigen.
    pub unsafe fn write_utf16_cstr(&mut self, ptr: *const u16) {
        if !ptr.is_null() {
            (self.raw.output_string)(self.raw, ptr);
        }
    }

    fn flush_buf(&mut self, buf: &mut [u16; 128], len: &mut usize) {
        if *len == 0 {
            return;
        }
        buf[*len] = 0;
        (self.raw.output_string)(self.raw, buf.as_ptr());
        *len = 0;
    }
}

impl fmt::Write for Console<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let mut buf = [0u16; 128];
        let mut len = 0;

        // Platz für bis zu 2 UTF-16-Code-Units (`\r\n` oder Surrogat) + Nullterminator.
        for ch in s.chars() {
            if len >= buf.len() - 3 {
                self.flush_buf(&mut buf, &mut len);
            }

            if ch == '\n' {
                buf[len] = b'\r' as u16;
                buf[len + 1] = b'\n' as u16;
                len += 2;
            } else if ch == '\r' {
                // `\n` erzeugt bereits `\r\n`.
                continue;
            } else if (ch as u32) <= 0xFFFF {
                buf[len] = ch as u16;
                len += 1;
            } else {
                // Nicht-BMP-Zeichen durch '?' ersetzen (UEFI garantiert nur UCS-2).
                buf[len] = b'?' as u16;
                len += 1;
            }
        }

        self.flush_buf(&mut buf, &mut len);
        Ok(())
    }
}
