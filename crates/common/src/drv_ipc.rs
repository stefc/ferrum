//! Gemeinsame `#![forbid(unsafe_code)]`-IPC-Wire-Protokolle für die Ring-3-Treiber-Server
//! (`audio-drv.elf`, `usb-drv.elf`, `storage-drv.elf`, `vfs-server.elf`, Microkernel `Phase B`).

#![forbid(unsafe_code)]

use crate::AudioHandoffState;

// ---- Audio-Treiber (`audio-drv.elf`) ----

pub const OP_AUDIO_STATUS: u16 = 0x0700;
pub const OP_AUDIO_ONESHOT_DONE: u16 = 0x0701;
pub const OP_AUDIO_STOP_FOR_SHUTDOWN: u16 = 0x0702;
pub const OP_AUDIO_INIT_HANDOFF: u16 = 0x0703;
pub const OP_AUDIO_PUMP: u16 = 0x0704;
/// Legacy-Alias für `audio-drv`-Fault-Inject (`drvkill audio` sendet zusätzlich `OP_DRV_INJECT_FAULT_COMMON`).
pub const OP_AUDIO_INJECT_FAULT: u16 = 0x07FF;

/// Übergabe-Paket für `OP_AUDIO_INIT_HANDOFF` (im `SharedMem`-Transferfenster von `audio-drv`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct AudioInitHandoffWire {
    pub handoff: AudioHandoffState,
    pub sd_page_off: u32,
    pub pcm_page_off: u32,
    pub song_page_off: u32,
    pub pci_cap_slot: u32,
    pub sd_mmio_slot: u32,
    pub pcm_dma_slot: u32,
    pub song_dma_slot: u32,
    pub bdf: u16,
    pub _pad: u16,
}

impl AudioInitHandoffWire {
    pub const SIZE: usize = core::mem::size_of::<Self>();
}

// ---- USB-Treiber (`usb-drv.elf`) ----

pub const OP_USB_PING: u16 = 0x0001;
pub const OP_USB_STATUS: u16 = 0x0002;
pub const OP_USB_RESCAN: u16 = 0x0003;
pub const OP_USB_INIT_CONTROLLERS: u16 = 0x0010;
pub const OP_USB_POLL_HID: u16 = 0x0011;
pub const OP_USB_CHECK_HOTPLUG: u16 = 0x0012;
pub const OP_USB_FORMAT_INFO: u16 = 0x0014;
pub const OP_USB_ACK_IRQ: u16 = 0x0015;
pub const OP_USB_BOOT_SUMMARY: u16 = 0x0016;
pub const OP_USB_DIAG_SNAPSHOT: u16 = 0x0017;
pub const OP_USB_BOT_LIST: u16 = 0x0020;
pub const OP_USB_BOT_SCSI_CMD: u16 = 0x0021;

/// Gepackte `words[0]`-Steuerflags für [`OP_USB_BOT_SCSI_CMD`] (ohne ABI-Bruch rückwärtskompatibel):
/// - Bits `0..15`: `bot_idx` (`0..MAX_USB_BOT_DEVICES`)
/// - Bits `16..23`: `dir_in` (`0` = OUT, `!= 0` = IN)
/// - Bits `24..31`: `use_peer` (`0` = `xfer_shmem`, `!= 0` = `usb_storage_mem`)
/// - Bits `32..39`: `lun` (SCSI Logical Unit Number `0..=max_lun`)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsbBotScsiFlags {
    pub bot_idx: u16,
    pub dir_in: bool,
    pub use_peer: bool,
    pub lun: u8,
}

impl UsbBotScsiFlags {
    /// Kodiert alle Steuerfelder in das 64-Bit-IPC-Wort `words[0]`.
    pub const fn to_word0(self) -> u64 {
        (self.bot_idx as u64)
            | ((self.dir_in as u64) << 16)
            | ((self.use_peer as u64) << 24)
            | ((self.lun as u64) << 32)
    }

    /// Dekodiert `words[0]` einer `OP_USB_BOT_SCSI_CMD`-Anfrage.
    pub const fn from_word0(w0: u64) -> Self {
        Self {
            bot_idx: (w0 & 0xFFFF) as u16,
            dir_in: ((w0 >> 16) & 0xFF) != 0,
            use_peer: ((w0 >> 24) & 0xFF) != 0,
            lun: ((w0 >> 32) & 0xFF) as u8,
        }
    }
}

/// Maximale Anzahl gleichzeitig delegierter USB-Controller an `usb-drv.elf`.
pub const MAX_USB_DRV_CONTROLLERS: usize = 4;

/// Maximale Anzahl HID-Key-Transitions pro `OP_USB_POLL_HID`-Batch.
pub const MAX_USB_HID_BATCH: usize = 32;

