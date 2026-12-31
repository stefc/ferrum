//! Dünne `x86_64`-`SYSCALL`-Wrapper (`syscall0..syscall6`) & ABI-Konstanten für Ring 3.

/// Syscall-Nummern gemäß `docs/spec/PROCESS_IPC_SPEC.md` §7.4.
pub const SYS_EXIT: u64 = 0;
pub const SYS_YIELD: u64 = 1;
pub const SYS_CALL: u64 = 2;
pub const SYS_RECV: u64 = 3;
pub const SYS_REPLY: u64 = 4;
pub const SYS_PULSE: u64 = 5;
pub const SYS_LEASE_IO: u64 = 6;
pub const SYS_SPAWN: u64 = 7;
pub const SYS_MEM_MAP: u64 = 8;
pub const SYS_ELF_VERIFY: u64 = 9;

/// Konventionelle Capability-Slots für FerrumOS Ring-3-Utilities (No Ambient Authority).
pub use ferrum_common::uabi::{
    CAP_CLOCK_PAGE, CAP_CPU_INSPECT, CAP_DISCOVERY, CAP_HUD, CAP_HW, CAP_KBD, CAP_MEM_RO,
    CAP_POWER, CAP_PROC, CAP_SESSION_CTRL, CAP_STDIO, CAP_SYSINFO, CAP_TTY_OUT, CAP_VFS,
    CAP_VFS_ADMIN, CAP_VFS_CHDIR, OP_DISCOVER_BATCH, OP_EXEC_GET_ARGS, OP_EXEC_READ_STDIN,
    OP_QUERY_HEAP_STATS, OP_TTY_WRITE,
};

/// Lease-Flags (`LEASE_READ` = `&[u8]`, `LEASE_WRITE` = `&mut [u8]`).
pub const LEASE_READ: u32 = 1 << 0;
pub const LEASE_WRITE: u32 = 1 << 1;

/// `sys_mem_map`-Flags (`MEM_MAP_FLAG_UNMAP` / `MEM_MAP_FLAG_WRITE`).
pub const MEM_MAP_FLAG_UNMAP: u64 = 1 << 0;
pub const MEM_MAP_FLAG_WRITE: u64 = 1 << 1;

/// Empfangene IPC-Nachricht oder Pulse-Maske von [`sys_recv`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecvMsg {
    pub status: i64,
    pub is_pulse: bool,
    pub pulse_bits: u64,
    pub reply_cap: u32,
    pub op_code: u16,
    pub lease_count: u8,
    pub flags: u8,
    pub words: [u64; 5],
}

/// Hubris Memory Lease Deskriptor (`16 B`, ABI-identisch zum Kernel).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeaseDesc {
    pub user_vaddr: u64,
    pub len: u32,
    pub flags: u32,
}

/// Vollständige Register-Antwort eines `sys_call` (`RAX` + bis zu `40 B` Payload).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CallReply {
    pub status: i64,
    pub words: [u64; 5],
}

/// Packt `(target_handle, op_code, lease_count, flags)` in das `RDI`-Register für `sys_call`.
#[inline]
pub const fn pack_call_arg(target_handle: u32, op_code: u16, lease_count: u8, flags: u8) -> u64 {
    (target_handle as u64)
        | ((op_code as u64) << 32)
        | ((lease_count as u64) << 48)
        | ((flags as u64) << 56)
}

/// Führt einen `SYSCALL` mit 0 Argumenten aus.
///
/// # Safety
/// Der Aufrufer muss sicherstellen, dass Syscall-Nummer und ABI-Konvention zum Kernel passen.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(always)]
pub unsafe fn syscall0(nr: u64) -> i64 {
    let ret: i64;
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") nr => ret,
            out("rcx") _,
            out("r11") _,
            lateout("xmm0") _,
            lateout("xmm1") _,
            lateout("xmm2") _,
            lateout("xmm3") _,
            lateout("xmm4") _,
            lateout("xmm5") _,
            lateout("xmm6") _,
            lateout("xmm7") _,
            lateout("xmm8") _,
            lateout("xmm9") _,
            lateout("xmm10") _,
            lateout("xmm11") _,
            lateout("xmm12") _,
            lateout("xmm13") _,
            lateout("xmm14") _,
            lateout("xmm15") _,
            options(nostack)
        );
    }
    ret
}

/// Host-Stub für [`syscall0`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn syscall0(_nr: u64) -> i64 {
    -3
}

