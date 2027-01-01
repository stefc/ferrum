//! OHCI-Host-Controller-Treiber (USB 1.1, `ProgIF 0x10`).
//!
//! Primär gedacht für die `MCP79`-Companion-Controller auf dem `MacBook5,2` (`A1181`),
//! die nach dem `EHCI`-`PortOwner = 1`-Handoff interne Full-/Low-Speed-Geräte bedienen.
//! `HCCA` (`256 B`), `Control-ED` (`16 B`), `4 × TD` sowie Setup- und `512-B`-Datenpuffer
//! liegen in **einer** 4-KiB-`ZoneDma32`-Seite.

use crate::ch9::SetupPacket;
use crate::{
    cache_flush_range, memory_barrier, mmio_read32, mmio_write32, UsbControllerKind, UsbError,
    UsbHostController, UsbInterruptPipeConfig, UsbPipeHandle, UsbPortStatus, UsbRouteInfo,
    UsbSpeed, MAX_INTERRUPT_PIPES_PER_HC,
};
#[cfg(feature = "storage")]
use crate::{UsbBulkPairConfig, UsbBulkPairHandle, MAX_BULK_PAIRS_PER_HC};
use ferrum_common::HalPlatform;

// OHCI Operational-Register (Offsets ab BAR0)
const HC_CONTROL: u64 = 0x04;
const HC_CMD_STATUS: u64 = 0x08;
const HC_INT_STATUS: u64 = 0x0C;
const HC_INT_DISABLE: u64 = 0x14;
const HC_HCCA: u64 = 0x18;
const HC_CTRL_HEAD_ED: u64 = 0x20;
const HC_CTRL_CUR_ED: u64 = 0x24;
#[cfg(feature = "storage")]
const HC_BULK_HEAD_ED: u64 = 0x28;
#[cfg(feature = "storage")]
const HC_BULK_CUR_ED: u64 = 0x2C;
const HC_FM_INTERVAL: u64 = 0x34;
const HC_RH_DESC_A: u64 = 0x48;
const HC_RH_STATUS: u64 = 0x50;
const HC_RH_PORT_STATUS_BASE: u64 = 0x54;

// HcControl-Bits
const CTRL_PLE: u32 = 1 << 2;
const CTRL_CLE: u32 = 1 << 4;
#[cfg(feature = "storage")]
const CTRL_BLE: u32 = 1 << 5;
const CTRL_HCFS_OPERATIONAL: u32 = 0x2 << 6;
const CTRL_IR: u32 = 1 << 8;

// HcCommandStatus-Bits
const CMD_HCR: u32 = 1 << 0;
const CMD_CLF: u32 = 1 << 1;
#[cfg(feature = "storage")]
const CMD_BLF: u32 = 1 << 2;
const CMD_OCR: u32 = 1 << 3;

/// Reines Write-to-Set-Kommandowort für `HcCommandStatus.BLF` (kein RMW!).
#[cfg(feature = "storage")]
#[inline]
pub const fn build_cmd_status_blf() -> u32 {
    CMD_BLF
}

// HcRhPortStatus-Bits
const RH_PS_CCS: u32 = 1 << 0;
const RH_PS_PES: u32 = 1 << 1;
const RH_PS_PRS: u32 = 1 << 4;
const RH_PS_PPS: u32 = 1 << 8;
const RH_PS_LSDA: u32 = 1 << 9;
const RH_PS_PRSC: u32 = 1 << 20;

// HcRhStatus-Bits
const RH_STATUS_LPSC: u32 = 1 << 16;

// ED-Flags
#[cfg(feature = "storage")]
const ED_OUT: u32 = 0b01 << 11;
const ED_IN: u32 = 0b10 << 11;
const ED_SKIP: u32 = 1 << 14;
const ED_LOW_SPEED: u32 = 1 << 13;

// TD-Flags
const TD_DP_SETUP: u32 = 0b00 << 19;
const TD_DP_OUT: u32 = 0b01 << 19;
const TD_DP_IN: u32 = 0b10 << 19;
const TD_DI_NONE: u32 = 0b111 << 21;
const TD_T_FROM_ED: u32 = 0b00 << 24;
const TD_T_DATA0: u32 = 0b10 << 24;
const TD_T_DATA1: u32 = 0b11 << 24;
const TD_CC_NOT_ACCESSED: u32 = 0b1111 << 28;
const TD_ROUNDING: u32 = 1 << 18;

// Offsets innerhalb der 4-KiB-ZoneDma32-Seite
const OFF_HCCA: usize = 0x000;
const OFF_CTRL_ED: usize = 0x100;
const OFF_TDS: usize = 0x120;
const OFF_SETUP_BUF: usize = 0x200;
const OFF_DATA_BUF: usize = 0x400;
const MAX_DATA_BUF: usize = 512;
// Freie Region ab 0x600: 4 × IntrPipeSlot à 0x80 B = 0x200 B (0x600..0x800):
//   +0x00: OhciEd (16 B), +0x10: TD0 (16 B), +0x20: TD1 (16 B), +0x40: Puffer (64 B).
const OFF_INTR_BASE: usize = 0x600;
const INTR_SLOT_STRIDE: usize = 0x80;
const INTR_TD0_OFFSET: usize = 0x10;
const INTR_TD1_OFFSET: usize = 0x20;
const INTR_BUF_OFFSET: usize = 0x40;
const MAX_INTR_PACKET_SIZE: u16 = 64;
// Freie Region ab 0x800 für synchrone Mass-Storage-Bulk-Paare (OHCI Feature `storage`):
//   0x800..0x880: 4 × (Bulk-IN ED 16 B + Bulk-OUT ED 16 B) = 128 B
//   0x900..0xB00: 32 × General TD (512 B) -> bis zu 31 × 4 KiB = 124 KiB + Dummy-Tail
#[cfg(feature = "storage")]
const OFF_BULK_EDS: usize = 0x800;
#[cfg(feature = "storage")]
const OFF_BULK_TDS: usize = 0x900;
#[cfg(feature = "storage")]
const MAX_BULK_TDS: usize = 32;

