//! Ring-0-Hardware-/Bus-/Storage-/SMC-Gateway („Pseudo-Inbox“, `HwGateway`, Slot `13`)
//! für `hwutils.elf`:
//! - `RIGHT_READ` (`CAP_BIT_HW_RO`): `pci`/`lspci` (`-v`, `--dump`), `usb`/`lsusb` (`--ports`),
//!   `lsblk`/`disks`, `gpt`, `blk read`, `battery`, `smc`
//! - `RIGHT_WRITE` (`CAP_BIT_HW_CTRL`): `usb --rescan`, `blk unlock-test`, `blk test-write`
//!   (strikte `WriteProtectPolicy` für interne Volumes bleibt vollständig im Kernel!)

use ferrum_common::uabi::{
    OP_HW_BLK_CTRL, OP_HW_BLK_READ, OP_HW_GPT, OP_HW_GPT_EDIT, OP_HW_GPT_VERIFY,
    OP_HW_INSTALL_DISK_IO, OP_HW_LSBLK, OP_HW_NVRAM_SET_BOOT, OP_HW_PCI, OP_HW_PCI_DUMP,
    OP_HW_SMC_BATTERY, OP_HW_USB, OP_HW_USB_RESCAN,
};

use crate::proc::handle::{Errno, KernelServiceKind, RIGHT_INSTALL, RIGHT_READ, RIGHT_WRITE};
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
        OP_HW_PCI | OP_HW_PCI_DUMP | OP_HW_USB | OP_HW_LSBLK | OP_HW_GPT | OP_HW_GPT_VERIFY
        | OP_HW_BLK_READ | OP_HW_SMC_BATTERY => {
            if (rights & RIGHT_READ) == 0 {
                return Err(Errno::InvalidHandle);
            }
            dispatch_hw_ro(op_code, words, client_pml4, leases)
        }
        OP_HW_USB_RESCAN | OP_HW_BLK_CTRL | OP_HW_GPT_EDIT => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            dispatch_hw_ctrl(op_code, words, client_pml4, leases)
        }
        OP_HW_INSTALL_DISK_IO | OP_HW_NVRAM_SET_BOOT => {
            if (rights & RIGHT_INSTALL) == 0 {
                return Err(Errno::InvalidHandle);
            }
            dispatch_hw_install(op_code, words, client_pml4, leases)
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
            let text = with_active_shell_ctx(|ctx| Ok(ctx.usb_sub.format_cli_info(ports_only)))?;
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
        OP_HW_GPT_VERIFY => {
            let spec = read_str_lease(client_pml4, leases, 0)?;
            let byte_offset = words[0] as usize;
            let (text, rc) = with_active_shell_ctx(|ctx| {
                let mut out = String::new();
                let rc =
                    crate::drivers::storage::cmd_gpt_verify(ctx.storage, spec.trim(), &mut out);
                Ok((out, rc))
            })?;
            let mut rep = write_text_to_lease_idx(&text, byte_offset, client_pml4, leases, 1)?;
            rep[3] = rc as u64;
            Ok(rep)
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
        OP_HW_GPT_EDIT => {
            let req = read_str_lease(client_pml4, leases, 0)?;
            let byte_offset = words[0] as usize;
            let (text, rc) = with_active_shell_ctx(|ctx| {
                let disk_name = req.split_whitespace().next().unwrap_or("");
                let mut mounted = false;
                if !disk_name.is_empty() {
                    for m in ctx.vfs.list_mounts(false) {
                        let d = m.device_str();
                        if d == disk_name
                            || (d.starts_with(disk_name)
                                && d.as_bytes().get(disk_name.len()) == Some(&b'p'))
                        {
                            mounted = true;
                            break;
                        }
                    }
                }
                let mut out = String::new();
                let rc = crate::drivers::storage::cmd_gpt_edit(
                    ctx.storage,
                    req.trim(),
                    mounted,
                    &mut out,
                );
                Ok((out, rc))
            })?;
            let mut rep = write_text_to_lease_idx(&text, byte_offset, client_pml4, leases, 1)?;
            rep[3] = rc as u64;
            Ok(rep)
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

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
fn dispatch_hw_install(
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    use crate::ipc::gateways::with_active_shell_ctx;
    use crate::ipc::lease::{read_lease_into_kernel_buf, write_lease_from_kernel_buf};
    use crate::proc::elf_cache::KernelFrameBackend;

    match op_code {
        OP_HW_INSTALL_DISK_IO => {
            let disk_name = read_str_lease(client_pml4, leases, 0)?;
            let subop = words[0];
            let start_lba = words[1];
            let max_pa = crate::mm::paging::detect_max_phys_bits();
            let backend = KernelFrameBackend;

            if subop == 2 {
                let is_mounted = with_active_shell_ctx(|ctx| {
                    let dn = disk_name.trim();
                    for m in ctx.vfs.list_mounts(false) {
                        let d = m.device_str();
                        if d == dn
                            || (d.starts_with(dn) && d.as_bytes().get(dn.len()) == Some(&b'p'))
                        {
                            return Ok(true);
                        }
                    }
                    Ok(false)
                })?;
                if is_mounted {
                    return Ok([0, 0, 0, (-16i64) as u64, 0]);
                }
            }

            match subop {
                0 | 3 => match crate::drivers::storage::cmd_install_raw_io(
                    subop,
                    disk_name.trim(),
                    start_lba,
                    &[],
                    None,
                ) {
                    Ok(w) => Ok(w),
                    Err(rc) => Ok([0, 0, 0, rc as u64, 0]),
                },
                1 => {
                    let out_lease = leases.get(1).ok_or(Errno::LeaseBounds)?;
                    let len = (out_lease.len as usize).min(32 * 1024);
                    let mut buf = alloc::vec![0u8; len];
                    match crate::drivers::storage::cmd_install_raw_io(
                        1,
                        disk_name.trim(),
                        start_lba,
                        &[],
                        Some(&mut buf),
                    ) {
                        Ok(w) => {
                            let _ = write_lease_from_kernel_buf(
                                client_pml4,
                                out_lease,
                                0,
                                &buf,
                                max_pa,
                                &backend,
                            )?;
                            Ok(w)
                        }
                        Err(rc) => Ok([0, 0, 0, rc as u64, 0]),
                    }
                }
                2 => {
                    let in_lease = leases.get(1).ok_or(Errno::LeaseBounds)?;
                    let len = (in_lease.len as usize).min(32 * 1024);
                    let mut buf = alloc::vec![0u8; len];
                    let _ = read_lease_into_kernel_buf(
                        client_pml4,
                        in_lease,
                        0,
                        &mut buf,
                        max_pa,
                        &backend,
                    )?;
                    match crate::drivers::storage::cmd_install_raw_io(
                        2,
                        disk_name.trim(),
                        start_lba,
                        &buf,
                        None,
                    ) {
                        Ok(w) => Ok(w),
                        Err(rc) => Ok([0, 0, 0, rc as u64, 0]),
                    }
                }
                _ => Err(Errno::InvalidArgs),
            }
        }
        OP_HW_NVRAM_SET_BOOT => {
            let guid_lease = leases.first().ok_or(Errno::LeaseBounds)?;
            if (guid_lease.len as usize) < 16 {
                return Err(Errno::LeaseBounds);
            }
            let mut guid = [0u8; 16];
            let max_pa = crate::mm::paging::detect_max_phys_bits();
            let backend = KernelFrameBackend;
            let _ = read_lease_into_kernel_buf(
                client_pml4,
                guid_lease,
                0,
                &mut guid,
                max_pa,
                &backend,
            )?;

            let (set_var_addr, hw_dp) = with_active_shell_ctx(|ctx| {
                let (transport, bdf, port_or_nsid) =
                    ferrum_hal::nvram::boot_device::unpack_boot_hw_loc(words[3]);
                let bus = (bdf >> 8) as u8;
                let dev = ((bdf >> 3) & 0x1F) as u8;
                let func = (bdf & 0x07) as u8;

                // Bei Geräten hinter einer PCIe-Root-Port-Bridge (bus > 0, z. B. A1502-NVMe)
                // die übergeordnete Bus-0-PCI-to-PCI-Bridge (06:04) ermitteln.
                let mut pci_chain = [(dev, func), (0u8, 0u8)];
                let mut pci_len = 1u8;
                if (transport == 1 || transport == 2) && bus > 0 {
                    use ferrum_common::PciConfigBus;
                    let guard = ctx.pci_bus.lock();
                    for d in ctx.pci_devs {
                        if d.bdf.bus == 0 && d.class == 0x06 && d.subclass == 0x04 {
                            let bus_reg = guard.read_u32(0, d.bdf.dev, d.bdf.func, 0x18);
                            let sec_bus = ((bus_reg >> 8) & 0xFF) as u8;
                            let sub_bus = ((bus_reg >> 16) & 0xFF) as u8;
                            if bus >= sec_bus && bus <= sub_bus && sec_bus != 0 {
                                pci_chain = [(d.bdf.dev, d.bdf.func), (dev, func)];
                                pci_len = 2;
                                break;
                            }
                        }
                    }
                }
                let hw_dp = match transport {
                    1 => ferrum_hal::nvram::boot_device::BootHwDevicePath::SataAhci {
                        pci_chain,
                        pci_len,
                        sata_port: port_or_nsid as u16,
                    },
                    2 => ferrum_hal::nvram::boot_device::BootHwDevicePath::NvmePcie {
                        pci_chain,
                        pci_len,
                        nsid: port_or_nsid.max(1),
                    },
                    _ => ferrum_hal::nvram::boot_device::BootHwDevicePath::None,
                };
                Ok((
                    (
                        ctx.boot_info.get_variable_addr,
                        ctx.boot_info.set_variable_addr,
                    ),
                    hw_dp,
                ))
            })?;
            if set_var_addr.1 == 0 {
                return Ok([0, 0, 0, 1, 0]);
            }

            let mut dp = [0u8; 224];
            let Some(dp_len) = ferrum_hal::nvram::boot_device::encode_efi_boot_device_data_full(
                hw_dp,
                words[0] as u32,
                words[1],
                words[2],
                &guid,
                ferrum_hal::nvram::boot_device::DEFAULT_EFI_BOOT_PATH,
                &mut dp,
            ) else {
                return Err(Errno::InvalidArgs);
            };
            let mut lo = [0u8; 320];
            let lo_len = ferrum_hal::nvram::boot_device::encode_efi_load_option(
                "FerrumOS",
                &dp[..dp_len],
                &mut lo,
            )
            .unwrap_or(0);

            let mut nv =
                ferrum_hal::nvram::EfiRuntimeNvramBackend::new(set_var_addr.0, set_var_addr.1);
            let _guard = crate::mm::EfiRuntimeCallGuard::enter();
            let apple_ok = nv
                .set_var_with_guid(
                    ferrum_hal::nvram::boot_device::VAR_APPLE_BOOT_DEVICE_DATA_UTF16.as_ptr(),
                    &ferrum_hal::nvram::boot_device::APPLE_BOOT_VARIABLE_GUID,
                    ferrum_hal::nvram::EFI_VAR_NV_BS_RT,
                    &dp[..dp_len],
                )
                .is_ok();
            // Veraltetes macOS-`efi-boot-device`-XML entfernen (Best-Effort, 0 B = löschen),
            // damit Apple EFI nicht am alten XML-Eintrag hängen bleibt.
            let _ = nv.set_var_with_guid(
                ferrum_hal::nvram::boot_device::VAR_APPLE_BOOT_DEVICE_UTF16.as_ptr(),
                &ferrum_hal::nvram::boot_device::APPLE_BOOT_VARIABLE_GUID,
                ferrum_hal::nvram::EFI_VAR_NV_BS_RT,
                &[],
            );
            let mut boot_order_ok = false;
            let mut boot_next_ok = false;
            if lo_len > 0 {
                let boot_num = ferrum_hal::nvram::boot_device::APPLE_DEFAULT_BOOT_NUM;
                let boot_var = ferrum_hal::nvram::boot_device::format_boot_var_utf16(boot_num);
                if nv
                    .set_var_with_guid(
                        boot_var.as_ptr(),
                        &ferrum_hal::nvram::boot_device::EFI_GLOBAL_VARIABLE_GUID,
                        ferrum_hal::nvram::EFI_VAR_NV_BS_RT,
                        &lo[..lo_len],
                    )
                    .is_ok()
                {
                    boot_order_ok = nv
                        .set_var_with_guid(
                            ferrum_hal::nvram::boot_device::VAR_BOOT_ORDER_UTF16.as_ptr(),
                            &ferrum_hal::nvram::boot_device::EFI_GLOBAL_VARIABLE_GUID,
                            ferrum_hal::nvram::EFI_VAR_NV_BS_RT,
                            &boot_num.to_le_bytes(),
                        )
                        .is_ok();
                    boot_next_ok = nv
                        .set_var_with_guid(
                            ferrum_hal::nvram::boot_device::VAR_BOOT_NEXT_UTF16.as_ptr(),
                            &ferrum_hal::nvram::boot_device::EFI_GLOBAL_VARIABLE_GUID,
                            ferrum_hal::nvram::EFI_VAR_NV_BS_RT,
                            &boot_num.to_le_bytes(),
                        )
                        .is_ok();
                }
            }
            Ok([
                u64::from(apple_ok),
                u64::from(boot_order_ok),
                u64::from(boot_next_ok),
                0,
                0,
            ])
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn dispatch_hw_install(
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
        for ctrl_op in [OP_HW_USB_RESCAN, OP_HW_BLK_CTRL, OP_HW_GPT_EDIT] {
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
        for inst_op in [OP_HW_INSTALL_DISK_IO, OP_HW_NVRAM_SET_BOOT] {
            assert_eq!(
                dispatch(
                    KernelServiceKind::HwGateway,
                    RIGHT_CALL | RIGHT_READ | RIGHT_WRITE,
                    inst_op,
                    [0; 5],
                    0,
                    &[],
                ),
                Err(Errno::InvalidHandle),
                "HwGateway install op 0x{:X} muss ohne RIGHT_INSTALL scheitern",
                inst_op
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
