//! Gemeinsamer `#![forbid(unsafe_code)]`-Userspace-ABI-Vertrag zwischen `ferrum-kernel`
//! und allen Ring-3-Utilities (`ferrum-user-rt`, `coreutils`, `fsutils`, `kbdutils`, `hudutils`).
//!
//! Definiert:
//! - Standard-Handle-Slots (`CAP_*`) und signierte Capability-Bitmasken (`CAP_BIT_*` in `APP1`)
//! - Das `discovery`-Protokoll (`CommandDescriptor`, `128 B`, padding-frei)
//! - Sämtliche `Phase-A`-`KernelService`-Gateway-Op-Codes („Pseudo-Inboxes“)
//! - `ExecArgsHeader` für die `Parked`-kompatible Übergabe von `verb`, `args` und `cwd`

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod wire;

/// Protokollversion für [`CommandDescriptor`].
pub const DISCOVERY_ABI_VERSION: u8 = 1;

/// Konventioneller Name des standardisierten Discovery-Applets in `APP1`.
pub const DISCOVER_APPLET_NAME: &str = "__discover";

/// Maximale Anzahl `CommandDescriptor`-Einträge pro `4-KiB`-`OP_DISCOVER_BATCH`-Lease (`32 × 128 B`).
pub const MAX_DISCOVER_BATCH: usize = 32;

/// Maximale Byte-Länge eines Befehls-Argument-Buffers (`OP_EXEC_GET_ARGS`).
pub const MAX_EXEC_ARGS_BYTES: usize = 512;

/// Feste Handle-Slots für Ring-3-Utility-Applets (No Ambient Authority: nicht angeforderte
/// Slots bleiben `HandleEntry::Empty`!).
pub const CAP_STDIO: u32 = 0;
pub const CAP_TTY_OUT: u32 = CAP_STDIO;
pub const CAP_MEM_RO: u32 = 1;
pub const CAP_CLOCK_PAGE: u32 = 2;
pub const CAP_SYSINFO: u32 = 3;
pub const CAP_SESSION_CTRL: u32 = 4;
pub const CAP_VFS: u32 = 5;
pub const CAP_KBD: u32 = 6;
pub const CAP_HUD: u32 = 7;
pub const CAP_POWER: u32 = 8;
pub const CAP_DISCOVERY: u32 = 9;
pub const CAP_VFS_CHDIR: u32 = 10;
pub const CAP_VFS_ADMIN: u32 = 11;
pub const CAP_PROC: u32 = 12;
pub const CAP_HW: u32 = 13;
pub const CAP_CPU_INSPECT: u32 = 14;

/// Capability-Bitmasken für `AppletEntry.required_caps: u32` (durch Ed25519 `SIG1` geschützt!).
pub const CAP_BIT_TTY_OUT: u32 = 1 << 0;
pub const CAP_BIT_MEM_RO: u32 = 1 << 1;
pub const CAP_BIT_CLOCK_PAGE: u32 = 1 << 2;
pub const CAP_BIT_SYSINFO_RO: u32 = 1 << 3;
pub const CAP_BIT_TTY_CTRL: u32 = 1 << 4;
pub const CAP_BIT_VFS_RO: u32 = 1 << 5;
pub const CAP_BIT_VFS_CHDIR: u32 = 1 << 6;
pub const CAP_BIT_VFS_RW: u32 = 1 << 7;
pub const CAP_BIT_VFS_ADMIN: u32 = 1 << 8;
pub const CAP_BIT_KBD_RO: u32 = 1 << 9;
pub const CAP_BIT_KBD_CTRL: u32 = 1 << 10;
pub const CAP_BIT_HUD_RO: u32 = 1 << 11;
pub const CAP_BIT_HUD_CTRL: u32 = 1 << 12;
pub const CAP_BIT_POWER_CTRL: u32 = 1 << 13;
pub const CAP_BIT_BENCH: u32 = 1 << 14;
pub const CAP_BIT_DISCOVERY: u32 = 1 << 15;
pub const CAP_BIT_PROC_RO: u32 = 1 << 16;
pub const CAP_BIT_PROC_CTRL: u32 = 1 << 17;
pub const CAP_BIT_HW_RO: u32 = 1 << 18;
pub const CAP_BIT_HW_CTRL: u32 = 1 << 19;
pub const CAP_BIT_CPU_RO: u32 = 1 << 20;
/// Exklusive SSD-Installer-Capability (`0x0020_0000`, nur für USB-exklusives `install.elf`).
pub const CAP_BIT_STORAGE_INSTALL: u32 = 1 << 21;

