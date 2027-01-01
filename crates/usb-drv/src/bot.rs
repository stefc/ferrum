//! USB Mass-Storage Bulk-Only-Transport (`BOT`) Bindung und SCSI-Befehlsausführung für `usb-drv`.

use ferrum_common::{DmaAllocation, HalPlatform};
use ferrum_hal_usb::bot::{BotTransport, CSW_STATUS_PASSED};
use ferrum_hal_usb::ch9::{InterfaceClass, SetupPacket};
use ferrum_hal_usb::enum_core::UsbDeviceSummary;
use ferrum_hal_usb::{UsbBulkPairConfig, UsbError, UsbHostController};

use crate::hid::UsbControllerSlot;

/// IPC-Antwortstatus für erfolgreiche `OP_USB_BOT_SCSI_CMD`-Ausführung.
pub const BOT_RPC_OK: i64 = 0;
/// IPC-Antwortstatus bei SCSI-Check-Condition / fehlgeschlagenem CSW (`REQUEST SENSE` in `words[1]`).
pub const BOT_RPC_ERR_CHECK_CONDITION: i64 = -1;
/// IPC-Antwortstatus bei USB-Transportfehler.
pub const BOT_RPC_ERR_TRANSPORT: i64 = -2;
/// IPC-Antwortstatus bei ungültigem `bot_idx`, ungültiger `lun > max_lun` oder ungültigem Puffer.
pub const BOT_RPC_ERR_INVALID_ARG: i64 = -3;

pub struct BoundBotDevice {
    pub hc_idx: usize,
    pub dev_addr: u8,
    pub vendor_id: u16,
    pub product_id: u16,
    pub max_lun: u8,
    pub bot: BotTransport,
    pub cmd_alloc: DmaAllocation,
    pub bounce_alloc: DmaAllocation,
}

/// Bindet ein Mass-Storage-BOT-Gerät inkl. 1-Seiten-CBW/CSW- und 16-Seiten-Bounce-DMA-Puffer.
///
/// Gibt `None` zurück, wenn das Gerät kein passendes `MassStorageBot`-Interface mit
/// Bulk-IN/OUT-Endpoints besitzt, `Some(Err(err))` bei echten Bind-Fehlern (mit sofortiger
/// Freigabe bereits allozierter DMA-Regionen) sowie `Some(Ok(...))` bei Erfolg.
pub fn try_bind_bot_device(
    ci: usize,
    dev: &UsbDeviceSummary,
    hc: &mut dyn UsbHostController,
    plat: &mut dyn HalPlatform,
) -> Option<Result<BoundBotDevice, UsbError>> {
    let iface_count = (dev.interface_count as usize).min(dev.interfaces.len());
    let iface = dev.interfaces[..iface_count].iter().copied().find(|it| {
        it.class_kind == InterfaceClass::MassStorageBot
            && it.bulk_in_ep.is_some()
            && it.bulk_out_ep.is_some()
    })?;
    let (Some(ep_in), Some(ep_out)) = (iface.bulk_in_ep, iface.bulk_out_ep) else {
        return None;
    };
    if iface.alternate_setting != 0 {
        let mut empty = [];
        let _ = hc.control_transfer_routed(
            dev.route,
            dev.address,
            dev.speed,
            dev.max_packet0,
            SetupPacket::set_interface(iface.interface_number, iface.alternate_setting),
            &mut empty,
            false,
            plat,
        );
    }
    let Some(cmd_alloc) = plat.alloc_dma_region(1) else {
        return Some(Err(UsbError::DmaAllocFailed));
    };
    let Some(bounce_alloc) = plat.alloc_dma_region(16) else {
        plat.free_dma_region(cmd_alloc);
        return Some(Err(UsbError::DmaAllocFailed));
    };
    let pair = match hc.open_bulk_pair(
        UsbBulkPairConfig {
            dev_addr: dev.address,
            route: dev.route,
            speed: dev.speed,
            in_ep_num: ep_in.number(),
            in_max_packet: ep_in.max_packet_size,
            in_max_burst: ep_in.ss_max_burst,
            out_ep_num: ep_out.number(),
            out_max_packet: ep_out.max_packet_size,
            out_max_burst: ep_out.ss_max_burst,
        },
        plat,
    ) {
        Ok(pair) => pair,
        Err(e) => {
            plat.free_dma_region(bounce_alloc);
            plat.free_dma_region(cmd_alloc);
            return Some(Err(e));
        }
    };
    let bot = BotTransport {
        route: dev.route,
        dev_addr: dev.address,
        speed: dev.speed,
        max_packet0: dev.max_packet0,
        iface_num: iface.interface_number,
        in_ep_addr: ep_in.address,
        out_ep_addr: ep_out.address,
        pair,
        cmd_dma_phys: cmd_alloc.dma_phys,
        next_tag: 1,
    };
    let max_lun = bot.query_max_lun(hc, plat);
    Some(Ok(BoundBotDevice {
        hc_idx: ci,
        dev_addr: dev.address,
        vendor_id: dev.vendor_id,
        product_id: dev.product_id,
        max_lun,
        bot,
        cmd_alloc,
        bounce_alloc,
    }))
}