/// OHCI Host Controller Communications Area (`256 Bytes`, `256-Byte`-ausgerichtet).
#[repr(C, align(256))]
#[derive(Debug, Clone, Copy)]
pub struct OhciHcca {
    /// Interrupt-ED-Tabellenzeiger (`32` Einträge).
    pub interrupt_table: [u32; 32],
    /// Aktuelle Frame-Nummer (von Hardware aktualisiert).
    pub frame_number: u16,
    /// Padding.
    pub pad1: u16,
    /// Zeiger auf die abgeschlossene `DoneHead`-TD-Liste.
    pub done_head: u32,
    /// Reserviert auf `256 B` Gesamtgröße.
    pub reserved: [u8; 116],
}

/// OHCI Endpoint Descriptor (`16 Bytes`, `16-Byte`-ausgerichtet).
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct OhciEd {
    /// Funktion, Endpoint, Richtung, Speed, Skip, Format und MaxPacketSize.
    pub control: u32,
    /// Physischer Zeiger auf den Tail-TD (Dummy).
    pub tail_p: u32,
    /// Physischer Zeiger auf den Head-TD (inkl. Halted-/Toggle-Carry-Bits).
    pub head_p: u32,
    /// Physischer Zeiger auf den nächsten ED.
    pub next_ed: u32,
}

/// OHCI General Transfer Descriptor (`16 Bytes`, `16-Byte`-ausgerichtet).
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct OhciTd {
    /// Rounding, Direction PID, DelayInterrupt, Toggle, ErrorCount und ConditionCode.
    pub control: u32,
    /// Current Buffer Pointer (`0` bei Zero-Length-Transfers).
    pub cbp: u32,
    /// Zeiger auf den nächsten TD.
    pub next_td: u32,
    /// Buffer End Pointer (inklusive Adresse des letzten Bytes).
    pub be: u32,
}

const _: () = {
    assert!(core::mem::size_of::<OhciHcca>() == 256);
    assert!(core::mem::align_of::<OhciHcca>() == 256);
    assert!(core::mem::size_of::<OhciEd>() == 16);
    assert!(core::mem::align_of::<OhciEd>() == 16);
    assert!(core::mem::size_of::<OhciTd>() == 16);
    assert!(core::mem::align_of::<OhciTd>() == 16);
};

/// Baut das `control`-Wort eines `OhciEd`.
pub const fn build_ed_control(dev_addr: u8, ep_num: u8, low_speed: bool, max_packet: u16) -> u32 {
    let mut ctl = (dev_addr as u32 & 0x7F)
        | ((ep_num as u32 & 0x0F) << 7)
        | ((max_packet as u32 & 0x7FF) << 16);
    if low_speed {
        ctl |= ED_LOW_SPEED;
    }
    ctl
}

/// Baut das `control`-Wort eines `OhciTd`.
pub const fn build_td_control(dir_pid: u32, data1: bool, rounding: bool) -> u32 {
    let toggle = if data1 { TD_T_DATA1 } else { TD_T_DATA0 };
    let mut ctl = dir_pid | TD_DI_NONE | toggle | TD_CC_NOT_ACCESSED;
    if rounding {
        ctl |= TD_ROUNDING;
    }
    ctl
}

/// Zustand eines belegten OHCI-`Interrupt-IN`-Slots (Ping-Pong Active/Tail-TD).
#[derive(Clone, Copy)]
struct IntrPipeSlot {
    active: bool,
    max_packet: u16,
    active_td_idx: u8,
}

impl IntrPipeSlot {
    const fn empty() -> Self {
        Self {
            active: false,
            max_packet: 0,
            active_td_idx: 0,
        }
    }
}

/// Zustand eines belegten OHCI-Bulk-IN/OUT-Pipe-Paares (`USB-BOT` auf `A1181`).
#[cfg(feature = "storage")]
#[derive(Clone, Copy)]
struct BulkPairSlot {
    active: bool,
    dev_addr: u8,
    route: UsbRouteInfo,
    speed: UsbSpeed,
    in_ep_num: u8,
    in_max_packet: u16,
    in_data1: bool,
    out_ep_num: u8,
    out_max_packet: u16,
    out_data1: bool,
}

#[cfg(feature = "storage")]
impl BulkPairSlot {
    const fn empty() -> Self {
        Self {
            active: false,
            dev_addr: 0,
            route: UsbRouteInfo::from_root_port(1),
            speed: UsbSpeed::Full,
            in_ep_num: 0,
            in_max_packet: 64,
            in_data1: false,
            out_ep_num: 0,
            out_max_packet: 64,
            out_data1: false,
        }
    }
}

/// Aktiver OHCI-Host-Controller.
pub struct OhciController {
    mmio_base: u64,
    port_count: u8,
    dma_cpu: u64,
    dma_phys: u32,
    intr_pipes: [IntrPipeSlot; MAX_INTERRUPT_PIPES_PER_HC],
    #[cfg(feature = "storage")]
    bulk_pairs: [BulkPairSlot; MAX_BULK_PAIRS_PER_HC],
}

