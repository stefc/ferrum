//! Minimale, abhängigkeitsfreie UEFI-2.x-Bindings (x86_64) für Milestone M1/M2.
//!
//! Umfasst `EFI_TABLE_HEADER`, `EFI_SYSTEM_TABLE`, `EFI_SIMPLE_TEXT_OUTPUT_PROTOCOL`,
//! `EFI_SIMPLE_TEXT_INPUT_PROTOCOL`, `EFI_GRAPHICS_OUTPUT_PROTOCOL` (GOP),
//! `EFI_CONSOLE_CONTROL_PROTOCOL` (Apple EFI) sowie `EFI_RUNTIME_SERVICES`
//! (`GetVariable`/`SetVariable` für NVRAM-Persistenz) vor `ExitBootServices`.

use core::ffi::c_void;
use core::fmt;
use core::mem::offset_of;

use ferrum_common::{FramebufferInfo, PixelFormat};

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

/// UEFI-Statuscode `EFI_NOT_READY`.
pub const EFI_NOT_READY: Status = EFI_ERROR_BIT | 6;

/// UEFI-Statuscode `EFI_NOT_FOUND`.
pub const EFI_NOT_FOUND: Status = EFI_ERROR_BIT | 14;

/// UEFI-Speichertyp `EfiLoaderData` (für temporäre Bootloader-Puffer).
pub const EFI_LOADER_DATA: u32 = 2;

/// UEFI-Speichertyp `EfiBootServicesData` (erforderlich für `EFI_PCI_IO_PROTOCOL::AllocateBuffer`).
pub const EFI_BOOT_SERVICES_DATA: u32 = 4;

/// UEFI-Allokationstyp `AllocateAnyPages` (beliebige freie physische Adresse).
pub const EFI_ALLOCATE_ANY_PAGES: u32 = 0;

/// UEFI-Allokationstyp `AllocateMaxAddress` (für 32-Bit-DMA-Puffer unter 4 GiB).
pub const EFI_ALLOCATE_MAX_ADDRESS: u32 = 1;

/// UEFI-Allokationstyp `AllocateAddress` (feste physische Wunschadresse).
pub const EFI_ALLOCATE_ADDRESS: u32 = 2;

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

/// GUID der ACPI-1.0-Konfigurationstabelle (`EFI_ACPI_TABLE_GUID`).
pub const ACPI_TABLE_GUID: Guid = Guid {
    data1: 0xEB9D_2D30,
    data2: 0x2D88,
    data3: 0x11D3,
    data4: [0x9A, 0x16, 0x00, 0x90, 0x27, 0x3F, 0xC1, 0x4D],
};

/// GUID der ACPI-2.0+-Konfigurationstabelle (`EFI_ACPI_20_TABLE_GUID`).
pub const ACPI_20_TABLE_GUID: Guid = Guid {
    data1: 0x8868_E871,
    data2: 0xE4F1,
    data3: 0x11D3,
    data4: [0xBC, 0x22, 0x00, 0x80, 0xC7, 0x3C, 0x88, 0x81],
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

/// GUID des `EFI_GRAPHICS_OUTPUT_PROTOCOL` (`9042A9DE-23DC-4A38-96FB-7ADED080516A`).
pub const GRAPHICS_OUTPUT_PROTOCOL_GUID: Guid = Guid {
    data1: 0x9042_A9DE,
    data2: 0x23DC,
    data3: 0x4A38,
    data4: [0x96, 0xFB, 0x7A, 0xDE, 0xD0, 0x80, 0x51, 0x6A],
};

/// GUID des `EFI_LOADED_IMAGE_PROTOCOL` (`5B1B31A1-9562-11D2-8E3F-00A0C969723B`).
pub const LOADED_IMAGE_PROTOCOL_GUID: Guid = Guid {
    data1: 0x5B1B_31A1,
    data2: 0x9562,
    data3: 0x11D2,
    data4: [0x8E, 0x3F, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B],
};

/// GUID des `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL` (`964E5B22-6459-11D2-8E39-00A0C969723B`).
pub const SIMPLE_FILE_SYSTEM_PROTOCOL_GUID: Guid = Guid {
    data1: 0x964E_5B22,
    data2: 0x6459,
    data3: 0x11D2,
    data4: [0x8E, 0x39, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B],
};

/// GUID von `EFI_FILE_INFO` (`09576E92-6D3F-11D2-8E39-00A0C969723B`).
pub const FILE_INFO_GUID: Guid = Guid {
    data1: 0x0957_6E92,
    data2: 0x6D3F,
    data3: 0x11D2,
    data4: [0x8E, 0x39, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B],
};

/// GUID des `EFI_DEVICE_PATH_PROTOCOL` (`09576E91-6D3F-11D2-8E39-00A0C969723B`).
pub const DEVICE_PATH_PROTOCOL_GUID: Guid = Guid {
    data1: 0x0957_6E91,
    data2: 0x6D3F,
    data3: 0x11D2,
    data4: [0x8E, 0x39, 0x00, 0xA0, 0xC9, 0x69, 0x72, 0x3B],
};

/// GUID des `EFI_PCI_IO_PROTOCOL` (`4CF5B200-68B8-4CA5-9EEC-B23E3F50029A`).
pub const PCI_IO_PROTOCOL_GUID: Guid = Guid {
    data1: 0x4CF5_B200,
    data2: 0x68B8,
    data3: 0x4CA5,
    data4: [0x9E, 0xEC, 0xB2, 0x3E, 0x3F, 0x50, 0x02, 0x9A],
};

/// Suchtyp `ByProtocol` für `EFI_BOOT_SERVICES::LocateHandleBuffer`.
pub const EFI_LOCATE_BY_PROTOCOL: u32 = 2;

/// DMA-Mapping-Operation `EfiPciIoOperationBusMasterCommonBuffer`.
pub const EFI_PCI_IO_OP_BUS_MASTER_COMMON_BUFFER: u32 = 2;

/// Datei-Öffnungsmodi für `EFI_FILE_PROTOCOL::Open`.
pub const EFI_FILE_MODE_READ: u64 = 0x0000_0000_0000_0001;
pub const EFI_FILE_MODE_WRITE: u64 = 0x0000_0000_0000_0002;
pub const EFI_FILE_MODE_CREATE: u64 = 0x8000_0000_0000_0000;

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
    pub create_event: *const c_void,
    pub set_timer: *const c_void,
    pub wait_for_event: extern "efiapi" fn(
        number_of_events: usize,
        event: *const *mut c_void,
        index: *mut usize,
    ) -> Status,
    _reserved_after_wait_to_handle: [usize; 6],
    pub handle_protocol: extern "efiapi" fn(
        handle: Handle,
        protocol: *const Guid,
        interface: *mut *mut c_void,
    ) -> Status,
    _reserved_after_handle_to_ebs: [usize; 9],
    pub exit_boot_services: extern "efiapi" fn(image_handle: Handle, map_key: usize) -> Status,
    _reserved_after_ebs_to_stall: [usize; 1],
    pub stall: extern "efiapi" fn(microseconds: usize) -> Status,
    _reserved_after_stall: [usize; 7],
    pub locate_handle_buffer: extern "efiapi" fn(
        search_type: u32,
        protocol: *const Guid,
        search_key: *mut c_void,
        no_handles: *mut usize,
        buffer: *mut *mut Handle,
    ) -> Status,
    pub locate_protocol: extern "efiapi" fn(
        protocol: *const Guid,
        registration: *mut c_void,
        interface: *mut *mut c_void,
    ) -> Status,
}

/// Minimales `EFI_PCI_IO_PROTOCOL`-Layout bis inkl. `GetLocation` (Offset `0x70`).
#[repr(C)]
pub struct PciIoProtocol {
    _reserved_ops: [usize; 9],
    pub map: extern "efiapi" fn(
        this: *mut PciIoProtocol,
        operation: u32,
        host_address: *mut c_void,
        number_of_bytes: *mut usize,
        device_address: *mut u64,
        mapping: *mut *mut c_void,
    ) -> Status,
    pub unmap: extern "efiapi" fn(this: *mut PciIoProtocol, mapping: *mut c_void) -> Status,
    pub allocate_buffer: extern "efiapi" fn(
        this: *mut PciIoProtocol,
        alloc_type: u32,
        memory_type: u32,
        pages: usize,
        host_address: *mut *mut c_void,
        attributes: u64,
    ) -> Status,
    pub free_buffer: extern "efiapi" fn(
        this: *mut PciIoProtocol,
        pages: usize,
        host_address: *mut c_void,
    ) -> Status,
    pub flush: extern "efiapi" fn(this: *mut PciIoProtocol) -> Status,
    pub get_location: extern "efiapi" fn(
        this: *mut PciIoProtocol,
        segment_number: *mut usize,
        bus_number: *mut usize,
        device_number: *mut usize,
        function_number: *mut usize,
    ) -> Status,
}