/// Maske aller definierten `CAP_BIT_*`-Bits (inkl. `CAP_BIT_STORAGE_INSTALL = 1 << 21`).
pub const CAP_BITS_ALL: u32 = (1 << 22) - 1;

// ---- Op-Codes der `Phase-A`-`KernelService`-Gateways („Pseudo-Inboxes“) ----

/// `TtySession` (Slot `0`): UTF-8/ANSI-Ausgabe per `LEASE_READ` (`<= 4 KiB`).
pub const OP_TTY_WRITE: u16 = 0x0001;
/// `TtySession` (Slot `0`): Liest `ExecArgsHeader + verb + args + cwd` per `LEASE_WRITE`.
pub const OP_EXEC_GET_ARGS: u16 = 0x0002;
/// `TtySession` (Slot `0`): Liest Piped-`stdin`-Chunks ab `words[0]` (Byte-Offset) per `LEASE_WRITE`.
pub const OP_EXEC_READ_STDIN: u16 = 0x0003;

/// `DiscoveryRegister` (Slot `9`): Registriert `1..=32` `CommandDescriptor`s per `LEASE_READ`.
pub const OP_DISCOVER_BATCH: u16 = 0x0001;

/// `SessionControl` (Slot `4`): Leert Scrollback der aktiven Session & meldet `ShellAction::Clear`.
pub const OP_TTY_CLEAR: u16 = 0x0001;

/// `HeapStatsReadOnly` (Slot `1`): Kompakte 32-B-Register-Statistik (M11-Basis-RPC).
pub const OP_QUERY_HEAP_STATS: u16 = 0x0001;
/// `HeapStatsReadOnly` (Slot `1`): Vollständiger `mem`/`mem --top`-Snapshot per `LEASE_WRITE`.
pub const OP_QUERY_MEM_DETAIL: u16 = 0x0002;
/// `HeapStatsReadOnly` (Slot `1`): SLUB-Klassen & Kennzahlen für `heap` per `LEASE_WRITE`.
pub const OP_QUERY_SLUB_DETAIL: u16 = 0x0003;
/// `HeapStatsReadOnly` (Slot `1`, erfordert `RIGHT_WRITE` via `CAP_BIT_BENCH`): `heap --bench`.
pub const OP_RUN_HEAP_BENCH: u16 = 0x0004;

/// `SysInfoReadOnly` (Slot `3`): Read-Only-System-Snapshots für `coreutils.elf`.
pub const OP_SYS_VERSION: u16 = 0x0001;
pub const OP_SYS_LIST_COMMANDS: u16 = 0x0002;
pub const OP_SYS_CORE_REGS: u16 = 0x0003;
pub const OP_SYS_CLOCK_META: u16 = 0x0004;
pub const OP_SYS_TIMER_IRQ: u16 = 0x0005;
pub const OP_SYS_ACPI: u16 = 0x0006;
pub const OP_SYS_BOOTCHART: u16 = 0x0007;
pub const OP_SYS_SCHED: u16 = 0x0008;
pub const OP_SYS_TTY: u16 = 0x0009;
pub const OP_SYS_HISTORY: u16 = 0x000A;
pub const OP_SYS_DMESG: u16 = 0x000B;
pub const OP_SYS_NVRAM: u16 = 0x000C;
pub const OP_SYS_IDT_AUDIO: u16 = 0x000D;
pub const OP_SYS_LIST_UTILITIES: u16 = 0x000E;

/// `PowerControl` (Slot `8`): Privilegierte Power-Anforderung (`ShellAction::Reboot`/`PowerOff`).
pub const OP_POWER_REBOOT: u16 = 0x0001;
pub const OP_POWER_POWEROFF: u16 = 0x0002;

/// `VfsGateway` (Slot `5`): Read-Only (`RIGHT_READ`) und Read/Write (`RIGHT_WRITE`, `WriteProtectPolicy`).
pub const OP_VFS_GET_CWD: u16 = 0x0001;
pub const OP_VFS_STAT: u16 = 0x0002;
pub const OP_VFS_READDIR: u16 = 0x0003;
pub const OP_VFS_READ_RANGE: u16 = 0x0004;
pub const OP_VFS_LIST_MOUNTS: u16 = 0x0005;
pub const OP_VFS_WRITE_FILE: u16 = 0x0010;
pub const OP_VFS_MKDIR: u16 = 0x0011;
pub const OP_VFS_RM: u16 = 0x0012;
pub const OP_VFS_RMDIR: u16 = 0x0013;
pub const OP_VFS_COPY_MOVE: u16 = 0x0014;