impl OhciController {
    /// Initialisiert den OHCI-Controller an `mmio_base`, führt den `IR`/`OCR`-Ownership-Handoff
    /// durch, schaltet in `UsbOperational` und legt `HCCA` + `Control-ED`/`TD`-Pool an.
    ///
    /// # Safety
    /// `mmio_base` muss die uncached gemappte `BAR0`-Adresse eines echten OHCI-Controllers sein.
    pub unsafe fn init(mmio_base: u64, plat: &mut dyn HalPlatform) -> Result<Self, UsbError> {
        // 1. BIOS/SMM Ownership-Handoff (IR -> OCR).
        let ctrl = unsafe { mmio_read32(mmio_base + HC_CONTROL) };
        if (ctrl & CTRL_IR) != 0 {
            unsafe { mmio_write32(mmio_base + HC_CMD_STATUS, CMD_OCR) };
            for _ in 0..500 {
                if (unsafe { mmio_read32(mmio_base + HC_CONTROL) } & CTRL_IR) == 0 {
                    break;
                }
                plat.stall_us(1_000);
            }
        }

        // 2. FrameInterval sichern und Host-Controller-Reset ausführen.
        let saved_fmi = unsafe { mmio_read32(mmio_base + HC_FM_INTERVAL) };
        let fm_interval = if (saved_fmi & 0x3FFF) != 0 {
            saved_fmi
        } else {
            (0x2778 << 16) | 0x2EDF
        };

        unsafe { mmio_write32(mmio_base + HC_CMD_STATUS, CMD_HCR) };
        let mut reset_done = false;
        for _ in 0..20 {
            if (unsafe { mmio_read32(mmio_base + HC_CMD_STATUS) } & CMD_HCR) == 0 {
                reset_done = true;
                break;
            }
            plat.stall_us(100);
        }
        if !reset_done {
            return Err(UsbError::Timeout);
        }

        // 3. 1× 4-KiB-ZoneDma32-Seite allozieren (`cpu_virt` vs. `dma_phys` getrennt).
        let dma_alloc = plat.alloc_dma_region(1).ok_or(UsbError::DmaAllocFailed)?;
        if dma_alloc.dma_phys > u32::MAX as u64 {
            plat.free_dma_region(dma_alloc);
            return Err(UsbError::DmaAllocFailed);
        }
        let dma_cpu = dma_alloc.cpu_virt as u64;
        let dma_phys = dma_alloc.dma_phys as u32;
        unsafe { core::ptr::write_bytes(dma_alloc.cpu_virt as *mut u8, 0, 4096) };

        // 4. HCCA und Control-ED konfigurieren (initial mit SKIP).
        let ctrl_ed = (dma_cpu + OFF_CTRL_ED as u64) as usize as *mut OhciEd;
        unsafe {
            (*ctrl_ed).control = ED_SKIP;
            cache_flush_range(dma_cpu, 4096);
        }

        let rh_desc_a = unsafe { mmio_read32(mmio_base + HC_RH_DESC_A) };
        let port_count = (rh_desc_a & 0xFF) as u8;

        // 5. Controller in UsbOperational bringen und Root-Hub-Power aktivieren.
        unsafe {
            mmio_write32(mmio_base + HC_INT_DISABLE, 0xFFFF_FFFF);
            mmio_write32(mmio_base + HC_HCCA, dma_phys + OFF_HCCA as u32);
            mmio_write32(mmio_base + HC_CTRL_HEAD_ED, dma_phys + OFF_CTRL_ED as u32);
            mmio_write32(mmio_base + HC_CTRL_CUR_ED, 0);
            mmio_write32(mmio_base + HC_FM_INTERVAL, fm_interval);
            mmio_write32(mmio_base + HC_CONTROL, CTRL_HCFS_OPERATIONAL | CTRL_CLE);
            mmio_write32(mmio_base + HC_RH_STATUS, RH_STATUS_LPSC);
        }
        plat.stall_us(20_000);

        Ok(Self {
            mmio_base,
            port_count,
            dma_cpu,
            dma_phys,
            intr_pipes: [IntrPipeSlot::empty(); MAX_INTERRUPT_PIPES_PER_HC],
            #[cfg(feature = "storage")]
            bulk_pairs: [BulkPairSlot::empty(); MAX_BULK_PAIRS_PER_HC],
        })
    }

    fn port_addr(&self, port: u8) -> Result<u64, UsbError> {
        if port == 0 || port > self.port_count {
            return Err(UsbError::InvalidPort);
        }
        Ok(self.mmio_base + HC_RH_PORT_STATUS_BASE + ((port - 1) as u64) * 4)
    }

    fn td_ptr(&self, idx: usize) -> *mut OhciTd {
        (self.dma_cpu + OFF_TDS as u64 + (idx * core::mem::size_of::<OhciTd>()) as u64) as usize
            as *mut OhciTd
    }

    fn td_phys(&self, idx: usize) -> u32 {
        self.dma_phys + OFF_TDS as u32 + (idx * core::mem::size_of::<OhciTd>()) as u32
    }

    const fn intr_slot_offset(slot: usize) -> usize {
        OFF_INTR_BASE + slot * INTR_SLOT_STRIDE
    }

    fn intr_ed_ptr(&self, slot: usize) -> *mut OhciEd {
        (self.dma_cpu + Self::intr_slot_offset(slot) as u64) as usize as *mut OhciEd
    }

    fn intr_ed_phys(&self, slot: usize) -> u32 {
        self.dma_phys + Self::intr_slot_offset(slot) as u32
    }

    fn intr_td_ptr(&self, slot: usize, td_idx: u8) -> *mut OhciTd {
        let off = if td_idx == 0 {
            INTR_TD0_OFFSET
        } else {
            INTR_TD1_OFFSET
        };
        (self.dma_cpu + (Self::intr_slot_offset(slot) + off) as u64) as usize as *mut OhciTd
    }