/// Ergebnis eines über `EFI_PCI_IO_PROTOCOL` allozierten und gemappten DMA-Puffers.
#[derive(Clone, Copy)]
pub struct PciDmaBuffer {
    pub pci_io: *mut PciIoProtocol,
    pub cpu_addr: u64,
    pub dma_addr: u64,
    pub pages: usize,
    pub mapping: *mut c_void,
}

/// UEFI-Zeitstruktur (`EFI_TIME`, 16 Bytes) für `<timestamp>-boot.log`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct EfiTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub _pad1: u8,
    pub nanosecond: u32,
    pub timezone: i16,
    pub daylight: u8,
    pub _pad2: u8,
}

/// Minimales `EFI_RUNTIME_SERVICES`-Layout bis inkl. `QueryVariableInfo` (Offset `0x80`).
#[repr(C)]
pub struct RuntimeServices {
    pub hdr: TableHeader,
    pub get_time: extern "efiapi" fn(time: *mut EfiTime, capabilities: *mut c_void) -> Status,
    _reserved_time_rest: [usize; 3],
    _reserved_virtual: [usize; 2],
    pub get_variable: extern "efiapi" fn(
        variable_name: *const u16,
        vendor_guid: *const Guid,
        attributes: *mut u32,
        data_size: *mut usize,
        data: *mut c_void,
    ) -> Status,
    pub get_next_variable_name: *const c_void,
    pub set_variable: extern "efiapi" fn(
        variable_name: *const u16,
        vendor_guid: *const Guid,
        attributes: u32,
        data_size: usize,
        data: *const c_void,
    ) -> Status,
    _reserved_after_set_variable: [usize; 4],
    pub query_variable_info: extern "efiapi" fn(
        attributes: u32,
        maximum_variable_storage_size: *mut u64,
        remaining_variable_storage_size: *mut u64,
        maximum_variable_size: *mut u64,
    ) -> Status,
}

/// Ergebnis von `EFI_RUNTIME_SERVICES::QueryVariableInfo`.
#[derive(Clone, Copy, Debug)]
pub enum QueryVarInfoResult {
    /// Service vorhanden und erfolgreich abgefragt (Werte in Bytes).
    Ok {
        max_storage: u64,
        remaining_storage: u64,
        max_variable: u64,
    },
    /// Nicht verfügbar (z. B. `UEFI < 2.0` / Apple EFI `0x0001000A` oder zu kleine Tabelle).
    Unavailable,
    /// Service vorhanden, lieferte aber einen Fehlerstatus (z. B. `EFI_UNSUPPORTED`).
    Failed(Status),
}

/// Minimales `EFI_LOADED_IMAGE_PROTOCOL` bis inkl. `DeviceHandle` (Offset `0x18`).
#[repr(C)]
pub struct LoadedImageProtocol {
    pub revision: u32,
    pub parent_handle: Handle,
    pub system_table: *mut SystemTable,
    pub device_handle: Handle,
}

/// `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL` (x86_64-Layout, 16 Bytes).
#[repr(C)]
pub struct SimpleFileSystemProtocol {
    pub revision: u64,
    pub open_volume: extern "efiapi" fn(this: *mut Self, root: *mut *mut FileProtocol) -> Status,
}

/// Minimales `EFI_FILE_PROTOCOL` bis inkl. `Flush` (Offset `0x50`).
#[repr(C)]
pub struct FileProtocol {
    pub revision: u64,
    pub open: extern "efiapi" fn(
        this: *mut Self,
        new_handle: *mut *mut Self,
        file_name: *const u16,
        open_mode: u64,
        attributes: u64,
    ) -> Status,
    pub close: extern "efiapi" fn(this: *mut Self) -> Status,
    pub delete: extern "efiapi" fn(this: *mut Self) -> Status,
    pub read:
        extern "efiapi" fn(this: *mut Self, buffer_size: *mut usize, buffer: *mut c_void) -> Status,
    pub write: extern "efiapi" fn(
        this: *mut Self,
        buffer_size: *mut usize,
        buffer: *const c_void,
    ) -> Status,
    pub get_position: *const c_void,
    pub set_position: *const c_void,
    pub get_info: extern "efiapi" fn(
        this: *mut Self,
        information_type: *const Guid,
        buffer_size: *mut usize,
        buffer: *mut c_void,
    ) -> Status,
    pub set_info: *const c_void,
    pub flush: extern "efiapi" fn(this: *mut Self) -> Status,
}

/// Fester Header von `EFI_FILE_INFO` (80 Bytes vor dem UTF-16-Dateinamen).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct FileInfoHeader {
    pub size: u64,
    pub file_size: u64,
    pub physical_size: u64,
    pub create_time: EfiTime,
    pub last_access_time: EfiTime,
    pub modification_time: EfiTime,
    pub attribute: u64,
}

/// Ergebnis des Schreibens von `<timestamp>-boot.log` auf das Boot-Volume.
#[derive(Clone, Copy, Debug)]
pub enum BootLogStatus {
    Written,
    LoadedImageFailed(Status),
    FileSystemFailed(Status),
    OpenVolumeFailed(Status),
    OpenFileFailed(Status),
    WriteFailed(Status),
    Unavailable,
}

/// Tastatureingabe-Struktur (`EFI_INPUT_KEY`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct InputKey {
    pub scan_code: u16,
    pub unicode_char: u16,
}

/// `EFI_SIMPLE_TEXT_INPUT_PROTOCOL` (x86_64-Layout, 24 Bytes).
#[repr(C)]
pub struct SimpleTextInputProtocol {
    pub reset: extern "efiapi" fn(this: *mut Self, extended_verification: bool) -> Status,
    pub read_key_stroke: extern "efiapi" fn(this: *mut Self, key: *mut InputKey) -> Status,
    pub wait_for_key: *mut c_void,
}

/// Farb-Bitmaske für `PixelFormat::Bitmask` (`EFI_PIXEL_BITMASK`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PixelBitmask {
    pub red_mask: u32,
    pub green_mask: u32,
    pub blue_mask: u32,
    pub reserved_mask: u32,
}

/// Modusinformationen eines GOP-Framebuffers (`EFI_GRAPHICS_OUTPUT_MODE_INFORMATION`).
#[repr(C)]
pub struct GraphicsOutputModeInformation {
    pub version: u32,
    pub horizontal_resolution: u32,
    pub vertical_resolution: u32,
    pub pixel_format: u32,
    pub pixel_information: PixelBitmask,
    pub pixels_per_scan_line: u32,
}

/// Aktueller GOP-Modus inkl. Framebuffer-Adresse (`EFI_GRAPHICS_OUTPUT_PROTOCOL_MODE`).
#[repr(C)]
pub struct GraphicsOutputProtocolMode {
    pub max_mode: u32,
    pub mode: u32,
    pub info: *mut GraphicsOutputModeInformation,
    pub size_of_info: usize,
    pub frame_buffer_base: u64,
    pub frame_buffer_size: usize,
}

/// `EFI_GRAPHICS_OUTPUT_PROTOCOL` (x86_64-Layout, 32 Bytes).
#[repr(C)]
pub struct GraphicsOutputProtocol {
    pub query_mode: *const c_void,
    pub set_mode: *const c_void,
    pub blt: *const c_void,
    pub mode: *mut GraphicsOutputProtocolMode,
}

/// Zusammenfassung eines nutzbaren linearen GOP-Framebuffers.
#[derive(Clone, Copy, Debug)]
pub struct GopFramebuffer {
    pub info: FramebufferInfo,
    pub red_mask: u32,
    pub green_mask: u32,
    pub blue_mask: u32,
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
    pub con_in: *mut SimpleTextInputProtocol,
    pub console_out_handle: Handle,
    pub con_out: *mut SimpleTextOutputProtocol,
    pub standard_error_handle: Handle,
    pub std_err: *mut SimpleTextOutputProtocol,
    pub runtime_services: *mut RuntimeServices,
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
    assert!(offset_of!(BootServices, wait_for_event) == 96);
    assert!(offset_of!(BootServices, handle_protocol) == 152);
    assert!(offset_of!(BootServices, stall) == 248);
    assert!(offset_of!(BootServices, locate_handle_buffer) == 312);
    assert!(offset_of!(BootServices, locate_protocol) == 320);
    assert!(core::mem::size_of::<BootServices>() == 328);
    assert!(offset_of!(PciIoProtocol, map) == 72);
    assert!(offset_of!(PciIoProtocol, unmap) == 80);
    assert!(offset_of!(PciIoProtocol, allocate_buffer) == 88);
    assert!(offset_of!(PciIoProtocol, free_buffer) == 96);
    assert!(offset_of!(PciIoProtocol, get_location) == 112);

    assert!(core::mem::size_of::<EfiTime>() == 16);
    assert!(offset_of!(RuntimeServices, get_time) == 24);
    assert!(offset_of!(RuntimeServices, get_variable) == 72);
    assert!(offset_of!(RuntimeServices, get_next_variable_name) == 80);
    assert!(offset_of!(RuntimeServices, set_variable) == 88);
    assert!(offset_of!(RuntimeServices, query_variable_info) == 128);
    assert!(core::mem::size_of::<RuntimeServices>() == 136);