/// `VfsChdir` (Slot `10`): Exklusiv für `cd` — prüft Zielverzeichnis und mutiert Session-`cwd`.
pub const OP_VFS_CHDIR: u16 = 0x0001;

/// `VfsAdmin` (Slot `11`): Exklusiv für `mount` & `umount`.
pub const OP_VFS_MOUNT: u16 = 0x0001;
pub const OP_VFS_UMOUNT: u16 = 0x0002;
pub const OP_VFS_MKFS_EXFAT: u16 = 0x0003;

/// `KbdGateway` (Slot `6`): Status/Events (`RIGHT_READ`) und Layout/Repeat (`RIGHT_WRITE`).
pub const OP_KBD_STATUS: u16 = 0x0001;
pub const OP_KBD_EVENTS: u16 = 0x0002;
pub const OP_KBD_SET_LAYOUT: u16 = 0x0010;
pub const OP_KBD_SET_RATE: u16 = 0x0011;

/// `HudGateway` (Slot `7`): Status/Gen7-Test (`RIGHT_READ`) und FPS/Slide/Light/Refresh (`RIGHT_WRITE`).
pub const OP_HUD_STATUS: u16 = 0x0001;
pub const OP_HUD_TEST_GEN7: u16 = 0x0002;
pub const OP_HUD_FONTS_STATUS: u16 = 0x0003;
pub const OP_HUD_SET_FPS: u16 = 0x0010;
pub const OP_HUD_REPLAY_SLIDE: u16 = 0x0011;
pub const OP_HUD_SET_LIGHT: u16 = 0x0012;
pub const OP_HUD_REFRESH_PANEL: u16 = 0x0013;

/// `ProcGateway` (Slot `12`): Prozess- & IPC-Introspektion (`RIGHT_READ`) sowie Trace/Bench (`RIGHT_WRITE`).
pub const OP_PROC_PS: u16 = 0x0001;
pub const OP_PROC_CAPLS: u16 = 0x0002;
pub const OP_PROC_IPCTRACE: u16 = 0x0003;
pub const OP_PROC_IPCTRACE_CTRL: u16 = 0x0010;
pub const OP_PROC_IPCBENCH: u16 = 0x0011;
pub const OP_PROC_DRVKILL: u16 = 0x0012;

/// `HwGateway` (Slot `13`): PCI/USB/Storage/GPT/SMC (`RIGHT_READ`) sowie Rescan/Blk-Test (`RIGHT_WRITE`).
pub const OP_HW_PCI: u16 = 0x0001;
pub const OP_HW_PCI_DUMP: u16 = 0x0002;
pub const OP_HW_USB: u16 = 0x0003;
pub const OP_HW_LSBLK: u16 = 0x0004;
pub const OP_HW_GPT: u16 = 0x0005;
pub const OP_HW_BLK_READ: u16 = 0x0006;
pub const OP_HW_SMC_BATTERY: u16 = 0x0007;
pub const OP_HW_GPT_VERIFY: u16 = 0x0008;
pub const OP_HW_USB_RESCAN: u16 = 0x0010;
pub const OP_HW_BLK_CTRL: u16 = 0x0011;
pub const OP_HW_GPT_EDIT: u16 = 0x0012;
pub const OP_HW_INSTALL_DISK_IO: u16 = 0x0013;
pub const OP_HW_NVRAM_SET_BOOT: u16 = 0x0014;

/// `CpuInspectGateway` (Slot `14`): Read-Only-Low-Level-Inspektion (`msr`, `ptwalk`, `elfinfo`, `xxd --phys`).
pub const OP_CPU_MSR: u16 = 0x0001;
pub const OP_CPU_PTWALK: u16 = 0x0002;
pub const OP_CPU_ELFINFO: u16 = 0x0003;
pub const OP_CPU_XXD_PHYS: u16 = 0x0004;

/// Befehls-Kategorie für `help` und `utils`.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandCategory {
    Core = 1,
    Fs = 2,
    Kbd = 3,
    Hud = 4,
    Proc = 5,
    Other = 6,
    Shell = 7,
    Hw = 8,
    Cpu = 9,
}