    fn intr_td_phys(&self, slot: usize, td_idx: u8) -> u32 {
        let off = if td_idx == 0 {
            INTR_TD0_OFFSET
        } else {
            INTR_TD1_OFFSET
        };
        self.dma_phys + (Self::intr_slot_offset(slot) + off) as u32
    }

    fn intr_buf_cpu(&self, slot: usize) -> u64 {
        self.dma_cpu + (Self::intr_slot_offset(slot) + INTR_BUF_OFFSET) as u64
    }

    fn intr_buf_phys(&self, slot: usize) -> u32 {
        self.dma_phys + (Self::intr_slot_offset(slot) + INTR_BUF_OFFSET) as u32
    }

    #[cfg(feature = "storage")]
    fn bulk_ed_ptr(&self, slot: usize, direction_in: bool) -> *mut OhciEd {
        let off = OFF_BULK_EDS + slot * 32 + if direction_in { 0 } else { 16 };
        (self.dma_cpu + off as u64) as usize as *mut OhciEd
    }

    #[cfg(feature = "storage")]
    fn bulk_ed_phys(&self, slot: usize, direction_in: bool) -> u32 {
        let off = OFF_BULK_EDS + slot * 32 + if direction_in { 0 } else { 16 };
        self.dma_phys + off as u32
    }

    #[cfg(feature = "storage")]
    fn bulk_td_ptr(&self, idx: usize) -> *mut OhciTd {
        let off = OFF_BULK_TDS + idx * core::mem::size_of::<OhciTd>();
        (self.dma_cpu + off as u64) as usize as *mut OhciTd
    }

    #[cfg(feature = "storage")]
    fn bulk_td_phys(&self, idx: usize) -> u32 {
        let off = OFF_BULK_TDS + idx * core::mem::size_of::<OhciTd>();
        self.dma_phys + off as u32
    }

    #[cfg(feature = "storage")]
    fn disable_bulk_list_and_wait(&self, plat: &mut dyn HalPlatform) {
        unsafe {
            let ctrl = mmio_read32(self.mmio_base + HC_CONTROL);
            if (ctrl & CTRL_BLE) != 0 {
                mmio_write32(self.mmio_base + HC_CONTROL, ctrl & !CTRL_BLE);
                // Mindestens einen 1-ms-SOF-Frame warten, bevor BulkHeadED umgehängt wird.
                plat.stall_us(1_500);
            }
            mmio_write32(self.mmio_base + HC_BULK_CUR_ED, 0);
        }
    }
}

impl UsbHostController for OhciController {
    fn kind(&self) -> UsbControllerKind {
        UsbControllerKind::Ohci
    }

    fn port_count(&self) -> u8 {
        self.port_count
    }

    fn port_status(&self, port: u8) -> UsbPortStatus {
        let Ok(addr) = self.port_addr(port) else {
            return UsbPortStatus::default();
        };
        let ps = unsafe { mmio_read32(addr) };
        let connected = (ps & RH_PS_CCS) != 0;
        let speed_hint = if !connected {
            None
        } else if (ps & RH_PS_LSDA) != 0 {
            Some(UsbSpeed::Low)
        } else {
            Some(UsbSpeed::Full)
        };
        UsbPortStatus {
            connected,
            enabled: (ps & RH_PS_PES) != 0,
            powered: (ps & RH_PS_PPS) != 0,
            reset: (ps & RH_PS_PRS) != 0,
            owner_companion: false,
            speed_hint,
        }
    }

    fn reset_and_enable_port(
        &mut self,
        port: u8,
        plat: &mut dyn HalPlatform,
    ) -> Result<UsbSpeed, UsbError> {
        let addr = self.port_addr(port)?;
        let ps = unsafe { mmio_read32(addr) };
        if (ps & RH_PS_CCS) == 0 {
            return Err(UsbError::Timeout);
        }

        // Port-Reset auslösen (SetPortReset).
        unsafe { mmio_write32(addr, RH_PS_PRS) };
        let mut after = 0u32;
        for _ in 0..100 {
            plat.stall_us(1_000);
            after = unsafe { mmio_read32(addr) };
            if (after & RH_PS_PRSC) != 0 || (after & RH_PS_PRS) == 0 {
                break;
            }
        }
        unsafe { mmio_write32(addr, RH_PS_PRSC) };

        if (after & RH_PS_PES) == 0 {
            return Err(UsbError::TransactionError);
        }
        plat.stall_us(10_000);
        if (after & RH_PS_LSDA) != 0 {
            Ok(UsbSpeed::Low)
        } else {
            Ok(UsbSpeed::Full)
        }
    }