    assert!(offset_of!(LoadedImageProtocol, device_handle) == 24);
    assert!(offset_of!(SimpleFileSystemProtocol, open_volume) == 8);
    assert!(offset_of!(FileProtocol, open) == 8);
    assert!(offset_of!(FileProtocol, close) == 16);
    assert!(offset_of!(FileProtocol, write) == 40);
    assert!(offset_of!(FileProtocol, flush) == 80);

    assert!(offset_of!(SimpleTextInputProtocol, reset) == 0);
    assert!(offset_of!(SimpleTextInputProtocol, read_key_stroke) == 8);
    assert!(offset_of!(SimpleTextInputProtocol, wait_for_key) == 16);
    assert!(core::mem::size_of::<SimpleTextInputProtocol>() == 24);
    assert!(core::mem::size_of::<InputKey>() == 4);

    assert!(offset_of!(GraphicsOutputModeInformation, horizontal_resolution) == 4);
    assert!(offset_of!(GraphicsOutputModeInformation, vertical_resolution) == 8);
    assert!(offset_of!(GraphicsOutputModeInformation, pixel_format) == 12);
    assert!(offset_of!(GraphicsOutputModeInformation, pixel_information) == 16);
    assert!(offset_of!(GraphicsOutputModeInformation, pixels_per_scan_line) == 32);
    assert!(core::mem::size_of::<GraphicsOutputModeInformation>() == 36);

    assert!(offset_of!(GraphicsOutputProtocolMode, info) == 8);
    assert!(offset_of!(GraphicsOutputProtocolMode, frame_buffer_base) == 24);
    assert!(offset_of!(GraphicsOutputProtocolMode, frame_buffer_size) == 32);
    assert!(core::mem::size_of::<GraphicsOutputProtocolMode>() == 40);

