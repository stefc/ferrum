//! USB Mass Storage Bulk-Only Transport (`BOT`, Class `08:06:50`, `#![no_std]`).
//!
//! Implementiert:
//! - `31-Byte CBW` (`USBC`) + optionale `Data-IN`/`Data-OUT`-Stage + `13-Byte CSW` (`USBS`)
//! - `64-Byte`-Cacheline-Trennung von `CBW` (`+0x000`) und `CSW` (`+0x040`)
//! - `STALL`-Behandlung via `clear_bulk_halt` + `CSW`-Read
//! - Phase-Error-Reset-Recovery (`bCSWStatus == 2`, USB-MSC-BOT §5.3.4)
//! - First-Error-Freeze vor jedem Retry

use ferrum_common::HalPlatform;

use crate::ch9::SetupPacket;
use crate::{UsbBulkPairHandle, UsbError, UsbHostController, UsbRouteInfo, UsbSpeed};

/// `CBW`-Signatur `"USBC"` (Little-Endian).
pub const CBW_SIGNATURE: u32 = 0x4342_5355;
/// `CSW`-Signatur `"USBS"` (Little-Endian).
pub const CSW_SIGNATURE: u32 = 0x5342_5355;

/// `CBW`-Flags: Datenrichtung Device -> Host (`IN`).
pub const CBW_FLAG_IN: u8 = 0x80;
/// `CBW`-Flags: Datenrichtung Host -> Device (`OUT`).
pub const CBW_FLAG_OUT: u8 = 0x00;

/// `CSW`-Statuscodes.
pub const CSW_STATUS_PASSED: u8 = 0x00;
pub const CSW_STATUS_FAILED: u8 = 0x01;
pub const CSW_STATUS_PHASE_ERROR: u8 = 0x02;

/// `31-Byte Command Block Wrapper` (USB-MSC-BOT §5.1).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandBlockWrapper {
    pub d_cbw_signature: u32,
    pub d_cbw_tag: u32,
    pub d_cbw_data_transfer_length: u32,
    pub bm_cbw_flags: u8,
    pub b_cbw_lun: u8,
    pub b_cbw_cb_length: u8,
    pub cbw_cb: [u8; 16],
}

const _: () = assert!(core::mem::size_of::<CommandBlockWrapper>() == 31);

impl CommandBlockWrapper {
    pub fn new(tag: u32, data_len: u32, direction_in: bool, lun: u8, cdb: &[u8]) -> Self {
        let mut cbw_cb = [0u8; 16];
        let n = cdb.len().min(16);
        cbw_cb[..n].copy_from_slice(&cdb[..n]);
        Self {
            d_cbw_signature: CBW_SIGNATURE,
            d_cbw_tag: tag,
            d_cbw_data_transfer_length: data_len,
            bm_cbw_flags: if direction_in {
                CBW_FLAG_IN
            } else {
                CBW_FLAG_OUT
            },
            b_cbw_lun: lun & 0x0F,
            b_cbw_cb_length: n as u8,
            cbw_cb,
        }
    }

    pub fn to_bytes(self) -> [u8; 31] {
        let mut out = [0u8; 31];
        out[0..4].copy_from_slice(&self.d_cbw_signature.to_le_bytes());
        out[4..8].copy_from_slice(&self.d_cbw_tag.to_le_bytes());
        out[8..12].copy_from_slice(&self.d_cbw_data_transfer_length.to_le_bytes());
        out[12] = self.bm_cbw_flags;
        out[13] = self.b_cbw_lun;
        out[14] = self.b_cbw_cb_length;
        out[15..31].copy_from_slice(&self.cbw_cb);
        out
    }
}

/// `13-Byte Command Status Wrapper` (USB-MSC-BOT §5.2).
#[repr(C, packed)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandStatusWrapper {
    pub d_csw_signature: u32,
    pub d_csw_tag: u32,
    pub d_csw_data_residue: u32,
    pub b_csw_status: u8,
}

const _: () = assert!(core::mem::size_of::<CommandStatusWrapper>() == 13);