/// Maximale Anzahl USB-BOT-Massenspeicher-Geräte.
pub const MAX_USB_BOT_DEVICES: usize = 8;

/// Beschreibung eines delegierten PCI-USB-Host-Controllers (`xHCI`/`EHCI`/`OHCI`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsbCtrlSpecWire {
    pub bdf: u16,
    pub vendor_id: u16,
    pub device_id: u16,
    pub prog_if: u8,
    pub irq_mode_tag: u8, // 0=none, 1=polled, 2=msi, 3=msix, 4=ioapic_gsi
    pub irq_vector: u8,
    pub irq_gsi: u8,
    pub pci_cap_slot: u8,
    pub mmio_cap_slot: u8,
    pub irq_cap_slot: u8,
    pub _pad: [u8; 3],
    pub bar0_phys: u64,
    pub bar0_len: u64,
}

impl UsbCtrlSpecWire {
    pub const SIZE: usize = core::mem::size_of::<Self>();

    pub fn to_le_bytes(&self) -> [u8; 32] {
        let mut b = [0u8; 32];
        b[0..2].copy_from_slice(&self.bdf.to_le_bytes());
        b[2..4].copy_from_slice(&self.vendor_id.to_le_bytes());
        b[4..6].copy_from_slice(&self.device_id.to_le_bytes());
        b[6] = self.prog_if;
        b[7] = self.irq_mode_tag;
        b[8] = self.irq_vector;
        b[9] = self.irq_gsi;
        b[10] = self.pci_cap_slot;
        b[11] = self.mmio_cap_slot;
        b[12] = self.irq_cap_slot;
        b[16..24].copy_from_slice(&self.bar0_phys.to_le_bytes());
        b[24..32].copy_from_slice(&self.bar0_len.to_le_bytes());
        b
    }

    pub fn from_le_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < 32 {
            return None;
        }
        Some(Self {
            bdf: u16::from_le_bytes([b[0], b[1]]),
            vendor_id: u16::from_le_bytes([b[2], b[3]]),
            device_id: u16::from_le_bytes([b[4], b[5]]),
            prog_if: b[6],
            irq_mode_tag: b[7],
            irq_vector: b[8],
            irq_gsi: b[9],
            pci_cap_slot: b[10],
            mmio_cap_slot: b[11],
            irq_cap_slot: b[12],
            _pad: [0; 3],
            bar0_phys: u64::from_le_bytes([b[16], b[17], b[18], b[19], b[20], b[21], b[22], b[23]]),
            bar0_len: u64::from_le_bytes([b[24], b[25], b[26], b[27], b[28], b[29], b[30], b[31]]),
        })
    }
}

/// Einzelne USB-HID-Tasten-Transition für `OP_USB_POLL_HID` (`8 B`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsbHidTransitionWire {
    pub usage: u8,
    pub pressed: u8,
    pub modifiers: u8,
    pub is_apple: u8,
    pub apple_fn: u8,
    pub _pad: [u8; 3],
}

impl UsbHidTransitionWire {
    pub const SIZE: usize = 8;

    pub const fn to_le_bytes(&self) -> [u8; 8] {
        [
            self.usage,
            self.pressed,
            self.modifiers,
            self.is_apple,
            self.apple_fn,
            0,
            0,
            0,
        ]
    }

    pub const fn from_le_bytes(b: [u8; 8]) -> Self {
        Self {
            usage: b[0],
            pressed: b[1],
            modifiers: b[2],
            is_apple: b[3],
            apple_fn: b[4],
            _pad: [0; 3],
        }
    }
}

/// Kompakte Beschreibung eines erkannten USB-Mass-Storage-BOT-Geräts (`16 B`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsbBotDevWire {
    pub bot_idx: u16,
    pub hc_idx: u16,
    pub dev_addr: u8,
    pub max_lun: u8,
    pub _pad: [u8; 2],
    pub vendor_id: u16,
    pub product_id: u16,
    pub _pad2: u32,
}

impl UsbBotDevWire {
    pub const SIZE: usize = 16;

    pub fn to_le_bytes(&self) -> [u8; 16] {
        let mut b = [0u8; 16];
        b[0..2].copy_from_slice(&self.bot_idx.to_le_bytes());
        b[2..4].copy_from_slice(&self.hc_idx.to_le_bytes());
        b[4] = self.dev_addr;
        b[5] = self.max_lun;
        b[8..10].copy_from_slice(&self.vendor_id.to_le_bytes());
        b[10..12].copy_from_slice(&self.product_id.to_le_bytes());
        b
    }

