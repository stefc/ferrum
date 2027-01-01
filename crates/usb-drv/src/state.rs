//! Zustandsautomat `UsbServerState` für Controller-Enumeration, Rescan, Diagnostik und Device-Binding.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use ferrum_common::drv_ipc::{UsbCtrlSpecWire, UsbDiagSnapshot, MAX_USB_BOT_DEVICES};
use ferrum_common::{HalPlatform, PciConfigBus};
use ferrum_hal_usb::ehci::{handoff_bios_legacy, EhciController};
use ferrum_hal_usb::enum_core::enumerate_root_ports_into;
use ferrum_hal_usb::ohci::OhciController;
use ferrum_hal_usb::{UsbControllerKind, UsbError};
use ferrum_user_rt::hal_plat::UserHalPlatform;
use ferrum_user_rt::irq_wait::IrqPulseHandle;
use ferrum_user_rt::pci_proxy::UserPciBus;

use crate::hc::{
    alloc_inventory_boxed, ensure_pci_d0_user, format_route_path, init_xhci_boxed, ActiveHc,
    HcEntry, PROGIF_EHCI, PROGIF_OHCI, PROGIF_XHCI,
};
use ferrum_usb_drv::bot::{apply_bot_bind_result, try_bind_bot_device, BoundBotDevice};
use ferrum_usb_drv::hid::{try_bind_keyboard, BoundKeyboard};

pub struct UsbServerState {
    pub controllers: Vec<HcEntry>,
    pub keyboards: Vec<BoundKeyboard>,
    pub bot_devs: Vec<BoundBotDevice>,
    pub next_usb_addr: u8,
    pub bind_fail_count: u8,
    pub last_bind_err: Option<UsbError>,
    pub irq_events: u64,
    pub rescan_count: u64,
}

impl UsbServerState {
    pub fn new() -> Self {
        Self {
            controllers: Vec::new(),
            keyboards: Vec::new(),
            bot_devs: Vec::new(),
            next_usb_addr: 1,
            bind_fail_count: 0,
            last_bind_err: None,
            irq_events: 0,
            rescan_count: 0,
        }
    }

    pub fn total_devices(&self) -> usize {
        self.controllers.iter().map(|c| c.inventory.count).sum()
    }

    pub fn is_bound_kbd(&self, hc_idx: usize, addr: u8) -> bool {
        self.keyboards
            .iter()
            .any(|k| k.hc_idx == hc_idx && k.dev_addr == addr)
    }

    pub fn teardown_pipes(&mut self, plat: &mut UserHalPlatform) {
        for old in self.keyboards.drain(..) {
            if let Some(hc) = self.controllers.get_mut(old.hc_idx) {
                hc.hc.as_ctrl_mut().close_interrupt_pipe(old.pipe, plat);
            }
        }
        for old in self.bot_devs.drain(..) {
            if let Some(hc) = self.controllers.get_mut(old.hc_idx) {
                hc.hc.as_ctrl_mut().close_bulk_pair(old.bot.pair, plat);
            }
            plat.free_dma_region(old.bounce_alloc);
            plat.free_dma_region(old.cmd_alloc);
        }
    }

    fn teardown_pipes_and_slots(&mut self, plat: &mut UserHalPlatform) {
        self.teardown_pipes(plat);
        for entry in &mut self.controllers {
            entry.hc.as_ctrl_mut().teardown_all_slots(plat);
        }
    }

    pub fn bind_hid_and_bot(&mut self, plat: &mut UserHalPlatform) {
        self.teardown_pipes(plat);
        self.bind_fail_count = 0;
        self.last_bind_err = None;

        for ci in 0..self.controllers.len() {
            let dev_count = self.controllers[ci].inventory.count;
            for di in 0..dev_count {
                let dev = self.controllers[ci].inventory.as_slice()[di];
                if dev.address == 0 {
                    continue;
                }

                // 1. HID Boot Keyboard binden
                if let Some(res) =
                    try_bind_keyboard(ci, &dev, self.controllers[ci].hc.as_ctrl_mut(), plat)
                {
                    match res {
                        Ok(kbd) => self.keyboards.push(kbd),
                        Err(e) => {
                            self.bind_fail_count = self.bind_fail_count.saturating_add(1);
                            self.last_bind_err = Some(e);
                        }
                    }
                }

                // 2. USB Mass-Storage BOT Bulk-Pair öffnen
                if self.bot_devs.len() < MAX_USB_BOT_DEVICES {
                    apply_bot_bind_result(
                        try_bind_bot_device(ci, &dev, self.controllers[ci].hc.as_ctrl_mut(), plat),
                        |bot_dev| self.bot_devs.push(bot_dev),
                        &mut self.bind_fail_count,
                        &mut self.last_bind_err,
                    );
                }
            }
        }
    }