impl CommandCategory {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Core),
            2 => Some(Self::Fs),
            3 => Some(Self::Kbd),
            4 => Some(Self::Hud),
            5 => Some(Self::Proc),
            6 => Some(Self::Other),
            7 => Some(Self::Shell),
            8 => Some(Self::Hw),
            9 => Some(Self::Cpu),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Core => "Core",
            Self::Fs => "FS",
            Self::Kbd => "Kbd",
            Self::Hud => "HUD",
            Self::Proc => "Proc",
            Self::Other => "Other",
            Self::Shell => "Shell",
            Self::Hw => "HW",
            Self::Cpu => "CPU",
        }
    }
}

/// Kontext-Hinweis für dynamische `Tab`-Completion im Kernel (`completion.rs`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompletionKind {
    None = 0,
    VfsPath = 1,
    BlockDevice = 2,
    Subcommands = 3,
}

impl CompletionKind {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::None),
            1 => Some(Self::VfsPath),
            2 => Some(Self::BlockDevice),
            3 => Some(Self::Subcommands),
            _ => None,
        }
    }
}

/// Flag für [`CommandDescriptor::flags`]: sekundärer Alias (in `help` kompakt ausblendbar,
/// aber voll ausführbar und in `Tab`-Completion aktiv).
pub const CMD_FLAG_ALIAS: u8 = 1 << 0;

/// Padding-freier `128-B`-Kommando-Deskriptor für das `discovery`-Protokoll (`OP_DISCOVER_BATCH`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandDescriptor {
    pub version: u8,
    pub category: u8,
    pub completion_kind: u8,
    pub flags: u8,
    pub applet_idx: u16,
    pub _pad0: u16,
    pub requested_caps: u32,
    pub _pad1: u32,
    pub name: [u8; 16],
    pub usage: [u8; 48],
    pub subcommands: [u8; 48],
}

/// Header-Struktur am Anfang eines `OP_EXEC_GET_ARGS`-Antwortpuffers (`16 B`).
///
/// Direkt dahinter liegen im Puffer ohne Trennzeichen nacheinander:
/// `[0..verb_len]` = UTF-8 `verb`, `[verb_len..verb_len+args_len]` = UTF-8 `args`,
/// `[verb_len+args_len..+cwd_len]` = UTF-8 `cwd`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExecArgsHeader {
    pub verb_len: u16,
    pub args_len: u16,
    pub cwd_len: u16,
    pub flags: u16,
    pub total_len: u32,
    pub _reserved: u32,
}

// --- Microkernel Phase B: Hardware-Capability Op-Codes (`PciDevice`, `IrqControl`, `DmaPool`) ---

/// `PciDevice`-RPC: 32-Bit-Config-Space-Read (Offset `0..4096`, 4-Byte-aligned).
pub const OP_PCI_READ_CFG32: u16 = 0x0101;
/// `PciDevice`-RPC: Sicherer `COMMAND`-Write (`BME`/`MSE`/`INTX_DISABLE`; Display `class 0x03` geschützt!).
pub const OP_PCI_WRITE_CMD_SAFE: u16 = 0x0102;
/// `PciDevice`-RPC: MSI / MSI-X / Legacy-INTx-Aktivierung über Ring-0-Router.
pub const OP_PCI_ENABLE_MSI_OR_INTX: u16 = 0x0103;
/// `PciDevice`-RPC: Read-Only-BAR-Abfrage (`bar_idx` in `allowed_bars_mask`).
pub const OP_PCI_QUERY_BAR: u16 = 0x0104;
/// `PciDevice`-RPC: Kontrollierter 32-Bit-Config-Space-Write auf eigenen Nicht-Display-BDF
/// (`offset >= 0x40` für PMCSR/USBLEGSUP/TCSEL/Intel-xHCI-Routing oder Audio-BAR0-Restore).
pub const OP_PCI_WRITE_CFG32_DEV: u16 = 0x0105;

/// `IrqControl`-RPC: Bindet `(endpoint_handle, pulse_bit)` an den IRQ-Vektor.
pub const OP_IRQ_BIND_PULSE: u16 = 0x0201;
/// `IrqControl`-RPC: Quittiert Level-`INTx` und demaskiert den I/O-APIC-Pin unter `IOAPIC_LOCK`.
pub const OP_IRQ_ACK: u16 = 0x0202;
/// `IrqControl`-RPC: Maskiert den IRQ-Vektor explizit.
pub const OP_IRQ_MASK: u16 = 0x0203;