    pub fn from_le_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < 16 {
            return None;
        }
        Some(Self {
            bot_idx: u16::from_le_bytes([b[0], b[1]]),
            hc_idx: u16::from_le_bytes([b[2], b[3]]),
            dev_addr: b[4],
            max_lun: b[5],
            _pad: [0; 2],
            vendor_id: u16::from_le_bytes([b[8], b[9]]),
            product_id: u16::from_le_bytes([b[10], b[11]]),
            _pad2: 0,
        })
    }
}

/// Diagnostik-Snapshot für die Ring-0-HUD-Box (`graphics/diag.rs`, `0` HAL-Typen!, `32 B`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsbDiagSnapshot {
    pub controller_count: u16,
    pub device_count: u16,
    pub keyboard_count: u8,
    pub bind_fail_count: u8,
    pub last_bind_err_code: u8, // 0=none, 1=TMO, 2=STL, 3=BAB, 4=TXE, 5=DMA, 6=SLT, 7=PRO, 8=HLT, 9=UNS
    pub _pad: u8,
    pub kbd_report_count: u64,
    pub ctrl_kinds: [u8; 4], // 0=none, 1=xHCI, 2=EHCI, 3=OHCI
    pub ctrl_devs: [u8; 4],
    pub ctrl_ports: [u8; 4],
    pub _pad2: u32,
}

impl UsbDiagSnapshot {
    pub const SIZE: usize = core::mem::size_of::<Self>();

    pub fn to_le_bytes(&self) -> [u8; 32] {
        let mut b = [0u8; 32];
        b[0..2].copy_from_slice(&self.controller_count.to_le_bytes());
        b[2..4].copy_from_slice(&self.device_count.to_le_bytes());
        b[4] = self.keyboard_count;
        b[5] = self.bind_fail_count;
        b[6] = self.last_bind_err_code;
        b[8..16].copy_from_slice(&self.kbd_report_count.to_le_bytes());
        b[16..20].copy_from_slice(&self.ctrl_kinds);
        b[20..24].copy_from_slice(&self.ctrl_devs);
        b[24..28].copy_from_slice(&self.ctrl_ports);
        b
    }

    pub fn from_le_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < Self::SIZE {
            return None;
        }
        let mut ctrl_kinds = [0u8; 4];
        let mut ctrl_devs = [0u8; 4];
        let mut ctrl_ports = [0u8; 4];
        ctrl_kinds.copy_from_slice(&b[16..20]);
        ctrl_devs.copy_from_slice(&b[20..24]);
        ctrl_ports.copy_from_slice(&b[24..28]);
        Some(Self {
            controller_count: u16::from_le_bytes([b[0], b[1]]),
            device_count: u16::from_le_bytes([b[2], b[3]]),
            keyboard_count: b[4],
            bind_fail_count: b[5],
            last_bind_err_code: b[6],
            _pad: 0,
            kbd_report_count: u64::from_le_bytes([
                b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15],
            ]),
            ctrl_kinds,
            ctrl_devs,
            ctrl_ports,
            _pad2: 0,
        })
    }

    pub const fn err_tag(code: u8) -> &'static str {
        match code {
            1 => "TMO",
            2 => "STL",
            3 => "BAB",
            4 => "TXE",
            5 => "DMA",
            6 => "SLT",
            7 => "PRO",
            8 => "HLT",
            9 => "UNS",
            _ => "OK",
        }
    }

    pub const fn kind_tag(kind: u8) -> &'static str {
        match kind {
            1 => "xHCI",
            2 => "EHCI",
            3 => "OHCI",
            _ => "?",
        }
    }
}

const _: () = {
    assert!(UsbCtrlSpecWire::SIZE == 32);
    assert!(core::mem::size_of::<UsbHidTransitionWire>() == 8);
    assert!(UsbBotDevWire::SIZE == 16);
    assert!(UsbDiagSnapshot::SIZE == 32);
    assert!(core::mem::size_of::<UsbDiagSnapshot>() == 32);
    assert!(core::mem::align_of::<UsbDiagSnapshot>() == 8);
    assert!(core::mem::offset_of!(UsbDiagSnapshot, controller_count) == 0);
    assert!(core::mem::offset_of!(UsbDiagSnapshot, device_count) == 2);
    assert!(core::mem::offset_of!(UsbDiagSnapshot, keyboard_count) == 4);
    assert!(core::mem::offset_of!(UsbDiagSnapshot, bind_fail_count) == 5);
    assert!(core::mem::offset_of!(UsbDiagSnapshot, last_bind_err_code) == 6);
    assert!(core::mem::offset_of!(UsbDiagSnapshot, _pad) == 7);
    assert!(core::mem::offset_of!(UsbDiagSnapshot, kbd_report_count) == 8);
    assert!(core::mem::offset_of!(UsbDiagSnapshot, ctrl_kinds) == 16);
    assert!(core::mem::offset_of!(UsbDiagSnapshot, ctrl_devs) == 20);
    assert!(core::mem::offset_of!(UsbDiagSnapshot, ctrl_ports) == 24);
    assert!(core::mem::offset_of!(UsbDiagSnapshot, _pad2) == 28);
};

