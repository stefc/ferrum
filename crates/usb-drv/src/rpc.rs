//! RPC-Hauptschleife (`drv_main`) und IRQ-Pulse-Dispatch für `usb-drv.elf`.

use alloc::vec::Vec;

use ferrum_common::drv_ipc::{
    UsbBotDevWire, UsbBotScsiFlags, UsbCtrlSpecWire, UsbDiagSnapshot, MAX_USB_BOT_DEVICES,
    MAX_USB_DRV_CONTROLLERS, OP_USB_ACK_IRQ, OP_USB_BOOT_SUMMARY, OP_USB_BOT_LIST,
    OP_USB_BOT_SCSI_CMD, OP_USB_CHECK_HOTPLUG, OP_USB_DIAG_SNAPSHOT, OP_USB_FORMAT_INFO,
    OP_USB_INIT_CONTROLLERS, OP_USB_PING, OP_USB_POLL_HID, OP_USB_RESCAN, OP_USB_STATUS,
};
use ferrum_common::uabi::{
    CAP_DRV_DMA_POOL, CAP_DRV_PEER_SHMEM, CAP_DRV_XFER_SHMEM, DRV_XFER_SHMEM_BYTES,
    OP_DRV_INJECT_FAULT_COMMON,
};
use ferrum_common::HalPlatform;
use ferrum_user_rt::hal_plat::UserHalPlatform;
use ferrum_user_rt::irq_wait::IrqPulseHandle;
use ferrum_user_rt::syscall::{sys_mem_map, sys_recv, sys_reply, sys_yield, MEM_MAP_FLAG_WRITE};

use ferrum_usb_drv::bot::{execute_bot_scsi_rpc, BOT_RPC_ERR_INVALID_ARG};
use ferrum_usb_drv::hid::poll_hid_batch;
use ferrum_usb_drv::state::UsbServerState;

const PULSE_USB_IRQ: u64 = 1 << 0;
const PULSE_USB_TICK: u64 = 1 << 1;