/// `DmaPool`-RPC: Alloziert physisch zusammenhängende `ZoneDma32`-Seiten (`Order 0..=10`) + VT-d-Mapping.
pub const OP_DMA_ALLOC: u16 = 0x0301;
/// `DmaPool`-RPC: Gibt eine `DmaMem`-Allokation (`VT-d`-Unmap + `IOTLB`-Flush → Buddy-Free) frei.
pub const OP_DMA_FREE: u16 = 0x0302;
/// `DmaPool`-RPC: Liefert `(dma_phys, pages, domain_id)` zu einem `DmaMem`-Handle.
pub const OP_DMA_QUERY: u16 = 0x0303;
/// `DmaPool`-RPC: Alloziert `ZoneDma32`-Seiten, mappt in `VT-d` UND direkt in User-`PML4` (ohne Handle-Verbrauch).
/// Antwort: `[dma_id, dma_phys, user_vaddr, pages, 0]`.
pub const OP_DMA_ALLOC_MAPPED: u16 = 0x0304;
/// `DmaPool`-RPC: Entmappt User-`PML4` + `VT-d` + gibt `ZoneDma32`-Frames anhand `dma_id` frei.
pub const OP_DMA_FREE_BY_ID: u16 = 0x0305;

/// `HeapPool`-RPC: Alloziert und mappt `words[0]` anonyme RW+NX-4-KiB-Seiten im User-Heap-Fenster.
/// Antwort: `[user_vaddr, mapped_pages, total_used_pages, max_pages, 0]`.
pub const OP_HEAP_ALLOC_PAGES: u16 = 0x0310;

/// Feste Capability-Slots für Ring-3-Treiber-Server (`usb-drv`, `storage-drv`, `vfs-server`, `audio-drv`).
pub const CAP_DRV_SELF_EP: u32 = 13;
pub const CAP_DRV_HEAP_POOL: u32 = 15;
pub const CAP_DRV_DMA_POOL: u32 = 16;
pub const CAP_DRV_XFER_SHMEM: u32 = 17;
pub const CAP_DRV_PEER_SHMEM: u32 = 18;
pub const CAP_DRV_PEER_EP: u32 = 19;
/// Ab Slot `20` (`20..32`) liegen gerätespezifische Hardware-Capabilities (`PciDevice`, `DeviceMmio`, `IrqControl`).
pub const CAP_DRV_HW_BASE: u32 = 20;

/// Größe eines Treiber-`SharedMem`-Transferfensters (`16` Seiten = `64 KiB` für Block-/VFS-Bursts).
pub const DRV_XFER_SHMEM_PAGES: usize = 16;
pub const DRV_XFER_SHMEM_BYTES: usize = DRV_XFER_SHMEM_PAGES * 4096;

/// Einheitlicher Test-Fault-Opcode für `drvkill <usb|storage|vfs|audio>` auf allen 4 Ring-3-Treibern.
pub const OP_DRV_INJECT_FAULT_COMMON: u16 = 0x00FF;

const _: () = {
    assert!(core::mem::size_of::<CommandDescriptor>() == 128);
    assert!(core::mem::align_of::<CommandDescriptor>() == 4);
    assert!(core::mem::offset_of!(CommandDescriptor, version) == 0);
    assert!(core::mem::offset_of!(CommandDescriptor, category) == 1);
    assert!(core::mem::offset_of!(CommandDescriptor, completion_kind) == 2);
    assert!(core::mem::offset_of!(CommandDescriptor, flags) == 3);
    assert!(core::mem::offset_of!(CommandDescriptor, applet_idx) == 4);
    assert!(core::mem::offset_of!(CommandDescriptor, _pad0) == 6);
    assert!(core::mem::offset_of!(CommandDescriptor, requested_caps) == 8);
    assert!(core::mem::offset_of!(CommandDescriptor, _pad1) == 12);
    assert!(core::mem::offset_of!(CommandDescriptor, name) == 16);
    assert!(core::mem::offset_of!(CommandDescriptor, usage) == 32);
    assert!(core::mem::offset_of!(CommandDescriptor, subcommands) == 80);

    assert!(core::mem::size_of::<ExecArgsHeader>() == 16);
    assert!(core::mem::align_of::<ExecArgsHeader>() == 4);
    assert!(core::mem::offset_of!(ExecArgsHeader, verb_len) == 0);
    assert!(core::mem::offset_of!(ExecArgsHeader, args_len) == 2);
    assert!(core::mem::offset_of!(ExecArgsHeader, cwd_len) == 4);
    assert!(core::mem::offset_of!(ExecArgsHeader, flags) == 6);
    assert!(core::mem::offset_of!(ExecArgsHeader, total_len) == 8);
};

