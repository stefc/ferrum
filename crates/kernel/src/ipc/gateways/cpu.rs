//! Ring-0-CPU-/MMU-/Binary-Inspektor-Gateway („Pseudo-Inbox“, `CpuInspectGateway`, Slot `14`)
//! für `cpuutils.elf` (`msr`, `ptwalk`, `elfinfo`) sowie `shellutils.elf` (`xxd --phys`):
//! Strikt **Read-Only** (`RIGHT_READ`, `CAP_BIT_CPU_RO`). `cpuid` läuft vollständig nativ in Ring 3!

use ferrum_common::uabi::{OP_CPU_ELFINFO, OP_CPU_MSR, OP_CPU_PTWALK, OP_CPU_XXD_PHYS};

use crate::proc::handle::{Errno, KernelServiceKind, RIGHT_READ};
use crate::proc::table::LeaseDesc;

/// Bedient `CpuInspectGateway` (`Slot 14`, strikt `RIGHT_READ`).
#[inline(never)]
pub fn dispatch(
    kind: KernelServiceKind,
    rights: u16,
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    if kind != KernelServiceKind::CpuInspectGateway {
        return Err(Errno::InvalidArgs);
    }
    if (rights & RIGHT_READ) == 0 {
        return Err(Errno::InvalidHandle);
    }
    match op_code {
        OP_CPU_MSR | OP_CPU_PTWALK | OP_CPU_ELFINFO | OP_CPU_XXD_PHYS => {
            dispatch_cpu_ro(op_code, words, client_pml4, leases)
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn read_arg_lease(
    client_pml4: u64,
    leases: &[LeaseDesc],
    idx: usize,
) -> Result<alloc::string::String, Errno> {
    use crate::ipc::lease::read_lease_into_kernel_buf;
    use crate::proc::elf_cache::KernelFrameBackend;

    let lease = leases.get(idx).ok_or(Errno::LeaseBounds)?;
    let len = (lease.len as usize).min(256);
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
fn dispatch_cpu_ro(
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    use alloc::string::String;
    use core::fmt::Write;

    use crate::ipc::gateways::{with_active_shell_ctx, write_text_chunk_to_lease};

    match op_code {
        OP_CPU_MSR => {
            let arg = read_arg_lease(client_pml4, leases, 0)?;
            let byte_offset = words[0] as usize;
            let mut out = String::new();
            crate::shell::inspect_cmds::cmd_msr(arg.trim(), &mut out);
            write_text_to_lease_idx(&out, byte_offset, client_pml4, leases, 1)
        }
        OP_CPU_PTWALK => {
            let arg = read_arg_lease(client_pml4, leases, 0)?;
            let byte_offset = words[0] as usize;
            let mut out = String::new();
            crate::shell::inspect_cmds::cmd_ptwalk(arg.trim(), &mut out);
            write_text_to_lease_idx(&out, byte_offset, client_pml4, leases, 1)
        }
        OP_CPU_XXD_PHYS => {
            let addr = words[0];
            let len = (words[1] as usize).clamp(1, 512);
            let byte_offset = words[2] as usize;
            let mut out = String::new();
            crate::shell::inspect_cmds::cmd_xxd_phys(addr, len, &mut out);
            write_text_chunk_to_lease(&out, byte_offset, client_pml4, leases)
        }
        OP_CPU_ELFINFO => {
            let raw_path = read_arg_lease(client_pml4, leases, 0)?;
            let byte_offset = words[0] as usize;
            let text = with_active_shell_ctx(|ctx| {
                let mut out = String::new();
                let target = ctx.vfs.resolve(raw_path.trim());
                let meta = match ctx
                    .vfs
                    .stat_path(&target, ctx.storage, ctx.usb_sub, ctx.plat)
                {
                    Ok(m) => m,
                    Err(e) => {
                        let _ = writeln!(out, "[ELF] {}: {}", target, e.as_str());
                        return Ok(out);
                    }
                };
                if meta.size > 4 * 1024 * 1024 {
                    out.push_str("[ELF] file exceeds 4 MiB inspector cap\n");
                    return Ok(out);
                }
                let mut buf = alloc::vec![0u8; meta.size as usize];
                let mut off = 0u64;
                while off < meta.size {
                    let want = (meta.size - off).min(4096) as usize;
                    match ctx.vfs.read_file_range(
                        &target,
                        off,
                        &mut buf[off as usize..off as usize + want],
                        ctx.storage,
                        ctx.usb_sub,
                        ctx.plat,
                    ) {
                        Ok(0) => break,
                        Ok(n) => off += n as u64,
                        Err(e) => {
                            let _ = writeln!(out, "[ELF] read {}: {}", target, e.as_str());
                            return Ok(out);
                        }
                    }
                }
                buf.truncate(off as usize);
                crate::shell::inspect_cmds::format_elfinfo(
                    &target,
                    &buf,
                    &ferrum_common::EMBEDDED_USER_ELF_SIGNING_PUBKEY,
                    ctx.tsc_hz,
                    &mut out,
                );
                Ok(out)
            })?;
            write_text_to_lease_idx(&text, byte_offset, client_pml4, leases, 1)
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn dispatch_cpu_ro(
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
    use crate::proc::handle::{RIGHT_CALL, RIGHT_WRITE};

    #[test]
    fn cpu_inspect_gateway_requires_read_right() {
        for op in [OP_CPU_MSR, OP_CPU_PTWALK, OP_CPU_ELFINFO, OP_CPU_XXD_PHYS] {
            assert_eq!(
                dispatch(
                    KernelServiceKind::CpuInspectGateway,
                    RIGHT_CALL | RIGHT_WRITE,
                    op,
                    [0; 5],
                    0,
                    &[],
                ),
                Err(Errno::InvalidHandle)
            );
        }
    }
}