// ---- Storage-Treiber (`storage-drv.elf`) ----

pub const OP_BLK_INIT_CONTROLLERS: u16 = 0x0010;
pub const OP_BLK_REBIND_USB: u16 = 0x0011;
pub const OP_BLK_BOOT_SUMMARY: u16 = 0x0012;
pub const OP_BLK_FORMAT_LSBLK: u16 = 0x0013;
pub const OP_BLK_FORMAT_GPT: u16 = 0x0014;
pub const OP_BLK_READ_HEX: u16 = 0x0015;
pub const OP_BLK_UNLOCK_TEST: u16 = 0x0016;
pub const OP_BLK_TEST_WRITE: u16 = 0x0017;
pub const OP_BLK_LIST_NAMES: u16 = 0x0018;
pub const OP_BLK_SHUTDOWN_ALL: u16 = 0x0019;
pub const OP_BLK_GPT_VERIFY: u16 = 0x001A;
pub const OP_BLK_GPT_EDIT: u16 = 0x001B;
pub const OP_BLK_INSTALL_RAW_IO: u16 = 0x001C;

pub const OP_BLK_PART_LIST: u16 = 0x0020;
pub const OP_BLK_PART_READ: u16 = 0x0021;
pub const OP_BLK_PART_WRITE: u16 = 0x0022;
pub const OP_BLK_PART_FLUSH: u16 = 0x0023;
pub const OP_BLK_PART_UNLOCK_RW: u16 = 0x0024;

pub const MAX_STORAGE_DRV_CONTROLLERS: usize = 8;
pub const MAX_STORAGE_PART_ENTRIES: usize = 64;

pub const STORAGE_CTRL_KIND_AHCI: u8 = 1;
pub const STORAGE_CTRL_KIND_NVME: u8 = 2;
pub const STORAGE_CTRL_KIND_NOTE_PCIE_AHCI: u8 = 3;

/// Delegierte PCI-Storage-Controller-Spezifikation (`32 B`) für `OP_BLK_INIT_CONTROLLERS`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageCtrlSpecWire {
    pub bdf: u16,
    pub vendor_id: u16,
    pub device_id: u16,
    pub kind: u8,
    pub bar_idx: u8,
    pub pci_cap_slot: u8,
    pub mmio_cap_slot: u8,
    pub _pad: [u8; 6],
    pub bar_phys: u64,
    pub bar_len: u64,
}

impl StorageCtrlSpecWire {
    pub const SIZE: usize = 32;

    pub fn to_le_bytes(&self) -> [u8; 32] {
        let mut b = [0u8; 32];
        b[0..2].copy_from_slice(&self.bdf.to_le_bytes());
        b[2..4].copy_from_slice(&self.vendor_id.to_le_bytes());
        b[4..6].copy_from_slice(&self.device_id.to_le_bytes());
        b[6] = self.kind;
        b[7] = self.bar_idx;
        b[8] = self.pci_cap_slot;
        b[9] = self.mmio_cap_slot;
        b[16..24].copy_from_slice(&self.bar_phys.to_le_bytes());
        b[24..32].copy_from_slice(&self.bar_len.to_le_bytes());
        b
    }

    pub fn from_le_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < 32 {
            return None;
        }
        Some(Self {
            bdf: u16::from_le_bytes([b[0], b[1]]),
            vendor_id: u16::from_le_bytes([b[2], b[3]]),
            device_id: u16::from_le_bytes([b[4], b[5]]),
            kind: b[6],
            bar_idx: b[7],
            pci_cap_slot: b[8],
            mmio_cap_slot: b[9],
            _pad: [0; 6],
            bar_phys: u64::from_le_bytes([b[16], b[17], b[18], b[19], b[20], b[21], b[22], b[23]]),
            bar_len: u64::from_le_bytes([b[24], b[25], b[26], b[27], b[28], b[29], b[30], b[31]]),
        })
    }
}

pub const PART_FLAG_REMOVABLE: u16 = 1 << 0;
pub const PART_FLAG_RW_ALLOWED: u16 = 1 << 1;
pub const PART_FLAG_IS_ESP: u16 = 1 << 2;
pub const PART_FLAG_IS_FERRUM_TEST: u16 = 1 << 3;
pub const PART_FLAG_IS_PROTECTED: u16 = 1 << 4;

