//! Ed25519-signierter Ring-3-USB-Treiber-Server (`usb-drv.elf`, Microkernel `Phase B`).
//!
//! Betreibt `ferrum-hal-usb` (`xHCI -> EHCI -> OHCI`, Multi-Tier-Hubs, HID-Boot-Keyboards &
//! USB-BOT-Bulk-Massenspeicher) vollständig isoliert in Ring 3 (`VT-d` `Domain 2`) auf Basis
//! von [`UserHalPlatform`], [`UserPciBus`] und [`IrqPulseHandle`].
//! Gebaut gegen `targets/x86_64-unknown-none-user-sse2.json` (**`0` AVX/SSE4.1/`lzcnt`**).

#![no_std]
#![no_main]

extern crate alloc;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_common::drv_ipc::{
    UsbBotDevWire, UsbCtrlSpecWire, UsbDiagSnapshot, UsbHidTransitionWire, MAX_USB_BOT_DEVICES,
    MAX_USB_DRV_CONTROLLERS, MAX_USB_HID_BATCH, OP_USB_ACK_IRQ, OP_USB_BOOT_SUMMARY,
    OP_USB_BOT_LIST, OP_USB_BOT_SCSI_CMD, OP_USB_CHECK_HOTPLUG, OP_USB_DIAG_SNAPSHOT,
    OP_USB_FORMAT_INFO, OP_USB_INIT_CONTROLLERS, OP_USB_PING, OP_USB_POLL_HID, OP_USB_RESCAN,
    OP_USB_STATUS,
};
use ferrum_common::uabi::{
    CAP_DRV_DMA_POOL, CAP_DRV_PEER_SHMEM, CAP_DRV_XFER_SHMEM, DRV_XFER_SHMEM_BYTES,
    OP_DRV_INJECT_FAULT_COMMON,
};
use ferrum_common::{DmaAllocation, HalPlatform, PciConfigBus};
use ferrum_hal_usb::bot::{BotTransport, CSW_STATUS_PASSED};
use ferrum_hal_usb::ch9::{InterfaceClass, SetupPacket, UsbConfigSummary};
use ferrum_hal_usb::ehci::{handoff_bios_legacy, EhciController};
use ferrum_hal_usb::enum_core::{enumerate_root_ports_into, UsbBusInventory};
use ferrum_hal_usb::hid::{
    hid_set_idle, hid_set_protocol, hid_set_report_leds, HidBootKeyboard, HidKeyTransition,
};
use ferrum_hal_usb::ohci::OhciController;
use ferrum_hal_usb::xhci::XhciController;
use ferrum_hal_usb::{
    UsbBulkPairConfig, UsbControllerKind, UsbError, UsbHostController, UsbInterruptPipeConfig,
    UsbPipeHandle, UsbRouteInfo, UsbSpeed,
};
use ferrum_user_rt::hal_plat::UserHalPlatform;
use ferrum_user_rt::irq_wait::IrqPulseHandle;
use ferrum_user_rt::pci_proxy::UserPciBus;
use ferrum_user_rt::syscall::{
    sys_exit, sys_mem_map, sys_recv, sys_reply, sys_yield, MEM_MAP_FLAG_WRITE,
};

const PROGIF_OHCI: u8 = 0x10;
const PROGIF_EHCI: u8 = 0x20;
const PROGIF_XHCI: u8 = 0x30;

const PULSE_USB_IRQ: u64 = 1 << 0;
const PULSE_USB_TICK: u64 = 1 << 1;

#[used]
#[link_section = ".rodata.applets_keep"]
static KEEP_APPLETS: [unsafe extern "C" fn() -> !; 1] = [drv_main];

#[no_mangle]
#[link_section = ".text._start"]
pub extern "C" fn _start() -> ! {
    drv_main()
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys_exit(-1)
}

enum ActiveHc {
    Xhci(Box<XhciController>),
    Ehci(Box<EhciController>),
    Ohci(Box<OhciController>),
}