    assert!(offset_of!(GraphicsOutputProtocol, mode) == 24);
    assert!(core::mem::size_of::<GraphicsOutputProtocol>() == 32);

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

// Compile-Time-Prüfung der UEFI-1.10/2.x-Offsets für IA-32 (32-Bit-EFI).
#[cfg(target_pointer_width = "32")]
const _: () = {
    assert!(core::mem::size_of::<Guid>() == 16);
    assert!(core::mem::size_of::<ConfigurationTable>() == 20);
    assert!(core::mem::size_of::<MemoryDescriptor>() == 40);
    assert!(core::mem::size_of::<TableHeader>() == 24);

    assert!(offset_of!(BootServices, allocate_pages) == 32);
    assert!(offset_of!(BootServices, free_pages) == 36);
    assert!(offset_of!(BootServices, get_memory_map) == 40);
    assert!(offset_of!(BootServices, allocate_pool) == 44);
    assert!(offset_of!(BootServices, free_pool) == 48);
    assert!(offset_of!(BootServices, wait_for_event) == 60);
    assert!(offset_of!(BootServices, handle_protocol) == 88);
    assert!(offset_of!(BootServices, exit_boot_services) == 128);
    assert!(offset_of!(BootServices, stall) == 136);
    assert!(offset_of!(BootServices, locate_handle_buffer) == 168);
    assert!(offset_of!(BootServices, locate_protocol) == 172);
    assert!(core::mem::size_of::<BootServices>() == 176);

    assert!(offset_of!(RuntimeServices, get_time) == 24);
    assert!(offset_of!(RuntimeServices, get_variable) == 48);
    assert!(offset_of!(RuntimeServices, set_variable) == 56);
    assert!(offset_of!(RuntimeServices, query_variable_info) == 76);
    assert!(core::mem::size_of::<RuntimeServices>() == 80);

    assert!(offset_of!(LoadedImageProtocol, device_handle) == 12);
    assert!(offset_of!(SimpleFileSystemProtocol, open_volume) == 8);
    assert!(offset_of!(FileProtocol, open) == 8);
    assert!(offset_of!(FileProtocol, close) == 12);
    assert!(offset_of!(FileProtocol, read) == 20);
    assert!(offset_of!(FileProtocol, write) == 24);
    assert!(offset_of!(FileProtocol, get_info) == 36);
    assert!(offset_of!(FileProtocol, flush) == 44);

    assert!(offset_of!(SystemTable, firmware_vendor) == 24);
    assert!(offset_of!(SystemTable, firmware_revision) == 28);
    assert!(offset_of!(SystemTable, con_in) == 36);
    assert!(offset_of!(SystemTable, con_out) == 44);
    assert!(offset_of!(SystemTable, runtime_services) == 56);
    assert!(offset_of!(SystemTable, boot_services) == 60);
    assert!(offset_of!(SystemTable, number_of_table_entries) == 64);
    assert!(offset_of!(SystemTable, configuration_table) == 68);
    assert!(core::mem::size_of::<SystemTable>() == 72);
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

/// Schaltet (sofern `EFI_CONSOLE_CONTROL_PROTOCOL` vorhanden ist) in den Grafikmodus.
///
/// Auf Apple-EFI-Geräten stellt dies sicher, dass Text-Cursor und `con_out`-Layer
/// nicht über den GOP-Framebuffer zeichnen.
///
/// # Safety
/// `boot_services` muss null oder ein gültiger Zeiger auf die aktive
/// `EFI_BOOT_SERVICES`-Tabelle (vor `ExitBootServices`) sein.
pub unsafe fn ensure_graphics_console(boot_services: *mut BootServices) -> bool {
    let Some(bs) = (unsafe { boot_services.as_ref() }) else {
        return false;
    };
    if (bs.hdr.header_size as usize) < core::mem::size_of::<BootServices>() {
        return false;
    }

    let mut interface: *mut c_void = core::ptr::null_mut();
    let status = (bs.locate_protocol)(
        &CONSOLE_CONTROL_PROTOCOL_GUID,
        core::ptr::null_mut(),
        &mut interface,
    );
    if status != EFI_SUCCESS || interface.is_null() {
        return false;
    }
    let cc = unsafe { &mut *(interface as *mut ConsoleControlProtocol) };
    (cc.set_mode)(cc, ConsoleControlScreenMode::Graphics) == EFI_SUCCESS
}

/// Sucht den aktiven linearen GOP-Framebuffer (`EFI_GRAPHICS_OUTPUT_PROTOCOL`).
///
/// # Safety
/// `boot_services` muss null oder ein gültiger Zeiger auf die aktive
/// `EFI_BOOT_SERVICES`-Tabelle (vor `ExitBootServices`) sein.
pub unsafe fn locate_gop(boot_services: *mut BootServices) -> Option<GopFramebuffer> {
    let bs = unsafe { boot_services.as_ref() }?;
    if (bs.hdr.header_size as usize) < core::mem::size_of::<BootServices>() {
        return None;
    }

    let mut interface: *mut c_void = core::ptr::null_mut();
    let status = (bs.locate_protocol)(
        &GRAPHICS_OUTPUT_PROTOCOL_GUID,
        core::ptr::null_mut(),
        &mut interface,
    );
    if status != EFI_SUCCESS || interface.is_null() {
        return None;
    }

    let gop = unsafe { &*(interface as *const GraphicsOutputProtocol) };
    let mode = unsafe { gop.mode.as_ref() }?;
    let info = unsafe { mode.info.as_ref() }?;

    let width = info.horizontal_resolution as usize;
    let height = info.vertical_resolution as usize;
    let stride = info.pixels_per_scan_line as usize;
    if mode.frame_buffer_base == 0 || width == 0 || height == 0 || stride < width {
        return None;
    }

    let min_bytes = height.checked_mul(stride)?.checked_mul(4)?;
    if mode.frame_buffer_size < min_bytes {
        return None;
    }

    let format = match info.pixel_format {
        0 => PixelFormat::Rgb,
        1 => PixelFormat::Bgr,
        2 => PixelFormat::Bitmask,
        // `PixelBltOnly` (3) oder unbekannt liefert keinen linearen Framebuffer.
        _ => return None,
    };

    Some(GopFramebuffer {
        info: FramebufferInfo {
            base: mode.frame_buffer_base,
            size: mode.frame_buffer_size as u64,
            width: width as u32,
            height: height as u32,
            stride: stride as u32,
            format,
            red_mask: info.pixel_information.red_mask,
            green_mask: info.pixel_information.green_mask,
            blue_mask: info.pixel_information.blue_mask,
            _pad: 0,
        },
        red_mask: info.pixel_information.red_mask,
        green_mask: info.pixel_information.green_mask,
        blue_mask: info.pixel_information.blue_mask,
    })
}

/// UEFI-Scancode für die `Esc`-Taste (`SCAN_ESC`).
pub const SCAN_ESC: u16 = 0x0017;
/// UEFI-Scancode für die `Del`-Taste (`SCAN_DELETE`).
pub const SCAN_DELETE: u16 = 0x0008;
/// UEFI-Scancode für die `F8`-Taste (`SCAN_F8` → Fault-Test `#BP` blau).
pub const SCAN_F8: u16 = 0x0012;
/// UEFI-Scancode für die `F9`-Taste (`SCAN_F9` → Fault-Test `panic!` gelb).
pub const SCAN_F2: u16 = 0x000C;
pub const SCAN_F9: u16 = 0x0013;

/// Vom nicht-blockierenden UEFI-Key-Polling erkannte Boot-Steuertasten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootKeyEvent {
    None,
    Esc,
    RefreshHwDump,
    FaultBp,
    FaultPanic,
    FaultPf,
}

/// Prüft nicht-blockierend auf Boot-Tasten (`Esc`, `F2`, `F8`, `F9`, `Del`/`⌫`).
///
/// # Safety
/// `con_in` muss null oder ein gültiger Zeiger auf `EFI_SIMPLE_TEXT_INPUT_PROTOCOL` sein.
pub unsafe fn poll_boot_key(con_in: *mut SimpleTextInputProtocol) -> BootKeyEvent {
    let Some(input) = (unsafe { con_in.as_mut() }) else {
        return BootKeyEvent::None;
    };
    let mut key = InputKey::default();
    let mut event = BootKeyEvent::None;
    for _ in 0..32 {
        if (input.read_key_stroke)(input, &mut key) != EFI_SUCCESS {
            break;
        }
        if key.scan_code == SCAN_ESC || key.unicode_char == 0x001B {
            event = BootKeyEvent::Esc;
        } else if key.scan_code == SCAN_F2 {
            event = BootKeyEvent::RefreshHwDump;
        } else if key.scan_code == SCAN_F8 {
            event = BootKeyEvent::FaultBp;
        } else if key.scan_code == SCAN_F9 {
            event = BootKeyEvent::FaultPanic;
        } else if key.scan_code == SCAN_DELETE
            || key.unicode_char == 0x0008
            || key.unicode_char == 0x007F
        {
            event = BootKeyEvent::FaultPf;
        }
    }
    event
}

/// Sucht die physische Adresse der ACPI-RSDP-Tabelle (2.0+ bevorzugt, 1.0 als Fallback).
///
/// # Safety
/// `st` muss eine gültige `EFI_SYSTEM_TABLE` sein.
pub unsafe fn find_acpi_rsdp(st: &SystemTable) -> u64 {
    if st.configuration_table.is_null() || st.number_of_table_entries == 0 {
        return 0;
    }
    let entries =
        unsafe { core::slice::from_raw_parts(st.configuration_table, st.number_of_table_entries) };
    let mut fallback = 0u64;
    for entry in entries {
        if entry.vendor_guid == ACPI_20_TABLE_GUID && !entry.vendor_table.is_null() {
            return entry.vendor_table as u64;
        }
        if entry.vendor_guid == ACPI_TABLE_GUID && !entry.vendor_table.is_null() {
            fallback = entry.vendor_table as u64;
        }
    }
    fallback
}

/// Sucht die physische Adresse der SMBIOS-Tabelle (3.x bevorzugt, 2.x als Fallback).
///
/// # Safety
/// `st` muss eine gültige `EFI_SYSTEM_TABLE` sein.
pub unsafe fn find_smbios_table(st: &SystemTable) -> u64 {
    if st.configuration_table.is_null() || st.number_of_table_entries == 0 {
        return 0;
    }
    let entries =
        unsafe { core::slice::from_raw_parts(st.configuration_table, st.number_of_table_entries) };
    let mut fallback = 0u64;
    for entry in entries {
        if entry.vendor_guid == SMBIOS3_TABLE_GUID && !entry.vendor_table.is_null() {
            return entry.vendor_table as u64;
        }
        if entry.vendor_guid == SMBIOS_TABLE_GUID && !entry.vendor_table.is_null() {
            fallback = entry.vendor_table as u64;
        }
    }
    fallback
}

/// Prüft nicht-blockierend, ob `Esc` gedrückt wurde (PS/2-Scancode `0x17` oder ASCII `0x1B`).
///
/// # Safety
/// `con_in` muss null oder ein gültiger Zeiger auf `EFI_SIMPLE_TEXT_INPUT_PROTOCOL` sein.
#[allow(dead_code)]
pub unsafe fn poll_esc_pressed(con_in: *mut SimpleTextInputProtocol) -> bool {
    unsafe { poll_boot_key(con_in) == BootKeyEvent::Esc }
}

/// Wartet blockierend, bis der Benutzer eine beliebige Taste drückt.
///
/// # Safety
/// `boot_services` und `con_in` müssen gültige Zeiger aus der aktiven
/// `EFI_SYSTEM_TABLE` (vor `ExitBootServices`) sein.
#[allow(dead_code)]
pub unsafe fn wait_for_keypress(
    boot_services: *mut BootServices,
    con_in: *mut SimpleTextInputProtocol,
) -> Option<InputKey> {
    let input = unsafe { con_in.as_mut() }?;
    let mut key = InputKey::default();

    // Bereits gepufferte Tasten (z. B. Option-/Enter-Taste vom Bootmenü) verwerfen.
    while (input.read_key_stroke)(input, &mut key) == EFI_SUCCESS {}

    let bs = unsafe { boot_services.as_ref() };
    let can_wait_event = !input.wait_for_key.is_null()
        && bs.is_some_and(|b| {
            (b.hdr.header_size as usize)
                >= offset_of!(BootServices, wait_for_event) + core::mem::size_of::<usize>()
        });

    loop {
        if can_wait_event {
            if let Some(b) = bs {
                let mut index: usize = 0;
                let events = [input.wait_for_key];
                let wait_status = (b.wait_for_event)(1, events.as_ptr(), &mut index);
                if wait_status == EFI_SUCCESS
                    && (input.read_key_stroke)(input, &mut key) == EFI_SUCCESS
                {
                    return Some(key);
                }
            }
        } else {
            let status = (input.read_key_stroke)(input, &mut key);
            if status == EFI_SUCCESS {
                return Some(key);
            }
            if status != EFI_NOT_READY {
                return None;
            }
            unsafe { stall_us(boot_services, 20_000) };
        }
    }
}

/// Liefert die Roh-Adresse von `EFI_RUNTIME_SERVICES::GetVariable` (`0`, falls nicht verfügbar).
///
/// Prüft bewusst gegen `0x60` (Ende von `SetVariable`), damit auch ältere
/// Apple-EFIs (`UEFI 0x0001000A` ohne `QueryVariableInfo`) weiter funktionieren.
///
/// # Safety
/// `runtime_services` muss null oder ein gültiger Zeiger auf `EFI_RUNTIME_SERVICES` sein.
pub unsafe fn runtime_get_variable_addr(runtime_services: *mut RuntimeServices) -> u64 {
    let Some(rt) = (unsafe { runtime_services.as_ref() }) else {
        return 0;
    };
    let min_rt = offset_of!(RuntimeServices, set_variable) + core::mem::size_of::<usize>();
    if (rt.hdr.header_size as usize) < min_rt {
        return 0;
    }
    rt.get_variable as usize as u64
}

/// Liefert die Roh-Adresse von `EFI_RUNTIME_SERVICES::SetVariable` (`0`, falls nicht verfügbar).
///
/// Prüft bewusst gegen das Ende von `SetVariable`, damit auch ältere
/// Apple-EFIs (`UEFI 0x0001000A` ohne `QueryVariableInfo`) weiter funktionieren.
///
/// # Safety
/// `runtime_services` muss null oder ein gültiger Zeiger auf `EFI_RUNTIME_SERVICES` sein.
#[cfg(target_pointer_width = "64")]
pub unsafe fn runtime_set_variable_addr(runtime_services: *mut RuntimeServices) -> u64 {
    let Some(rt) = (unsafe { runtime_services.as_ref() }) else {
        return 0;
    };
    let min_rt = offset_of!(RuntimeServices, set_variable) + core::mem::size_of::<usize>();
    if (rt.hdr.header_size as usize) < min_rt {
        return 0;
    }
    rt.set_variable as usize as u64
}

/// Fragt über `EFI_RUNTIME_SERVICES::QueryVariableInfo` (UEFI 2.0+) Kapazität und
/// freien Speicher des NVRAM-Variable-Stores für die angegebenen `attributes` ab.
///
/// # Safety
/// `runtime_services` muss null oder ein gültiger Zeiger auf `EFI_RUNTIME_SERVICES` sein.
pub unsafe fn query_variable_info(
    runtime_services: *mut RuntimeServices,
    attributes: u32,
) -> QueryVarInfoResult {
    let Some(rt) = (unsafe { runtime_services.as_ref() }) else {
        return QueryVarInfoResult::Unavailable;
    };
    // `QueryVariableInfo` existiert erst ab UEFI 2.0 (`header_size >= 136`, Offset `0x80`).
    if rt.hdr.revision < 0x0002_0000
        || (rt.hdr.header_size as usize) < core::mem::size_of::<RuntimeServices>()
    {
        return QueryVarInfoResult::Unavailable;
    }
    let mut max_storage: u64 = 0;
    let mut remaining_storage: u64 = 0;
    let mut max_variable: u64 = 0;
    let status = (rt.query_variable_info)(
        attributes,
        &mut max_storage,
        &mut remaining_storage,
        &mut max_variable,
    );
    if status == EFI_SUCCESS {
        QueryVarInfoResult::Ok {
            max_storage,
            remaining_storage,
            max_variable,
        }
    } else {
        QueryVarInfoResult::Failed(status)
    }
}

/// Liest die aktuelle Firmware-Uhrzeit (`EFI_RUNTIME_SERVICES::GetTime`).
///
/// # Safety
/// `runtime_services` muss null oder ein gültiger Zeiger auf `EFI_RUNTIME_SERVICES` sein.
pub unsafe fn read_efi_time(runtime_services: *mut RuntimeServices) -> Option<EfiTime> {
    let rt = unsafe { runtime_services.as_ref() }?;
    let min_rt = offset_of!(RuntimeServices, get_time) + core::mem::size_of::<usize>();
    if (rt.hdr.header_size as usize) < min_rt {
        return None;
    }
    let mut time = EfiTime::default();
    if (rt.get_time)(&mut time, core::ptr::null_mut()) == EFI_SUCCESS && time.year >= 2000 {
        Some(time)
    } else {
        None
    }
}

/// Schreibt eine Log-Datei auf das Boot-Volume (`loaded_image.device_handle`)
/// und ersetzt eine bereits vorhandene Datei gleichen Namens.
///
/// # Safety
/// `image_handle`, `boot_services` müssen vor `ExitBootServices` gültig sein und
/// `filename_utf16` muss nullterminiertes UTF-16 sein.
pub unsafe fn write_boot_log(
    image_handle: Handle,
    boot_services: *mut BootServices,
    filename_utf16: *const u16,
    content: &[u8],
) -> BootLogStatus {
    unsafe { write_boot_log_opts(image_handle, boot_services, filename_utf16, content, true) }
}

/// Schreibt eine Log-Datei auf das Boot-Volume (`loaded_image.device_handle`).
///
/// Bei `overwrite_existing == false` (eindeutig zeitgestempelte `*-boot.log`-Dateien)
/// entfällt der vorgeschaltete `Open(READ|WRITE)`+`Delete`-Suchlauf über das gesamte
/// FAT32-Root-Verzeichnis. Zudem wird vor `Close()` kein redundantes `Flush()` mehr
/// aufgerufen: `EFI_FILE_PROTOCOL.Close()` flusht laut UEFI-Spezifikation §13.5 alle
/// Daten- und FAT-Metadaten bereits einmalig und vermeidet den 70-s-Doppel-Flush-Hänger
/// auf Apple EFI `0x0001000A` (`MacBook5,2` / Nvidia MCP79 USB-2.0).
///
/// # Safety
/// `image_handle`, `boot_services` müssen vor `ExitBootServices` gültig sein und
/// `filename_utf16` muss nullterminiertes UTF-16 sein.
pub unsafe fn write_boot_log_opts(
    image_handle: Handle,
    boot_services: *mut BootServices,
    filename_utf16: *const u16,
    content: &[u8],
    overwrite_existing: bool,
) -> BootLogStatus {
    let Some(bs) = (unsafe { boot_services.as_ref() }) else {
        return BootLogStatus::Unavailable;
    };
    if image_handle.is_null()
        || filename_utf16.is_null()
        || (bs.hdr.header_size as usize) < core::mem::size_of::<BootServices>()
    {
        return BootLogStatus::Unavailable;
    }

    let mut li_ptr: *mut c_void = core::ptr::null_mut();
    let status = (bs.handle_protocol)(image_handle, &LOADED_IMAGE_PROTOCOL_GUID, &mut li_ptr);
    if status != EFI_SUCCESS || li_ptr.is_null() {
        return BootLogStatus::LoadedImageFailed(status);
    }
    let li = unsafe { &*(li_ptr as *const LoadedImageProtocol) };
    if li.device_handle.is_null() {
        return BootLogStatus::FileSystemFailed(EFI_NOT_FOUND);
    }

    let mut fs_ptr: *mut c_void = core::ptr::null_mut();
    let status = (bs.handle_protocol)(
        li.device_handle,
        &SIMPLE_FILE_SYSTEM_PROTOCOL_GUID,
        &mut fs_ptr,
    );
    if status != EFI_SUCCESS || fs_ptr.is_null() {
        return BootLogStatus::FileSystemFailed(status);
    }
    let fs = unsafe { &mut *(fs_ptr as *mut SimpleFileSystemProtocol) };

    let mut root: *mut FileProtocol = core::ptr::null_mut();
    let status = (fs.open_volume)(fs, &mut root);
    if status != EFI_SUCCESS || root.is_null() {
        return BootLogStatus::OpenVolumeFailed(status);
    }
    let root_ref = unsafe { &mut *root };

    let mut file: *mut FileProtocol = core::ptr::null_mut();
    if overwrite_existing
        && (root_ref.open)(
            root_ref,
            &mut file,
            filename_utf16,
            EFI_FILE_MODE_READ | EFI_FILE_MODE_WRITE,
            0,
        ) == EFI_SUCCESS
        && !file.is_null()
    {
        // Vorhandene Datei löschen, damit kürzere Überschreibungen (z. B. `hardware.yaml`)
        // niemals alte Rest-Bytes am Dateiende stehen lassen (`Delete` schließt das Handle).
        let old_ref = unsafe { &mut *file };
        let _ = (old_ref.delete)(old_ref);
        file = core::ptr::null_mut();
    }
    let status = (root_ref.open)(
        root_ref,
        &mut file,
        filename_utf16,
        EFI_FILE_MODE_READ | EFI_FILE_MODE_WRITE | EFI_FILE_MODE_CREATE,
        0,
    );
    if status != EFI_SUCCESS || file.is_null() {
        let _ = (root_ref.close)(root_ref);
        return BootLogStatus::OpenFileFailed(status);
    }

    let file_ref = unsafe { &mut *file };
    let mut write_len = content.len();
    let w_status = (file_ref.write)(file_ref, &mut write_len, content.as_ptr() as *const c_void);
    let _ = (file_ref.close)(file_ref);
    let _ = (root_ref.close)(root_ref);

    if w_status == EFI_SUCCESS {
        BootLogStatus::Written
    } else {
        BootLogStatus::WriteFailed(w_status)
    }
}

/// Liest rein lesend die ersten Bytes einer Datei vom Boot-Volume (`loaded_image.device_handle`).
///
/// # Safety
/// `image_handle` und `boot_services` müssen vor `ExitBootServices` gültig sein;
/// `filename_utf16` muss nullterminiertes UTF-16 sein.
pub unsafe fn read_boot_file_prefix(
    image_handle: Handle,
    boot_services: *mut BootServices,
    filename_utf16: *const u16,
    out: &mut [u8],
) -> Option<usize> {
    let bs = unsafe { boot_services.as_ref() }?;
    if image_handle.is_null()
        || filename_utf16.is_null()
        || out.is_empty()
        || (bs.hdr.header_size as usize) < core::mem::size_of::<BootServices>()
    {
        return None;
    }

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
    let open_st = (root_ref.open)(root_ref, &mut file, filename_utf16, EFI_FILE_MODE_READ, 0);
    if open_st != EFI_SUCCESS || file.is_null() {
        let _ = (root_ref.close)(root_ref);
        return None;
    }
    let file_ref = unsafe { &mut *file };
    let mut read_len = out.len();
    let r_st = (file_ref.read)(file_ref, &mut read_len, out.as_mut_ptr() as *mut c_void);
    let _ = (file_ref.close)(file_ref);
    let _ = (root_ref.close)(root_ref);
    if r_st == EFI_SUCCESS && read_len > 0 {
        Some(read_len.min(out.len()))
    } else {
        None
    }
}

/// Alloziert `pages` 4-KiB-Seiten unterhalb von 4 GiB (`EfiLoaderData`, kompatibel mit
/// `BOOTIA32.EFI` und `ZoneDma32`).
///
/// # Safety
/// `boot_services` muss ein gültiger Zeiger auf die aktive
/// `EFI_BOOT_SERVICES`-Tabelle (vor `ExitBootServices`) sein.
pub unsafe fn allocate_pages_below_4g(
    boot_services: *mut BootServices,
    pages: usize,
) -> Option<u64> {
    let bs = unsafe { boot_services.as_ref() }?;
    let min_bs = offset_of!(BootServices, free_pages) + core::mem::size_of::<usize>();
    if pages == 0 || (bs.hdr.header_size as usize) < min_bs {
        return None;
    }
    const EFI_ALLOCATE_MAX_ADDRESS: u32 = 1;
    let mut addr: u64 = 0xFFFF_FFFF;
    if (bs.allocate_pages)(EFI_ALLOCATE_MAX_ADDRESS, EFI_LOADER_DATA, pages, &mut addr)
        != EFI_SUCCESS
        || addr == 0
        || addr >= 0x1_0000_0000
    {
        return None;
    }
    Some(addr)
}

/// Alloziert `pages` 4-KiB-Seiten an beliebiger freier Adresse (z. B. für RAM-Backbuffer).
///
/// # Safety
/// `boot_services` muss ein gültiger Zeiger auf die aktive
/// `EFI_BOOT_SERVICES`-Tabelle (vor `ExitBootServices`) sein.
pub unsafe fn allocate_pages_any(boot_services: *mut BootServices, pages: usize) -> Option<u64> {
    let bs = unsafe { boot_services.as_ref() }?;
    let min_bs = offset_of!(BootServices, free_pages) + core::mem::size_of::<usize>();
    if pages == 0 || (bs.hdr.header_size as usize) < min_bs {
        return None;
    }
    let mut addr: u64 = 0;
    if (bs.allocate_pages)(EFI_ALLOCATE_ANY_PAGES, EFI_LOADER_DATA, pages, &mut addr) != EFI_SUCCESS
        || addr == 0
    {
        return None;
    }
    Some(addr)
}

/// Gibt zuvor über [`allocate_pages_any`] / [`allocate_pages_at`] reservierte Seiten wieder frei.
///
/// # Safety
/// `boot_services` muss ein gültiger Zeiger vor `ExitBootServices` sein; `addr` und `pages`
/// müssen zu einer aktiven Seitenallokation gehören.
pub unsafe fn free_pages_any(boot_services: *mut BootServices, addr: u64, pages: usize) {
    let Some(bs) = (unsafe { boot_services.as_ref() }) else {
        return;
    };
    let min_bs = offset_of!(BootServices, free_pages) + core::mem::size_of::<usize>();
    if addr == 0 || pages == 0 || (bs.hdr.header_size as usize) < min_bs {
        return;
    }
    let _ = (bs.free_pages)(addr, pages);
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
    let min_bs = offset_of!(BootServices, free_pool) + core::mem::size_of::<usize>();
    if (bs.hdr.header_size as usize) < min_bs {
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
    let min_bs = offset_of!(BootServices, free_pages) + core::mem::size_of::<usize>();
    if pages == 0 || (bs.hdr.header_size as usize) < min_bs {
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

/// Sucht das `EFI_PCI_IO_PROTOCOL` für eine bestimmte PCI-Adresse (`seg:bus:dev.func`).
///
/// # Safety
/// `boot_services` muss vor `ExitBootServices` gültig sein.
pub unsafe fn locate_pci_io_for_bdf(
    boot_services: *mut BootServices,
    seg: u16,
    bus: u8,
    dev: u8,
    func: u8,
) -> Option<*mut PciIoProtocol> {
    // SAFETY: Aufrufer garantiert Gültigkeit vor `ExitBootServices`.
    let bs = unsafe { boot_services.as_ref() }?;
    if (bs.hdr.header_size as usize) < core::mem::size_of::<BootServices>() {
        return None;
    }
    let mut count: usize = 0;
    let mut handles: *mut Handle = core::ptr::null_mut();
    let status = (bs.locate_handle_buffer)(
        EFI_LOCATE_BY_PROTOCOL,
        &PCI_IO_PROTOCOL_GUID,
        core::ptr::null_mut(),
        &mut count,
        &mut handles,
    );
    if status != EFI_SUCCESS || handles.is_null() || count == 0 {
        return None;
    }

    let mut found: Option<*mut PciIoProtocol> = None;
    for i in 0..count {
        // SAFETY: `handles` enthält `count` gültige UEFI-Handles.
        let handle = unsafe { *handles.add(i) };
        let mut iface: *mut c_void = core::ptr::null_mut();
        if (bs.handle_protocol)(handle, &PCI_IO_PROTOCOL_GUID, &mut iface) != EFI_SUCCESS
            || iface.is_null()
        {
            continue;
        }
        let pci_io = iface as *mut PciIoProtocol;
        let (mut s, mut b, mut d, mut f) = (0usize, 0usize, 0usize, 0usize);
        // SAFETY: `pci_io` ist ein gültiges `EFI_PCI_IO_PROTOCOL`.
        if unsafe { ((*pci_io).get_location)(pci_io, &mut s, &mut b, &mut d, &mut f) }
            == EFI_SUCCESS
            && s == seg as usize
            && b == bus as usize
            && d == dev as usize
            && f == func as usize
        {
            found = Some(pci_io);
            break;
        }
    }
    let _ = (bs.free_pool)(handles as *mut c_void);
    found
}

/// Alloziert einen kohärenten Bus-Master-DMA-Puffer über `EFI_PCI_IO_PROTOCOL`
/// (`AllocateBuffer` + `Map(CommonBuffer)`), damit auch bei aktivem Apple-EFI-VT-d
/// (IOMMU) eine gültige Geräte-DMA-Adresse vorliegt.
///
/// # Safety
/// `pci_io` muss ein gültiges `EFI_PCI_IO_PROTOCOL` vor `ExitBootServices` sein.
pub unsafe fn allocate_pci_dma_buffer(
    pci_io: *mut PciIoProtocol,
    pages: usize,
) -> Result<PciDmaBuffer, (usize, usize)> {
    if pci_io.is_null() || pages == 0 {
        return Err((EFI_NOT_FOUND, 0));
    }
    let mut host_addr: *mut c_void = core::ptr::null_mut();
    let status = unsafe {
        ((*pci_io).allocate_buffer)(
            pci_io,
            EFI_ALLOCATE_ANY_PAGES,
            EFI_BOOT_SERVICES_DATA,
            pages,
            &mut host_addr,
            0,
        )
    };
    if status != EFI_SUCCESS || host_addr.is_null() {
        return Err((status, 0));
    }
    let total_bytes = pages.saturating_mul(4096);
    // SAFETY: Der frisch allozierte Puffer gehört exklusiv dem Aufrufer.
    unsafe { core::ptr::write_bytes(host_addr as *mut u8, 0, total_bytes) };

    let mut mapped_bytes = total_bytes;
    let mut dma_addr: u64 = 0;
    let mut mapping: *mut c_void = core::ptr::null_mut();
    let map_status = unsafe {
        ((*pci_io).map)(
            pci_io,
            EFI_PCI_IO_OP_BUS_MASTER_COMMON_BUFFER,
            host_addr,
            &mut mapped_bytes,
            &mut dma_addr,
            &mut mapping,
        )
    };
    if map_status != EFI_SUCCESS || mapped_bytes < total_bytes || dma_addr == 0 {
        unsafe { ((*pci_io).free_buffer)(pci_io, pages, host_addr) };
        return Err((status, map_status));
    }

    Ok(PciDmaBuffer {
        pci_io,
        cpu_addr: host_addr as u64,
        dma_addr,
        pages,
        mapping,
    })
}

/// Hebt ein `EFI_PCI_IO_PROTOCOL`-DMA-Mapping auf und gibt den Puffer frei.
///
/// # Safety
/// `buf` muss von [`allocate_pci_dma_buffer`] stammen und darf nicht mehr per DMA genutzt werden.
pub unsafe fn free_pci_dma_buffer(buf: PciDmaBuffer) {
    if buf.pci_io.is_null() {
        return;
    }
    if !buf.mapping.is_null() {
        unsafe { ((*buf.pci_io).unmap)(buf.pci_io, buf.mapping) };
    }
    if buf.cpu_addr != 0 && buf.pages > 0 {
        unsafe { ((*buf.pci_io).free_buffer)(buf.pci_io, buf.pages, buf.cpu_addr as *mut c_void) };
    }
}

/// Gibt zuvor per `allocate_dma_pages` belegte Seiten wieder frei.
///
/// # Safety
/// `addr` muss von `allocate_dma_pages` mit derselben Seitenanzahl stammen und
/// darf nicht mehr von Hardware-DMA verwendet werden.
pub unsafe fn free_dma_pages(boot_services: *mut BootServices, addr: u64, pages: usize) {
    // SAFETY: Aufrufer garantiert Gültigkeit vor `ExitBootServices`.
    if let Some(bs) = unsafe { boot_services.as_ref() } {
        let min_bs = offset_of!(BootServices, free_pages) + core::mem::size_of::<usize>();
        if (bs.hdr.header_size as usize) >= min_bs && addr != 0 && pages > 0 {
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
        let min_bs = offset_of!(BootServices, stall) + core::mem::size_of::<usize>();
        if (bs.hdr.header_size as usize) >= min_bs {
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

// Compile-Time-Prüfung der kritischen UEFI-Spec-Offsets (x86_64).
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(offset_of!(BootServices, exit_boot_services) == 0xE8);
    assert!(offset_of!(BootServices, stall) == 0xF8);
    assert!(offset_of!(FileProtocol, read) == 0x20);
    assert!(offset_of!(FileProtocol, get_info) == 0x40);
};

/// Alloziert `pages` 4-KiB-Seiten an einer festen physischen Wunschadresse.
///
/// # Safety
/// `boot_services` muss vor `ExitBootServices` gültig sein.
pub unsafe fn allocate_pages_at(
    boot_services: *mut BootServices,
    phys_addr: u64,
    pages: usize,
) -> Option<u64> {
    let bs = unsafe { boot_services.as_ref()? };
    if pages == 0 {
        return None;
    }
    let mut addr = phys_addr;
    let status = (bs.allocate_pages)(EFI_ALLOCATE_ADDRESS, EFI_LOADER_DATA, pages, &mut addr);
    if status == EFI_SUCCESS {
        Some(addr)
    } else {
        None
    }
}

/// Liest eine Datei vom Boot-Volume (FAT32-ESP) in frisch allozierte `EfiLoaderData`-Seiten.
///
/// Ruft während des Lesens in 64-KiB-Blöcken `on_pump()` auf, damit das
/// Hintergrund-Audio (`Ring-DMA`) beim Laden des Kernels nicht leerläuft.
///
/// # Safety
/// `image_handle` und `boot_services` müssen vor `ExitBootServices` gültig sein,
/// `path_utf16` muss eine nullterminierte UTF-16LE-Pfadangabe sein.
pub unsafe fn read_boot_file_to_pages(
    image_handle: Handle,
    boot_services: *mut BootServices,
    path_utf16: *const u16,
    mut on_pump: impl FnMut(),
) -> Result<(u64, usize, usize), Status> {
    let Some(bs) = (unsafe { boot_services.as_ref() }) else {
        return Err(EFI_NOT_FOUND);
    };
    if image_handle.is_null() || path_utf16.is_null() {
        return Err(EFI_NOT_FOUND);
    }

    let mut li_ptr: *mut c_void = core::ptr::null_mut();
    let status = (bs.handle_protocol)(image_handle, &LOADED_IMAGE_PROTOCOL_GUID, &mut li_ptr);
    if status != EFI_SUCCESS || li_ptr.is_null() {
        return Err(status);
    }
    let li = unsafe { &*(li_ptr as *const LoadedImageProtocol) };
    if li.device_handle.is_null() {
        return Err(EFI_NOT_FOUND);
    }

    let mut fs_ptr: *mut c_void = core::ptr::null_mut();
    let status = (bs.handle_protocol)(
        li.device_handle,
        &SIMPLE_FILE_SYSTEM_PROTOCOL_GUID,
        &mut fs_ptr,
    );
    if status != EFI_SUCCESS || fs_ptr.is_null() {
        return Err(status);
    }
    let fs = unsafe { &mut *(fs_ptr as *mut SimpleFileSystemProtocol) };

    let mut root: *mut FileProtocol = core::ptr::null_mut();
    let status = (fs.open_volume)(fs, &mut root);
    if status != EFI_SUCCESS || root.is_null() {
        return Err(status);
    }
    let root_ref = unsafe { &mut *root };

    let mut file: *mut FileProtocol = core::ptr::null_mut();
    let status = (root_ref.open)(root_ref, &mut file, path_utf16, EFI_FILE_MODE_READ, 0);
    if status != EFI_SUCCESS || file.is_null() {
        let _ = (root_ref.close)(root_ref);
        return Err(status);
    }
    let file_ref = unsafe { &mut *file };

    let mut info_buf = [0u8; 512];
    let mut info_len = info_buf.len();
    let gi_status = (file_ref.get_info)(
        file_ref,
        &FILE_INFO_GUID,
        &mut info_len,
        info_buf.as_mut_ptr() as *mut c_void,
    );
    if gi_status != EFI_SUCCESS || info_len < core::mem::size_of::<FileInfoHeader>() {
        let _ = (file_ref.close)(file_ref);
        let _ = (root_ref.close)(root_ref);
        return Err(gi_status);
    }
    let info = unsafe { &*(info_buf.as_ptr() as *const FileInfoHeader) };
    let file_size = info.file_size as usize;
    if file_size == 0 {
        let _ = (file_ref.close)(file_ref);
        let _ = (root_ref.close)(root_ref);
        return Err(EFI_NOT_FOUND);
    }

    let pages = file_size.div_ceil(4096);
    let Some(buf_addr) = (unsafe { allocate_pages_any(boot_services, pages) }) else {
        let _ = (file_ref.close)(file_ref);
        let _ = (root_ref.close)(root_ref);
        return Err(EFI_BUFFER_TOO_SMALL);
    };

    let mut total_read = 0usize;
    const CHUNK: usize = 512 * 1024;
    while total_read < file_size {
        on_pump();
        let remaining = file_size - total_read;
        let mut req = remaining.min(CHUNK);
        let dst = (buf_addr as *mut u8).wrapping_add(total_read) as *mut c_void;
        let r_status = (file_ref.read)(file_ref, &mut req, dst);
        if r_status != EFI_SUCCESS {
            let _ = (bs.free_pages)(buf_addr, pages);
            let _ = (file_ref.close)(file_ref);
            let _ = (root_ref.close)(root_ref);
            return Err(r_status);
        }
        if req == 0 {
            break;
        }
        total_read += req;
    }

    let _ = (file_ref.close)(file_ref);
    let _ = (root_ref.close)(root_ref);
    Ok((buf_addr, total_read, pages))
}

/// Liest die aktuelle UEFI-Memory-Map in einen vorallozierten Puffer.
///
/// Liefert `(map_len, map_key, desc_size, desc_version)`.
///
/// # Safety
/// `boot_services` muss vor `ExitBootServices` gültig sein; `buf_ptr` muss auf
/// mindestens `buf_cap` Bytes beschreibbaren Speicher zeigen.
pub unsafe fn get_memory_map_raw(
    boot_services: *mut BootServices,
    buf_ptr: *mut u8,
    buf_cap: usize,
) -> Result<(usize, usize, usize, u32), Status> {
    let Some(bs) = (unsafe { boot_services.as_ref() }) else {
        return Err(EFI_NOT_FOUND);
    };
    let mut map_size = buf_cap;
    let mut map_key = 0usize;
    let mut desc_size = 0usize;
    let mut desc_version = 0u32;
    let status = (bs.get_memory_map)(
        &mut map_size,
        buf_ptr as *mut MemoryDescriptor,
        &mut map_key,
        &mut desc_size,
        &mut desc_version,
    );
    if status == EFI_SUCCESS {
        Ok((map_size, map_key, desc_size, desc_version))
    } else {
        Err(status)
    }
}

/// Generischer Header jedes UEFI-`EFI_DEVICE_PATH_PROTOCOL`-Nodes (`4 B`, byte-aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DevicePathProtocolHeader {
    pub dp_type: u8,
    pub sub_type: u8,
    pub length: [u8; 2],
}

impl DevicePathProtocolHeader {
    /// Liest den 4-Byte-Header sicher aus einem unaligned Byte-Slice.
    #[inline]
    pub const fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < 4 {
            return None;
        }
        Some(Self {
            dp_type: b[0],
            sub_type: b[1],
            length: [b[2], b[3]],
        })
    }

    /// Dekodiert die Node-Länge in Bytes (Little-Endian).
    #[inline]
    pub const fn node_len(self) -> usize {
        u16::from_le_bytes(self.length) as usize
    }

    /// Liefert `true`, falls der End-Node des gesamten DevicePath (`0x7F/0xFF`) erreicht ist.
    #[inline]
    pub const fn is_end_entire(self) -> bool {
        self.dp_type == 0x7F && self.sub_type == 0xFF
    }
}

/// Maximal zulässige DevicePath-Nodes beim Traversal (Schutz gegen kaputte Firmware-Ketten).
const MAX_DEVICE_PATH_NODES: usize = 64;
/// Maximale Gesamtgröße eines UEFI-DevicePath-Blobs beim Auslesen (`4 KiB`).
const MAX_DEVICE_PATH_BYTES: usize = 4096;

/// Extrahiert `(unique_guid, start_lba)` aus einem rohen UEFI-`EFI_DEVICE_PATH_PROTOCOL`-Puffer,
/// sobald ein Media-Hard-Drive-Node (`0x04/0x01`) im GPT-Format (`0x02`) mit 128-Bit-GUID-Signatur
/// (`0x02`) erreicht wird.
///
/// Rein byte-basiert ohne `usize`-Pointer-Annahmen (identisch für `BOOTIA32.EFI` und `BOOTX64.EFI`).
pub fn parse_gpt_harddrive_dp(bytes: &[u8]) -> Option<([u8; 16], u64)> {
    let mut offset = 0usize;
    for _ in 0..MAX_DEVICE_PATH_NODES {
        let Some(hdr) = DevicePathProtocolHeader::from_bytes(&bytes[offset..]) else {
            break;
        };
        let dp_len = hdr.node_len();
        if dp_len < 4 || offset.saturating_add(dp_len) > bytes.len() {
            break;
        }
        if hdr.is_end_entire() {
            break;
        }
        if hdr.dp_type == 0x04 && hdr.sub_type == 0x01 && dp_len >= 42 {
            let node = &bytes[offset..offset + dp_len];
            if node[40] == 0x02 && node[41] == 0x02 {
                let start_lba = u64::from_le_bytes([
                    node[8], node[9], node[10], node[11], node[12], node[13], node[14], node[15],
                ]);
                let mut unique_guid = [0u8; 16];
                unique_guid.copy_from_slice(&node[24..40]);
                return Some((unique_guid, start_lba));
            }
        }
        offset += dp_len;
    }
    None
}

/// Liest über `LoadedImage::device_handle` und `EFI_DEVICE_PATH_PROTOCOL` die GPT-`UniquePartitionGUID`
/// sowie die Start-LBA der tatsächlich gebooteten Partition aus (`0` USB-/Storage-Treibercode).
///
/// Liefert bei Fehlern oder Non-GPT-Bootmedien sauber `([0u8; 16], 0)` für den Fallback im VFS-Server.
///
/// # Safety
/// `image_handle` und `boot_services` müssen vor `ExitBootServices` gültig sein.
pub unsafe fn query_boot_partition_hint(
    image_handle: Handle,
    boot_services: *mut BootServices,
) -> ([u8; 16], u64) {
    let Some(bs) = (unsafe { boot_services.as_ref() }) else {
        return ([0; 16], 0);
    };
    let min_bs = offset_of!(BootServices, handle_protocol) + core::mem::size_of::<usize>();
    if image_handle.is_null() || (bs.hdr.header_size as usize) < min_bs {
        return ([0; 16], 0);
    }

    let mut li_ptr: *mut c_void = core::ptr::null_mut();
    if (bs.handle_protocol)(image_handle, &LOADED_IMAGE_PROTOCOL_GUID, &mut li_ptr) != EFI_SUCCESS
        || li_ptr.is_null()
    {
        return ([0; 16], 0);
    }
    let li = unsafe { &*(li_ptr as *const LoadedImageProtocol) };
    if li.device_handle.is_null() {
        return ([0; 16], 0);
    }

    let mut dp_ptr: *mut c_void = core::ptr::null_mut();
    if (bs.handle_protocol)(li.device_handle, &DEVICE_PATH_PROTOCOL_GUID, &mut dp_ptr)
        != EFI_SUCCESS
        || dp_ptr.is_null()
    {
        return ([0; 16], 0);
    }

    let base = dp_ptr as *const u8;
    let mut total_len = 0usize;
    for _ in 0..MAX_DEVICE_PATH_NODES {
        if total_len.saturating_add(4) > MAX_DEVICE_PATH_BYTES {
            break;
        }
        let raw_hdr = unsafe { core::slice::from_raw_parts(base.add(total_len), 4) };
        let Some(hdr) = DevicePathProtocolHeader::from_bytes(raw_hdr) else {
            break;
        };
        let dp_len = hdr.node_len();
        if dp_len < 4 || total_len.saturating_add(dp_len) > MAX_DEVICE_PATH_BYTES {
            break;
        }
        total_len += dp_len;
        if hdr.is_end_entire() {
            break;
        }
    }
    if total_len < 4 {
        return ([0; 16], 0);
    }
    let bytes = unsafe { core::slice::from_raw_parts(base, total_len) };
    parse_gpt_harddrive_dp(bytes).unwrap_or(([0; 16], 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn append_gpt_hd_node(
        buf: &mut [u8],
        pos: &mut usize,
        part_num: u32,
        start_lba: u64,
        size_lba: u64,
        guid: &[u8; 16],
        part_fmt: u8,
        sig_type: u8,
    ) {
        let p = *pos;
        buf[p] = 0x04;
        buf[p + 1] = 0x01;
        buf[p + 2..p + 4].copy_from_slice(&42u16.to_le_bytes());
        buf[p + 4..p + 8].copy_from_slice(&part_num.to_le_bytes());
        buf[p + 8..p + 16].copy_from_slice(&start_lba.to_le_bytes());
        buf[p + 16..p + 24].copy_from_slice(&size_lba.to_le_bytes());
        buf[p + 24..p + 40].copy_from_slice(guid);
        buf[p + 40] = part_fmt;
        buf[p + 41] = sig_type;
        *pos += 42;
    }

    fn append_end_node(buf: &mut [u8], pos: &mut usize, sub_type: u8) {
        let p = *pos;
        buf[p] = 0x7F;
        buf[p + 1] = sub_type;
        buf[p + 2..p + 4].copy_from_slice(&4u16.to_le_bytes());
        *pos += 4;
    }

    #[test]
    fn parses_pci_usb_gpt_harddrive_device_path() {
        let expected_guid = [
            0x16, 0x78, 0x19, 0xA4, 0xAD, 0x64, 0x16, 0x4D, 0xB3, 0xAA, 0xF8, 0x12, 0x34, 0x56,
            0x78, 0x9A,
        ];
        let mut dp = [0u8; 128];
        let mut pos = 0usize;
        // ACPI PciRoot (12 B)
        dp[pos] = 0x02;
        dp[pos + 1] = 0x01;
        dp[pos + 2..pos + 4].copy_from_slice(&12u16.to_le_bytes());
        pos += 12;
        // PCI (6 B)
        dp[pos] = 0x01;
        dp[pos + 1] = 0x01;
        dp[pos + 2..pos + 4].copy_from_slice(&6u16.to_le_bytes());
        pos += 6;
        // Messaging USB (6 B)
        dp[pos] = 0x03;
        dp[pos + 1] = 0x05;
        dp[pos + 2..pos + 4].copy_from_slice(&6u16.to_le_bytes());
        pos += 6;
        // HardDrive Media GPT Node (42 B)
        append_gpt_hd_node(
            &mut dp,
            &mut pos,
            2,
            129_024,
            126_976,
            &expected_guid,
            0x02,
            0x02,
        );
        // End Entire Device Path
        append_end_node(&mut dp, &mut pos, 0xFF);

        assert_eq!(
            parse_gpt_harddrive_dp(&dp[..pos]),
            Some((expected_guid, 129_024))
        );
    }

    #[test]
    fn rejects_mbr_short_truncated_and_overlong_device_paths() {
        let guid = [0xAAu8; 16];
        let mut dp = [0u8; 512];

        // 1. MBR-HD-Node (`partition_format = 0x01`, `signature_type = 0x01`) ignorieren
        let mut pos = 0usize;
        append_gpt_hd_node(&mut dp, &mut pos, 1, 2048, 4096, &guid, 0x01, 0x01);
        append_end_node(&mut dp, &mut pos, 0xFF);
        assert_eq!(parse_gpt_harddrive_dp(&dp[..pos]), None);

        // 2. End-Node vor HD-Node beendet Traversal sofort
        pos = 0;
        append_end_node(&mut dp, &mut pos, 0xFF);
        append_gpt_hd_node(&mut dp, &mut pos, 1, 2048, 4096, &guid, 0x02, 0x02);
        assert_eq!(parse_gpt_harddrive_dp(&dp[..pos]), None);

        // 3. Zu kurzer Node (`len < 4` oder `len < 42` bei HD) wird sicher verworfen
        assert_eq!(parse_gpt_harddrive_dp(&[0x04, 0x01, 0x03, 0x00]), None);
        assert_eq!(
            parse_gpt_harddrive_dp(&[0x04, 0x01, 0x10, 0x00, 0, 0, 0, 0]),
            None
        );

        // 4. Fehlender End-Node ohne HD-Node crasht nicht
        let no_end = [0x01, 0x01, 0x06, 0x00, 0x00, 0x1D];
        assert_eq!(parse_gpt_harddrive_dp(&no_end), None);

        // 5. End-This-Instance (0x7F/0x01) überqueren
        pos = 0;
        append_end_node(&mut dp, &mut pos, 0x01);
        append_gpt_hd_node(&mut dp, &mut pos, 3, 258_048, 1024, &guid, 0x02, 0x02);
        append_end_node(&mut dp, &mut pos, 0xFF);
        assert_eq!(parse_gpt_harddrive_dp(&dp[..pos]), Some((guid, 258_048)));

        // 6. Node-Deckel (64 Nodes) stoppt vor Node #65
        pos = 0;
        for _ in 0..MAX_DEVICE_PATH_NODES {
            dp[pos] = 0x01;
            dp[pos + 1] = 0x01;
            dp[pos + 2..pos + 4].copy_from_slice(&6u16.to_le_bytes());
            pos += 6;
        }
        append_gpt_hd_node(&mut dp, &mut pos, 1, 2048, 4096, &guid, 0x02, 0x02);
        append_end_node(&mut dp, &mut pos, 0xFF);
        assert_eq!(parse_gpt_harddrive_dp(&dp[..pos]), None);
    }
}