/// Partitions-Metadaten für `OP_BLK_PART_LIST` (`storage-drv` → `vfs-server`, `80 B`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StoragePartWire {
    pub disk_slot: u16,
    pub disk_gen: u16,
    pub part_idx: u16,
    pub flags: u16,
    pub logical_block_size: u32,
    pub _pad: u32,
    pub first_lba: u64,
    pub last_lba: u64,
    pub dev_name: [u8; 16],
    pub part_name: [u8; 16],
    /// GPT-`UniquePartitionGUID` (Mixed-Endian wie im GPT-Header, `[0; 16]` bei Legacy-MBR).
    pub unique_guid: [u8; 16],
}

impl StoragePartWire {
    pub const SIZE: usize = 80;

    pub fn pack_disk_id(&self) -> u32 {
        (self.disk_slot as u32) | ((self.disk_gen as u32) << 16)
    }

    pub fn block_count(&self) -> u64 {
        if self.last_lba >= self.first_lba {
            self.last_lba - self.first_lba + 1
        } else {
            0
        }
    }

    pub fn dev_name_str(&self) -> &str {
        crate::uabi::fixed_str_slice(&self.dev_name)
    }

    pub fn part_name_str(&self) -> &str {
        crate::uabi::fixed_str_slice(&self.part_name)
    }

    pub fn to_le_bytes(&self) -> [u8; 80] {
        let mut b = [0u8; 80];
        b[0..2].copy_from_slice(&self.disk_slot.to_le_bytes());
        b[2..4].copy_from_slice(&self.disk_gen.to_le_bytes());
        b[4..6].copy_from_slice(&self.part_idx.to_le_bytes());
        b[6..8].copy_from_slice(&self.flags.to_le_bytes());
        b[8..12].copy_from_slice(&self.logical_block_size.to_le_bytes());
        b[16..24].copy_from_slice(&self.first_lba.to_le_bytes());
        b[24..32].copy_from_slice(&self.last_lba.to_le_bytes());
        b[32..48].copy_from_slice(&self.dev_name);
        b[48..64].copy_from_slice(&self.part_name);
        b[64..80].copy_from_slice(&self.unique_guid);
        b
    }

    pub fn from_le_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < 80 {
            return None;
        }
        let mut dev_name = [0u8; 16];
        let mut part_name = [0u8; 16];
        let mut unique_guid = [0u8; 16];
        dev_name.copy_from_slice(&b[32..48]);
        part_name.copy_from_slice(&b[48..64]);
        unique_guid.copy_from_slice(&b[64..80]);
        Some(Self {
            disk_slot: u16::from_le_bytes([b[0], b[1]]),
            disk_gen: u16::from_le_bytes([b[2], b[3]]),
            part_idx: u16::from_le_bytes([b[4], b[5]]),
            flags: u16::from_le_bytes([b[6], b[7]]),
            logical_block_size: u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            _pad: 0,
            first_lba: u64::from_le_bytes([b[16], b[17], b[18], b[19], b[20], b[21], b[22], b[23]]),
            last_lba: u64::from_le_bytes([b[24], b[25], b[26], b[27], b[28], b[29], b[30], b[31]]),
            dev_name,
            part_name,
            unique_guid,
        })
    }
}

// ---- VFS-Server (`vfs-server.elf`, 0 Hardware-Capabilities!) ----

/// Steuerflag für [`OP_VFS_SRV_AUTOMOUNT`] (`words[0]` Bit 0): bestehende Mounts bewahren
/// (`clear_existing = false`), kompatibel zum Legacy-Wert `words[0] == 1`.
pub const AUTOMOUNT_FLAG_PRESERVE_EXISTING: u64 = 1 << 0;
/// Steuerflag für [`OP_VFS_SRV_AUTOMOUNT`] (`words[0]` Bit 1): `words[1..=2]` enthalten die
/// 16-Byte-GPT-`UniquePartitionGUID` der tatsächlich gebooteten ESP.
pub const AUTOMOUNT_FLAG_HAS_BOOT_GUID: u64 = 1 << 1;
/// Steuerflag für [`OP_VFS_SRV_AUTOMOUNT`] (`words[0]` Bit 2): `words[3]` enthält die
/// GPT-Start-LBA der tatsächlich gebooteten ESP als Fallback-Hinweis.
pub const AUTOMOUNT_FLAG_HAS_BOOT_START_LBA: u64 = 1 << 2;

/// Abwärtskompatibles Register-Paket für [`OP_VFS_SRV_AUTOMOUNT`] (`words[0..5]`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VfsAutomountReq {
    pub clear_existing: bool,
    pub boot_part_guid: Option<[u8; 16]>,
    pub boot_part_start_lba: Option<u64>,
}