impl ActiveHc {
    fn as_ctrl(&self) -> &dyn UsbHostController {
        match self {
            Self::Xhci(c) => c.as_ref(),
            Self::Ehci(c) => c.as_ref(),
            Self::Ohci(c) => c.as_ref(),
        }
    }

    fn as_ctrl_mut(&mut self) -> &mut dyn UsbHostController {
        match self {
            Self::Xhci(c) => c.as_mut(),
            Self::Ehci(c) => c.as_mut(),
            Self::Ohci(c) => c.as_mut(),
        }
    }
}

struct HcEntry {
    spec: UsbCtrlSpecWire,
    kind: UsbControllerKind,
    hc: ActiveHc,
    inventory: Box<UsbBusInventory>,
    last_root_conn_mask: u32,
}

struct BoundKeyboard {
    hc_idx: usize,
    dev_addr: u8,
    route: UsbRouteInfo,
    speed: UsbSpeed,
    max_packet0: u16,
    iface_num: u8,
    max_packet: u16,
    pipe: UsbPipeHandle,
    state: HidBootKeyboard,
    led_mask: u8,
    report_count: u64,
}

struct BoundBotDevice {
    hc_idx: usize,
    dev_addr: u8,
    vendor_id: u16,
    product_id: u16,
    max_lun: u8,
    bot: BotTransport,
    cmd_alloc: DmaAllocation,
    bounce_alloc: DmaAllocation,
}

struct UsbServerState {
    controllers: Vec<HcEntry>,
    keyboards: Vec<BoundKeyboard>,
    bot_devs: Vec<BoundBotDevice>,
    next_usb_addr: u8,
    bind_fail_count: u8,
    last_bind_err: Option<UsbError>,
    irq_events: u64,
    rescan_count: u64,
}