/// Haupteinstiegspunkt des Ring-3-USB-Treiber-Servers (`APP1` Applet `0`).
#[no_mangle]
pub extern "C" fn drv_main() -> ! {
    let mut plat = UserHalPlatform::new(CAP_DRV_DMA_POOL, 2_000_000_000);
    let xfer_va = sys_mem_map(CAP_DRV_XFER_SHMEM, 0, MEM_MAP_FLAG_WRITE);
    let xfer_ptr = if xfer_va > 0 {
        xfer_va as *mut u8
    } else {
        core::ptr::null_mut()
    };
    let peer_va = sys_mem_map(CAP_DRV_PEER_SHMEM, 0, MEM_MAP_FLAG_WRITE);
    let peer_ptr = if peer_va > 0 {
        peer_va as *mut u8
    } else {
        core::ptr::null_mut()
    };

    let mut state = UsbServerState::new();

    loop {
        let msg = sys_recv(PULSE_USB_IRQ | PULSE_USB_TICK, 0);
        if msg.status != 0 {
            sys_yield();
            continue;
        }
        if msg.is_pulse {
            if (msg.pulse_bits & PULSE_USB_IRQ) != 0 {
                state.irq_events = state.irq_events.wrapping_add(1);
                for entry in &mut state.controllers {
                    let _ = entry.hc.as_ctrl_mut().ack_interrupts();
                    if entry.spec.irq_cap_slot != 0 && entry.spec.irq_cap_slot != u8::MAX {
                        let _ = IrqPulseHandle::new(entry.spec.irq_cap_slot as u32).ack();
                    }
                }
            }
            continue;
        }

        match msg.op_code {
            OP_USB_PING => {
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [
                        0x5553_4233,
                        state.controllers.len() as u64,
                        state.total_devices() as u64,
                        state.keyboards.len() as u64,
                        0,
                    ],
                );
            }
            OP_USB_STATUS => {
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [
                        state.controllers.len() as u64,
                        state.irq_events,
                        state.rescan_count,
                        plat.read_tsc(),
                        0,
                    ],
                );
            }
            OP_USB_INIT_CONTROLLERS => {
                let count = (msg.words[0] as usize).min(MAX_USB_DRV_CONTROLLERS);
                let mut specs = Vec::with_capacity(count);
                if !xfer_ptr.is_null() {
                    let raw =
                        unsafe { core::slice::from_raw_parts(xfer_ptr, DRV_XFER_SHMEM_BYTES) };
                    for i in 0..count {
                        let off = i * UsbCtrlSpecWire::SIZE;
                        if let Some(sp) = UsbCtrlSpecWire::from_le_bytes(&raw[off..]) {
                            specs.push(sp);
                        }
                    }
                }
                state.init_controllers(&specs, &mut plat);
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [
                        state.controllers.len() as u64,
                        state.total_devices() as u64,
                        state.keyboards.len() as u64,
                        state.bot_devs.len() as u64,
                        0,
                    ],
                );
            }
            OP_USB_POLL_HID => {
                let target_led = (msg.words[0] & 0xFF) as u8;
                let sync_led = msg.words[1] != 0;
                let out_cnt = poll_hid_batch(
                    &mut state.controllers,
                    &mut state.keyboards,
                    xfer_ptr,
                    target_led,
                    sync_led,
                    &mut plat,
                );
                let total_reports: u64 = state.keyboards.iter().map(|k| k.report_count).sum();
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [
                        out_cnt as u64,
                        total_reports,
                        state.keyboards.len() as u64,
                        0,
                        0,
                    ],
                );
            }
            OP_USB_CHECK_HOTPLUG => {
                let mut changed = false;
                for entry in &mut state.controllers {
                    let c = entry.hc.as_ctrl();
                    let pc = c.port_count().min(32);
                    let mut mask = 0u32;
                    for p in 1..=pc {
                        if c.port_status(p).connected {
                            mask |= 1u32 << (p - 1);
                        }
                    }
                    if mask != entry.last_root_conn_mask {
                        entry.last_root_conn_mask = mask;
                        changed = true;
                    }
                }
                let _ = sys_reply(msg.reply_cap, 0, [u64::from(changed), 0, 0, 0, 0]);
            }
            OP_USB_RESCAN => {
                state.rescan_all(&mut plat);
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [
                        state.total_devices() as u64,
                        state.keyboards.len() as u64,
                        state.bot_devs.len() as u64,
                        state.rescan_count,
                        0,
                    ],
                );
            }
            OP_USB_FORMAT_INFO => {
                let ports_only = msg.words[0] != 0;
                let text = state.format_cli_info(ports_only);
                let bytes = text.as_bytes();
                let n = bytes.len().min(DRV_XFER_SHMEM_BYTES);
                if !xfer_ptr.is_null() && n > 0 {
                    unsafe {
                        core::ptr::copy_nonoverlapping(bytes.as_ptr(), xfer_ptr, n);
                    }
                }
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [
                        n as u64,
                        state.controllers.len() as u64,
                        state.total_devices() as u64,
                        state.keyboards.len() as u64,
                        0,
                    ],
                );
            }
            OP_USB_BOOT_SUMMARY => {
                let text = state.format_boot_summary();
                let bytes = text.as_bytes();
                let n = bytes.len().min(DRV_XFER_SHMEM_BYTES);
                if !xfer_ptr.is_null() && n > 0 {
                    unsafe {
                        core::ptr::copy_nonoverlapping(bytes.as_ptr(), xfer_ptr, n);
                    }
                }
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [
                        n as u64,
                        state.controllers.len() as u64,
                        state.total_devices() as u64,
                        state.keyboards.len() as u64,
                        0,
                    ],
                );
            }
            OP_USB_DIAG_SNAPSHOT => {
                let snap = state.diag_snapshot();
                if !xfer_ptr.is_null() {
                    let raw = snap.to_le_bytes();
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            raw.as_ptr(),
                            xfer_ptr,
                            UsbDiagSnapshot::SIZE,
                        );
                    }
                }
                let _ = sys_reply(
                    msg.reply_cap,
                    0,
                    [
                        snap.controller_count as u64,
                        snap.device_count as u64,
                        snap.keyboard_count as u64,
                        snap.kbd_report_count,
                        0,
                    ],
                );
            }
            OP_USB_ACK_IRQ => {
                let vec = (msg.words[0] & 0xFF) as u8;
                let mut matched = 0u64;
                let mut any_sts = 0u32;
                for entry in &mut state.controllers {
                    if entry.spec.irq_vector == vec || vec == 0 {
                        any_sts |= entry.hc.as_ctrl_mut().ack_interrupts();
                        matched += 1;
                    }
                }
                let _ = sys_reply(msg.reply_cap, 0, [matched, any_sts as u64, 0, 0, 0]);
            }
            OP_USB_BOT_LIST => {
                let use_peer = msg.words[0] != 0;
                let dst = if use_peer { peer_ptr } else { xfer_ptr };
                let count = state.bot_devs.len().min(MAX_USB_BOT_DEVICES);
                if !dst.is_null() {
                    for (i, b) in state.bot_devs.iter().take(count).enumerate() {
                        let wire = UsbBotDevWire {
                            bot_idx: i as u16,
                            hc_idx: b.hc_idx as u16,
                            dev_addr: b.dev_addr,
                            max_lun: b.max_lun,
                            _pad: [0; 2],
                            vendor_id: b.vendor_id,
                            product_id: b.product_id,
                            _pad2: 0,
                        };
                        let raw = wire.to_le_bytes();
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                raw.as_ptr(),
                                dst.add(i * UsbBotDevWire::SIZE),
                                UsbBotDevWire::SIZE,
                            );
                        }
                    }
                }
                let _ = sys_reply(msg.reply_cap, 0, [count as u64, 0, 0, 0, 0]);
            }
            OP_USB_BOT_SCSI_CMD => {
                let flags = UsbBotScsiFlags::from_word0(msg.words[0]);
                let bot_idx = flags.bot_idx as usize;
                let dir_in = flags.dir_in;
                let use_peer = flags.use_peer;
                let lun = flags.lun;
                let data_len = (msg.words[1] as usize).min(DRV_XFER_SHMEM_BYTES);
                let mut cdb = [0u8; 16];
                cdb[0..8].copy_from_slice(&msg.words[2].to_le_bytes());
                cdb[8..16].copy_from_slice(&msg.words[3].to_le_bytes());
                let cdb_len = (msg.words[4] as usize).clamp(6, 16);

                let shm_ptr = if use_peer { peer_ptr } else { xfer_ptr };
                if bot_idx >= state.bot_devs.len() || (data_len > 0 && shm_ptr.is_null()) {
                    let _ = sys_reply(msg.reply_cap, BOT_RPC_ERR_INVALID_ARG, [0; 5]);
                    continue;
                }
                let shm_buf = if data_len > 0 {
                    unsafe { core::slice::from_raw_parts_mut(shm_ptr, data_len) }
                } else {
                    &mut []
                };

                let (status, words) = execute_bot_scsi_rpc(
                    &mut state.controllers,
                    &mut state.bot_devs[bot_idx],
                    lun,
                    &cdb[..cdb_len],
                    shm_buf,
                    dir_in,
                    &mut plat,
                );
                let _ = sys_reply(msg.reply_cap, status, words);
            }
            OP_DRV_INJECT_FAULT_COMMON => {
                // Gezielter Ring-3-#PF für den Live-Supervisor-Recovery-Test (`drvkill usb`)!
                unsafe {
                    core::arch::asm!("mov {0}, [0]", out(reg) _, options(nostack, readonly));
                }
                let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
            }
            _ => {
                let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
            }
        }
    }
}