    pub fn init_controllers(&mut self, specs: &[UsbCtrlSpecWire], plat: &mut UserHalPlatform) {
        self.teardown_pipes_and_slots(plat);
        self.controllers.clear();
        self.next_usb_addr = 1;

        // Strikte Reihenfolge erzwingen: xHCI -> EHCI -> OHCI!
        let mut sorted: Vec<UsbCtrlSpecWire> = specs.to_vec();
        sorted.sort_unstable_by_key(|s| ferrum_usb_drv::controller_init_order_key(s.prog_if));

        for spec in sorted {
            let bar_page_phys = spec.bar0_phys & !0xFFF;
            let bar_page_off = spec.bar0_phys & 0xFFF;
            let Some(bar_va_base) = plat.map_and_register_mmio_bar(
                spec.mmio_cap_slot as u32,
                bar_page_phys,
                spec.bar0_len.saturating_add(bar_page_off),
            ) else {
                continue;
            };
            let bar_va = (bar_va_base as u64).wrapping_add(bar_page_off);
            let mut pci = UserPciBus::new(spec.pci_cap_slot as u32, spec.bdf);
            let bus = (spec.bdf >> 8) as u8;
            let dev = ((spec.bdf >> 3) & 0x1F) as u8;
            let func = (spec.bdf & 0x7) as u8;

            // Power D0 + MSE | BME über BDF-isolierte `PciDevice`-Capability!
            ensure_pci_d0_user(&mut pci, plat, bus, dev, func);
            let _ = pci.write_command_safe(0x0006, 0);

            let active = match spec.prog_if {
                PROGIF_XHCI => {
                    // Intel Panther Point (8086:1E31): USB3/USB2-Port-Routing freischalten.
                    if spec.vendor_id == 0x8086 && spec.device_id == 0x1E31 {
                        let mask3 = pci.read_u32(bus, dev, func, 0xD4);
                        let cur3 = pci.read_u32(bus, dev, func, 0xD0);
                        if mask3 != 0 && (cur3 & mask3) != mask3 {
                            pci.write_u32(bus, dev, func, 0xD0, cur3 | mask3);
                        }
                        let mask2 = pci.read_u32(bus, dev, func, 0xDC);
                        let cur2 = pci.read_u32(bus, dev, func, 0xD8);
                        if mask2 != 0 && (cur2 & mask2) != mask2 {
                            pci.write_u32(bus, dev, func, 0xD8, cur2 | mask2);
                        }
                    }
                    init_xhci_boxed(bar_va, spec.bar0_len, plat)
                }
                PROGIF_EHCI => {
                    let hccparams =
                        unsafe { core::ptr::read_volatile((bar_va + 0x08) as *const u32) };
                    let eecp = ((hccparams >> 8) & 0xFF) as u8;
                    let legsup = handoff_bios_legacy(&mut pci, bus, dev, func, eecp, plat);
                    let cmd_after = (pci.read_u32(bus, dev, func, 0x04) & 0xFFFF) as u16;
                    unsafe { EhciController::init(bar_va, plat) }
                        .ok()
                        .map(|mut c| {
                            c.set_boot_diag(legsup, cmd_after);
                            ActiveHc::Ehci(Box::new(c))
                        })
                }
                PROGIF_OHCI => unsafe { OhciController::init(bar_va, plat) }
                    .ok()
                    .map(|c| ActiveHc::Ohci(Box::new(c))),
                _ => None,
            };

            let Some(mut hc) = active else {
                continue;
            };
            // Root-Port-Verbindungsmaske VOR der Enumeration festhalten, damit spät
            // nachkommende xHCI-Geräte (A1502) beim ersten Hotplug-Tick nachgescannt werden;
            // während der Enumeration an OHCI-Companions übergebene EHCI-Ports (A1181) werden
            // danach sauber ausgeblendet, damit kein falscher Hotplug-Rescan ausgelöst wird!
            let mut mask_before = 0u32;
            let pc = hc.as_ctrl().port_count().min(32);
            for p in 1..=pc {
                if hc.as_ctrl().port_status(p).connected {
                    mask_before |= 1u32 << (p - 1);
                }
            }

            let kind = hc.as_ctrl().kind();
            let mut inventory = alloc_inventory_boxed(kind);
            let mut next_addr = self.next_usb_addr.clamp(1, 127);
            enumerate_root_ports_into(hc.as_ctrl_mut(), &mut next_addr, plat, &mut inventory);
            self.next_usb_addr = next_addr;

            let mut companion_mask_after = 0u32;
            for p in 1..=pc {
                if hc.as_ctrl().port_status(p).owner_companion {
                    companion_mask_after |= 1u32 << (p - 1);
                }
            }
            let mask =
                ferrum_usb_drv::compute_initial_root_conn_mask(mask_before, companion_mask_after);

            let _ = hc.as_ctrl_mut().ack_interrupts();
            if spec.irq_cap_slot != 0 && spec.irq_cap_slot != u8::MAX {
                let _ = IrqPulseHandle::new(spec.irq_cap_slot as u32).ack();
            }

            self.controllers.push(HcEntry {
                spec,
                kind,
                hc,
                inventory,
                last_root_conn_mask: mask,
            });
        }

        self.bind_hid_and_bot(plat);
    }

