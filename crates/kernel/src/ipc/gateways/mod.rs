//! Domänenspezifische Ring-0-`KernelService`-Gateways („Pseudo-Inboxes“ in `Phase A`).
//!
//! Alle Ring-3-Utilities (`coreutils`, `fsutils`, `kbdutils`, `hudutils`) sprechen
//! Ring-0-Funktionalitäten ausschließlich über diese capability-geschützten Gateways an.

pub mod cpu;
pub mod hud;
pub mod hw;
pub mod kbd;
pub mod proc;
pub mod sysinfo;
pub mod vfs;

use crate::ipc::lease::write_lease_from_kernel_buf;
use crate::proc::elf_cache::KernelFrameBackend;
use crate::proc::handle::{Errno, KernelServiceKind};
use crate::proc::table::LeaseDesc;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use crate::mm::sync::IrqSpinLock;

/// Scoped-Zeiger auf den aktiven `ShellContext` während eines synchronen Ring-3-Befehlslaufs.
///
/// **Aliasing-Invariante:** Während `run_process_sync` in `enter_ring3_trampoline` nach Ring 3
/// gesprungen ist, existiert auf dem BSP-Kernel-Stack keine aktive `&mut`-Referenz auf `ShellContext`.
/// Bei einem `SYSCALL` leiht sich das Gateway den Zeiger exklusiv unter `ACTIVE_SHELL_HOST` aus;
/// beim `Drop` von [`ActiveShellContextGuard`] (auch nach einem Ring-3-Fault!) wird er sofort
/// wieder auf `0` zurückgesetzt.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static ACTIVE_SHELL_HOST: IrqSpinLock<usize> = IrqSpinLock::new(0);

/// RAII-Guard zum zeitlich strikt begrenzten Bereitstellen von `ShellContext` für Ring-3-Gateways.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub struct ActiveShellContextGuard;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
impl ActiveShellContextGuard {
    /// Bindet `ctx` für die Dauer eines synchronen Ring-3-Utility-Aufrufs.
    ///
    /// # Safety
    /// Der Aufrufer darf `ctx` nicht berühren, solange der Guard lebt (insbesondere während
    /// `run_process_sync`).
    pub unsafe fn enter(ctx: &mut crate::shell::ShellContext<'_>) -> Self {
        let ptr = (ctx as *mut crate::shell::ShellContext<'_>) as usize;
        *ACTIVE_SHELL_HOST.lock() = ptr;
        Self
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
impl Drop for ActiveShellContextGuard {
    fn drop(&mut self) {
        *ACTIVE_SHELL_HOST.lock() = 0;
    }
}

/// Führt eine Closure mit exklusivem Zugriff auf den aktiven `ShellContext` aus.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub(crate) fn with_active_shell_ctx<R>(
    f: impl FnOnce(&mut crate::shell::ShellContext<'_>) -> Result<R, Errno>,
) -> Result<R, Errno> {
    let guard = ACTIVE_SHELL_HOST.lock();
    let ptr = *guard;
    if ptr == 0 {
        return Err(Errno::InvalidHandle);
    }
    // SAFETY: `ActiveShellContextGuard::enter` garantiert Gültigkeit & Exklusivität während
    // des synchronen Ring-3-Aufrufs.
    let ctx = unsafe { &mut *(ptr as *mut crate::shell::ShellContext<'_>) };
    f(ctx)
}

/// Schreibt einen UTF-8-Text-Chunk ab `byte_offset` `SMAP`-sicher in `Lease 0` (`LEASE_WRITE`).
/// Liefert `[written, total_bytes, 0, 0, 0]`.
pub(crate) fn write_text_chunk_to_lease(
    text: &str,
    byte_offset: usize,
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    let lease = leases.first().ok_or(Errno::LeaseBounds)?;
    let bytes = text.as_bytes();
    let total = bytes.len();
    if byte_offset >= total {
        return Ok([0, total as u64, 0, 0, 0]);
    }
    let mut end = total.min(byte_offset.saturating_add(lease.len as usize));
    if (lease.len as usize) >= 4 && end < total {
        while end > byte_offset && !text.is_char_boundary(end) {
            end -= 1;
        }
        if end == byte_offset {
            end = total.min(byte_offset.saturating_add(lease.len as usize));
        }
    }
    let slice = &bytes[byte_offset..end];
    let max_pa = crate::mm::paging::detect_max_phys_bits();
    let backend = KernelFrameBackend;
    let written = write_lease_from_kernel_buf(client_pml4, lease, 0, slice, max_pa, &backend)?;
    Ok([written as u64, total as u64, 0, 0, 0])
}

/// Schreibt beliebige Rohbytes `SMAP`-sicher in `Lease 0` (`LEASE_WRITE`).
pub(crate) fn write_bytes_to_lease(
    bytes: &[u8],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    let lease = leases.first().ok_or(Errno::LeaseBounds)?;
    if (lease.len as usize) < bytes.len() {
        return Err(Errno::LeaseBounds);
    }
    let max_pa = crate::mm::paging::detect_max_phys_bits();
    let backend = KernelFrameBackend;
    let written = write_lease_from_kernel_buf(client_pml4, lease, 0, bytes, max_pa, &backend)?;
    Ok([written as u64, bytes.len() as u64, 0, 0, 0])
}

/// Zentraler Dispatcher für alle erweiterten `Phase-A`-`KernelService`-Gateways.
pub fn dispatch(
    kind: KernelServiceKind,
    rights: u16,
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    match kind {
        KernelServiceKind::HeapStatsReadOnly
        | KernelServiceKind::SysInfoReadOnly
        | KernelServiceKind::SessionControl
        | KernelServiceKind::PowerControl => {
            sysinfo::dispatch(kind, rights, op_code, words, client_pml4, leases)
        }
        KernelServiceKind::VfsGateway
        | KernelServiceKind::VfsChdir
        | KernelServiceKind::VfsAdmin => {
            vfs::dispatch(kind, rights, op_code, words, client_pml4, leases)
        }
        KernelServiceKind::KbdGateway => {
            kbd::dispatch(kind, rights, op_code, words, client_pml4, leases)
        }
        KernelServiceKind::HudGateway => {
            hud::dispatch(kind, rights, op_code, words, client_pml4, leases)
        }
        KernelServiceKind::ProcGateway => {
            proc::dispatch(kind, rights, op_code, words, client_pml4, leases)
        }
        KernelServiceKind::HwGateway => {
            hw::dispatch(kind, rights, op_code, words, client_pml4, leases)
        }
        KernelServiceKind::CpuInspectGateway => {
            cpu::dispatch(kind, rights, op_code, words, client_pml4, leases)
        }
        KernelServiceKind::TtyWriteOnly | KernelServiceKind::DiscoveryRegister => {
            Err(Errno::InvalidArgs)
        }
    }
}