/// Führt einen `SYSCALL` mit 1 Argument aus.
///
/// # Safety
/// Syscall-Nummer und Argument `a0` müssen dem FerrumOS-Syscall-ABI entsprechen.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(always)]
pub unsafe fn syscall1(nr: u64, a0: u64) -> i64 {
    let ret: i64;
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") nr => ret,
            in("rdi") a0,
            out("rcx") _,
            out("r11") _,
            lateout("xmm0") _,
            lateout("xmm1") _,
            lateout("xmm2") _,
            lateout("xmm3") _,
            lateout("xmm4") _,
            lateout("xmm5") _,
            lateout("xmm6") _,
            lateout("xmm7") _,
            lateout("xmm8") _,
            lateout("xmm9") _,
            lateout("xmm10") _,
            lateout("xmm11") _,
            lateout("xmm12") _,
            lateout("xmm13") _,
            lateout("xmm14") _,
            lateout("xmm15") _,
            options(nostack)
        );
    }
    ret
}

/// Host-Stub für [`syscall1`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn syscall1(_nr: u64, _a0: u64) -> i64 {
    -3
}

/// Führt einen `SYSCALL` mit 2 Argumenten aus.
///
/// # Safety
/// Syscall-Nummer und Argumente `a0..a1` müssen dem FerrumOS-Syscall-ABI entsprechen.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(always)]
pub unsafe fn syscall2(nr: u64, a0: u64, a1: u64) -> i64 {
    let ret: i64;
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") nr => ret,
            in("rdi") a0,
            in("rsi") a1,
            out("rcx") _,
            out("r11") _,
            lateout("xmm0") _,
            lateout("xmm1") _,
            lateout("xmm2") _,
            lateout("xmm3") _,
            lateout("xmm4") _,
            lateout("xmm5") _,
            lateout("xmm6") _,
            lateout("xmm7") _,
            lateout("xmm8") _,
            lateout("xmm9") _,
            lateout("xmm10") _,
            lateout("xmm11") _,
            lateout("xmm12") _,
            lateout("xmm13") _,
            lateout("xmm14") _,
            lateout("xmm15") _,
            options(nostack)
        );
    }
    ret
}

/// Host-Stub für [`syscall2`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn syscall2(_nr: u64, _a0: u64, _a1: u64) -> i64 {
    -3
}

/// Führt einen `SYSCALL` mit 3 Argumenten aus.
///
/// # Safety
/// Syscall-Nummer und Argumente `a0..a2` müssen dem FerrumOS-Syscall-ABI entsprechen.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(always)]
pub unsafe fn syscall3(nr: u64, a0: u64, a1: u64, a2: u64) -> i64 {
    let ret: i64;
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") nr => ret,
            in("rdi") a0,
            in("rsi") a1,
            in("rdx") a2,
            out("rcx") _,
            out("r11") _,
            lateout("xmm0") _,
            lateout("xmm1") _,
            lateout("xmm2") _,
            lateout("xmm3") _,
            lateout("xmm4") _,
            lateout("xmm5") _,
            lateout("xmm6") _,
            lateout("xmm7") _,
            lateout("xmm8") _,
            lateout("xmm9") _,
            lateout("xmm10") _,
            lateout("xmm11") _,
            lateout("xmm12") _,
            lateout("xmm13") _,
            lateout("xmm14") _,
            lateout("xmm15") _,
            options(nostack)
        );
    }
    ret
}

/// Host-Stub für [`syscall3`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn syscall3(_nr: u64, _a0: u64, _a1: u64, _a2: u64) -> i64 {
    -3
}

/// Führt einen `SYSCALL` mit 6 Argumenten aus und liefert Status + `40 B` Register-Antwort.
///
/// # Safety
/// Alle Register-Argumente (inkl. etwaiger Zeiger in `a5`) müssen gültig sein.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(always)]
pub unsafe fn syscall6_reply(
    nr: u64,
    a0: u64,
    mut a1: u64,
    mut a2: u64,
    mut a3: u64,
    mut a4: u64,
    mut a5: u64,
) -> CallReply {
    let status: i64;
    unsafe {
        core::arch::asm!(
            "syscall",
            inlateout("rax") nr => status,
            in("rdi") a0,
            inout("rsi") a1,
            inout("rdx") a2,
            inout("r10") a3,
            inout("r8") a4,
            inout("r9") a5,
            out("rcx") _,
            out("r11") _,
            // Synchrone Ring-3-RPCs (z. B. vfs-server -> storage-drv) können SSE2-Register
            // im Peer-Prozess verändern; expliziter XMM-Clobber schützt Live-Werte in Ring 3.
            lateout("xmm0") _,
            lateout("xmm1") _,
            lateout("xmm2") _,
            lateout("xmm3") _,
            lateout("xmm4") _,
            lateout("xmm5") _,
            lateout("xmm6") _,
            lateout("xmm7") _,
            lateout("xmm8") _,
            lateout("xmm9") _,
            lateout("xmm10") _,
            lateout("xmm11") _,
            lateout("xmm12") _,
            lateout("xmm13") _,
            lateout("xmm14") _,
            lateout("xmm15") _,
            options(nostack)
        );
    }
    CallReply {
        status,
        words: [a1, a2, a3, a4, a5],
    }
}

