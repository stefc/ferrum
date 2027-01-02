//! Zustandsautomat `UsbServerState` für Controller-Enumeration, Rescan, Diagnostik und Device-Binding.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use ferrum_common::drv_ipc::{
    UsbCtrlSpecWire, UsbDiagSnapshot, MAX_USB_BOT_DEVICES, MAX_USB_DRV_CONTROLLERS,
};
use ferrum_common::uabi::CAP_DRV_SELF_EP;
use ferrum_common::{HalPlatform, PciConfigBus};
use ferrum_hal_usb::ehci::{handoff_bios_legacy, EhciController};
use ferrum_hal_usb::enum_core::enumerate_root_ports_into;
use ferrum_hal_usb::ohci::OhciController;
use ferrum_hal_usb::{UsbControllerKind, UsbError};
use ferrum_user_rt::hal_plat::UserHalPlatform;
use ferrum_user_rt::irq_wait::IrqPulseHandle;
use ferrum_user_rt::pci_proxy::UserPciBus;

use crate::bot::{apply_bot_bind_result, try_bind_bot_device, BoundBotDevice};
use crate::hc::{
    alloc_inventory_boxed, ensure_pci_d0_user, format_route_path, init_xhci_boxed, ActiveHc,
    HcEntry, PROGIF_EHCI, PROGIF_OHCI, PROGIF_XHCI,
};
use crate::hid::{try_bind_keyboard, BoundKeyboard};

pub struct UsbServerState {
    pub controllers: Vec<HcEntry>,
    pub keyboards: Vec<BoundKeyboard>,
    pub bot_devs: Vec<BoundBotDevice>,
    pub next_usb_addr: u8,
    pub bind_fail_count: u8,
    pub irq_bind_fail_count: u8,
    pub last_bind_err: Option<UsbError>,
    pub irq_events: u64,
    pub rescan_count: u64,
}

impl Default for UsbServerState {
    fn default() -> Self {
        Self::new()
    }
}