/// Kopiert einen ASCII-String `const`-fähig in ein NUL-aufgefülltes Festgrößen-Array.
pub const fn copy_fixed_str<const N: usize>(s: &str) -> [u8; N] {
    let mut out = [0u8; N];
    let bytes = s.as_bytes();
    let max = if N > 0 { N - 1 } else { 0 };
    let mut i = 0usize;
    while i < bytes.len() && i < max {
        out[i] = bytes[i];
        i += 1;
    }
    out
}

/// Liest einen NUL-terminierten UTF-8-String aus einem Festgrößen-Byte-Array.
pub fn fixed_str_slice(buf: &[u8]) -> &str {
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    core::str::from_utf8(&buf[..len]).unwrap_or("")
}

impl CommandDescriptor {
    /// Erzeugt einen neuen, vollständig initialisierten [`CommandDescriptor`] in `const`-Kontexten.
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        name: &str,
        applet_idx: u16,
        category: CommandCategory,
        completion_kind: CompletionKind,
        flags: u8,
        requested_caps: u32,
        usage: &str,
        subcommands: &str,
    ) -> Self {
        Self {
            version: DISCOVERY_ABI_VERSION,
            category: category as u8,
            completion_kind: completion_kind as u8,
            flags,
            applet_idx,
            _pad0: 0,
            requested_caps,
            _pad1: 0,
            name: copy_fixed_str::<16>(name),
            usage: copy_fixed_str::<48>(usage),
            subcommands: copy_fixed_str::<48>(subcommands),
        }
    }

    pub const fn empty() -> Self {
        Self {
            version: 0,
            category: 0,
            completion_kind: 0,
            flags: 0,
            applet_idx: 0,
            _pad0: 0,
            requested_caps: 0,
            _pad1: 0,
            name: [0; 16],
            usage: [0; 48],
            subcommands: [0; 48],
        }
    }

    pub fn name_str(&self) -> &str {
        fixed_str_slice(&self.name)
    }

    pub fn usage_str(&self) -> &str {
        fixed_str_slice(&self.usage)
    }

    pub fn subcommands_str(&self) -> &str {
        fixed_str_slice(&self.subcommands)
    }

    /// Serialisiert den Deskriptor explizit in `128` Little-Endian-Bytes.
    pub fn to_le_bytes(&self) -> [u8; 128] {
        let mut out = [0u8; 128];
        out[0] = self.version;
        out[1] = self.category;
        out[2] = self.completion_kind;
        out[3] = self.flags;
        out[4..6].copy_from_slice(&self.applet_idx.to_le_bytes());
        out[6..8].copy_from_slice(&self._pad0.to_le_bytes());
        out[8..12].copy_from_slice(&self.requested_caps.to_le_bytes());
        out[12..16].copy_from_slice(&self._pad1.to_le_bytes());
        out[16..32].copy_from_slice(&self.name);
        out[32..80].copy_from_slice(&self.usage);
        out[80..128].copy_from_slice(&self.subcommands);
        out
    }

    /// Dekodiert einen `128-B`-Slice streng (prüft Version, Padding, Kategorie, CompletionKind und ASCII-Name).
    pub fn from_le_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < 128 {
            return None;
        }
        let version = b[0];
        if version != DISCOVERY_ABI_VERSION {
            return None;
        }
        let category = b[1];
        let completion_kind = b[2];
        CommandCategory::from_u8(category)?;
        CompletionKind::from_u8(completion_kind)?;
        let flags = b[3];
        let applet_idx = u16::from_le_bytes([b[4], b[5]]);
        let pad0 = u16::from_le_bytes([b[6], b[7]]);
        let requested_caps = u32::from_le_bytes([b[8], b[9], b[10], b[11]]);
        let pad1 = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
        if pad0 != 0 || pad1 != 0 {
            return None;
        }
        let mut name = [0u8; 16];
        name.copy_from_slice(&b[16..32]);
        let mut usage = [0u8; 48];
        usage.copy_from_slice(&b[32..80]);
        let mut subcommands = [0u8; 48];
        subcommands.copy_from_slice(&b[80..128]);
        let desc = Self {
            version,
            category,
            completion_kind,
            flags,
            applet_idx,
            _pad0: 0,
            requested_caps,
            _pad1: 0,
            name,
            usage,
            subcommands,
        };
        if !is_valid_command_name(desc.name_str()) {
            return None;
        }
        Some(desc)
    }
}