impl VfsAutomountReq {
    /// Kodiert alle Flags sowie den optionalen GUID-/Start-LBA-Hint in `words[0..5]`.
    pub const fn to_words(self) -> [u64; 5] {
        let mut flags = if self.clear_existing {
            0
        } else {
            AUTOMOUNT_FLAG_PRESERVE_EXISTING
        };
        let (w1, w2) = match self.boot_part_guid {
            Some(g)
                if (g[0]
                    | g[1]
                    | g[2]
                    | g[3]
                    | g[4]
                    | g[5]
                    | g[6]
                    | g[7]
                    | g[8]
                    | g[9]
                    | g[10]
                    | g[11]
                    | g[12]
                    | g[13]
                    | g[14]
                    | g[15])
                    != 0 =>
            {
                flags |= AUTOMOUNT_FLAG_HAS_BOOT_GUID;
                (
                    u64::from_le_bytes([g[0], g[1], g[2], g[3], g[4], g[5], g[6], g[7]]),
                    u64::from_le_bytes([g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15]]),
                )
            }
            _ => (0, 0),
        };
        let w3 = match self.boot_part_start_lba {
            Some(lba) if lba != 0 => {
                flags |= AUTOMOUNT_FLAG_HAS_BOOT_START_LBA;
                lba
            }
            _ => 0,
        };
        [flags, w1, w2, w3, 0]
    }

    /// Dekodiert `words[0..5]` rückwärtskompatibel (inkl. Legacy `[0; 5]` und `[1, 0, 0, 0, 0]`).
    pub const fn from_words(words: [u64; 5]) -> Self {
        let clear_existing = (words[0] & AUTOMOUNT_FLAG_PRESERVE_EXISTING) == 0;
        let boot_part_guid =
            if (words[0] & AUTOMOUNT_FLAG_HAS_BOOT_GUID) != 0 && (words[1] != 0 || words[2] != 0) {
                let lo = words[1].to_le_bytes();
                let hi = words[2].to_le_bytes();
                Some([
                    lo[0], lo[1], lo[2], lo[3], lo[4], lo[5], lo[6], lo[7], hi[0], hi[1], hi[2],
                    hi[3], hi[4], hi[5], hi[6], hi[7],
                ])
            } else {
                None
            };
        let boot_part_start_lba =
            if (words[0] & AUTOMOUNT_FLAG_HAS_BOOT_START_LBA) != 0 && words[3] != 0 {
                Some(words[3])
            } else {
                None
            };
        Self {
            clear_existing,
            boot_part_guid,
            boot_part_start_lba,
        }
    }
}

/// `words[0]` Bit 0 (`0`): Mounts zurücksetzen; Bit 0 (`1`): bestehende Mounts bewahren.
/// Optionale Bits `1..=2` + `words[1..=3]` übergeben Boot-ESP-GUID und Start-LBA ([`VfsAutomountReq`]).
pub const OP_VFS_SRV_AUTOMOUNT: u16 = 0x0030;
pub const OP_VFS_SRV_STAT: u16 = 0x0031;
pub const OP_VFS_SRV_READDIR: u16 = 0x0032;
pub const OP_VFS_SRV_READ_RANGE: u16 = 0x0033;
pub const OP_VFS_SRV_WRITE_FILE: u16 = 0x0034;
pub const OP_VFS_SRV_MKDIR: u16 = 0x0035;
pub const OP_VFS_SRV_RM: u16 = 0x0036;
pub const OP_VFS_SRV_RMDIR: u16 = 0x0037;
pub const OP_VFS_SRV_COPY_MOVE: u16 = 0x0038;
pub const OP_VFS_SRV_LIST_MOUNTS: u16 = 0x0039;
pub const OP_VFS_SRV_MOUNT: u16 = 0x003A;
pub const OP_VFS_SRV_UMOUNT: u16 = 0x003B;
pub const OP_VFS_SRV_SYNC_ALL: u16 = 0x003C;
pub const OP_VFS_SRV_UNMOUNT_DISK_IDS: u16 = 0x003D;
pub const OP_VFS_SRV_CHECK_VALID_PATH: u16 = 0x003E;
pub const OP_VFS_SRV_MKFS_EXFAT: u16 = 0x003F;

/// VFS-Fehlercodes im IPC-Wire-Protokoll (`0 = Ok`).
pub const VFS_ERR_OK: u64 = 0;
pub const VFS_ERR_NOT_FOUND: u64 = 1;
pub const VFS_ERR_NOT_A_DIR: u64 = 2;
pub const VFS_ERR_IS_A_DIR: u64 = 3;
pub const VFS_ERR_READ_ONLY_MOUNT: u64 = 4;
pub const VFS_ERR_ALREADY_EXISTS: u64 = 5;
pub const VFS_ERR_DIR_NOT_EMPTY: u64 = 6;
pub const VFS_ERR_INVALID_NAME: u64 = 7;
pub const VFS_ERR_DISK_FULL: u64 = 8;
pub const VFS_ERR_IO: u64 = 9;
pub const VFS_ERR_OTHER: u64 = 10;
pub const VFS_ERR_READ_ONLY_FS: u64 = 11;
pub const VFS_ERR_WRITE_PROTECTED: u64 = 12;