/// Host-Stub für [`syscall6_reply`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn syscall6_reply(
    _nr: u64,
    _a0: u64,
    _a1: u64,
    _a2: u64,
    _a3: u64,
    _a4: u64,
    _a5: u64,
) -> CallReply {
    CallReply {
        status: -3,
        words: [0; 5],
    }
}

/// Beendet den aktuellen Ring-3-Prozess (`code == 0` -> `Parked`-Pool).
#[inline]
pub fn sys_exit(code: i64) -> ! {
    unsafe {
        let _ = syscall1(SYS_EXIT, code as u64);
    }
    loop {
        core::hint::spin_loop();
    }
}

/// Gibt den Rest der laufenden Zeitscheibe freiwillig ab.
#[inline]
pub fn sys_yield() {
    unsafe {
        let _ = syscall0(SYS_YIELD);
    }
}

/// Synchroner `40-B`-Register-RPC ohne Leases.
#[inline]
pub fn sys_call_reg(target_handle: u32, op_code: u16, words: [u64; 5]) -> CallReply {
    let rdi = pack_call_arg(target_handle, op_code, 0, 0);
    unsafe {
        syscall6_reply(
            SYS_CALL, rdi, words[0], words[1], words[2], words[3], words[4],
        )
    }
}

/// Synchroner RPC mit `1..=4` Memory Leases (`R9 = lease_ptr`).
#[inline]
pub fn sys_call_leases(
    target_handle: u32,
    op_code: u16,
    leases: &[LeaseDesc],
    words: [u64; 4],
) -> CallReply {
    let cnt = leases.len().min(4) as u8;
    let rdi = pack_call_arg(target_handle, op_code, cnt, 0);
    let lease_ptr = leases.as_ptr() as u64;
    unsafe {
        syscall6_reply(
            SYS_CALL, rdi, words[0], words[1], words[2], words[3], lease_ptr,
        )
    }
}

/// Synchroner `40-B`-Register-RPC ohne Leases (Alias für Ring-3-Treiber).
#[inline]
pub fn sys_call_words(target_handle: u32, op_code: u16, words: [u64; 5]) -> CallReply {
    sys_call_reg(target_handle, op_code, words)
}

/// Wartet auf eine eingehende RPC-Nachricht oder einen Pulse aus `pulse_mask` (`SYS_RECV`).
#[inline]
pub fn sys_recv(pulse_mask: u64, flags: u64) -> RecvMsg {
    let mut rdi_out = pulse_mask;
    let rep = {
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        unsafe {
            let status: i64;
            let mut w0 = flags;
            let mut w1: u64 = 0;
            let mut w2: u64 = 0;
            let mut w3: u64 = 0;
            let mut w4: u64 = 0;
            core::arch::asm!(
                "syscall",
                inlateout("rax") SYS_RECV => status,
                inlateout("rdi") rdi_out,
                inlateout("rsi") w0,
                inlateout("rdx") w1,
                inlateout("r10") w2,
                inlateout("r8") w3,
                inlateout("r9") w4,
                out("rcx") _,
                out("r11") _,
                options(nostack)
            );
            CallReply {
                status,
                words: [w0, w1, w2, w3, w4],
            }
        }
        #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
        {
            let _ = (flags, &mut rdi_out);
            CallReply {
                status: -3,
                words: [0; 5],
            }
        }
    };
    if rep.status != 0 {
        return RecvMsg {
            status: rep.status,
            ..RecvMsg::default()
        };
    }
    let op_code = ((rdi_out >> 32) & 0xFFFF) as u16;
    if op_code == 0 && (rdi_out & pulse_mask) != 0 {
        RecvMsg {
            status: 0,
            is_pulse: true,
            pulse_bits: rdi_out,
            ..RecvMsg::default()
        }
    } else {
        RecvMsg {
            status: 0,
            is_pulse: false,
            pulse_bits: 0,
            reply_cap: (rdi_out & 0xFFFF_FFFF) as u32,
            op_code,
            lease_count: ((rdi_out >> 48) & 0xFF) as u8,
            flags: ((rdi_out >> 56) & 0xFF) as u8,
            words: rep.words,
        }
    }
}