    pub fn rescan_all(&mut self, plat: &mut UserHalPlatform) {
        self.teardown_pipes_and_slots(plat);
        let mut next_addr = 1u8;
        for entry in &mut self.controllers {
            enumerate_root_ports_into(
                entry.hc.as_ctrl_mut(),
                &mut next_addr,
                plat,
                &mut entry.inventory,
            );
            let mut mask = 0u32;
            let pc = entry.hc.as_ctrl().port_count().min(32);
            for p in 1..=pc {
                if entry.hc.as_ctrl().port_status(p).connected {
                    mask |= 1u32 << (p - 1);
                }
            }
            entry.last_root_conn_mask = mask;
            let _ = entry.hc.as_ctrl_mut().ack_interrupts();
            if entry.spec.irq_cap_slot != 0 && entry.spec.irq_cap_slot != u8::MAX {
                let _ = IrqPulseHandle::new(entry.spec.irq_cap_slot as u32).ack();
            }
        }
        self.next_usb_addr = next_addr;
        self.rescan_count = self.rescan_count.saturating_add(1);
        self.bind_hid_and_bot(plat);
    }

    pub fn format_boot_summary(&self) -> String {
        let mut out = String::with_capacity(512);
        let _ = writeln!(
            out,
            "[USB] {} controller(s) active (Ring 3), {} device(s) enumerated",
            self.controllers.len(),
            self.total_devices()
        );
        for (ci, hc) in self.controllers.iter().enumerate() {
            let bus = (hc.spec.bdf >> 8) as u8;
            let dev = ((hc.spec.bdf >> 3) & 0x1F) as u8;
            let func = (hc.spec.bdf & 0x7) as u8;
            let _ = writeln!(
                out,
                "[USB]  HC{} {} [{:02X}:{:02X}.{}] ports={} devs={} handoffs={}",
                ci,
                hc.kind.as_str(),
                bus,
                dev,
                func,
                hc.hc.as_ctrl().port_count(),
                hc.inventory.count,
                hc.inventory.companion_handoffs
            );
            for d in hc.inventory.as_slice() {
                let mut rbuf = [0u8; 24];
                let rpath = format_route_path(d.route, &mut rbuf);
                let kbd_tag = if self.is_bound_kbd(ci, d.address) {
                    " [KBD]"
                } else {
                    ""
                };
                let _ = writeln!(
                    out,
                    "[USB]   {}->A{} [{}] {:04X}:{:04X} {} '{}'{} (tt=A{}:P{})",
                    rpath,
                    d.address,
                    d.speed.as_str(),
                    d.vendor_id,
                    d.product_id,
                    d.iface_class.as_str(),
                    d.product_str(),
                    kbd_tag,
                    d.route.tt_hub_addr,
                    d.route.tt_port
                );
            }
        }
        if !self.keyboards.is_empty() {
            let _ = writeln!(
                out,
                "[KBD] {} USB HID boot keyboard(s) bound (layout=auto-de)",
                self.keyboards.len()
            );
        }
        out
    }