    fn control_transfer(
        &mut self,
        _port: u8,
        dev_addr: u8,
        speed: UsbSpeed,
        max_packet0: u16,
        setup: SetupPacket,
        data: &mut [u8],
        direction_in: bool,
        plat: &mut dyn HalPlatform,
    ) -> Result<usize, UsbError> {
        let xfer_len = data.len().min(MAX_DATA_BUF);
        if data.len() > MAX_DATA_BUF {
            return Err(UsbError::BufferTooSmall);
        }

        let setup_cpu = (self.dma_cpu + OFF_SETUP_BUF as u64) as usize as *mut u8;
        let setup_phys = self.dma_phys + OFF_SETUP_BUF as u32;
        let data_cpu = (self.dma_cpu + OFF_DATA_BUF as u64) as usize as *mut u8;
        let data_phys = self.dma_phys + OFF_DATA_BUF as u32;

        let setup_bytes = setup.to_bytes();
        unsafe {
            core::ptr::copy_nonoverlapping(setup_bytes.as_ptr(), setup_cpu, 8);
            if !direction_in && xfer_len > 0 {
                core::ptr::copy_nonoverlapping(data.as_ptr(), data_cpu, xfer_len);
            } else if xfer_len > 0 {
                core::ptr::write_bytes(data_cpu, 0, xfer_len);
            }
        }

        // TD-Kette aufbauen: SETUP (0) -> [DATA (1)] -> STATUS -> Dummy-Tail.
        let mut idx = 0usize;
        let setup_td = self.td_ptr(idx);
        unsafe {
            *setup_td = OhciTd {
                control: build_td_control(TD_DP_SETUP, false, false),
                cbp: setup_phys,
                next_td: self.td_phys(idx + 1),
                be: setup_phys + 7,
            };
        }
        idx += 1;

        let data_td_idx = if xfer_len > 0 {
            let td = self.td_ptr(idx);
            let dir = if direction_in { TD_DP_IN } else { TD_DP_OUT };
            unsafe {
                *td = OhciTd {
                    control: build_td_control(dir, true, direction_in),
                    cbp: data_phys,
                    next_td: self.td_phys(idx + 1),
                    be: data_phys + xfer_len as u32 - 1,
                };
            }
            let ret = Some(idx);
            idx += 1;
            ret
        } else {
            None
        };

        let status_td = self.td_ptr(idx);
        let status_dir = if xfer_len > 0 && direction_in {
            TD_DP_OUT
        } else {
            TD_DP_IN
        };
        let tail_idx = idx + 1;
        unsafe {
            *status_td = OhciTd {
                control: build_td_control(status_dir, true, false),
                cbp: 0,
                next_td: self.td_phys(tail_idx),
                be: 0,
            };
            *self.td_ptr(tail_idx) = OhciTd::default();
        }

        let ctrl_ed = (self.dma_cpu + OFF_CTRL_ED as u64) as usize as *mut OhciEd;
        let low_speed = matches!(speed, UsbSpeed::Low);
        unsafe {
            (*ctrl_ed).control = build_ed_control(dev_addr, 0, low_speed, max_packet0);
            (*ctrl_ed).head_p = self.td_phys(0);
            (*ctrl_ed).tail_p = self.td_phys(tail_idx);
            (*ctrl_ed).next_ed = 0;
            cache_flush_range(self.dma_cpu, 4096);
            mmio_write32(self.mmio_base + HC_CTRL_CUR_ED, 0);
            mmio_write32(self.mmio_base + HC_CMD_STATUS, CMD_CLF);
        }

        // Polling bis HeadP == TailP oder Halted-Bit (Bit 0) gesetzt.
        let tail_phys = self.td_phys(tail_idx);
        let mut done = false;
        let mut halted = false;
        for _ in 0..500 {
            memory_barrier();
            unsafe { cache_flush_range(self.dma_cpu + OFF_CTRL_ED as u64, 128) };
            let head = unsafe { core::ptr::read_volatile(&(*ctrl_ed).head_p) };
            if (head & 0x1) != 0 {
                halted = true;
                break;
            }
            if (head & !0xF) == tail_phys {
                done = true;
                break;
            }
            plat.stall_us(1_000);
        }

        unsafe {
            (*ctrl_ed).control |= ED_SKIP;
            cache_flush_range(self.dma_cpu + OFF_CTRL_ED as u64, 16);
        }

        if halted {
            return Err(UsbError::Stall);
        }
        if !done {
            return Err(UsbError::Timeout);
        }

        let transferred = if let Some(di) = data_td_idx {
            let td = self.td_ptr(di);
            unsafe { cache_flush_range(self.dma_cpu + OFF_TDS as u64, 64) };
            let cbp = unsafe { core::ptr::read_volatile(&(*td).cbp) };
            let got = if cbp == 0 {
                xfer_len
            } else {
                (cbp.saturating_sub(data_phys) as usize).min(xfer_len)
            };
            if direction_in && got > 0 {
                unsafe {
                    cache_flush_range(self.dma_cpu + OFF_DATA_BUF as u64, got);
                    core::ptr::copy_nonoverlapping(data_cpu, data.as_mut_ptr(), got);
                }
            }
            got
        } else {
            0
        };

        Ok(transferred)
    }

    fn control_transfer_routed(
        &mut self,
        route: UsbRouteInfo,
        dev_addr: u8,
        speed: UsbSpeed,
        max_packet0: u16,
        setup: SetupPacket,
        data: &mut [u8],
        direction_in: bool,
        plat: &mut dyn HalPlatform,
    ) -> Result<usize, UsbError> {
        self.control_transfer(
            route.root_port,
            dev_addr,
            speed,
            max_packet0,
            setup,
            data,
            direction_in,
            plat,
        )
    }