/// Übernimmt ein Bind-Ergebnis in die Geräteliste oder aktualisiert die Diagnose-Fehlerzähler.
pub fn apply_bot_bind_result<T>(
    res: Option<Result<T, UsbError>>,
    on_ok: impl FnOnce(T),
    bind_fail_count: &mut u8,
    last_bind_err: &mut Option<UsbError>,
) {
    if let Some(outcome) = res {
        match outcome {
            Ok(item) => on_ok(item),
            Err(e) => {
                *bind_fail_count = bind_fail_count.saturating_add(1);
                *last_bind_err = Some(e);
            }
        }
    }
}

/// Führt ein SCSI-BOT-Kommando für `lun` (`0..=bot_dev.max_lun`) über den ZoneDma32-Bounce-Puffer
/// aus und liefert `(status, words)`.
pub fn execute_bot_scsi_rpc<C: UsbControllerSlot>(
    controllers: &mut [C],
    bot_dev: &mut BoundBotDevice,
    lun: u8,
    cdb: &[u8],
    shm_buf: &mut [u8],
    dir_in: bool,
    plat: &mut dyn HalPlatform,
) -> (i64, [u64; 5]) {
    if lun > bot_dev.max_lun {
        return (BOT_RPC_ERR_INVALID_ARG, [0; 5]);
    }
    let data_len = shm_buf.len();
    let bounce_bytes = bot_dev.bounce_alloc.pages.saturating_mul(4096);
    if data_len > bounce_bytes {
        return (BOT_RPC_ERR_INVALID_ARG, [0; 5]);
    }
    let Some(hc_entry) = controllers.get_mut(bot_dev.hc_idx) else {
        return (BOT_RPC_ERR_INVALID_ARG, [0; 5]);
    };

    let bounce_cpu = bot_dev.bounce_alloc.cpu_virt as *mut u8;
    let bounce_dma = bot_dev.bounce_alloc.dma_phys;

    // Bei WRITE: Daten aus SharedMem in den ZoneDma32-Bounce-Puffer kopieren.
    if !dir_in && data_len > 0 {
        unsafe {
            core::ptr::copy_nonoverlapping(shm_buf.as_ptr(), bounce_cpu, data_len);
        }
    }

    let hc = hc_entry.as_ctrl_mut();
    let res = bot_dev
        .bot
        .execute_command(hc, lun, cdb, bounce_dma, data_len, dir_in, plat);

    match res {
        Ok(out) if out.csw_status == CSW_STATUS_PASSED => {
            let by_residue = data_len.saturating_sub(out.residue as usize);
            let actual_len = out.data_transferred.min(by_residue);
            if dir_in && data_len > 0 {
                unsafe {
                    if actual_len > 0 {
                        core::ptr::copy_nonoverlapping(
                            bounce_cpu,
                            shm_buf.as_mut_ptr(),
                            actual_len,
                        );
                    }
                }
                if actual_len < data_len {
                    shm_buf[actual_len..].fill(0);
                }
            }
            (BOT_RPC_OK, [out.residue as u64, actual_len as u64, 0, 0, 0])
        }
        Ok(out) => {
            // Automatischer `REQUEST SENSE (18 B)` auf derselben LUN für präzise Diagnose.
            let sense_cdb: [u8; 6] = [0x03, 0, 0, 0, 18, 0];
            let packed = match bot_dev
                .bot
                .execute_command(hc, lun, &sense_cdb, bounce_dma, 18, true, plat)
            {
                Ok(sout) if sout.csw_status == CSW_STATUS_PASSED && sout.data_transferred >= 14 => {
                    let mut sbuf = [0u8; 18];
                    unsafe {
                        core::ptr::copy_nonoverlapping(bounce_cpu, sbuf.as_mut_ptr(), 18);
                    }
                    let sense_key = (sbuf[2] & 0x0F) as u32;
                    let asc = sbuf[12] as u32;
                    let ascq = sbuf[13] as u32;
                    (sense_key << 16) | (asc << 8) | ascq
                }
                _ => 0,
            };
            (
                BOT_RPC_ERR_CHECK_CONDITION,
                [out.csw_status as u64, packed as u64, 0, 0, 0],
            )
        }
        Err(_) => (BOT_RPC_ERR_TRANSPORT, [0; 5]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrum_hal_usb::bot::{CSW_STATUS_FAILED, CSW_STATUS_PASSED};
    use ferrum_hal_usb::ch9::{UsbEndpointInfo, UsbInterfaceInfo};
    use ferrum_hal_usb::{
        UsbBulkPairHandle, UsbControllerKind, UsbPortStatus, UsbRouteInfo, UsbSpeed,
    };

    struct MockBotPlat {
        fail_on_alloc_call: Option<usize>,
        alloc_calls: usize,
        free_calls: usize,
        allocs: Vec<(u64, Box<[u8]>, bool)>,
    }

    impl MockBotPlat {
        fn new(fail_on_alloc_call: Option<usize>) -> Self {
            Self {
                fail_on_alloc_call,
                alloc_calls: 0,
                free_calls: 0,
                allocs: Vec::new(),
            }
        }

        fn live_alloc_count(&self) -> usize {
            self.allocs.iter().filter(|(_, _, active)| *active).count()
        }
    }

    impl HalPlatform for MockBotPlat {
        fn stall_us(&mut self, _us: u64) {}
        fn alloc_dma_pages(&mut self, pages: usize) -> Option<u64> {
            self.alloc_dma_buffer(pages).map(|(_, p)| p)
        }
        fn alloc_pages(&mut self, pages: usize) -> Option<u64> {
            self.alloc_dma_pages(pages)
        }
        fn free_pages(&mut self, phys: u64, pages: usize) {
            self.free_dma_buffer(phys, phys, pages);
        }
        fn phys_to_virt(&self, phys: u64) -> usize {
            phys as usize
        }
        fn alloc_dma_buffer(&mut self, pages: usize) -> Option<(u64, u64)> {
            self.alloc_calls += 1;
            if self.fail_on_alloc_call == Some(self.alloc_calls) {
                return None;
            }
            let mut buf = vec![0u8; pages * 4096].into_boxed_slice();
            let ptr = buf.as_mut_ptr() as u64;
            self.allocs.push((ptr, buf, true));
            Some((ptr, ptr))
        }
        fn free_dma_buffer(&mut self, _cpu_addr: u64, dma_addr: u64, _pages: usize) {
            self.free_calls += 1;
            if let Some(entry) = self
                .allocs
                .iter_mut()
                .find(|(ptr, _, active)| *active && *ptr == dma_addr)
            {
                entry.2 = false;
            }
        }
        fn read_tsc(&self) -> u64 {
            0
        }
    }

    struct MockBotHc {
        open_pair_res: Result<UsbBulkPairHandle, UsbError>,
        max_lun_resp: u8,
        fail_first_cmd_with_sense: bool,
        sense_tuple: (u8, u8, u8),
        last_tag: u32,
        last_opcode: u8,
        recorded_cbws: Vec<(u8, u8)>,
    }

    impl MockBotHc {
        fn new(open_pair_res: Result<UsbBulkPairHandle, UsbError>, max_lun_resp: u8) -> Self {
            Self {
                open_pair_res,
                max_lun_resp,
                fail_first_cmd_with_sense: false,
                sense_tuple: (0x02, 0x3A, 0x00),
                last_tag: 0,
                last_opcode: 0,
                recorded_cbws: Vec::new(),
            }
        }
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
            data: &mut [u8],
            direction_in: bool,
            _plat: &mut dyn HalPlatform,
        ) -> Result<usize, UsbError> {
            if direction_in && setup.b_request == 0xFE && !data.is_empty() {
                data[0] = self.max_lun_resp;
                return Ok(1);
            }
            Ok(0)
        }
        fn open_bulk_pair(
            &mut self,
            _cfg: UsbBulkPairConfig,
            _plat: &mut dyn HalPlatform,
        ) -> Result<UsbBulkPairHandle, UsbError> {
            self.open_pair_res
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
                let lun = raw[13];
                let opcode = raw[15];
                self.last_opcode = opcode;
                self.recorded_cbws.push((opcode, lun));
                return Ok(31);
            }
            if direction_in && len == 13 {
                let mut csw = [0u8; 13];
                csw[0..4].copy_from_slice(b"USBS");
                csw[4..8].copy_from_slice(&self.last_tag.to_le_bytes());
                csw[12] = if self.fail_first_cmd_with_sense && self.last_opcode != 0x03 {
                    CSW_STATUS_FAILED
                } else {
                    CSW_STATUS_PASSED
                };
                unsafe {
                    core::ptr::copy_nonoverlapping(csw.as_ptr(), buf_phys as usize as *mut u8, 13);
                }
                return Ok(13);
            }
            if direction_in && self.last_opcode == 0x03 && len >= 14 {
                let mut sense = [0u8; 18];
                sense[0] = 0x70;
                sense[2] = self.sense_tuple.0 & 0x0F;
                sense[12] = self.sense_tuple.1;
                sense[13] = self.sense_tuple.2;
                let n = len.min(18);
                unsafe {
                    core::ptr::copy_nonoverlapping(sense.as_ptr(), buf_phys as usize as *mut u8, n);
                }
                return Ok(n);
            }
            Ok(len)
        }
        fn ack_interrupts(&mut self) -> u32 {
            0
        }
    }

    impl UsbControllerSlot for MockBotHc {
        fn as_ctrl_mut(&mut self) -> &mut dyn UsbHostController {
            self
        }
    }

    fn make_bot_summary() -> UsbDeviceSummary {
        let mut dev = UsbDeviceSummary::empty();
        dev.port = 1;
        dev.address = 2;
        dev.speed = UsbSpeed::High;
        dev.vendor_id = 0x1234;
        dev.product_id = 0x5678;
        dev.max_packet0 = 64;
        dev.route = UsbRouteInfo::from_root_port(1);
        dev.iface_class = InterfaceClass::MassStorageBot;
        dev.interface_count = 1;
        dev.interfaces[0] = UsbInterfaceInfo {
            interface_number: 0,
            alternate_setting: 0,
            num_endpoints: 2,
            iface_class: 0x08,
            iface_subclass: 0x06,
            iface_protocol: 0x50,
            class_kind: InterfaceClass::MassStorageBot,
            interrupt_in_ep: None,
            bulk_in_ep: Some(UsbEndpointInfo {
                address: 0x81,
                attributes: 0x02,
                max_packet_size: 512,
                interval: 0,
                ss_max_burst: 0,
            }),
            bulk_out_ep: Some(UsbEndpointInfo {
                address: 0x02,
                attributes: 0x02,
                max_packet_size: 512,
                interval: 0,
                ss_max_burst: 0,
            }),
        };
        dev
    }

    #[test]
    fn try_bind_bot_device_ignores_non_bot_without_dma() {
        let mut dev = UsbDeviceSummary::empty();
        dev.address = 3;
        dev.interface_count = 1;
        let mut hc = MockBotHc::new(Ok(UsbBulkPairHandle(0)), 0);
        let mut plat = MockBotPlat::new(None);
        let mut bots = Vec::new();
        let mut fails = 0u8;
        let mut last_err = None;

        apply_bot_bind_result(
            try_bind_bot_device(0, &dev, &mut hc, &mut plat),
            |b| bots.push(b),
            &mut fails,
            &mut last_err,
        );
        assert!(bots.is_empty());
        assert_eq!(fails, 0);
        assert_eq!(last_err, None);
        assert_eq!(plat.alloc_calls, 0);
        assert_eq!(plat.live_alloc_count(), 0);
    }

    #[test]
    fn try_bind_bot_device_counts_cmd_dma_failure_without_leak() {
        let dev = make_bot_summary();
        let mut hc = MockBotHc::new(Ok(UsbBulkPairHandle(0)), 0);
        let mut plat = MockBotPlat::new(Some(1));
        let mut bots = Vec::new();
        let mut fails = 0u8;
        let mut last_err = None;

        apply_bot_bind_result(
            try_bind_bot_device(0, &dev, &mut hc, &mut plat),
            |b| bots.push(b),
            &mut fails,
            &mut last_err,
        );
        assert!(bots.is_empty());
        assert_eq!(fails, 1);
        assert_eq!(last_err, Some(UsbError::DmaAllocFailed));
        assert_eq!(plat.live_alloc_count(), 0);
    }

    #[test]
    fn try_bind_bot_device_frees_cmd_dma_when_bounce_alloc_fails() {
        let dev = make_bot_summary();
        let mut hc = MockBotHc::new(Ok(UsbBulkPairHandle(0)), 0);
        let mut plat = MockBotPlat::new(Some(2));
        let mut bots = Vec::new();
        let mut fails = 0u8;
        let mut last_err = None;

        apply_bot_bind_result(
            try_bind_bot_device(0, &dev, &mut hc, &mut plat),
            |b| bots.push(b),
            &mut fails,
            &mut last_err,
        );
        assert!(bots.is_empty());
        assert_eq!(fails, 1);
        assert_eq!(last_err, Some(UsbError::DmaAllocFailed));
        assert_eq!(plat.free_calls, 1);
        assert_eq!(plat.live_alloc_count(), 0);
    }

    #[test]
    fn try_bind_bot_device_frees_all_dma_on_open_bulk_pair_error() {
        let dev = make_bot_summary();
        let mut hc = MockBotHc::new(Err(UsbError::NoSlots), 2);
        let mut plat = MockBotPlat::new(None);
        let mut bots = Vec::new();
        let mut fails = 0u8;
        let mut last_err = None;

        apply_bot_bind_result(
            try_bind_bot_device(0, &dev, &mut hc, &mut plat),
            |b| bots.push(b),
            &mut fails,
            &mut last_err,
        );
        assert!(bots.is_empty());
        assert_eq!(fails, 1);
        assert_eq!(last_err, Some(UsbError::NoSlots));
        assert_eq!(plat.alloc_calls, 2);
        assert_eq!(plat.free_calls, 2);
        assert_eq!(plat.live_alloc_count(), 0);
    }

    #[test]
    fn try_bind_bot_device_queries_max_lun_and_keeps_dma_on_success() {
        let dev = make_bot_summary();
        let mut hc = MockBotHc::new(Ok(UsbBulkPairHandle(1)), 3);
        let mut plat = MockBotPlat::new(None);
        let mut bots = Vec::new();
        let mut fails = 0u8;
        let mut last_err = None;

        apply_bot_bind_result(
            try_bind_bot_device(0, &dev, &mut hc, &mut plat),
            |b| bots.push(b),
            &mut fails,
            &mut last_err,
        );
        assert_eq!(bots.len(), 1);
        assert_eq!(bots[0].max_lun, 3);
        assert_eq!(fails, 0);
        assert_eq!(last_err, None);
        assert_eq!(plat.live_alloc_count(), 2);
    }

    #[test]
    fn execute_bot_scsi_rpc_rejects_lun_above_max_lun() {
        let dev = make_bot_summary();
        let mut hcs = [MockBotHc::new(Ok(UsbBulkPairHandle(0)), 1)];
        let mut plat = MockBotPlat::new(None);
        let mut bot_dev = try_bind_bot_device(0, &dev, &mut hcs[0], &mut plat)
            .expect("BOT device")
            .expect("bind ok");
        assert_eq!(bot_dev.max_lun, 1);

        let mut shm = [0u8; 36];
        let (status, words) = execute_bot_scsi_rpc(
            &mut hcs,
            &mut bot_dev,
            2,
            &[0x12, 0, 0, 0, 36, 0],
            &mut shm,
            true,
            &mut plat,
        );
        assert_eq!(status, BOT_RPC_ERR_INVALID_ARG);
        assert_eq!(words, [0; 5]);
        assert!(hcs[0].recorded_cbws.is_empty());
    }

    #[test]
    fn execute_bot_scsi_rpc_forwards_lun_to_command_and_request_sense() {
        let dev = make_bot_summary();
        let mut hcs = [MockBotHc::new(Ok(UsbBulkPairHandle(0)), 3)];
        hcs[0].fail_first_cmd_with_sense = true;
        hcs[0].sense_tuple = (0x02, 0x3A, 0x01);
        let mut plat = MockBotPlat::new(None);
        let mut bot_dev = try_bind_bot_device(0, &dev, &mut hcs[0], &mut plat)
            .expect("BOT device")
            .expect("bind ok");

        // Gültige LUN 2 bei max_lun == 3: Hauptbefehl & automatisches REQUEST SENSE müssen LUN 2 tragen.
        let (status, words) = execute_bot_scsi_rpc(
            &mut hcs,
            &mut bot_dev,
            2,
            &[0x00, 0, 0, 0, 0, 0],
            &mut [],
            true,
            &mut plat,
        );
        assert_eq!(status, BOT_RPC_ERR_CHECK_CONDITION);
        assert_eq!(words[0], CSW_STATUS_FAILED as u64);
        assert_eq!(words[1], 0x0002_3A01);
        assert_eq!(hcs[0].recorded_cbws, vec![(0x00, 2), (0x03, 2)]);

        // Erfolgreiche Transaktion auf LUN 3 (`lun == max_lun`):
        hcs[0].fail_first_cmd_with_sense = false;
        hcs[0].recorded_cbws.clear();
        let mut cap_buf = [0u8; 8];
        let (ok_status, ok_words) = execute_bot_scsi_rpc(
            &mut hcs,
            &mut bot_dev,
            3,
            &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            &mut cap_buf,
            true,
            &mut plat,
        );
        assert_eq!(ok_status, BOT_RPC_OK);
        assert_eq!(ok_words[1], 8);
        assert_eq!(hcs[0].recorded_cbws, vec![(0x25, 3)]);
    }
}