    pub fn format_cli_info(&self, ports_only: bool) -> String {
        let mut out = String::with_capacity(512);
        if ports_only {
            for (ci, hc) in self.controllers.iter().enumerate() {
                let c = hc.hc.as_ctrl();
                let _ = writeln!(
                    out,
                    "[USB] HC{} {} ({} ports):",
                    ci,
                    hc.kind.as_str(),
                    c.port_count()
                );
                for p in 1..=c.port_count() {
                    let st = c.port_status(p);
                    let _ = writeln!(
                        out,
                        "  P{}: conn={} en={} pwr={} rst={} owner_comp={} speed={:?}",
                        p,
                        st.connected,
                        st.enabled,
                        st.powered,
                        st.reset,
                        st.owner_companion,
                        st.speed_hint
                    );
                }
            }
            return out;
        }

        let _ = writeln!(
            out,
            "[USB] {} controller(s) [Ring-3 usb-drv], {} enumerated device(s):",
            self.controllers.len(),
            self.total_devices()
        );
        for (ci, hc) in self.controllers.iter().enumerate() {
            let bus = (hc.spec.bdf >> 8) as u8;
            let dev = ((hc.spec.bdf >> 3) & 0x1F) as u8;
            let func = (hc.spec.bdf & 0x7) as u8;
            let irq_str = match hc.spec.irq_mode_tag {
                2 => alloc::format!("MSI 0x{:02X}", hc.spec.irq_vector),
                3 => alloc::format!("MSIX 0x{:02X}", hc.spec.irq_vector),
                4 => alloc::format!("GSI {}->0x{:02X}", hc.spec.irq_gsi, hc.spec.irq_vector),
                1 => String::from("polled"),
                _ => String::from("none"),
            };
            let _ = writeln!(
                out,
                "  HC{} {} [{:02X}:{:02X}.{}] {:04X}:{:04X} BAR0=0x{:X} ports={} irq={} (handoffs={} fail={})",
                ci,
                hc.kind.as_str(),
                bus,
                dev,
                func,
                hc.spec.vendor_id,
                hc.spec.device_id,
                hc.spec.bar0_phys,
                hc.hc.as_ctrl().port_count(),
                irq_str,
                hc.inventory.companion_handoffs,
                hc.inventory.failed_ports,
            );
            if hc.inventory.failed_ports > 0 {
                if let ActiveHc::Ehci(ref ehci) = hc.hc {
                    let d = ehci.debug_diag(1);
                    let _ = writeln!(
                        out,
                        "    [EHCI-DIAG] step='{}' sts=0x{:X} tok=0x{:X} ok={} req=0x{:08X} cq=0x{:X} dma=0x{:X} async=0x{:X}",
                        d.first_err_step,
                        d.first_err_sts,
                        d.first_err_tok,
                        d.ep0_ok_count,
                        d.first_err_req,
                        d.first_err_cur_qtd,
                        d.dma_phys,
                        d.async_list_addr,
                    );
                }
            }
            for d in hc.inventory.as_slice() {
                let mut rbuf = [0u8; 24];
                let rpath = format_route_path(d.route, &mut rbuf);
                let kbd_tag = if self.is_bound_kbd(ci, d.address) {
                    " [KBD]"
                } else {
                    ""
                };
                let _ = writeln!(
                    out,
                    "    {} -> Addr {} [{}] {:04X}:{:04X} {} mps={}{} tt=A{}:P{} | '{}' '{}'",
                    rpath,
                    d.address,
                    d.speed.as_str(),
                    d.vendor_id,
                    d.product_id,
                    d.iface_class.as_str(),
                    d.max_packet0,
                    kbd_tag,
                    d.route.tt_hub_addr,
                    d.route.tt_port,
                    d.manufacturer_str(),
                    d.product_str()
                );
            }
        }
        out
    }

    pub fn diag_snapshot(&self) -> UsbDiagSnapshot {
        let mut snap = UsbDiagSnapshot {
            controller_count: self.controllers.len() as u16,
            device_count: self.total_devices() as u16,
            keyboard_count: self.keyboards.len().min(255) as u8,
            bind_fail_count: self.bind_fail_count,
            last_bind_err_code: ferrum_usb_drv::usb_error_to_diag_code(self.last_bind_err),
            _pad: 0,
            kbd_report_count: self.keyboards.iter().map(|k| k.report_count).sum(),
            ctrl_kinds: [0; 4],
            ctrl_devs: [0; 4],
            ctrl_ports: [0; 4],
            _pad2: 0,
        };
        for (i, c) in self.controllers.iter().take(4).enumerate() {
            snap.ctrl_kinds[i] = match c.kind {
                UsbControllerKind::Xhci => 1,
                UsbControllerKind::Ehci => 2,
                UsbControllerKind::Ohci => 3,
            };
            snap.ctrl_devs[i] = c.inventory.count.min(255) as u8;
            snap.ctrl_ports[i] = c.hc.as_ctrl().port_count();
        }
        snap
    }
}