    fn open_interrupt_in(
        &mut self,
        cfg: UsbInterruptPipeConfig,
        _plat: &mut dyn HalPlatform,
    ) -> Result<UsbPipeHandle, UsbError> {
        if cfg.ep_num == 0 || cfg.ep_num > 15 || cfg.max_packet_size == 0 {
            return Err(UsbError::ProtocolError);
        }
        let slot = self
            .intr_pipes
            .iter()
            .position(|p| !p.active)
            .ok_or(UsbError::NoSlots)?;

        let max_pkt = cfg.max_packet_size.min(MAX_INTR_PACKET_SIZE);
        let low_speed = matches!(cfg.speed, UsbSpeed::Low);

        let ed = self.intr_ed_ptr(slot);
        let ed_phys = self.intr_ed_phys(slot);
        let td_active = self.intr_td_ptr(slot, 0);
        let td_active_phys = self.intr_td_phys(slot, 0);
        let td_tail = self.intr_td_ptr(slot, 1);
        let td_tail_phys = self.intr_td_phys(slot, 1);
        let buf_cpu = self.intr_buf_cpu(slot);
        let buf_phys = self.intr_buf_phys(slot);

        unsafe {
            core::ptr::write_bytes(
                buf_cpu as usize as *mut u8,
                0,
                MAX_INTR_PACKET_SIZE as usize,
            );
            *td_active = OhciTd {
                control: TD_DP_IN | TD_DI_NONE | TD_T_FROM_ED | TD_ROUNDING | TD_CC_NOT_ACCESSED,
                cbp: buf_phys,
                next_td: td_tail_phys,
                be: buf_phys + max_pkt as u32 - 1,
            };
            *td_tail = OhciTd::default();
            *ed = OhciEd {
                control: build_ed_control(cfg.dev_addr, cfg.ep_num, low_speed, max_pkt) | ED_IN,
                tail_p: td_tail_phys,
                head_p: td_active_phys,
                next_ed: 0,
            };
            cache_flush_range(ed as usize as u64, INTR_SLOT_STRIDE);

            // In jeden 8. Slot von HCCA::interrupt_table[0..32] einhängen.
            let hcca = (self.dma_cpu + OFF_HCCA as u64) as usize as *mut OhciHcca;
            let mut idx = slot;
            while idx < 32 {
                core::ptr::write_volatile(&mut (*hcca).interrupt_table[idx], ed_phys);
                idx += 8;
            }
            cache_flush_range(hcca as usize as u64, 256);

            let ctrl = mmio_read32(self.mmio_base + HC_CONTROL);
            mmio_write32(self.mmio_base + HC_CONTROL, ctrl | CTRL_PLE);
        }

        self.intr_pipes[slot] = IntrPipeSlot {
            active: true,
            max_packet: max_pkt,
            active_td_idx: 0,
        };
        Ok(UsbPipeHandle(slot as u8))
    }

    fn poll_interrupt_in(
        &mut self,
        pipe: UsbPipeHandle,
        out: &mut [u8],
        _plat: &mut dyn HalPlatform,
    ) -> Result<Option<usize>, UsbError> {
        let slot = pipe.0 as usize;
        if slot >= MAX_INTERRUPT_PIPES_PER_HC || !self.intr_pipes[slot].active {
            return Err(UsbError::ProtocolError);
        }
        let max_pkt = self.intr_pipes[slot].max_packet;
        let cur_idx = self.intr_pipes[slot].active_td_idx;
        let next_idx = cur_idx ^ 1;

        let ed = self.intr_ed_ptr(slot);
        let td_done = self.intr_td_ptr(slot, cur_idx);
        let td_new_active = self.intr_td_ptr(slot, next_idx);
        let td_new_tail_phys = self.intr_td_phys(slot, cur_idx);
        let buf_cpu = self.intr_buf_cpu(slot);
        let buf_phys = self.intr_buf_phys(slot);

        unsafe {
            memory_barrier();
            cache_flush_range(ed as usize as u64, INTR_SLOT_STRIDE);
            let head_p = core::ptr::read_volatile(&(*ed).head_p);
            if (head_p & 0x1) != 0 {
                return Err(UsbError::Stall);
            }
            let tail_p = core::ptr::read_volatile(&(*ed).tail_p);
            if (head_p & !0xF) != tail_p {
                return Ok(None);
            }

            let cbp = core::ptr::read_volatile(&(*td_done).cbp);
            let actual = if cbp == 0 {
                max_pkt as usize
            } else {
                (cbp.saturating_sub(buf_phys) as usize).min(max_pkt as usize)
            };
            let copy_len = actual.min(out.len());
            if copy_len > 0 {
                cache_flush_range(buf_cpu, copy_len);
                core::ptr::copy_nonoverlapping(
                    buf_cpu as usize as *const u8,
                    out.as_mut_ptr(),
                    copy_len,
                );
            }

            // Ping-Pong: bisheriger Tail-TD wird neuer Active-TD (TD_T_FROM_ED bewahrt toggleCarry!).
            *td_new_active = OhciTd {
                control: TD_DP_IN | TD_DI_NONE | TD_T_FROM_ED | TD_ROUNDING | TD_CC_NOT_ACCESSED,
                cbp: buf_phys,
                next_td: td_new_tail_phys,
                be: buf_phys + max_pkt as u32 - 1,
            };
            *td_done = OhciTd::default();
            // Barriere vor tail_p-Update, damit OHCI niemals einen unfertigen TD sieht.
            cache_flush_range(
                td_new_active as usize as u64,
                core::mem::size_of::<OhciTd>(),
            );
            cache_flush_range(td_done as usize as u64, core::mem::size_of::<OhciTd>());
            memory_barrier();
            core::ptr::write_volatile(&mut (*ed).tail_p, td_new_tail_phys);
            cache_flush_range(ed as usize as u64, core::mem::size_of::<OhciEd>());

            self.intr_pipes[slot].active_td_idx = next_idx;
            Ok(Some(copy_len))
        }
    }

    fn close_interrupt_pipe(&mut self, pipe: UsbPipeHandle, _plat: &mut dyn HalPlatform) {
        let slot = pipe.0 as usize;
        if slot >= MAX_INTERRUPT_PIPES_PER_HC || !self.intr_pipes[slot].active {
            return;
        }
        unsafe {
            let ed = self.intr_ed_ptr(slot);
            (*ed).control |= ED_SKIP;
            cache_flush_range(ed as usize as u64, 16);

            let hcca = (self.dma_cpu + OFF_HCCA as u64) as usize as *mut OhciHcca;
            let mut idx = slot;
            while idx < 32 {
                core::ptr::write_volatile(&mut (*hcca).interrupt_table[idx], 0);
                idx += 8;
            }
            cache_flush_range(hcca as usize as u64, 256);
        }
        self.intr_pipes[slot] = IntrPipeSlot::empty();
        if self.intr_pipes.iter().all(|p| !p.active) {
            unsafe {
                let ctrl = mmio_read32(self.mmio_base + HC_CONTROL);
                mmio_write32(self.mmio_base + HC_CONTROL, ctrl & !CTRL_PLE);
            }
        }
    }

