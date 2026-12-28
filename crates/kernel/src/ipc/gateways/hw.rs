//! Ring-0-Hardware-/Bus-/Storage-/SMC-Gateway („Pseudo-Inbox“, `HwGateway`, Slot `13`)
//! für `hwutils.elf`:
//! - `RIGHT_READ` (`CAP_BIT_HW_RO`): `pci`/`lspci` (`-v`, `--dump`), `usb`/`lsusb` (`--ports`),
//!   `lsblk`/`disks`, `gpt`, `blk read`, `battery`, `smc`
//! - `RIGHT_WRITE` (`CAP_BIT_HW_CTRL`): `usb --rescan`, `blk unlock-test`, `blk test-write`
//!   (strikte `WriteProtectPolicy` für interne Volumes bleibt vollständig im Kernel!)

use ferrum_common::uabi::{
    OP_HW_BLK_CTRL, OP_HW_BLK_READ, OP_HW_GPT, OP_HW_LSBLK, OP_HW_PCI, OP_HW_PCI_DUMP,
    OP_HW_SMC_BATTERY, OP_HW_USB, OP_HW_USB_RESCAN,
};

use crate::proc::handle::{Errno, KernelServiceKind, RIGHT_READ, RIGHT_WRITE};
use crate::proc::table::LeaseDesc;

