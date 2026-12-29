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

/// Diagnostik-Snapshot für die Ring-0-HUD-Box (`graphics/diag.rs`, `0` HAL-Typen!).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsbDiagSnapshot {
    pub controller_count: u16,
    pub device_count: u16,
    pub keyboard_count: u8,
    pub bind_fail_count: u8,
    pub last_bind_err_code: u8, // 0=none, 1=TMO, 2=STL, 3=BAB, 4=TXE, 5=DMA, 6=SLT, 7=PRO, 8=HLT, 9=UNS
    pub kbd_report_count: u64,
    pub ctrl_kinds: [u8; 4], // 0=none, 1=xHCI, 2=EHCI, 3=OHCI
    pub ctrl_devs: [u8; 4],
    pub ctrl_ports: [u8; 4],
}

impl UsbDiagSnapshot {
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
};