    #[cfg(feature = "storage")]
    fn open_bulk_pair(
        &mut self,
        cfg: UsbBulkPairConfig,
        _plat: &mut dyn HalPlatform,
    ) -> Result<UsbBulkPairHandle, UsbError> {
        if cfg.in_ep_num == 0
            || cfg.in_ep_num > 15
            || cfg.out_ep_num == 0
            || cfg.out_ep_num > 15
            || cfg.in_max_packet == 0
            || cfg.out_max_packet == 0
        {
            return Err(UsbError::ProtocolError);
        }
        let slot = self
            .bulk_pairs
            .iter()
            .position(|p| !p.active)
            .ok_or(UsbError::NoSlots)?;
        self.bulk_pairs[slot] = BulkPairSlot {
            active: true,
            dev_addr: cfg.dev_addr,
            route: cfg.route,
            speed: cfg.speed,
            in_ep_num: cfg.in_ep_num,
            in_max_packet: cfg.in_max_packet.min(64),
            in_data1: false,
            out_ep_num: cfg.out_ep_num,
            out_max_packet: cfg.out_max_packet.min(64),
            out_data1: false,
        };
        Ok(UsbBulkPairHandle(slot as u8))
    }

    #[cfg(feature = "storage")]
    fn bulk_transfer(
        &mut self,
        pair: UsbBulkPairHandle,
        direction_in: bool,
        buf_phys: u64,
        len: usize,
        timeout_ms: u32,
        plat: &mut dyn HalPlatform,
    ) -> Result<usize, UsbError> {
        let slot_idx = pair.0 as usize;
        if slot_idx >= MAX_BULK_PAIRS_PER_HC || !self.bulk_pairs[slot_idx].active {
            return Err(UsbError::ProtocolError);
        }
        if len > 0 && buf_phys.saturating_add(len as u64) > (u32::MAX as u64 + 1) {
            return Err(UsbError::DmaAllocFailed);
        }
        let slot = self.bulk_pairs[slot_idx];
        let (ep_num, max_pkt, data1) = if direction_in {
            (slot.in_ep_num, slot.in_max_packet, slot.in_data1)
        } else {
            (slot.out_ep_num, slot.out_max_packet, slot.out_data1)
        };
        let dir_pid = if direction_in { TD_DP_IN } else { TD_DP_OUT };
        let ed_dir = if direction_in { ED_IN } else { ED_OUT };

        if len > 0 && !direction_in {
            unsafe { cache_flush_range(plat.phys_to_virt(buf_phys) as u64, len) };
        }

        // Split strikt an 4-KiB-Seitengrenzen: garantiert <= 1 Seite pro OHCI-TD (kein Cross-Page-Quirk).
        let mut td_count = 0usize;
        if len == 0 {
            unsafe {
                *self.bulk_td_ptr(0) = OhciTd {
                    control: dir_pid | TD_DI_NONE | TD_T_FROM_ED | TD_CC_NOT_ACCESSED,
                    cbp: 0,
                    next_td: self.bulk_td_phys(1),
                    be: 0,
                };
            }
            td_count = 1;
        } else {
            let mut rem = len;
            let mut cur = buf_phys as u32;
            while rem > 0 {
                if td_count + 1 >= MAX_BULK_TDS {
                    return Err(UsbError::BufferTooSmall);
                }
                let page_room = 4096usize - ((cur as usize) & 0xFFF);
                let chunk = rem.min(page_room);
                unsafe {
                    *self.bulk_td_ptr(td_count) = OhciTd {
                        control: dir_pid
                            | TD_DI_NONE
                            | TD_T_FROM_ED
                            | if direction_in { TD_ROUNDING } else { 0 }
                            | TD_CC_NOT_ACCESSED,
                        cbp: cur,
                        next_td: self.bulk_td_phys(td_count + 1),
                        be: cur + (chunk as u32) - 1,
                    };
                }
                cur = cur.wrapping_add(chunk as u32);
                rem -= chunk;
                td_count += 1;
            }
        }
        let tail_idx = td_count;
        let tail_phys = self.bulk_td_phys(tail_idx);
        unsafe { *self.bulk_td_ptr(tail_idx) = OhciTd::default() };

        self.disable_bulk_list_and_wait(plat);
        let ed = self.bulk_ed_ptr(slot_idx, direction_in);
        let ed_phys = self.bulk_ed_phys(slot_idx, direction_in);
        let carry = if data1 { 0x2u32 } else { 0x0u32 };
        unsafe {
            *ed = OhciEd {
                control: build_ed_control(
                    slot.dev_addr,
                    ep_num,
                    matches!(slot.speed, UsbSpeed::Low),
                    max_pkt,
                ) | ed_dir,
                tail_p: tail_phys,
                head_p: self.bulk_td_phys(0) | carry,
                next_ed: 0,
            };
            cache_flush_range(
                self.dma_cpu + OFF_BULK_EDS as u64,
                MAX_BULK_PAIRS_PER_HC * 32,
            );
            cache_flush_range(self.dma_cpu + OFF_BULK_TDS as u64, MAX_BULK_TDS * 16);
            mmio_write32(self.mmio_base + HC_BULK_HEAD_ED, ed_phys);
            mmio_write32(self.mmio_base + HC_BULK_CUR_ED, 0);
            let ctrl = mmio_read32(self.mmio_base + HC_CONTROL);
            mmio_write32(self.mmio_base + HC_CONTROL, ctrl | CTRL_BLE);
            mmio_write32(self.mmio_base + HC_CMD_STATUS, build_cmd_status_blf());
        }

        let limit = timeout_ms.max(100);
        let mut done = false;
        let mut halted = false;
        let mut head_after = 0u32;
        for _ in 0..limit {
            memory_barrier();
            unsafe { cache_flush_range(ed as usize as u64, 16) };
            head_after = unsafe { core::ptr::read_volatile(&(*ed).head_p) };
            if (head_after & 0x1) != 0 {
                halted = true;
                break;
            }
            if (head_after & !0xF) == tail_phys {
                done = true;
                break;
            }
            plat.stall_us(1_000);
        }

        unsafe {
            (*ed).control |= ED_SKIP;
            cache_flush_range(ed as usize as u64, 16);
        }
        self.disable_bulk_list_and_wait(plat);

        // Toggle-Carry aus OHCI head_p[1] persistent speichern.
        let next_data1 = (head_after & 0x2) != 0;
        if direction_in {
            self.bulk_pairs[slot_idx].in_data1 = next_data1;
        } else {
            self.bulk_pairs[slot_idx].out_data1 = next_data1;
        }

        if halted {
            return Err(UsbError::Stall);
        }
        if !done {
            return Err(UsbError::Timeout);
        }

        let mut remaining = 0usize;
        if len > 0 {
            unsafe { cache_flush_range(self.dma_cpu + OFF_BULK_TDS as u64, (td_count + 1) * 16) };
            for i in 0..td_count {
                let td = unsafe { core::ptr::read_volatile(self.bulk_td_ptr(i)) };
                if td.cbp != 0 && td.be >= td.cbp {
                    remaining += (td.be - td.cbp + 1) as usize;
                }
            }
            if direction_in {
                unsafe { cache_flush_range(plat.phys_to_virt(buf_phys) as u64, len) };
            }
        }
        Ok(len.saturating_sub(remaining))
    }

