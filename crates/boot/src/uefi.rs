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
#[allow(dead_code)]
pub const EFI_SUCCESS: Status = 0;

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
    pub boot_services: *mut c_void,
    pub number_of_table_entries: usize,
    pub configuration_table: *mut c_void,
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
    pub enable_cursor: *const c_void,
    pub mode: *const c_void,
}

// Compile-Time-Prüfung der UEFI-2.x-Offsets für x86_64.
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(core::mem::size_of::<TableHeader>() == 24);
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
    assert!(core::mem::size_of::<SimpleTextOutputProtocol>() == 80);
};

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
