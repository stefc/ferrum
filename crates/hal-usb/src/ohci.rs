//! OHCI-Host-Controller-Treiber (USB 1.1, `ProgIF 0x10`).
//!
//! Primär gedacht für die `MCP79`-Companion-Controller auf dem `MacBook5,2` (`A1181`),
//! die nach dem `EHCI`-`PortOwner = 1`-Handoff interne Full-/Low-Speed-Geräte bedienen.
//! `HCCA` (`256 B`), `Control-ED` (`16 B`), `4 × TD` sowie Setup- und `512-B`-Datenpuffer
//! liegen in **einer** 4-KiB-`ZoneDma32`-Seite.

use crate::ch9::SetupPacket;
use crate::{
    cache_flush_range, memory_barrier, mmio_read32, mmio_write32, UsbControllerKind, UsbError,
    UsbHostController, UsbPortStatus, UsbSpeed,
};
use ferrum_common::HalPlatform;

// OHCI Operational-Register (Offsets ab BAR0)
const HC_CONTROL: u64 = 0x04;
const HC_CMD_STATUS: u64 = 0x08;
const HC_INT_STATUS: u64 = 0x0C;
const HC_INT_DISABLE: u64 = 0x14;
const HC_HCCA: u64 = 0x18;
const HC_CTRL_HEAD_ED: u64 = 0x20;
const HC_CTRL_CUR_ED: u64 = 0x24;
const HC_FM_INTERVAL: u64 = 0x34;
const HC_RH_DESC_A: u64 = 0x48;
const HC_RH_STATUS: u64 = 0x50;
const HC_RH_PORT_STATUS_BASE: u64 = 0x54;

// HcControl-Bits
const CTRL_CLE: u32 = 1 << 4;
const CTRL_HCFS_OPERATIONAL: u32 = 0x2 << 6;
const CTRL_IR: u32 = 1 << 8;

// HcCommandStatus-Bits
const CMD_HCR: u32 = 1 << 0;
const CMD_CLF: u32 = 1 << 1;
const CMD_OCR: u32 = 1 << 3;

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
const ED_SKIP: u32 = 1 << 14;
const ED_LOW_SPEED: u32 = 1 << 13;

// TD-Flags
const TD_DP_SETUP: u32 = 0b00 << 19;
const TD_DP_OUT: u32 = 0b01 << 19;
const TD_DP_IN: u32 = 0b10 << 19;
const TD_DI_NONE: u32 = 0b111 << 21;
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

/// Aktiver OHCI-Host-Controller.
pub struct OhciController {
    mmio_base: u64,
    port_count: u8,
    dma_cpu: u64,
    dma_phys: u32,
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

        // 3. 1× 4-KiB-ZoneDma32-Seite allozieren.
        let dma_cpu = plat.alloc_dma_pages(1).ok_or(UsbError::DmaAllocFailed)?;
        if dma_cpu > u32::MAX as u64 {
            plat.free_pages(dma_cpu, 1);
            return Err(UsbError::DmaAllocFailed);
        }
        unsafe { core::ptr::write_bytes(dma_cpu as usize as *mut u8, 0, 4096) };
        let dma_phys = dma_cpu as u32;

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
}