impl CommandStatusWrapper {
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < 13 {
            return None;
        }
        Some(Self {
            d_csw_signature: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            d_csw_tag: u32::from_le_bytes([b[4], b[5], b[6], b[7]]),
            d_csw_data_residue: u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
            b_csw_status: b[12],
        })
    }

    pub fn is_valid_for(self, expected_tag: u32) -> bool {
        self.d_csw_signature == CSW_SIGNATURE && self.d_csw_tag == expected_tag
    }
}

/// Ergebnis eines ausgeführten USB-BOT-Kommandos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotCommandOutcome {
    pub csw_status: u8,
    pub data_transferred: usize,
    pub residue: u32,
}

/// Kontext für eine aktive USB-BOT-Instanz (nutzt 1 × `4-KiB`-DMA-Steuerseite).
#[derive(Debug, Clone, Copy)]
pub struct BotTransport {
    pub route: UsbRouteInfo,
    pub dev_addr: u8,
    pub speed: UsbSpeed,
    pub max_packet0: u16,
    pub iface_num: u8,
    pub in_ep_addr: u8,
    pub out_ep_addr: u8,
    pub pair: UsbBulkPairHandle,
    /// `4-KiB`-`ZoneDma32`-Seite: `+0x000` = CBW (31 B), `+0x040` = CSW (13 B).
    pub cmd_dma_phys: u64,
    pub next_tag: u32,
}

impl BotTransport {
    /// Führt `GET_MAX_LUN (0xFE)` aus; `STALL` wird gemäß Spec §3.2 als `0` toleriert.
    pub fn query_max_lun(&self, hc: &mut dyn UsbHostController, plat: &mut dyn HalPlatform) -> u8 {
        let mut buf = [0u8; 1];
        let setup = SetupPacket::msc_get_max_lun(self.iface_num);
        match hc.control_transfer_routed(
            self.route,
            self.dev_addr,
            self.speed,
            self.max_packet0,
            setup,
            &mut buf,
            true,
            plat,
        ) {
            Ok(1) => buf[0].min(15),
            _ => 0,
        }
    }

    /// USB-MSC-BOT §5.3.4 Bulk-Only Reset Recovery.
    pub fn reset_recovery(&self, hc: &mut dyn UsbHostController, plat: &mut dyn HalPlatform) {
        let mut empty = [];
        let _ = hc.control_transfer_routed(
            self.route,
            self.dev_addr,
            self.speed,
            self.max_packet0,
            SetupPacket::msc_bulk_only_reset(self.iface_num),
            &mut empty,
            false,
            plat,
        );
        plat.stall_us(10_000);
        let _ = hc.clear_bulk_halt(self.pair, true, self.max_packet0, plat);
        let _ = hc.clear_bulk_halt(self.pair, false, self.max_packet0, plat);
    }