impl UsbServerState {
    pub fn new() -> Self {
        Self {
            controllers: Vec::new(),
            keyboards: Vec::new(),
            bot_devs: Vec::new(),
            next_usb_addr: 1,
            bind_fail_count: 0,
            irq_bind_fail_count: 0,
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
        self.init_controllers_with(
            specs,
            plat,
            |p, mmio_slot, bar_phys, bar_len| {
                p.map_and_register_mmio_bar(mmio_slot, bar_phys, bar_len)
            },
            |p, bar_phys, mmio_slot| p.unmap_mmio_bar(bar_phys, mmio_slot),
            |p| p.free_all_owned_dma(),
            |pci_slot, bdf, set_bits, clr_bits| {
                let mut pci = UserPciBus::new(pci_slot, bdf);
                let _ = pci.write_command_safe(set_bits, clr_bits);
            },
            |spec, bar_va, p| {
                let mut pci = UserPciBus::new(spec.pci_cap_slot as u32, spec.bdf);
                let bus = (spec.bdf >> 8) as u8;
                let dev = ((spec.bdf >> 3) & 0x1F) as u8;
                let func = (spec.bdf & 0x7) as u8;

                // Power D0 + MSE | BME über BDF-isolierte `PciDevice`-Capability!
                ensure_pci_d0_user(&mut pci, p, bus, dev, func);
                let _ = pci.write_command_safe(0x0006, 0);

                match spec.prog_if {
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
                        init_xhci_boxed(bar_va, spec.bar0_len, p)
                    }
                    PROGIF_EHCI => {
                        let hccparams =
                            unsafe { core::ptr::read_volatile((bar_va + 0x08) as *const u32) };
                        let eecp = ((hccparams >> 8) & 0xFF) as u8;
                        let legsup = handoff_bios_legacy(&mut pci, bus, dev, func, eecp, p);
                        let cmd_after = (pci.read_u32(bus, dev, func, 0x04) & 0xFFFF) as u16;
                        unsafe { EhciController::init(bar_va, p) }
                            .ok()
                            .map(|mut c| {
                                c.set_boot_diag(legsup, cmd_after);
                                ActiveHc::Ehci(Box::new(c))
                            })
                    }
                    PROGIF_OHCI => unsafe { OhciController::init(bar_va, p) }
                        .ok()
                        .map(|c| ActiveHc::Ohci(Box::new(c))),
                    _ => None,
                }
            },
            |slot, ep, pulse_bit| IrqPulseHandle::new(slot).bind_pulse(ep, pulse_bit),
            |slot| IrqPulseHandle::new(slot).ack(),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn init_controllers_with<FMap, FUnmap, FFreeDma, FPciCmd, FProbe, FBindIrq, FAckIrq>(
        &mut self,
        specs: &[UsbCtrlSpecWire],
        plat: &mut UserHalPlatform,
        mut map_bar: FMap,
        mut unmap_bar: FUnmap,
        mut free_all_dma: FFreeDma,
        mut pci_cmd: FPciCmd,
        mut probe_hc: FProbe,
        bind_irq: FBindIrq,
        ack_irq: FAckIrq,
    ) where
        FMap: FnMut(&mut UserHalPlatform, u32, u64, u64) -> Option<usize>,
        FUnmap: FnMut(&mut UserHalPlatform, u64, u32) -> bool,
        FFreeDma: FnMut(&mut UserHalPlatform) -> usize,
        FPciCmd: FnMut(u32, u16, u16, u16),
        FProbe: FnMut(&UsbCtrlSpecWire, u64, &mut UserHalPlatform) -> Option<ActiveHc>,
        FBindIrq: FnMut(u32, u32, u64) -> bool,
        FAckIrq: FnMut(u32) -> bool,
    {
        self.teardown_pipes_and_slots(plat);
        for entry in &self.controllers {
            pci_cmd(entry.spec.pci_cap_slot as u32, entry.spec.bdf, 0, 0x0004);
        }
        self.controllers.clear();
        let _ = free_all_dma(plat);
        self.next_usb_addr = 1;
        self.irq_bind_fail_count = 0;

        // Strikte Reihenfolge erzwingen: xHCI -> EHCI -> OHCI!
        let mut sorted: Vec<UsbCtrlSpecWire> = specs.to_vec();
        sorted.sort_unstable_by_key(|s| crate::controller_init_order_key(s.prog_if));

        for spec in sorted {
            let bar_page_phys = spec.bar0_phys & !0xFFF;
            let bar_page_off = spec.bar0_phys & 0xFFF;
            let Some(bar_va_base) = map_bar(
                plat,
                spec.mmio_cap_slot as u32,
                bar_page_phys,
                spec.bar0_len.saturating_add(bar_page_off),
            ) else {
                continue;
            };
            let bar_va = (bar_va_base as u64).wrapping_add(bar_page_off);

            let Some(mut hc) = probe_hc(&spec, bar_va, plat) else {
                pci_cmd(spec.pci_cap_slot as u32, spec.bdf, 0, 0x0004);
                let _ = unmap_bar(plat, bar_page_phys, spec.mmio_cap_slot as u32);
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
            let mask = crate::compute_initial_root_conn_mask(mask_before, companion_mask_after);

            let _ = hc.as_ctrl_mut().ack_interrupts();

            self.controllers.push(HcEntry {
                spec,
                kind,
                hc,
                inventory,
                last_root_conn_mask: mask,
                empty_level_irq_streak: 0,
                irq_bound: false,
                irq_scream_masked: false,
            });
        }

        self.bind_hid_and_bot(plat);
        bind_and_ack_controller_irqs(
            &mut self.controllers,
            &mut self.irq_bind_fail_count,
            bind_irq,
            ack_irq,
        );
    }

    pub fn rescan_all(&mut self, plat: &mut UserHalPlatform) {
        self.rescan_all_with(
            plat,
            |slot, ep, pulse_bit| IrqPulseHandle::new(slot).bind_pulse(ep, pulse_bit),
            |slot| IrqPulseHandle::new(slot).ack(),
        );
    }

    fn rescan_all_with<FBindIrq, FAckIrq>(
        &mut self,
        plat: &mut UserHalPlatform,
        bind_irq: FBindIrq,
        ack_irq: FAckIrq,
    ) where
        FBindIrq: FnMut(u32, u32, u64) -> bool,
        FAckIrq: FnMut(u32) -> bool,
    {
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
        }
        self.next_usb_addr = next_addr;
        self.rescan_count = self.rescan_count.saturating_add(1);
        self.bind_hid_and_bot(plat);
        bind_and_ack_controller_irqs(
            &mut self.controllers,
            &mut self.irq_bind_fail_count,
            bind_irq,
            ack_irq,
        );
    }

    /// Quittiert Hardware-IRQs aller aktiven Controller über `IrqControl` und schützt
    /// Shared-Level-GSIs (z. B. A1278 EHCI GSI 16/23) durch einen `Scream-Guard`.
    pub fn ack_controller_irq(&mut self) {
        self.ack_controller_irqs_with(
            |slot| IrqPulseHandle::new(slot).ack(),
            |slot| IrqPulseHandle::new(slot).mask(),
        );
    }

    fn ack_controller_irqs_with<FAck, FMask>(&mut self, mut ack_irq: FAck, mut mask_irq: FMask)
    where
        FAck: FnMut(u32) -> bool,
        FMask: FnMut(u32) -> bool,
    {
        let n = self.controllers.len();
        if n == 0 {
            return;
        }
        let mut sts_stack = [0u32; MAX_USB_DRV_CONTROLLERS];
        let mut sts_heap: Vec<u32> = Vec::new();
        let sts_slice: &mut [u32] = if n <= sts_stack.len() {
            &mut sts_stack[..n]
        } else {
            sts_heap.resize(n, 0);
            &mut sts_heap[..n]
        };
        for (idx, entry) in self.controllers.iter_mut().enumerate() {
            sts_slice[idx] = entry.hc.as_ctrl_mut().ack_interrupts();
        }

        let mut handled_vectors = [0u8; 16];
        let mut handled_len = 0usize;

        for idx in 0..n {
            let spec = self.controllers[idx].spec;
            let vec_sts = if spec.irq_vector != 0 {
                let mut combined = 0u32;
                for (j, other) in self.controllers.iter().enumerate() {
                    if other.spec.irq_vector == spec.irq_vector {
                        combined |= sts_slice[j];
                    }
                }
                combined
            } else {
                sts_slice[idx]
            };

            let is_level = spec.irq_mode_tag == crate::IRQ_MODE_IOAPIC_GSI;
            let entry = &mut self.controllers[idx];
            let has_irq_cap =
                spec.irq_cap_slot != 0 && spec.irq_cap_slot != u8::MAX && entry.irq_bound;
            if !has_irq_cap {
                if is_level && vec_sts == 0 {
                    entry.empty_level_irq_streak = entry.empty_level_irq_streak.saturating_add(1);
                } else {
                    entry.empty_level_irq_streak = 0;
                }
                continue;
            }

            let already_handled =
                spec.irq_vector != 0 && handled_vectors[..handled_len].contains(&spec.irq_vector);

            if !is_level {
                entry.empty_level_irq_streak = 0;
                if !already_handled {
                    let _ = ack_irq(spec.irq_cap_slot as u32);
                    record_handled_vector(&mut handled_vectors, &mut handled_len, spec.irq_vector);
                }
                continue;
            }

            if vec_sts != 0 {
                entry.empty_level_irq_streak = 0;
                entry.irq_scream_masked = false;
                if !already_handled {
                    let _ = ack_irq(spec.irq_cap_slot as u32);
                    record_handled_vector(&mut handled_vectors, &mut handled_len, spec.irq_vector);
                }
                continue;
            }

            entry.empty_level_irq_streak = entry.empty_level_irq_streak.saturating_add(1);
            if entry.empty_level_irq_streak >= crate::LEVEL_IRQ_SCREAM_LIMIT {
                if !entry.irq_scream_masked {
                    entry.irq_scream_masked = true;
                    if !already_handled {
                        let _ = mask_irq(spec.irq_cap_slot as u32);
                        record_handled_vector(
                            &mut handled_vectors,
                            &mut handled_len,
                            spec.irq_vector,
                        );
                    }
                }
            } else if !already_handled {
                let _ = ack_irq(spec.irq_cap_slot as u32);
                record_handled_vector(&mut handled_vectors, &mut handled_len, spec.irq_vector);
            }
        }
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
            let irq_state = if hc.irq_scream_masked {
                " [masked]"
            } else if hc.spec.irq_cap_slot != 0 && hc.spec.irq_cap_slot != u8::MAX && !hc.irq_bound
            {
                " [unbound]"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "  HC{} {} [{:02X}:{:02X}.{}] {:04X}:{:04X} BAR0=0x{:X} ports={} irq={}{} (handoffs={} fail={})",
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
                irq_state,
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
            last_bind_err_code: crate::usb_error_to_diag_code(self.last_bind_err),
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

fn record_handled_vector(buf: &mut [u8; 16], len: &mut usize, vector: u8) {
    if vector != 0 && *len < buf.len() {
        buf[*len] = vector;
        *len += 1;
    }
}

fn bind_and_ack_controller_irqs<FBind, FAck>(
    controllers: &mut [HcEntry],
    irq_bind_fail_count: &mut u8,
    mut bind_irq: FBind,
    mut ack_irq: FAck,
) where
    FBind: FnMut(u32, u32, u64) -> bool,
    FAck: FnMut(u32) -> bool,
{
    *irq_bind_fail_count = 0;
    for entry in controllers {
        let _ = entry.hc.as_ctrl_mut().ack_interrupts();
        entry.empty_level_irq_streak = 0;
        entry.irq_scream_masked = false;
        let slot = entry.spec.irq_cap_slot;
        if slot == 0 || slot == u8::MAX {
            entry.irq_bound = false;
            continue;
        }
        let bound = bind_irq(slot as u32, CAP_DRV_SELF_EP, crate::PULSE_USB_IRQ);
        entry.irq_bound = bound;
        if bound {
            let _ = ack_irq(slot as u32);
        } else {
            *irq_bind_fail_count = irq_bind_fail_count.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;
    use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use ferrum_hal_usb::ch9::SetupPacket;
    use ferrum_hal_usb::{UsbHostController, UsbPortStatus, UsbSpeed};
    use std::sync::Arc;

    struct MockStateHc {
        teardown_calls: Arc<AtomicUsize>,
        ack_sts: Arc<AtomicU32>,
    }

    impl UsbHostController for MockStateHc {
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
            Err(UsbError::Timeout)
        }

        fn control_transfer(
            &mut self,
            _port: u8,
            _dev_addr: u8,
            _speed: UsbSpeed,
            _max_packet0: u16,
            _setup: SetupPacket,
            _data: &mut [u8],
            _direction_in: bool,
            _plat: &mut dyn HalPlatform,
        ) -> Result<usize, UsbError> {
            Err(UsbError::Unsupported)
        }

        fn teardown_all_slots(&mut self, _plat: &mut dyn HalPlatform) -> usize {
            self.teardown_calls.fetch_add(1, Ordering::Relaxed);
            1
        }

        fn ack_interrupts(&mut self) -> u32 {
            self.ack_sts.load(Ordering::Relaxed)
        }
    }

    fn make_spec(bdf: u16, bar0_phys: u64, mmio_slot: u8, pci_slot: u8) -> UsbCtrlSpecWire {
        UsbCtrlSpecWire {
            bdf,
            vendor_id: 0x8086,
            device_id: 0x1E31,
            prog_if: PROGIF_XHCI,
            irq_mode_tag: 2,
            irq_vector: 0x40,
            irq_gsi: 0,
            pci_cap_slot: pci_slot,
            mmio_cap_slot: mmio_slot,
            irq_cap_slot: u8::MAX,
            _pad: [0; 3],
            bar0_phys,
            bar0_len: 0x1_0000,
        }
    }

    #[test]
    fn repeated_init_controllers_clears_bme_tears_down_slots_and_never_leaks_bars_or_dma() {
        let mut state = UsbServerState::new();
        let mut plat = UserHalPlatform::new(9, 2_000_000_000);
        let specs = [make_spec(0x00A0, 0xFEA0_0000, 10, 11)];

        let teardown_calls = Arc::new(AtomicUsize::new(0));
        let map_calls = Cell::new(0usize);
        let unmap_calls = Cell::new(0usize);
        let mut bme_clear_calls = 0usize;
        let mut next_dma_id = 1u32;
        let mut total_freed_dma = 0usize;

        for cycle in 0..20 {
            state.next_usb_addr = 42;
            state.init_controllers_with(
                &specs,
                &mut plat,
                |p, h, phys, len| {
                    p.map_and_register_mmio_bar_with(
                        h,
                        phys,
                        len,
                        |_| {
                            map_calls.set(map_calls.get() + 1);
                            0x0000_4000_0000_0000
                        },
                        |_, _| {
                            unmap_calls.set(unmap_calls.get() + 1);
                        },
                    )
                },
                |p, phys, h| {
                    p.unmap_mmio_bar_with(phys, h, |_, _| {
                        unmap_calls.set(unmap_calls.get() + 1);
                    })
                },
                |p| {
                    let n = p.free_all_owned_dma_with(|_, _| {});
                    total_freed_dma += n;
                    n
                },
                |_pci_slot, bdf, set_bits, clr_bits| {
                    assert_eq!(bdf, 0x00A0);
                    if set_bits == 0 && clr_bits == 0x0004 {
                        bme_clear_calls += 1;
                    }
                },
                |_spec, _bar_va, p| {
                    // Simuliert 12 allozierte DMA-Seiten pro Controller-Init (20 * 12 = 240 > 192!).
                    for i in 0..12u64 {
                        let id = next_dma_id;
                        next_dma_id += 1;
                        let phys = 0x2000_0000 + i * 0x1000;
                        let virt = 0x0000_5000_0000_0000 + i * 0x1000;
                        assert!(p
                            .alloc_dma_buffer_with(1, |_, _| (0, id, phys, virt))
                            .is_some());
                    }
                    Some(ActiveHc::Mock(Box::new(MockStateHc {
                        teardown_calls: Arc::clone(&teardown_calls),
                        ack_sts: Arc::new(AtomicU32::new(0)),
                    })))
                },
                |_, _, _| false,
                |_| false,
            );

            assert_eq!(state.controllers.len(), 1);
            assert_eq!(state.next_usb_addr, 1);
            assert_eq!(plat.active_mmio_bar_count(), 1);
            assert_eq!(plat.active_owned_dma_count(), 12);
            assert_eq!(teardown_calls.load(Ordering::Relaxed), cycle);
            assert_eq!(bme_clear_calls, cycle);
        }

        assert_eq!(map_calls.get(), 1);
        assert_eq!(unmap_calls.get(), 0);
        assert_eq!(total_freed_dma, 19 * 12);
    }

    #[test]
    fn failed_controller_init_immediately_unmaps_mmio_bar_and_clears_bme() {
        let mut state = UsbServerState::new();
        let mut plat = UserHalPlatform::new(9, 2_000_000_000);
        let specs = [make_spec(0x00B0, 0xFEB0_0000, 12, 13)];

        let map_calls = Cell::new(0usize);
        let unmap_calls = Cell::new(0usize);
        let mut bme_clear_calls = 0usize;

        for _ in 0..20 {
            state.init_controllers_with(
                &specs,
                &mut plat,
                |p, h, phys, len| {
                    p.map_and_register_mmio_bar_with(
                        h,
                        phys,
                        len,
                        |_| {
                            map_calls.set(map_calls.get() + 1);
                            0x0000_4100_0000_0000
                        },
                        |_, _| {
                            unmap_calls.set(unmap_calls.get() + 1);
                        },
                    )
                },
                |p, phys, h| {
                    p.unmap_mmio_bar_with(phys, h, |_, _| {
                        unmap_calls.set(unmap_calls.get() + 1);
                    })
                },
                |p| p.free_all_owned_dma_with(|_, _| {}),
                |_pci_slot, bdf, set_bits, clr_bits| {
                    assert_eq!(bdf, 0x00B0);
                    if set_bits == 0 && clr_bits == 0x0004 {
                        bme_clear_calls += 1;
                    }
                },
                |_spec, _bar_va, _p| None,
                |_, _, _| false,
                |_| false,
            );

            assert!(state.controllers.is_empty());
            assert_eq!(plat.active_mmio_bar_count(), 0);
        }

        assert_eq!(map_calls.get(), 20);
        assert_eq!(unmap_calls.get(), 20);
        assert_eq!(bme_clear_calls, 20);
    }

    #[test]
    fn init_and_rescan_bind_pulse_check_return_value_and_ack() {
        let mut state = UsbServerState::new();
        let mut plat = UserHalPlatform::new(9, 2_000_000_000);
        let mut spec_ok = make_spec(0x00D0, 0xFED0_0000, 10, 11);
        spec_ok.irq_cap_slot = 22;
        spec_ok.irq_mode_tag = crate::IRQ_MODE_IOAPIC_GSI;
        spec_ok.irq_vector = 0x41;
        spec_ok.irq_gsi = 23;
        let specs = [spec_ok];

        let mut bind_calls = Vec::new();
        let mut ack_calls = Vec::new();

        // 1. Fehlgeschlagener `bind_pulse` -> `irq_bound=false`, `irq_bind_fail_count=1`, kein `ack()`.
        state.init_controllers_with(
            &specs,
            &mut plat,
            |p, h, phys, len| {
                p.map_and_register_mmio_bar_with(h, phys, len, |_| 0x0000_4200_0000_0000, |_, _| {})
            },
            |p, phys, h| p.unmap_mmio_bar_with(phys, h, |_, _| {}),
            |p| p.free_all_owned_dma_with(|_, _| {}),
            |_, _, _, _| {},
            |_, _, _| {
                Some(ActiveHc::Mock(Box::new(MockStateHc {
                    teardown_calls: Arc::new(AtomicUsize::new(0)),
                    ack_sts: Arc::new(AtomicU32::new(0)),
                })))
            },
            |slot, ep, bit| {
                bind_calls.push((slot, ep, bit));
                false
            },
            |slot| {
                ack_calls.push(slot);
                true
            },
        );
        assert_eq!(
            bind_calls,
            alloc::vec![(22, CAP_DRV_SELF_EP, crate::PULSE_USB_IRQ)]
        );
        assert!(ack_calls.is_empty());
        assert_eq!(state.irq_bind_fail_count, 1);
        assert!(!state.controllers[0].irq_bound);

        // 2. Erfolgreicher `rescan_all` -> bindet & quittiert sauber, Fehlerzähler auf 0.
        bind_calls.clear();
        state.controllers[0].empty_level_irq_streak = 4;
        state.controllers[0].irq_scream_masked = true;
        state.rescan_all_with(
            &mut plat,
            |slot, ep, bit| {
                bind_calls.push((slot, ep, bit));
                true
            },
            |slot| {
                ack_calls.push(slot);
                true
            },
        );
        assert_eq!(
            bind_calls,
            alloc::vec![(22, CAP_DRV_SELF_EP, crate::PULSE_USB_IRQ)]
        );
        assert_eq!(ack_calls, alloc::vec![22]);
        assert_eq!(state.irq_bind_fail_count, 0);
        assert!(state.controllers[0].irq_bound);
        assert_eq!(state.controllers[0].empty_level_irq_streak, 0);
        assert!(!state.controllers[0].irq_scream_masked);
    }

    #[test]
    fn level_irq_scream_guard_masks_after_four_empty_irqs_and_resets_on_activity() {
        let mut state = UsbServerState::new();
        let mut plat = UserHalPlatform::new(9, 2_000_000_000);
        let mut ehci_lvl = make_spec(0x00D0, 0xFED0_0000, 10, 11);
        ehci_lvl.prog_if = PROGIF_EHCI;
        ehci_lvl.irq_mode_tag = crate::IRQ_MODE_IOAPIC_GSI;
        ehci_lvl.irq_vector = 0x41;
        ehci_lvl.irq_gsi = 23;
        ehci_lvl.irq_cap_slot = 22;

        let mut xhci_msi = make_spec(0x00A0, 0xFEA0_0000, 12, 13);
        xhci_msi.prog_if = PROGIF_XHCI;
        xhci_msi.irq_mode_tag = 2; // MSI (edge)
        xhci_msi.irq_vector = 0x40;
        xhci_msi.irq_cap_slot = 25;

        let ehci_sts = Arc::new(AtomicU32::new(0));
        let xhci_sts = Arc::new(AtomicU32::new(0));
        let ehci_sts_c = Arc::clone(&ehci_sts);
        let xhci_sts_c = Arc::clone(&xhci_sts);

        state.init_controllers_with(
            &[ehci_lvl, xhci_msi],
            &mut plat,
            |p, h, phys, len| {
                p.map_and_register_mmio_bar_with(
                    h,
                    phys,
                    len,
                    |_| (0x0000_4300_0000_0000u64 + phys) as i64,
                    |_, _| {},
                )
            },
            |p, phys, h| p.unmap_mmio_bar_with(phys, h, |_, _| {}),
            |p| p.free_all_owned_dma_with(|_, _| {}),
            |_, _, _, _| {},
            move |spec, _, _| {
                let sts = if spec.bdf == 0x00D0 {
                    Arc::clone(&ehci_sts_c)
                } else {
                    Arc::clone(&xhci_sts_c)
                };
                Some(ActiveHc::Mock(Box::new(MockStateHc {
                    teardown_calls: Arc::new(AtomicUsize::new(0)),
                    ack_sts: sts,
                })))
            },
            |_, _, _| true,
            |_| true,
        );

        let ehci_idx = state
            .controllers
            .iter()
            .position(|c| c.spec.bdf == 0x00D0)
            .unwrap();
        let xhci_idx = state
            .controllers
            .iter()
            .position(|c| c.spec.bdf == 0x00A0)
            .unwrap();

        // 3 leere Level-IRQs: streak 1..3 -> jeweils `ack`, noch kein `mask`.
        for expected_streak in 1..=3u8 {
            let mut acks = Vec::new();
            let mut masks = Vec::new();
            state.ack_controller_irqs_with(
                |slot| {
                    acks.push(slot);
                    true
                },
                |slot| {
                    masks.push(slot);
                    true
                },
            );
            assert_eq!(
                state.controllers[ehci_idx].empty_level_irq_streak,
                expected_streak
            );
            assert!(!state.controllers[ehci_idx].irq_scream_masked);
            assert_eq!(state.controllers[xhci_idx].empty_level_irq_streak, 0);
            assert!(acks.contains(&22));
            assert!(acks.contains(&25));
            assert!(masks.is_empty());
        }

        // Echter EHCI-Interrupt zwischendurch setzt den Streak zurück auf 0!
        ehci_sts.store(0x01, Ordering::Relaxed);
        {
            let mut masks = Vec::new();
            state.ack_controller_irqs_with(
                |_| true,
                |slot| {
                    masks.push(slot);
                    true
                },
            );
            assert_eq!(state.controllers[ehci_idx].empty_level_irq_streak, 0);
            assert!(masks.is_empty());
        }

        // 4 leere Level-IRQs in Folge -> Scream-Guard maskiert Slot 22 explizit!
        ehci_sts.store(0, Ordering::Relaxed);
        for _ in 0..3 {
            state.ack_controller_irqs_with(
                |_| true,
                |_| panic!("darf vor streak 4 nicht maskieren"),
            );
        }
        let mut acks4 = Vec::new();
        let mut masks4 = Vec::new();
        state.ack_controller_irqs_with(
            |slot| {
                acks4.push(slot);
                true
            },
            |slot| {
                masks4.push(slot);
                true
            },
        );
        assert_eq!(state.controllers[ehci_idx].empty_level_irq_streak, 4);
        assert!(state.controllers[ehci_idx].irq_scream_masked);
        assert_eq!(masks4, alloc::vec![22]);
        assert!(!acks4.contains(&22));
        assert!(acks4.contains(&25));

        // Weitere Pulse dürfen Slot 22 weder erneut maskieren noch demaskieren; MSI bleibt aktiv.
        let mut acks5 = Vec::new();
        let mut masks5 = Vec::new();
        state.ack_controller_irqs_with(
            |slot| {
                acks5.push(slot);
                true
            },
            |slot| {
                masks5.push(slot);
                true
            },
        );
        assert_eq!(acks5, alloc::vec![25]);
        assert!(masks5.is_empty());
    }

    #[test]
    fn shared_level_gsi_does_not_mask_when_peer_controller_on_same_vector_has_activity() {
        let mut state = UsbServerState::new();
        let mut plat = UserHalPlatform::new(9, 2_000_000_000);

        let mut ehci0 = make_spec(0x00D0, 0xFED0_0000, 10, 11);
        ehci0.prog_if = PROGIF_EHCI;
        ehci0.irq_mode_tag = crate::IRQ_MODE_IOAPIC_GSI;
        ehci0.irq_vector = 0x41;
        ehci0.irq_gsi = 23;
        ehci0.irq_cap_slot = 22;

        let mut ehci1 = make_spec(0x00E0, 0xFEE0_0000, 12, 13);
        ehci1.prog_if = PROGIF_EHCI;
        ehci1.irq_mode_tag = crate::IRQ_MODE_IOAPIC_GSI;
        ehci1.irq_vector = 0x41;
        ehci1.irq_gsi = 23;
        ehci1.irq_cap_slot = 25;

        let sts0 = Arc::new(AtomicU32::new(0));
        let sts1 = Arc::new(AtomicU32::new(0x01)); // Peer aktiv auf selbem Shared-GSI!
        let sts0_c = Arc::clone(&sts0);
        let sts1_c = Arc::clone(&sts1);

        state.init_controllers_with(
            &[ehci0, ehci1],
            &mut plat,
            |p, h, phys, len| {
                p.map_and_register_mmio_bar_with(
                    h,
                    phys,
                    len,
                    |_| (0x0000_4400_0000_0000u64 + phys) as i64,
                    |_, _| {},
                )
            },
            |p, phys, h| p.unmap_mmio_bar_with(phys, h, |_, _| {}),
            |p| p.free_all_owned_dma_with(|_, _| {}),
            |_, _, _, _| {},
            move |spec, _, _| {
                let sts = if spec.bdf == 0x00D0 {
                    Arc::clone(&sts0_c)
                } else {
                    Arc::clone(&sts1_c)
                };
                Some(ActiveHc::Mock(Box::new(MockStateHc {
                    teardown_calls: Arc::new(AtomicUsize::new(0)),
                    ack_sts: sts,
                })))
            },
            |_, _, _| true,
            |_| true,
        );

        for _ in 0..8 {
            let mut acks = Vec::new();
            state.ack_controller_irqs_with(
                |slot| {
                    acks.push(slot);
                    true
                },
                |_| panic!("aktives Shared-GSI darf nicht maskiert werden"),
            );
            assert_eq!(acks.len(), 1);
            assert_eq!(state.controllers[0].empty_level_irq_streak, 0);
            assert_eq!(state.controllers[1].empty_level_irq_streak, 0);
        }
    }
}