/// Prüft, ob ein per `discovery` gemeldeter Befehlsname strikt gültiges CLI-ASCII (`1..=15` Zeichen) ist.
pub fn is_valid_command_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 15 {
        return false;
    }
    let first = bytes[0];
    if !first.is_ascii_lowercase() {
        return false;
    }
    bytes.iter().all(|&b| {
        b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_' || b == b'.'
    })
}

impl ExecArgsHeader {
    pub fn to_le_bytes(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out[0..2].copy_from_slice(&self.verb_len.to_le_bytes());
        out[2..4].copy_from_slice(&self.args_len.to_le_bytes());
        out[4..6].copy_from_slice(&self.cwd_len.to_le_bytes());
        out[6..8].copy_from_slice(&self.flags.to_le_bytes());
        out[8..12].copy_from_slice(&self.total_len.to_le_bytes());
        out[12..16].copy_from_slice(&self._reserved.to_le_bytes());
        out
    }

    pub fn from_le_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < 16 {
            return None;
        }
        Some(Self {
            verb_len: u16::from_le_bytes([b[0], b[1]]),
            args_len: u16::from_le_bytes([b[2], b[3]]),
            cwd_len: u16::from_le_bytes([b[4], b[5]]),
            flags: u16::from_le_bytes([b[6], b[7]]),
            total_len: u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            _reserved: u32::from_le_bytes([b[12], b[13], b[14], b[15]]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_descriptor_roundtrip_and_strict_validation() {
        let desc = CommandDescriptor::new(
            "ls",
            3,
            CommandCategory::Fs,
            CompletionKind::VfsPath,
            0,
            CAP_BIT_TTY_OUT | CAP_BIT_VFS_RO,
            "ls [-l|-a] [path]",
            "-l|-a|-la",
        );
        let raw = desc.to_le_bytes();
        let parsed = CommandDescriptor::from_le_bytes(&raw).expect("valid CommandDescriptor");
        assert_eq!(parsed, desc);
        assert_eq!(parsed.name_str(), "ls");
        assert_eq!(parsed.usage_str(), "ls [-l|-a] [path]");
        assert_eq!(parsed.subcommands_str(), "-l|-a|-la");

        // Ungültiges Padding -> None
        let mut bad_pad = raw;
        bad_pad[6] = 1;
        assert!(CommandDescriptor::from_le_bytes(&bad_pad).is_none());

        // Ungültige Version -> None
        let mut bad_ver = raw;
        bad_ver[0] = 99;
        assert!(CommandDescriptor::from_le_bytes(&bad_ver).is_none());

        // Ungültiger Befehlsname (Großbuchstaben / Sonderzeichen) -> None
        let bad_name = CommandDescriptor::new(
            "BadCmd!",
            1,
            CommandCategory::Core,
            CompletionKind::None,
            0,
            CAP_BIT_TTY_OUT,
            "",
            "",
        );
        assert!(CommandDescriptor::from_le_bytes(&bad_name.to_le_bytes()).is_none());
    }

    #[test]
    fn exec_args_header_roundtrip() {
        let hdr = ExecArgsHeader {
            verb_len: 2,
            args_len: 14,
            cwd_len: 9,
            flags: 0,
            total_len: 41,
            _reserved: 0,
        };
        assert_eq!(ExecArgsHeader::from_le_bytes(&hdr.to_le_bytes()), Some(hdr));
    }

    #[test]
    fn driver_capability_slots_are_disjoint() {
        assert_ne!(CAP_DRV_SELF_EP, CAP_CLOCK_PAGE);
        assert_ne!(CAP_DRV_SELF_EP, 14);
        assert!(CAP_DRV_SELF_EP < CAP_DRV_HEAP_POOL);
        assert!(CAP_DRV_HW_BASE > CAP_DRV_PEER_EP);
    }
}