impl UsbServerState {
    fn new() -> Self {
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

    fn total_devices(&self) -> usize {
        self.controllers.iter().map(|c| c.inventory.count).sum()
    }

    fn is_bound_kbd(&self, hc_idx: usize, addr: u8) -> bool {
        self.keyboards
            .iter()
            .any(|k| k.hc_idx == hc_idx && k.dev_addr == addr)
    }

    fn teardown_pipes(&mut self, plat: &mut UserHalPlatform) {
        for old in self.keyboards.drain(..) {
            if let Some(hc) = self.controllers.get_mut(old.hc_idx) {
                hc.hc.as_ctrl_mut().close_interrupt_pipe(old.pipe);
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

    fn bind_hid_and_bot(&mut self, plat: &mut UserHalPlatform) {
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
                let summary = UsbConfigSummary {
                    total_length: 0,
                    configuration_value: dev.config_value,
                    num_interfaces: dev.interface_count,
                    num_endpoints: 0,
                    iface_class: dev.interfaces[0].iface_class,
                    iface_subclass: dev.interfaces[0].iface_subclass,
                    iface_protocol: dev.interfaces[0].iface_protocol,
                    class_kind: dev.iface_class,
                    interfaces: dev.interfaces,
                    interface_count: dev.interface_count,
                };
                let kbd_iface = summary
                    .find_hid_keyboard_interface(dev.vendor_id)
                    .or_else(|| {
                        if dev.iface_class == InterfaceClass::HidKeyboard && dev.interface_count > 0
                        {
                            Some(dev.interfaces[0])
                        } else {
                            None
                        }
                    });
                if let Some(iface) = kbd_iface {
                    if let Some(ep) = iface.interrupt_in_ep {
                        let max_pkt = ep.max_packet_size.clamp(1, 64);
                        let iface_num = iface.interface_number;
                        let hc = self.controllers[ci].hc.as_ctrl_mut();
                        let mut empty = [0u8; 0];
                        let _ = hc.control_transfer_routed(
                            dev.route,
                            dev.address,
                            dev.speed,
                            dev.max_packet0,
                            hid_set_protocol(iface_num, true),
                            &mut empty,
                            false,
                            plat,
                        );
                        let _ = hc.control_transfer_routed(
                            dev.route,
                            dev.address,
                            dev.speed,
                            dev.max_packet0,
                            hid_set_idle(iface_num, 0, 0),
                            &mut empty,
                            false,
                            plat,
                        );
                        let mut led_buf = [0u8; 1];
                        let _ = hc.control_transfer_routed(
                            dev.route,
                            dev.address,
                            dev.speed,
                            dev.max_packet0,
                            hid_set_report_leds(iface_num),
                            &mut led_buf,
                            false,
                            plat,
                        );
                        let cfg = UsbInterruptPipeConfig {
                            dev_addr: dev.address,
                            route: dev.route,
                            speed: dev.speed,
                            ep_num: ep.number(),
                            max_packet_size: max_pkt,
                            interval_raw: ep.interval,
                        };
                        match hc.open_interrupt_in(cfg, plat) {
                            Ok(pipe) => {
                                self.keyboards.push(BoundKeyboard {
                                    hc_idx: ci,
                                    dev_addr: dev.address,
                                    route: dev.route,
                                    speed: dev.speed,
                                    max_packet0: dev.max_packet0,
                                    iface_num,
                                    max_packet: max_pkt,
                                    pipe,
                                    state: HidBootKeyboard::new(dev.vendor_id == 0x05AC),
                                    led_mask: 0,
                                    report_count: 0,
                                });
                            }
                            Err(e) => {
                                self.bind_fail_count = self.bind_fail_count.saturating_add(1);
                                self.last_bind_err = Some(e);
                            }
                        }
                    }
                }

                // 2. USB Mass-Storage BOT Bulk-Pair öffnen
                if self.bot_devs.len() < MAX_USB_BOT_DEVICES {
                    let bot_iface = dev.interfaces[..dev.interface_count as usize]
                        .iter()
                        .copied()
                        .find(|it| {
                            it.class_kind == InterfaceClass::MassStorageBot
                                && it.bulk_in_ep.is_some()
                                && it.bulk_out_ep.is_some()
                        });
                    if let Some(iface) = bot_iface {
                        if let (Some(ep_in), Some(ep_out)) = (iface.bulk_in_ep, iface.bulk_out_ep) {
                            if iface.alternate_setting != 0 {
                                let mut empty = [];
                                let hc = self.controllers[ci].hc.as_ctrl_mut();
                                let _ = hc.control_transfer_routed(
                                    dev.route,
                                    dev.address,
                                    dev.speed,
                                    dev.max_packet0,
                                    SetupPacket::set_interface(
                                        iface.interface_number,
                                        iface.alternate_setting,
                                    ),
                                    &mut empty,
                                    false,
                                    plat,
                                );
                            }
                            let Some(cmd_alloc) = plat.alloc_dma_region(1) else {
                                continue;
                            };
                            let Some(bounce_alloc) = plat.alloc_dma_region(16) else {
                                plat.free_dma_region(cmd_alloc);
                                continue;
                            };
                            let pair_res = self.controllers[ci].hc.as_ctrl_mut().open_bulk_pair(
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
                                continue;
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
                            let max_lun =
                                bot.query_max_lun(self.controllers[ci].hc.as_ctrl_mut(), plat);
                            self.bot_devs.push(BoundBotDevice {
                                hc_idx: ci,
                                dev_addr: dev.address,
                                vendor_id: dev.vendor_id,
                                product_id: dev.product_id,
                                max_lun,
                                bot,
                                cmd_alloc,
                                bounce_alloc,
                            });
                        }
                    }
                }
            }
        }
    }

    fn init_controllers(&mut self, specs: &[UsbCtrlSpecWire], plat: &mut UserHalPlatform) {
        self.teardown_pipes(plat);
        self.controllers.clear();
        self.next_usb_addr = 1;

        // Strikte Reihenfolge erzwingen: xHCI -> EHCI -> OHCI!
        let mut sorted: Vec<UsbCtrlSpecWire> = specs.to_vec();
        sorted.sort_unstable_by_key(|s| match s.prog_if {
            PROGIF_XHCI => 0u8,
            PROGIF_EHCI => 1u8,
            PROGIF_OHCI => 2u8,
            _ => 3u8,
        });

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
            // nachkommende Geräte (die erst während der Enumeration anderer Ports
            // `CCS=1` erreichen) beim ersten `UsbHotplugCheck` automatisch nachgescannt werden!
            let mut mask = 0u32;
            let pc = hc.as_ctrl().port_count().min(32);
            for p in 1..=pc {
                if hc.as_ctrl().port_status(p).connected {
                    mask |= 1u32 << (p - 1);
                }
            }

            let kind = hc.as_ctrl().kind();
            let mut inventory = alloc_inventory_boxed(kind);
            let mut next_addr = self.next_usb_addr.clamp(1, 127);
            enumerate_root_ports_into(hc.as_ctrl_mut(), &mut next_addr, plat, &mut inventory);
            self.next_usb_addr = next_addr;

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

    fn rescan_all(&mut self, plat: &mut UserHalPlatform) {
        self.teardown_pipes(plat);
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

    fn format_boot_summary(&self) -> String {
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

    fn format_cli_info(&self, ports_only: bool) -> String {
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

    fn diag_snapshot(&self) -> UsbDiagSnapshot {
        let mut snap = UsbDiagSnapshot {
            controller_count: self.controllers.len() as u16,
            device_count: self.total_devices() as u16,
            keyboard_count: self.keyboards.len().min(255) as u8,
            bind_fail_count: self.bind_fail_count,
            last_bind_err_code: match self.last_bind_err {
                None => 0,
                Some(UsbError::Timeout) => 1,
                Some(UsbError::Stall) => 2,
                Some(UsbError::Babble) => 3,
                Some(UsbError::TransactionError) => 4,
                Some(UsbError::DmaAllocFailed) => 5,
                Some(UsbError::NoSlots) => 6,
                Some(UsbError::ProtocolError) => 7,
                Some(UsbError::ControllerHalted) => 8,
                Some(UsbError::Unsupported) => 9,
                Some(_) => 7,
            },
            kbd_report_count: self.keyboards.iter().map(|k| k.report_count).sum(),
            ctrl_kinds: [0; 4],
            ctrl_devs: [0; 4],
            ctrl_ports: [0; 4],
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

fn ensure_pci_d0_user(
    pci: &mut UserPciBus,
    plat: &mut UserHalPlatform,
    bus: u8,
    dev: u8,
    func: u8,
) {
    let status = ((pci.read_u32(bus, dev, func, 0x04) >> 16) & 0xFFFF) as u16;
    if (status & (1 << 4)) == 0 {
        return;
    }
    let mut ptr = (pci.read_u32(bus, dev, func, 0x34) & 0xFC) as u8;
    for _ in 0..32 {
        if ptr < 0x40 || ptr == 0xFC {
            break;
        }
        let hdr = pci.read_u32(bus, dev, func, ptr);
        if (hdr & 0xFF) == 0x01 {
            let pmcsr = pci.read_u32(bus, dev, func, ptr.wrapping_add(4));
            if (pmcsr & 0x03) != 0 {
                pci.write_u32(bus, dev, func, ptr.wrapping_add(4), pmcsr & !0x03);
                plat.stall_us(10_000);
            }
            return;
        }
        ptr = ((hdr >> 8) & 0xFC) as u8;
    }
}

#[inline(never)]
fn init_xhci_boxed(bar_va: u64, bar_len: u64, plat: &mut dyn HalPlatform) -> Option<ActiveHc> {
    let layout = core::alloc::Layout::new::<XhciController>();
    let raw = unsafe { alloc::alloc::alloc_zeroed(layout) as *mut XhciController };
    if raw.is_null() {
        return None;
    }
    match unsafe { XhciController::init_in_place(raw, bar_va, bar_len, plat) } {
        Ok(()) => Some(ActiveHc::Xhci(unsafe { Box::from_raw(raw) })),
        Err(_) => {
            unsafe { alloc::alloc::dealloc(raw as *mut u8, layout) };
            None
        }
    }
}

#[inline(never)]
fn alloc_inventory_boxed(kind: UsbControllerKind) -> Box<UsbBusInventory> {
    let layout = core::alloc::Layout::new::<UsbBusInventory>();
    let raw = unsafe { alloc::alloc::alloc_zeroed(layout) as *mut UsbBusInventory };
    if raw.is_null() {
        alloc::alloc::handle_alloc_error(layout);
    }
    let mut b = unsafe { Box::from_raw(raw) };
    b.reset(kind);
    b
}

fn format_route_path(route: UsbRouteInfo, buf: &mut [u8; 24]) -> &str {
    struct Fixed<'a> {
        b: &'a mut [u8],
        n: usize,
    }
    impl Write for Fixed<'_> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let bytes = s.as_bytes();
            let avail = self.b.len().saturating_sub(self.n);
            let k = bytes.len().min(avail);
            self.b[self.n..self.n + k].copy_from_slice(&bytes[..k]);
            self.n += k;
            Ok(())
        }
    }
    let mut f = Fixed { b: buf, n: 0 };
    let _ = write!(f, "P{}", route.root_port);
    for tier in 0..route.depth.min(4) {
        let port = ((route.route_string >> (tier * 4)) & 0xF) as u8;
        if port != 0 {
            let _ = write!(f, ".{}", port);
        }
    }
    let written = f.n;
    core::str::from_utf8(&buf[..written]).unwrap_or("P?")
}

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
                let mut out_cnt = 0usize;
                let mut report = [0u8; 64];
                let mut transitions = [HidKeyTransition {
                    usage: 0,
                    pressed: false,
                    modifiers: 0,
                    is_apple: false,
                    apple_fn: false,
                }; 16];

                for kbd in &mut state.keyboards {
                    let Some(entry) = state.controllers.get_mut(kbd.hc_idx) else {
                        continue;
                    };
                    let hc = entry.hc.as_ctrl_mut();
                    let read_len = (kbd.max_packet as usize).clamp(8, report.len());
                    if let Ok(Some(n)) =
                        hc.poll_interrupt_in(kbd.pipe, &mut report[..read_len], &mut plat)
                    {
                        if n >= 8 {
                            kbd.report_count = kbd.report_count.saturating_add(1);
                            let cnt = kbd.state.diff_report(&report[..n], &mut transitions);
                            if !xfer_ptr.is_null() {
                                for tr in &transitions[..cnt] {
                                    if out_cnt >= MAX_USB_HID_BATCH {
                                        break;
                                    }
                                    let wire = UsbHidTransitionWire {
                                        usage: tr.usage,
                                        pressed: u8::from(tr.pressed),
                                        modifiers: tr.modifiers,
                                        is_apple: u8::from(tr.is_apple),
                                        apple_fn: u8::from(tr.apple_fn),
                                        _pad: [0; 3],
                                    };
                                    let bytes = wire.to_le_bytes();
                                    unsafe {
                                        core::ptr::copy_nonoverlapping(
                                            bytes.as_ptr(),
                                            xfer_ptr.add(out_cnt * UsbHidTransitionWire::SIZE),
                                            UsbHidTransitionWire::SIZE,
                                        );
                                    }
                                    out_cnt += 1;
                                }
                            }
                        }
                    }
                }

                if sync_led {
                    for kbd in &mut state.keyboards {
                        if kbd.led_mask == target_led {
                            continue;
                        }
                        if let Some(entry) = state.controllers.get_mut(kbd.hc_idx) {
                            let mut led_buf = [target_led];
                            let _ = entry.hc.as_ctrl_mut().control_transfer_routed(
                                kbd.route,
                                kbd.dev_addr,
                                kbd.speed,
                                kbd.max_packet0,
                                hid_set_report_leds(kbd.iface_num),
                                &mut led_buf,
                                false,
                                &mut plat,
                            );
                            kbd.led_mask = target_led;
                        }
                    }
                }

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
                    unsafe {
                        core::ptr::write_unaligned(xfer_ptr as *mut UsbDiagSnapshot, snap);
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
                let bot_idx = (msg.words[0] & 0xFFFF) as usize;
                let dir_in = ((msg.words[0] >> 16) & 0xFF) != 0;
                let use_peer = ((msg.words[0] >> 24) & 0xFF) != 0;
                let data_len = (msg.words[1] as usize).min(DRV_XFER_SHMEM_BYTES);
                let mut cdb = [0u8; 16];
                cdb[0..8].copy_from_slice(&msg.words[2].to_le_bytes());
                cdb[8..16].copy_from_slice(&msg.words[3].to_le_bytes());
                let cdb_len = (msg.words[4] as usize).clamp(6, 16);

                let shm_ptr = if use_peer { peer_ptr } else { xfer_ptr };
                if bot_idx >= state.bot_devs.len() || (data_len > 0 && shm_ptr.is_null()) {
                    let _ = sys_reply(msg.reply_cap, -3, [0; 5]);
                    continue;
                }

                let hc_idx = state.bot_devs[bot_idx].hc_idx;
                let bounce_cpu = state.bot_devs[bot_idx].bounce_alloc.cpu_virt as *mut u8;
                let bounce_dma = state.bot_devs[bot_idx].bounce_alloc.dma_phys;

                // Bei WRITE: Daten aus SharedMem in den ZoneDma32-Bounce-Puffer kopieren.
                if !dir_in && data_len > 0 {
                    unsafe {
                        core::ptr::copy_nonoverlapping(shm_ptr, bounce_cpu, data_len);
                    }
                }

                let res = {
                    let hc = state.controllers[hc_idx].hc.as_ctrl_mut();
                    state.bot_devs[bot_idx].bot.execute_command(
                        hc,
                        0,
                        &cdb[..cdb_len],
                        bounce_dma,
                        data_len,
                        dir_in,
                        &mut plat,
                    )
                };

                match res {
                    Ok(out) if out.csw_status == CSW_STATUS_PASSED => {
                        if dir_in && data_len > 0 {
                            unsafe {
                                core::ptr::copy_nonoverlapping(bounce_cpu, shm_ptr, data_len);
                            }
                        }
                        let _ = sys_reply(msg.reply_cap, 0, [out.residue as u64, 0, 0, 0, 0]);
                    }
                    Ok(out) => {
                        // Automatischer `REQUEST SENSE (18 B)` für präzise Diagnose.
                        let sense_cdb: [u8; 6] = [0x03, 0, 0, 0, 18, 0];
                        let hc = state.controllers[hc_idx].hc.as_ctrl_mut();
                        let _ = state.bot_devs[bot_idx]
                            .bot
                            .execute_command(hc, 0, &sense_cdb, bounce_dma, 18, true, &mut plat);
                        let mut sbuf = [0u8; 18];
                        unsafe {
                            core::ptr::copy_nonoverlapping(bounce_cpu, sbuf.as_mut_ptr(), 18);
                        }
                        let sense_key = (sbuf[2] & 0x0F) as u32;
                        let asc = sbuf[12] as u32;
                        let ascq = sbuf[13] as u32;
                        let packed = (sense_key << 16) | (asc << 8) | ascq;
                        let _ = sys_reply(
                            msg.reply_cap,
                            -1,
                            [out.csw_status as u64, packed as u64, 0, 0, 0],
                        );
                    }
                    Err(_) => {
                        let _ = sys_reply(msg.reply_cap, -2, [0; 5]);
                    }
                }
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