/// Bedient `HwGateway` (`Slot 13`).
#[inline(never)]
pub fn dispatch(
    kind: KernelServiceKind,
    rights: u16,
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    if kind != KernelServiceKind::HwGateway {
        return Err(Errno::InvalidArgs);
    }
    match op_code {
        OP_HW_PCI | OP_HW_PCI_DUMP | OP_HW_USB | OP_HW_LSBLK | OP_HW_GPT | OP_HW_BLK_READ
        | OP_HW_SMC_BATTERY => {
            if (rights & RIGHT_READ) == 0 {
                return Err(Errno::InvalidHandle);
            }
            dispatch_hw_ro(op_code, words, client_pml4, leases)
        }
        OP_HW_USB_RESCAN | OP_HW_BLK_CTRL => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            dispatch_hw_ctrl(op_code, words, client_pml4, leases)
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn read_str_lease(
    client_pml4: u64,
    leases: &[LeaseDesc],
    idx: usize,
) -> Result<alloc::string::String, Errno> {
    use crate::ipc::lease::read_lease_into_kernel_buf;
    use crate::proc::elf_cache::KernelFrameBackend;

    let lease = leases.get(idx).ok_or(Errno::LeaseBounds)?;
    let len = (lease.len as usize).min(128);
    if len == 0 {
        return Ok(alloc::string::String::new());
    }
    let mut buf = alloc::vec![0u8; len];
    let max_pa = crate::mm::paging::detect_max_phys_bits();
    let backend = KernelFrameBackend;
    let got = read_lease_into_kernel_buf(client_pml4, lease, 0, &mut buf, max_pa, &backend)?;
    let s = core::str::from_utf8(&buf[..got]).map_err(|_| Errno::InvalidArgs)?;
    Ok(alloc::string::String::from(s))
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn write_text_to_lease_idx(
    text: &str,
    byte_offset: usize,
    client_pml4: u64,
    leases: &[LeaseDesc],
    idx: usize,
) -> Result<[u64; 5], Errno> {
    use crate::ipc::lease::write_lease_from_kernel_buf;
    use crate::proc::elf_cache::KernelFrameBackend;

    let lease = leases.get(idx).ok_or(Errno::LeaseBounds)?;
    let bytes = text.as_bytes();
    let total = bytes.len();
    if byte_offset >= total {
        return Ok([0, total as u64, 0, 0, 0]);
    }
    let max_pa = crate::mm::paging::detect_max_phys_bits();
    let backend = KernelFrameBackend;
    let written = write_lease_from_kernel_buf(
        client_pml4,
        lease,
        0,
        &bytes[byte_offset..],
        max_pa,
        &backend,
    )?;
    Ok([written as u64, total as u64, 0, 0, 0])
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
fn dispatch_hw_ro(
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    use alloc::string::String;
    use core::fmt::Write;
    use ferrum_hal::bus::pci_ids::{class_short_name, lookup_device_name, vendor_short_name};
    use ferrum_hal::bus::pci_scan::PciBar;

    use crate::ipc::gateways::{with_active_shell_ctx, write_text_chunk_to_lease};

    match op_code {
        OP_HW_PCI => {
            let verbose = words[0] != 0;
            let byte_offset = words[1] as usize;
            let text = with_active_shell_ctx(|ctx| {
                let mut out = String::with_capacity(512);
                if !verbose {
                    let _ = writeln!(
                        out,
                        "[PCI] {} functions (bus mode={}):",
                        ctx.pci_devs.len(),
                        if ctx.pci_used_ecam {
                            "MCFG-ECAM"
                        } else {
                            "Port-0xCF8"
                        }
                    );
                    for d in ctx.pci_devs {
                        let name = lookup_device_name(d.vendor_id, d.device_id)
                            .unwrap_or_else(|| class_short_name(d.class, d.subclass, d.prog_if));
                        let _ = writeln!(
                            out,
                            "  {:04X}:{:02X}:{:02X}.{} {:04X}:{:04X} [{:02X}{:02X}:{:02X}] {} {} (BAR0=0x{:X}{})",
                            d.bdf.seg,
                            d.bdf.bus,
                            d.bdf.dev,
                            d.bdf.func,
                            d.vendor_id,
                            d.device_id,
                            d.class,
                            d.subclass,
                            d.prog_if,
                            vendor_short_name(d.vendor_id),
                            name,
                            d.bars[0].base_u64(),
                            if d.bar_sizing_skipped { ", RO" } else { "" }
                        );
                    }
                } else {
                    let _ = writeln!(
                        out,
                        "[PCI -v] {} functions ({}):",
                        ctx.pci_devs.len(),
                        if ctx.pci_used_ecam {
                            "MCFG-ECAM"
                        } else {
                            "Port-0xCF8"
                        }
                    );
                    for d in ctx.pci_devs {
                        let name = lookup_device_name(d.vendor_id, d.device_id)
                            .unwrap_or_else(|| class_short_name(d.class, d.subclass, d.prog_if));
                        let _ = writeln!(
                            out,
                            "  {:02X}:{:02X}.{} {:04X}:{:04X} {} cmd=0x{:04X} pin={} line={} caps=[PM:{} MSI:{} MSIX:{} PCIe:{}]",
                            d.bdf.bus,
                            d.bdf.dev,
                            d.bdf.func,
                            d.vendor_id,
                            d.device_id,
                            name,
                            d.command,
                            d.irq_pin,
                            d.irq_line,
                            d.caps.pm.map_or("no", |_| "yes"),
                            d.caps.msi.map_or("no", |m| if m.is_64bit { "64b" } else { "32b" }),
                            d.caps.msix.map_or("no", |_| "yes"),
                            d.caps.pcie.map_or("no", |_| "yes"),
                        );
                        for (bi, bar) in d.bars.iter().enumerate() {
                            match *bar {
                                PciBar::None => {}
                                PciBar::Io { base, size } => {
                                    let _ = writeln!(
                                        out,
                                        "    BAR{}: I/O 0x{:X} (size={} B)",
                                        bi, base, size
                                    );
                                }
                                PciBar::Mem32 {
                                    base,
                                    size,
                                    prefetchable,
                                } => {
                                    let _ = writeln!(
                                        out,
                                        "    BAR{}: Mem32 0x{:X} (size={} B, pref={})",
                                        bi, base, size, prefetchable
                                    );
                                }
                                PciBar::Mem64 {
                                    base,
                                    size,
                                    prefetchable,
                                } => {
                                    let _ = writeln!(
                                        out,
                                        "    BAR{}: Mem64 0x{:X} (size={} B, pref={})",
                                        bi, base, size, prefetchable
                                    );
                                }
                            }
                        }
                    }
                }
                Ok(out)
            })?;
            write_text_chunk_to_lease(&text, byte_offset, client_pml4, leases)
        }
        OP_HW_PCI_DUMP => {
            let b = ((words[0] >> 16) & 0xFF) as u8;
            let d = ((words[0] >> 8) & 0xFF) as u8;
            let f = (words[0] & 0xFF) as u8;
            let ext = words[1] != 0;
            let byte_offset = words[2] as usize;
            let text = with_active_shell_ctx(|ctx| {
                let mut out = String::new();
                let guard = ctx.pci_bus.lock();
                crate::shell::inspect_cmds::format_pci_config_dump(&*guard, b, d, f, ext, &mut out);
                Ok(out)
            })?;
            write_text_chunk_to_lease(&text, byte_offset, client_pml4, leases)
        }
        OP_HW_USB => {
            let ports_only = words[0] != 0;
            let byte_offset = words[1] as usize;
            let text = with_active_shell_ctx(|ctx| {
                let mut out = String::with_capacity(512);
                if ports_only {
                    for (ci, hc) in ctx.usb_sub.controllers.iter().enumerate() {
                        let c = hc.controller.as_controller();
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
                } else {
                    let _ = writeln!(
                        out,
                        "[USB] {} controller(s), {} enumerated device(s):",
                        ctx.usb_sub.controllers.len(),
                        ctx.usb_sub.total_devices()
                    );
                    for (ci, hc) in ctx.usb_sub.controllers.iter().enumerate() {
                        let irq_str = match hc.irq.mode {
                            crate::arch::pci_irq::PciIrqMode::Msi { vector } => alloc::format!(
                                "MSI 0x{:02X} (hits={})",
                                vector,
                                crate::arch::irq::pci_irq_count(vector)
                            ),
                            crate::arch::pci_irq::PciIrqMode::MsiX { vector } => alloc::format!(
                                "MSIX 0x{:02X} (hits={})",
                                vector,
                                crate::arch::irq::pci_irq_count(vector)
                            ),
                            crate::arch::pci_irq::PciIrqMode::IoApicGsi { gsi, vector, .. } => {
                                alloc::format!(
                                    "GSI {}->0x{:02X} (hits={})",
                                    gsi,
                                    vector,
                                    crate::arch::irq::pci_irq_count(vector)
                                )
                            }
                            crate::arch::pci_irq::PciIrqMode::PolledFallback => {
                                String::from("polled")
                            }
                            crate::arch::pci_irq::PciIrqMode::None => String::from("none"),
                        };
                        let _ = writeln!(
                            out,
                            "  HC{} {} [{:02X}:{:02X}.{}] {:04X}:{:04X} BAR0=0x{:X} ports={} irq={} (handoffs={} fail={})",
                            ci,
                            hc.kind.as_str(),
                            hc.bdf.bus,
                            hc.bdf.dev,
                            hc.bdf.func,
                            hc.vendor_id,
                            hc.device_id,
                            hc.mmio_base,
                            hc.controller.as_controller().port_count(),
                            irq_str,
                            hc.inventory.companion_handoffs,
                            hc.inventory.failed_ports,
                        );
                        for d in hc.inventory.as_slice() {
                            let mut rbuf = [0u8; 24];
                            let rpath = crate::drivers::usb::format_route_path(d.route, &mut rbuf);
                            let kbd_tag = if ctx.usb_sub.is_bound_keyboard(ci, d.address) {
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
                }
                Ok(out)
            })?;
            write_text_chunk_to_lease(&text, byte_offset, client_pml4, leases)
        }
        OP_HW_LSBLK => {
            let byte_offset = words[0] as usize;
            let text = with_active_shell_ctx(|ctx| {
                let mut out = String::new();
                crate::drivers::storage::format_lsblk(ctx.storage, &mut out);
                Ok(out)
            })?;
            write_text_chunk_to_lease(&text, byte_offset, client_pml4, leases)
        }
        OP_HW_GPT => {
            let spec = read_str_lease(client_pml4, leases, 0)?;
            let byte_offset = words[0] as usize;
            let text = with_active_shell_ctx(|ctx| {
                let mut out = String::new();
                crate::drivers::storage::format_gpt(ctx.storage, spec.trim(), &mut out);
                Ok(out)
            })?;
            write_text_to_lease_idx(&text, byte_offset, client_pml4, leases, 1)
        }
        OP_HW_BLK_READ => {
            let spec = read_str_lease(client_pml4, leases, 0)?;
            let lba = words[0];
            let cnt = words[1].clamp(1, 8);
            let byte_offset = words[2] as usize;
            let text = with_active_shell_ctx(|ctx| {
                let mut out = String::new();
                crate::drivers::storage::cmd_read_hex(
                    ctx.storage,
                    ctx.usb_sub,
                    spec.trim(),
                    lba,
                    cnt,
                    ctx.plat,
                    &mut out,
                );
                Ok(out)
            })?;
            write_text_to_lease_idx(&text, byte_offset, client_pml4, leases, 1)
        }
        OP_HW_SMC_BATTERY => {
            let want_smc = words[0] != 0;
            let byte_offset = words[1] as usize;
            let text = with_active_shell_ctx(|ctx| {
                let mut out = String::new();
                if want_smc {
                    crate::shell::inspect_cmds::format_smc_report(ctx.smc_snapshot, &mut out);
                } else {
                    crate::shell::inspect_cmds::format_battery_report(ctx.smc_snapshot, &mut out);
                }
                Ok(out)
            })?;
            write_text_chunk_to_lease(&text, byte_offset, client_pml4, leases)
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn dispatch_hw_ro(
    _op_code: u16,
    _words: [u64; 5],
    _client_pml4: u64,
    _leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    Err(Errno::InvalidHandle)
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
fn dispatch_hw_ctrl(
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    use alloc::string::String;

    use crate::ipc::gateways::with_active_shell_ctx;
    use crate::ipc::services::{PendingShellAction, ACTIVE_EXEC_STATE};

    match op_code {
        OP_HW_USB_RESCAN => {
            ACTIVE_EXEC_STATE.lock().pending_action = PendingShellAction::RescanUsb;
            Ok([0; 5])
        }
        OP_HW_BLK_CTRL => {
            let spec = read_str_lease(client_pml4, leases, 0)?;
            let is_test_write = words[0] != 0;
            let lba = words[1];
            let byte_offset = words[2] as usize;
            let text = with_active_shell_ctx(|ctx| {
                let mut out = String::new();
                if is_test_write {
                    crate::drivers::storage::cmd_test_write(
                        ctx.storage,
                        ctx.usb_sub,
                        spec.trim(),
                        lba,
                        ctx.plat,
                        &mut out,
                    );
                } else {
                    crate::drivers::storage::cmd_unlock_test(ctx.storage, spec.trim(), &mut out);
                }
                Ok(out)
            })?;
            write_text_to_lease_idx(&text, byte_offset, client_pml4, leases, 1)
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn dispatch_hw_ctrl(
    _op_code: u16,
    _words: [u64; 5],
    _client_pml4: u64,
    _leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    Err(Errno::InvalidHandle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proc::handle::RIGHT_CALL;

    #[test]
    fn hw_gateway_isolates_ro_and_ctrl_rights() {
        for ctrl_op in [OP_HW_USB_RESCAN, OP_HW_BLK_CTRL] {
            assert_eq!(
                dispatch(
                    KernelServiceKind::HwGateway,
                    RIGHT_CALL | RIGHT_READ,
                    ctrl_op,
                    [0; 5],
                    0,
                    &[],
                ),
                Err(Errno::InvalidHandle),
                "HwGateway ctrl op 0x{:X} muss ohne RIGHT_WRITE scheitern",
                ctrl_op
            );
        }
        for ro_op in [OP_HW_PCI, OP_HW_USB, OP_HW_LSBLK, OP_HW_SMC_BATTERY] {
            assert_eq!(
                dispatch(
                    KernelServiceKind::HwGateway,
                    RIGHT_CALL | RIGHT_WRITE,
                    ro_op,
                    [0; 5],
                    0,
                    &[],
                ),
                Err(Errno::InvalidHandle)
            );
        }
    }
}