    /// Führt eine vollständige `CBW -> [Data] -> CSW`-Sequenz aus.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_command(
        &mut self,
        hc: &mut dyn UsbHostController,
        lun: u8,
        cdb: &[u8],
        data_dma_phys: u64,
        data_len: usize,
        direction_in: bool,
        plat: &mut dyn HalPlatform,
    ) -> Result<BotCommandOutcome, UsbError> {
        let tag = self.next_tag;
        self.next_tag = self.next_tag.wrapping_add(1).max(1);

        let cbw_bytes =
            CommandBlockWrapper::new(tag, data_len as u32, direction_in, lun, cdb).to_bytes();
        let cbw_phys = self.cmd_dma_phys;
        let csw_phys = self.cmd_dma_phys + 0x40; // getrennte 64-B-Cacheline!
        let cbw_virt = plat.phys_to_virt(cbw_phys);
        let csw_virt = plat.phys_to_virt(csw_phys);
        unsafe {
            core::ptr::copy_nonoverlapping(cbw_bytes.as_ptr(), cbw_virt as *mut u8, 31);
            core::ptr::write_bytes(csw_virt as *mut u8, 0, 16);
        }

        // 1. CBW senden (Bulk-OUT)
        if let Err(e) = hc.bulk_transfer(self.pair, false, cbw_phys, 31, 2_000, plat) {
            self.reset_recovery(hc, plat);
            return Err(e);
        }

        // 2. Optionale Data-Stage
        let mut transferred = 0usize;
        if data_len > 0 {
            match hc.bulk_transfer(
                self.pair,
                direction_in,
                data_dma_phys,
                data_len,
                5_000,
                plat,
            ) {
                Ok(n) => transferred = n,
                Err(UsbError::Stall) => {
                    let _ = hc.clear_bulk_halt(self.pair, direction_in, self.max_packet0, plat);
                }
                Err(e) => {
                    self.reset_recovery(hc, plat);
                    return Err(e);
                }
            }
        }

        // 3. CSW empfangen (Bulk-IN, 1 Retry nach STALL laut Spec §5.3.1)
        let csw_res = hc.bulk_transfer(self.pair, true, csw_phys, 13, 2_000, plat);
        let csw_len = match csw_res {
            Ok(n) => n,
            Err(UsbError::Stall) => {
                let _ = hc.clear_bulk_halt(self.pair, true, self.max_packet0, plat);
                hc.bulk_transfer(self.pair, true, csw_phys, 13, 2_000, plat)?
            }
            Err(e) => {
                self.reset_recovery(hc, plat);
                return Err(e);
            }
        };
        if csw_len < 13 {
            self.reset_recovery(hc, plat);
            return Err(UsbError::ProtocolError);
        }

        let mut csw_raw = [0u8; 13];
        unsafe {
            core::ptr::copy_nonoverlapping(csw_virt as *const u8, csw_raw.as_mut_ptr(), 13);
        }
        let Some(csw) = CommandStatusWrapper::from_bytes(&csw_raw) else {
            self.reset_recovery(hc, plat);
            return Err(UsbError::ProtocolError);
        };
        if !csw.is_valid_for(tag)
            || csw.b_csw_status == CSW_STATUS_PHASE_ERROR
            || csw.d_csw_data_residue > data_len as u32
        {
            self.reset_recovery(hc, plat);
            return Err(UsbError::ProtocolError);
        }

        Ok(BotCommandOutcome {
            csw_status: csw.b_csw_status,
            data_transferred: transferred,
            residue: csw.d_csw_data_residue,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{UsbControllerKind, UsbPortStatus};

    #[test]
    fn cbw_and_csw_wire_layout_and_endianness() {
        let cbw = CommandBlockWrapper::new(
            0x1122_3344,
            512,
            true,
            0,
            &[0x28, 0, 0, 0, 0, 1, 0, 0, 1, 0],
        );
        let raw = cbw.to_bytes();
        assert_eq!(&raw[0..4], b"USBC");
        assert_eq!(
            u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]),
            0x1122_3344
        );
        assert_eq!(u32::from_le_bytes([raw[8], raw[9], raw[10], raw[11]]), 512);
        assert_eq!(raw[12], 0x80);
        assert_eq!(raw[14], 10);

        let mut csw_raw = [0u8; 13];
        csw_raw[0..4].copy_from_slice(b"USBS");
        csw_raw[4..8].copy_from_slice(&0x1122_3344u32.to_le_bytes());
        csw_raw[12] = CSW_STATUS_PASSED;
        let csw = CommandStatusWrapper::from_bytes(&csw_raw).expect("csw");
        assert!(csw.is_valid_for(0x1122_3344));
        assert!(!csw.is_valid_for(0x9999_9999));
    }

    struct MockBotHc {
        stall_data_once: bool,
        csw_status: u8,
        clear_halt_calls: usize,
        reset_calls: usize,
        last_tag: u32,
    }

    impl UsbHostController for MockBotHc {
        fn kind(&self) -> UsbControllerKind {
            UsbControllerKind::Xhci
        }
        fn port_count(&self) -> u8 {
            1
        }
        fn port_status(&self, _port: u8) -> UsbPortStatus {
            UsbPortStatus::default()
        }
        fn reset_and_enable_port(
            &mut self,
            _port: u8,
            _plat: &mut dyn HalPlatform,
        ) -> Result<UsbSpeed, UsbError> {
            Ok(UsbSpeed::High)
        }
        fn control_transfer(
            &mut self,
            _port: u8,
            _dev_addr: u8,
            _speed: UsbSpeed,
            _max_packet0: u16,
            setup: SetupPacket,
            _data: &mut [u8],
            _direction_in: bool,
            _plat: &mut dyn HalPlatform,
        ) -> Result<usize, UsbError> {
            if setup.b_request == 0xFF {
                self.reset_calls += 1;
            }
            Ok(0)
        }
        fn bulk_transfer(
            &mut self,
            _pair: UsbBulkPairHandle,
            direction_in: bool,
            buf_phys: u64,
            len: usize,
            _timeout_ms: u32,
            _plat: &mut dyn HalPlatform,
        ) -> Result<usize, UsbError> {
            if !direction_in && len == 31 {
                let raw =
                    unsafe { core::slice::from_raw_parts(buf_phys as usize as *const u8, 31) };
                self.last_tag = u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]);
                return Ok(31);
            }
            if direction_in && len == 13 {
                let mut csw = [0u8; 13];
                csw[0..4].copy_from_slice(b"USBS");
                csw[4..8].copy_from_slice(&self.last_tag.to_le_bytes());
                csw[12] = self.csw_status;
                unsafe {
                    core::ptr::copy_nonoverlapping(csw.as_ptr(), buf_phys as usize as *mut u8, 13);
                }
                return Ok(13);
            }
            if self.stall_data_once {
                self.stall_data_once = false;
                return Err(UsbError::Stall);
            }
            Ok(len)
        }
        fn clear_bulk_halt(
            &mut self,
            _pair: UsbBulkPairHandle,
            _direction_in: bool,
            _max_packet0: u16,
            _plat: &mut dyn HalPlatform,
        ) -> Result<(), UsbError> {
            self.clear_halt_calls += 1;
            Ok(())
        }
        fn ack_interrupts(&mut self) -> u32 {
            0
        }
    }

    struct DummyPlat;
    impl HalPlatform for DummyPlat {
        fn stall_us(&mut self, _us: u64) {}
        fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn free_pages(&mut self, _phys: u64, _pages: usize) {}
        fn read_tsc(&self) -> u64 {
            0
        }
    }

    #[test]
    fn recovers_from_data_in_stall_via_clear_halt_and_reads_csw() {
        let mut cmd_page = [0u8; 4096];
        let mut data_buf = [0u8; 512];
        let mut bot = BotTransport {
            route: UsbRouteInfo::from_root_port(1),
            dev_addr: 2,
            speed: UsbSpeed::High,
            max_packet0: 64,
            iface_num: 0,
            in_ep_addr: 0x81,
            out_ep_addr: 0x02,
            pair: UsbBulkPairHandle(0),
            cmd_dma_phys: cmd_page.as_mut_ptr() as usize as u64,
            next_tag: 1,
        };
        let mut hc = MockBotHc {
            stall_data_once: true,
            csw_status: CSW_STATUS_FAILED,
            clear_halt_calls: 0,
            reset_calls: 0,
            last_tag: 0,
        };
        let out = bot
            .execute_command(
                &mut hc,
                0,
                &[0x28; 10],
                data_buf.as_mut_ptr() as usize as u64,
                512,
                true,
                &mut DummyPlat,
            )
            .expect("csw read after stall");
        assert_eq!(out.csw_status, CSW_STATUS_FAILED);
        assert_eq!(hc.clear_halt_calls, 1);
        assert_eq!(hc.reset_calls, 0);
    }

    #[test]
    fn performs_reset_recovery_on_phase_error_status_2() {
        let mut cmd_page = [0u8; 4096];
        let mut data_buf = [0u8; 512];
        let mut bot = BotTransport {
            route: UsbRouteInfo::from_root_port(1),
            dev_addr: 2,
            speed: UsbSpeed::High,
            max_packet0: 64,
            iface_num: 0,
            in_ep_addr: 0x81,
            out_ep_addr: 0x02,
            pair: UsbBulkPairHandle(0),
            cmd_dma_phys: cmd_page.as_mut_ptr() as usize as u64,
            next_tag: 7,
        };
        let mut hc = MockBotHc {
            stall_data_once: false,
            csw_status: CSW_STATUS_PHASE_ERROR,
            clear_halt_calls: 0,
            reset_calls: 0,
            last_tag: 0,
        };
        let err = bot
            .execute_command(
                &mut hc,
                0,
                &[0x28; 10],
                data_buf.as_mut_ptr() as usize as u64,
                512,
                true,
                &mut DummyPlat,
            )
            .unwrap_err();
        assert_eq!(err, UsbError::ProtocolError);
        assert_eq!(hc.reset_calls, 1);
        assert_eq!(hc.clear_halt_calls, 2);
    }
}