    #[cfg(feature = "storage")]
    fn clear_bulk_halt(
        &mut self,
        pair: UsbBulkPairHandle,
        direction_in: bool,
        max_packet0: u16,
        plat: &mut dyn HalPlatform,
    ) -> Result<(), UsbError> {
        let slot_idx = pair.0 as usize;
        if slot_idx >= MAX_BULK_PAIRS_PER_HC || !self.bulk_pairs[slot_idx].active {
            return Err(UsbError::ProtocolError);
        }
        let slot = self.bulk_pairs[slot_idx];
        let ep_addr = if direction_in {
            0x80 | slot.in_ep_num
        } else {
            slot.out_ep_num
        };
        let mut empty = [];
        let _ = self.control_transfer_routed(
            slot.route,
            slot.dev_addr,
            slot.speed,
            max_packet0,
            SetupPacket::clear_endpoint_halt(ep_addr),
            &mut empty,
            false,
            plat,
        )?;
        if direction_in {
            self.bulk_pairs[slot_idx].in_data1 = false;
        } else {
            self.bulk_pairs[slot_idx].out_data1 = false;
        }
        Ok(())
    }

    #[cfg(feature = "storage")]
    fn close_bulk_pair(&mut self, pair: UsbBulkPairHandle, plat: &mut dyn HalPlatform) {
        let slot_idx = pair.0 as usize;
        if slot_idx >= MAX_BULK_PAIRS_PER_HC || !self.bulk_pairs[slot_idx].active {
            return;
        }
        self.disable_bulk_list_and_wait(plat);
        self.bulk_pairs[slot_idx] = BulkPairSlot::empty();
    }

    fn ack_interrupts(&mut self) -> u32 {
        let sts = unsafe { mmio_read32(self.mmio_base + HC_INT_STATUS) };
        if sts != 0 {
            unsafe { mmio_write32(self.mmio_base + HC_INT_STATUS, sts) };
        }
        sts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ohci_ed_and_td_builders_encode_fields() {
        let ed = build_ed_control(5, 0, true, 8);
        assert_eq!(ed & 0x7F, 5);
        assert_ne!(ed & ED_LOW_SPEED, 0);
        assert_eq!((ed >> 16) & 0x7FF, 8);

        let td = build_td_control(TD_DP_IN, true, true);
        assert_eq!(td & (0b11 << 19), TD_DP_IN);
        assert_eq!(td & (0b11 << 24), TD_T_DATA1);
        assert_ne!(td & TD_ROUNDING, 0);
        assert_eq!(td & TD_CC_NOT_ACCESSED, TD_CC_NOT_ACCESSED);
    }

    #[cfg(feature = "storage")]
    #[test]
    fn ohci_cmd_status_blf_write_is_not_rmw() {
        assert_eq!(build_cmd_status_blf(), CMD_BLF);
        assert_eq!(build_cmd_status_blf() & CMD_HCR, 0);
        assert_eq!(build_cmd_status_blf() & CMD_OCR, 0);
        assert_eq!(build_cmd_status_blf() & CMD_CLF, 0);
    }

    #[cfg(feature = "storage")]
    #[test]
    fn ohci_bulk_ed_td_layout_and_toggle_carry() {
        assert_eq!(core::mem::size_of::<OhciEd>(), 16);
        assert_eq!(core::mem::align_of::<OhciEd>(), 16);
        assert_eq!(core::mem::size_of::<OhciTd>(), 16);
        assert_eq!(core::mem::align_of::<OhciTd>(), 16);
        let head_p_data1 = 0x1000u32 | 0x2;
        assert_ne!(head_p_data1 & 0x2, 0);
        let head_p_halt = 0x1000u32 | 0x1;
        assert_ne!(head_p_halt & 0x1, 0);
        assert!(OFF_BULK_TDS + MAX_BULK_TDS * 16 <= 4096);
    }
}