const _: () = {
    assert!(core::mem::size_of::<StorageCtrlSpecWire>() == StorageCtrlSpecWire::SIZE);
    assert!(core::mem::size_of::<StoragePartWire>() == StoragePartWire::SIZE);
    assert!(core::mem::align_of::<StoragePartWire>() == 8);
    assert!(core::mem::offset_of!(StoragePartWire, unique_guid) == 64);
    assert!(MAX_STORAGE_PART_ENTRIES * StoragePartWire::SIZE <= crate::uabi::DRV_XFER_SHMEM_BYTES);
};

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::{align_of, offset_of, size_of};

    #[test]
    fn storage_part_wire_80b_layout_and_roundtrip() {
        assert_eq!(StoragePartWire::SIZE, 80);
        assert_eq!(size_of::<StoragePartWire>(), 80);
        assert_eq!(align_of::<StoragePartWire>(), 8);
        assert_eq!(offset_of!(StoragePartWire, unique_guid), 64);
        assert!(MAX_STORAGE_PART_ENTRIES * StoragePartWire::SIZE <= 65_536);

        let guid = [
            0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E,
            0xC9, 0x3B,
        ];
        let mut dev_name = [0u8; 16];
        dev_name[..6].copy_from_slice(b"usb0p2");
        let mut part_name = [0u8; 16];
        part_name[..11].copy_from_slice(b"Ferrum-v014");

        let part = StoragePartWire {
            disk_slot: 1,
            disk_gen: 3,
            part_idx: 1,
            flags: PART_FLAG_REMOVABLE | PART_FLAG_IS_ESP | PART_FLAG_IS_PROTECTED,
            logical_block_size: 512,
            _pad: 0x1234_5678,
            first_lba: 129_024,
            last_lba: 255_999,
            dev_name,
            part_name,
            unique_guid: guid,
        };
        let raw = part.to_le_bytes();
        assert_eq!(&raw[64..80], &guid);

        let decoded = StoragePartWire::from_le_bytes(&raw).expect("80-B-Slice dekodierbar");
        assert_eq!(decoded.disk_slot, 1);
        assert_eq!(decoded.disk_gen, 3);
        assert_eq!(decoded.part_idx, 1);
        assert_eq!(decoded.flags, part.flags);
        assert_eq!(decoded.logical_block_size, 512);
        assert_eq!(decoded._pad, 0);
        assert_eq!(decoded.first_lba, 129_024);
        assert_eq!(decoded.last_lba, 255_999);
        assert_eq!(decoded.dev_name_str(), "usb0p2");
        assert_eq!(decoded.part_name_str(), "Ferrum-v014");
        assert_eq!(decoded.unique_guid, guid);
        assert!(StoragePartWire::from_le_bytes(&raw[..79]).is_none());
    }

    #[test]
    fn vfs_automount_req_words_preserve_legacy_and_roundtrip_hints() {
        // Legacy `[0; 5]` -> clear_existing = true, keine Hints
        assert_eq!(
            VfsAutomountReq::from_words([0; 5]),
            VfsAutomountReq {
                clear_existing: true,
                boot_part_guid: None,
                boot_part_start_lba: None,
            }
        );
        // Legacy `[1, 0, 0, 0, 0]` -> clear_existing = false, keine Hints
        assert_eq!(
            VfsAutomountReq::from_words([1, 0, 0, 0, 0]),
            VfsAutomountReq {
                clear_existing: false,
                boot_part_guid: None,
                boot_part_start_lba: None,
            }
        );

        let guid = [
            0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0x10, 0x32, 0x54, 0x76, 0x98, 0xBA,
            0xDC, 0xFE,
        ];
        let req = VfsAutomountReq {
            clear_existing: false,
            boot_part_guid: Some(guid),
            boot_part_start_lba: Some(129_024),
        };
        let words = req.to_words();
        assert_eq!(
            words[0],
            AUTOMOUNT_FLAG_PRESERVE_EXISTING
                | AUTOMOUNT_FLAG_HAS_BOOT_GUID
                | AUTOMOUNT_FLAG_HAS_BOOT_START_LBA
        );
        assert_eq!(VfsAutomountReq::from_words(words), req);

        // Null-GUID und Start-LBA 0 werden beim Packen ignoriert.
        let zero_req = VfsAutomountReq {
            clear_existing: true,
            boot_part_guid: Some([0; 16]),
            boot_part_start_lba: Some(0),
        };
        assert_eq!(zero_req.to_words(), [0; 5]);
    }

    #[test]
    fn usb_diag_snapshot_layout_and_wire_roundtrip() {
        assert_eq!(UsbDiagSnapshot::SIZE, 32);
        assert_eq!(size_of::<UsbDiagSnapshot>(), 32);
        assert_eq!(align_of::<UsbDiagSnapshot>(), 8);
        assert_eq!(offset_of!(UsbDiagSnapshot, controller_count), 0);
        assert_eq!(offset_of!(UsbDiagSnapshot, device_count), 2);
        assert_eq!(offset_of!(UsbDiagSnapshot, keyboard_count), 4);
        assert_eq!(offset_of!(UsbDiagSnapshot, bind_fail_count), 5);
        assert_eq!(offset_of!(UsbDiagSnapshot, last_bind_err_code), 6);
        assert_eq!(offset_of!(UsbDiagSnapshot, _pad), 7);
        assert_eq!(offset_of!(UsbDiagSnapshot, kbd_report_count), 8);
        assert_eq!(offset_of!(UsbDiagSnapshot, ctrl_kinds), 16);
        assert_eq!(offset_of!(UsbDiagSnapshot, ctrl_devs), 20);
        assert_eq!(offset_of!(UsbDiagSnapshot, ctrl_ports), 24);
        assert_eq!(offset_of!(UsbDiagSnapshot, _pad2), 28);

        let snap = UsbDiagSnapshot {
            controller_count: 0x1234,
            device_count: 0xABCD,
            keyboard_count: 3,
            bind_fail_count: 2,
            last_bind_err_code: 7,
            _pad: 0xAA,
            kbd_report_count: 0x0102_0304_0506_0708,
            ctrl_kinds: [1, 2, 3, 0],
            ctrl_devs: [4, 2, 1, 0],
            ctrl_ports: [8, 6, 2, 0],
            _pad2: 0xDEAD_BEEF,
        };
        let raw = snap.to_le_bytes();
        assert_eq!(&raw[0..2], &[0x34, 0x12]);
        assert_eq!(&raw[2..4], &[0xCD, 0xAB]);
        assert_eq!(raw[4], 3);
        assert_eq!(raw[5], 2);
        assert_eq!(raw[6], 7);
        assert_eq!(raw[7], 0);
        assert_eq!(&raw[8..16], &0x0102_0304_0506_0708u64.to_le_bytes());
        assert_eq!(&raw[16..20], &[1, 2, 3, 0]);
        assert_eq!(&raw[20..24], &[4, 2, 1, 0]);
        assert_eq!(&raw[24..28], &[8, 6, 2, 0]);
        assert_eq!(&raw[28..32], &[0, 0, 0, 0]);

        let decoded =
            UsbDiagSnapshot::from_le_bytes(&raw).expect("32-Byte-Slice muss dekodierbar sein");
        assert_eq!(decoded.controller_count, 0x1234);
        assert_eq!(decoded.device_count, 0xABCD);
        assert_eq!(decoded.keyboard_count, 3);
        assert_eq!(decoded.bind_fail_count, 2);
        assert_eq!(decoded.last_bind_err_code, 7);
        assert_eq!(decoded._pad, 0);
        assert_eq!(decoded.kbd_report_count, 0x0102_0304_0506_0708);
        assert_eq!(decoded.ctrl_kinds, [1, 2, 3, 0]);
        assert_eq!(decoded.ctrl_devs, [4, 2, 1, 0]);
        assert_eq!(decoded.ctrl_ports, [8, 6, 2, 0]);
        assert_eq!(decoded._pad2, 0);
        assert_eq!(decoded.to_le_bytes(), raw);

        // Zu kurze Slices müssen abgelehnt werden; längere Slices lesen die ersten 32 Bytes.
        assert!(UsbDiagSnapshot::from_le_bytes(&raw[..31]).is_none());
        let mut extended = [0xFFu8; 40];
        extended[..32].copy_from_slice(&raw);
        assert_eq!(UsbDiagSnapshot::from_le_bytes(&extended), Some(decoded));
    }

    #[test]
    fn usb_bot_scsi_flags_word0_roundtrip() {
        for lun in [0u8, 1, 7, 15, 255] {
            let flags = UsbBotScsiFlags {
                bot_idx: 0x1234,
                dir_in: lun % 2 == 0,
                use_peer: true,
                lun,
            };
            let w0 = flags.to_word0();
            assert_eq!((w0 >> 32) & 0xFF, lun as u64);
            assert_eq!(w0 & 0xFFFF, 0x1234);
            assert!(((w0 >> 24) & 0xFF) != 0);
            assert_eq!(UsbBotScsiFlags::from_word0(w0), flags);
        }
    }
}