/// Sendet eine Antwort über eine Einmal-`ReplyCap` (`SYS_REPLY`).
#[inline]
pub fn sys_reply(reply_cap: u32, status: i64, words: [u64; 5]) -> i64 {
    unsafe {
        syscall6_reply(
            SYS_REPLY,
            reply_cap as u64,
            status as u64,
            words[0],
            words[1],
            words[2],
            words[3],
        )
        .status
    }
}

/// Mappt ein `SharedMem`-, `DeviceMmio`-, `DmaMem`- oder `ReadOnlyKernelPage`-Handle in die Lower Half.
#[inline]
pub fn sys_mem_map(handle: u32, hint_vaddr: u64, flags: u64) -> i64 {
    unsafe { syscall3(SYS_MEM_MAP, handle as u64, hint_vaddr, flags) }
}

/// Sendet ein asynchrones `O(1)`-64-Bit-Pulse-Muster an ein `Endpoint`-Handle (`SYS_PULSE`).
#[inline]
pub fn sys_pulse(endpoint_handle: u32, bits: u64) -> i64 {
    unsafe { syscall2(SYS_PULSE, endpoint_handle as u64, bits) }
}

/// Liest `dst.len()` Bytes aus dem Client-Lease `lease_idx` ab `offset` (`SYS_LEASE_IO`, `LEASE_READ`).
#[inline]
pub fn sys_lease_read(reply_cap: u32, lease_idx: usize, offset: u32, dst: &mut [u8]) -> i64 {
    if dst.is_empty() {
        return 0;
    }
    unsafe {
        syscall6_reply(
            SYS_LEASE_IO,
            reply_cap as u64,
            lease_idx as u64,
            offset as u64,
            dst.as_mut_ptr() as u64,
            dst.len() as u64,
            0, // LEASE_DIR_READ
        )
        .status
    }
}

/// Schreibt `src` in das Client-Lease `lease_idx` ab `offset` (`SYS_LEASE_IO`, `LEASE_WRITE`).
#[inline]
pub fn sys_lease_write(reply_cap: u32, lease_idx: usize, offset: u32, src: &[u8]) -> i64 {
    if src.is_empty() {
        return 0;
    }
    unsafe {
        syscall6_reply(
            SYS_LEASE_IO,
            reply_cap as u64,
            lease_idx as u64,
            offset as u64,
            src.as_ptr() as u64,
            src.len() as u64,
            1, // LEASE_DIR_WRITE
        )
        .status
    }
}

/// Schreibt einen Byte-Slice per `LEASE_READ` an das `TtyWriteOnly`-Gateway.
#[inline]
pub fn tty_write(tty_handle: u32, bytes: &[u8]) -> i64 {
    if bytes.is_empty() {
        return 0;
    }
    let lease = [LeaseDesc {
        user_vaddr: bytes.as_ptr() as u64,
        len: bytes.len().min(4096) as u32,
        flags: LEASE_READ,
    }];
    let rep = sys_call_leases(tty_handle, OP_TTY_WRITE, &lease, [0; 4]);
    rep.status
}

/// Liest einen Piped-`stdin`-Chunk ab `byte_offset` in `buf` (`LEASE_WRITE`) von `CAP_STDIO`.
/// Liefert `Some((gelesene_bytes, gesamt_bytes))` oder `None` bei Fehler.
#[inline]
pub fn read_stdin_chunk(byte_offset: usize, buf: &mut [u8]) -> Option<(usize, usize)> {
    if buf.is_empty() {
        return Some((0, 0));
    }
    let lease = [LeaseDesc {
        user_vaddr: buf.as_mut_ptr() as u64,
        len: buf.len().min(4096) as u32,
        flags: LEASE_WRITE,
    }];
    let rep = sys_call_leases(
        CAP_STDIO,
        OP_EXEC_READ_STDIN,
        &lease,
        [byte_offset as u64, 0, 0, 0],
    );
    if rep.status < 0 {
        return None;
    }
    let got = (rep.words[0] as usize).min(buf.len());
    let total = rep.words[1] as usize;
    Some((got, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_call_arg_matches_kernel_abi() {
        let packed = pack_call_arg(7, 0x1234, 2, 0x05);
        assert_eq!(packed & 0xFFFF_FFFF, 7);
        assert_eq!((packed >> 32) & 0xFFFF, 0x1234);
        assert_eq!((packed >> 48) & 0xFF, 2);
        assert_eq!((packed >> 56) & 0xFF, 0x05);
        assert_eq!(core::mem::size_of::<LeaseDesc>(), 16);
    }
}
