//! USB Mass-Storage Bulk-Only-Transport (`BOT`) Bindung und SCSI-Befehlsausführung für `usb-drv`.

use ferrum_common::{DmaAllocation, HalPlatform};
use ferrum_hal_usb::bot::{BotTransport, CSW_STATUS_PASSED};
use ferrum_hal_usb::ch9::{InterfaceClass, SetupPacket};
use ferrum_hal_usb::enum_core::UsbDeviceSummary;
use ferrum_hal_usb::{UsbBulkPairConfig, UsbHostController};
use ferrum_user_rt::hal_plat::UserHalPlatform;

use crate::hc::HcEntry;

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

pub fn try_bind_bot_device(
    ci: usize,
    dev: &UsbDeviceSummary,
    hc: &mut dyn UsbHostController,
    plat: &mut UserHalPlatform,
) -> Option<BoundBotDevice> {
    let iface = dev.interfaces[..dev.interface_count as usize]
        .iter()
        .copied()
        .find(|it| {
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
    let cmd_alloc = plat.alloc_dma_region(1)?;
    let Some(bounce_alloc) = plat.alloc_dma_region(16) else {
        plat.free_dma_region(cmd_alloc);
        return None;
    };
    let pair_res = hc.open_bulk_pair(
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
    );
    let Ok(pair) = pair_res else {
        plat.free_dma_region(bounce_alloc);
        plat.free_dma_region(cmd_alloc);
        return None;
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
    Some(BoundBotDevice {
        hc_idx: ci,
        dev_addr: dev.address,
        vendor_id: dev.vendor_id,
        product_id: dev.product_id,
        max_lun,
        bot,
        cmd_alloc,
        bounce_alloc,
    })
}

/// Führt ein SCSI-BOT-Kommando über den ZoneDma32-Bounce-Puffer aus und liefert `(status, words)`.
pub fn execute_bot_scsi_rpc(
    controllers: &mut [HcEntry],
    bot_dev: &mut BoundBotDevice,
    cdb: &[u8],
    shm_ptr: *mut u8,
    data_len: usize,
    dir_in: bool,
    plat: &mut UserHalPlatform,
) -> (i64, [u64; 5]) {
    let hc_idx = bot_dev.hc_idx;
    let bounce_cpu = bot_dev.bounce_alloc.cpu_virt as *mut u8;
    let bounce_dma = bot_dev.bounce_alloc.dma_phys;

    // Bei WRITE: Daten aus SharedMem in den ZoneDma32-Bounce-Puffer kopieren.
    if !dir_in && data_len > 0 {
        unsafe {
            core::ptr::copy_nonoverlapping(shm_ptr, bounce_cpu, data_len);
        }
    }

    let res = {
        let hc = controllers[hc_idx].hc.as_ctrl_mut();
        bot_dev
            .bot
            .execute_command(hc, 0, cdb, bounce_dma, data_len, dir_in, plat)
    };

    match res {
        Ok(out) if out.csw_status == CSW_STATUS_PASSED => {
            let by_residue = data_len.saturating_sub(out.residue as usize);
            let actual_len = out.data_transferred.min(by_residue);
            if dir_in && data_len > 0 {
                unsafe {
                    if actual_len > 0 {
                        core::ptr::copy_nonoverlapping(bounce_cpu, shm_ptr, actual_len);
                    }
                    if actual_len < data_len {
                        core::ptr::write_bytes(shm_ptr.add(actual_len), 0, data_len - actual_len);
                    }
                }
            }
            (0, [out.residue as u64, actual_len as u64, 0, 0, 0])
        }
        Ok(out) => {
            // Automatischer `REQUEST SENSE (18 B)` für präzise Diagnose.
            let sense_cdb: [u8; 6] = [0x03, 0, 0, 0, 18, 0];
            let hc = controllers[hc_idx].hc.as_ctrl_mut();
            let packed = match bot_dev
                .bot
                .execute_command(hc, 0, &sense_cdb, bounce_dma, 18, true, plat)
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
            (-1, [out.csw_status as u64, packed as u64, 0, 0, 0])
        }
        Err(_) => (-2, [0; 5]),
    }
}
