//! Symmetrisches All-AP-Bring-up (`BSP + AP1..AP_{MAX_CPUS-1}`, `[PERF-03]`, `[PERF-06]`).
//!
//! - Kompaktes `16 -> 32 -> 64-Bit`-Trampolin (`0` AVX/VEX/SSE4.1-Instruktionen — sicher auf
//!   `A1181` Core 2 Duo!).
//! - Nutzt die generationssichere `CPUID.0BH`-/`01H`-/`04H`-Topologie ([`crate::arch::topology`])
//!   statt starrer APIC-ID-XOR-Masken (`2C/2T` auf `A1181` vs. `2C/4T` auf `A1278`..`A1708`).
//! - Überlappt die laut Intel-MP-Spec geforderte `10-ms`-`INIT`-Wartezeit von `AP1` direkt mit dem
//!   `10-ms`-HPET-Kalibrierfenster in [`crate::arch::timer::init_and_start`].
//! - Jeder AP erhält einen eigenen guard-geschützten `16-KiB`-Stack, `32-KiB`-`IST1`-`#DF`-Stack,
//!   eigene `GDT`/`TSS`, gemeinsame `IDT`, `IA32_PAT = 0x0007_0501_0007_0406`, `CR0.WP`,
//!   `EFER.NXE`, `SSE2` und CPUID-geprüftes `CR4.OSXSAVE` + `XCR0 |= 0x7` in reinem Integer-ASM
//!   **vor** dem ersten Rust-Prolog!
//! - `AP1` übernimmt zunächst das parallele `GLYPH_ATLAS`-Prebake und reiht sich danach ebenso
//!   wie `AP2..AP_{N-1}` als vollwertiger Scheduler-Thread in den `ARAT`-geprüften Idle-Loop ein.

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use core::sync::atomic::AtomicU64;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::arch::acpi::AcpiInfo;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const AP_TRAMPOLINE_FALLBACK_PHYS: u64 = 0x8000;
const AP_STACK_SIZE: usize = 16 * 1024;
/// Anzahl allozierter 4-KiB-Seiten für den AP-Kernel-Stack (`1` Guard-Page + `4` Stack-Seiten, Buddy Order 3 = `8`).
pub const AP_KSTACK_ALLOC_PAGES: usize = 8;
/// Anzahl allozierter 4-KiB-Seiten für den AP-`IST1`-Stack (`1` Guard-Page + `8` Stack-Seiten = `9`, Buddy Order 4 = `16`).
pub const AP_IST1_ALLOC_PAGES: usize = 16;
/// Nutzbare `IST1`-Stack-Größe (`32 KiB`).
pub const AP_IST1_STACK_SIZE: usize = 32 * 1024;

/// Ergebnis einer erfolgreichen, guard-geschützten AP-Stack-Allokation (Kernel- + `IST1`-Stack).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApStackAllocation {
    pub kstack_block_phys: u64,
    pub kstack_guard_phys: u64,
    pub kstack_bottom: u64,
    pub kstack_top: u64,
    pub ist1_block_phys: u64,
    pub ist1_guard_phys: u64,
    pub ist1_bottom: u64,
    pub ist1_top: u64,
}

/// Alloziert Kernel-Stack (`16 KiB` + `4-KiB`-Guard) und `IST1`-Stack (`32 KiB` + `4-KiB`-Guard)
/// mit vollständigem Rollback bei Teilfehlern (`[TD-33]`, host-testbar).
pub fn alloc_ap_stacks_with<FAlloc, FFree, FUnmap, FPhysToVirt>(
    mut alloc_pages_fn: FAlloc,
    mut free_pages_fn: FFree,
    mut unmap_guard_fn: FUnmap,
    phys_to_virt_fn: FPhysToVirt,
) -> Option<ApStackAllocation>
where
    FAlloc: FnMut(usize) -> Option<u64>,
    FFree: FnMut(u64, usize),
    FUnmap: FnMut(u64) -> bool,
    FPhysToVirt: Fn(u64) -> u64,
{
    let kstack_block_phys = alloc_pages_fn(AP_KSTACK_ALLOC_PAGES)?;
    let kstack_guard_phys = kstack_block_phys;
    if !unmap_guard_fn(kstack_guard_phys) {
        free_pages_fn(kstack_block_phys, AP_KSTACK_ALLOC_PAGES);
        return None;
    }

    let Some(ist1_block_phys) = alloc_pages_fn(AP_IST1_ALLOC_PAGES) else {
        // Vollständiges Rollback: alle verbleibenden gemappten Seiten des Kernel-Stacks freigeben.
        free_pages_fn(kstack_block_phys + 4096, AP_KSTACK_ALLOC_PAGES - 1);
        return None;
    };
    let ist1_guard_phys = ist1_block_phys;
    if !unmap_guard_fn(ist1_guard_phys) {
        free_pages_fn(ist1_block_phys, AP_IST1_ALLOC_PAGES);
        free_pages_fn(kstack_block_phys + 4096, AP_KSTACK_ALLOC_PAGES - 1);
        return None;
    }

    let kstack_bottom = phys_to_virt_fn(kstack_block_phys + 4096);
    let kstack_top = kstack_bottom + AP_STACK_SIZE as u64;
    let ist1_bottom = phys_to_virt_fn(ist1_block_phys + 4096);
    let ist1_top = ist1_bottom + AP_IST1_STACK_SIZE as u64;

    Some(ApStackAllocation {
        kstack_block_phys,
        kstack_guard_phys,
        kstack_bottom,
        kstack_top,
        ist1_block_phys,
        ist1_guard_phys,
        ist1_bottom,
        ist1_top,
    })
}

/// Berechnet die APIC-IDs aller APs (`1..count`), denen in `begin_ap1_init` parallel ein `INIT`-IPI
/// gesendet wird, damit alle APs das `10-ms`-HPET-Fenster gemeinsam überlappen (`[TD-33]`).
pub fn collect_parallel_init_targets(
    topo: &crate::arch::topology::TopologyInfo,
) -> ([u32; crate::arch::topology::MAX_LOGICAL_CPUS], usize) {
    let mut out = [0u32; crate::arch::topology::MAX_LOGICAL_CPUS];
    let mut n = 0usize;
    let count = topo
        .logical_count
        .min(crate::arch::topology::MAX_LOGICAL_CPUS);
    for cpu_idx in 1..count {
        if let Some(apic_id) = topo.apic_id_of(cpu_idx) {
            out[n] = apic_id;
            n += 1;
        }
    }
    (out, n)
}
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const IA32_PAT_MSR: u32 = 0x277;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const IA32_PAT_FERRUM_WC: u64 = 0x0007_0501_0007_0406;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const IA32_EFER_MSR: u32 = 0xC000_0080;

static AP1_ONLINE: AtomicBool = AtomicBool::new(false);
static ONLINE_CPUS_MASK: AtomicU32 = AtomicU32::new(1);
static ONLINE_CPU_COUNT: AtomicU32 = AtomicU32::new(1);

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static CURRENT_BOOT_CPU_IDX: AtomicU64 = AtomicU64::new(0);
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static CURRENT_BOOT_IST1_TOP: AtomicU64 = AtomicU64::new(0);
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static CURRENT_BOOT_STACK_BOTTOM: AtomicU64 = AtomicU64::new(0);
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static CURRENT_BOOT_STACK_TOP: AtomicU64 = AtomicU64::new(0);
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static CURRENT_BOOT_AP_DONE: AtomicBool = AtomicBool::new(false);

/// Meldet `true`, sobald `AP1` erfolgreich gebootet wurde.
#[cfg_attr(not(test), allow(dead_code))]
#[inline]
pub fn is_ap1_online() -> bool {
    AP1_ONLINE.load(Ordering::Acquire)
}

/// Bitmaske aller online befindlichen logischen CPU-Threads (Bit `0` = `BSP`).
#[inline]
#[cfg_attr(not(test), allow(dead_code))]
pub fn online_cpus_mask() -> u32 {
    ONLINE_CPUS_MASK.load(Ordering::Acquire)
}

/// Anzahl aller online befindlichen logischen CPU-Threads (`>= 1`).
#[inline]
#[cfg_attr(not(test), allow(dead_code))]
pub fn online_cpu_count() -> u32 {
    ONLINE_CPU_COUNT.load(Ordering::Acquire)
}

/// Prüft, ob eine `CR3`-Basisadresse ohne Abschneiden im 32-Bit-Protected-Mode-Trampolin
/// (`mov cr3, eax`) geladen werden kann (`!= 0`, 4-KiB-aligned, `< 4 GiB`).
#[inline]
pub const fn is_trampoline_cr3_valid(cr3: u64) -> bool {
    let base = cr3 & !0xFFF;
    base != 0 && base < 0x1_0000_0000
}

// Reines Baseline-x86-Trampolin (`16 -> 32 -> 64-Bit`) ohne jegliche SIMD-/AVX-/SSE4.1-Opcodes.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
core::arch::global_asm!(
    ".section .text.ap_trampoline, \"ax\"",
    ".global ap_tramp_start",
    ".global ap_tramp_pm32_patch",
    ".global ap_tramp_pm32",
    ".global ap_tramp_ebx_patch",
    ".global ap_tramp_lm64_patch",
    ".global ap_tramp_lm64",
    ".global ap_tramp_end",
    ".code16",
    "ap_tramp_start:",
    "cli",
    "cld",
    "mov ax, cs",
    "mov ds, ax",
    "mov es, ax",
    "mov ss, ax",
    "mov sp, 0x0FF0",
    "lgdt [0x0220]",
    "mov eax, cr0",
    "or eax, 1",
    "mov cr0, eax",
    ".byte 0x66, 0xEA",
    "ap_tramp_pm32_patch:",
    ".long 0",
    ".word 0x0008",
    ".code32",
    "ap_tramp_pm32:",
    "mov ax, 0x10",
    "mov ds, ax",
    "mov es, ax",
    "mov ss, ax",
    "mov fs, ax",
    "mov gs, ax",
    ".byte 0xBB",
    "ap_tramp_ebx_patch:",
    ".long 0",
    "mov eax, cr4",
    "or eax, 0x20",
    "mov cr4, eax",
    "mov eax, [ebx + 0x180]",
    "mov cr3, eax",
    "mov ecx, 0xC0000080",
    "rdmsr",
    "or eax, 0x0900",
    "wrmsr",
    "mov eax, cr0",
    "or eax, 0x80010000",
    "mov cr0, eax",
    "lgdt [ebx + 0x260]",
    ".byte 0xEA",
    "ap_tramp_lm64_patch:",
    ".long 0",
    ".word 0x0008",
    ".code64",
    "ap_tramp_lm64:",
    "mov ax, 0x10",
    "mov ds, ax",
    "mov es, ax",
    "mov ss, ax",
    "xor eax, eax",
    "mov fs, ax",
    "mov gs, ax",
    "mov ebx, ebx",
    "mov rsp, [rbx + 0x188]",
    "and rsp, -16",
    "mov rax, [rbx + 0x190]",
    "jmp rax",
    "ap_tramp_end:",
    ".code64",
);

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
core::arch::global_asm!(
    ".section .text.ap1_entry, \"ax\"",
    ".global ap1_asm_entry",
    ".code64",
    "ap1_asm_entry:",
    "cli",
    "mov rax, cr0",
    "or rax, 0x10002",
    "and rax, -5",
    "mov cr0, rax",
    "mov r8, cr4",
    "or r8, 0x600",
    "mov eax, 1",
    "xor ecx, ecx",
    "cpuid",
    "and ecx, 0x14000000",
    "cmp ecx, 0x14000000",
    "jne 2f",
    "or r8, 0x40000",
    "mov cr4, r8",
    "xor ecx, ecx",
    "xgetbv",
    "or eax, 7",
    "xsetbv",
    "jmp 3f",
    "2:",
    "mov cr4, r8",
    "3:",
    "xor ebp, ebp",
    "call {rust_entry}",
    "4:",
    "cli",
    "hlt",
    "jmp 4b",
    rust_entry = sym ap_rust_entry,
);

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
extern "C" {
    static ap_tramp_start: u8;
    static ap_tramp_pm32_patch: u8;
    static ap_tramp_pm32: u8;
    static ap_tramp_ebx_patch: u8;
    static ap_tramp_lm64_patch: u8;
    static ap_tramp_lm64: u8;
    static ap_tramp_end: u8;
    static ap1_asm_entry: u8;
}

/// Gemeinsamer Rust-Einstiegspunkt für alle Sekundärkerne (`AP1..AP_{MAX_CPUS-1}`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
extern "sysv64" fn ap_rust_entry() -> ! {
    let cpu_idx = CURRENT_BOOT_CPU_IDX.load(Ordering::Acquire) as usize;
    let ist1_top = CURRENT_BOOT_IST1_TOP.load(Ordering::Acquire);
    let sb = CURRENT_BOOT_STACK_BOTTOM.load(Ordering::Acquire);
    let st = CURRENT_BOOT_STACK_TOP.load(Ordering::Acquire);

    unsafe {
        crate::arch::gdt::init_ap(cpu_idx, ist1_top);
        crate::arch::idt::load_existing();

        // IA32_PAT ist ein per-logical-processor MSR (zwingend für PA4=WC auf jedem HT-Thread!).
        let pat_lo = IA32_PAT_FERRUM_WC as u32;
        let pat_hi = (IA32_PAT_FERRUM_WC >> 32) as u32;
        core::arch::asm!(
            "wrmsr",
            in("ecx") IA32_PAT_MSR,
            in("eax") pat_lo,
            in("edx") pat_hi,
            options(nomem, nostack, preserves_flags)
        );

        let efer_lo: u32;
        let efer_hi: u32;
        core::arch::asm!(
            "rdmsr",
            in("ecx") IA32_EFER_MSR,
            out("eax") efer_lo,
            out("edx") efer_hi,
            options(nomem, nostack, preserves_flags)
        );
        core::arch::asm!(
            "wrmsr",
            in("ecx") IA32_EFER_MSR,
            in("eax") (efer_lo | (1 << 11)),
            in("edx") efer_hi,
            options(nomem, nostack, preserves_flags)
        );

        // Nach Verlassen des `0x8000`-Trampolins dauerhaft auf `KERNEL_MASTER_PML4` wechseln.
        let master_cr3 = crate::mm::kernel_master_pml4_phys();
        if master_cr3 != 0 {
            core::arch::asm!(
                "mov cr3, {0}",
                in(reg) master_cr3,
                options(nostack, preserves_flags)
            );
        }
        crate::arch::cpu_caps::init_ap1();
        crate::arch::syscall::init_ap(cpu_idx);
        crate::arch::apic::enable_ap_lapic();

        // Pro-CPU Idle-Kernel-Stack für `restore_kernel_address_space()` registrieren (`[TD-30]`)
        // und Stack-Sentinels für **alle** Online-APs (`AP1..AP_{MAX_CPUS-1}`) initialisieren (`[TD-33]`).
        if sb != 0 && st > sb {
            crate::proc::sched_proc::set_cpu_idle_kernel_rsp(cpu_idx, st & !0xFu64);
            crate::mm::stack_probe::register_ap_stack_bounds(cpu_idx, sb, st);
            let rsp: usize;
            core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags));
            if rsp > (sb as usize).saturating_add(128) && rsp <= st as usize {
                crate::mm::stack_probe::fill_sentinel_range(sb as usize, rsp - 128);
            }
        }
    }

    ONLINE_CPUS_MASK.fetch_or(1u32 << cpu_idx, Ordering::AcqRel);
    ONLINE_CPU_COUNT.fetch_add(1, Ordering::AcqRel);
    crate::proc::sched::mark_cpu_online(cpu_idx);
    CURRENT_BOOT_AP_DONE.store(true, Ordering::Release);

    if cpu_idx == 1 {
        AP1_ONLINE.store(true, Ordering::Release);
        crate::media_worker::MEDIA_CHANNEL.mark_ap1_online();
        crate::media_worker::ap1_main_loop()
    } else {
        crate::proc::sched::context::ap_scheduler_idle_loop(cpu_idx)
    }
}

/// Alloziert Guard-geschützten `16-KiB`-Kernel-Stack sowie Guard-geschützten `32-KiB`-`IST1`-Stack
/// für einen AP inkl. vollständigem Rollback bei Teilfehlern (`[TD-33]`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn alloc_ap_stacks() -> Option<(u64, u64, u64)> {
    let alloc = alloc_ap_stacks_with(
        crate::mm::alloc_pages,
        crate::mm::free_pages,
        crate::mm::unmap_4k_guard,
        |p| crate::mm::phys_to_virt(p) as u64,
    )?;
    Some((alloc.kstack_bottom, alloc.kstack_top, alloc.ist1_top))
}

/// Schreibt die Trampolin-Seite `< 1 MiB` (Code + gepatchte Sprungziele + GDT32/64).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
unsafe fn write_trampoline_page(cr3: u64, stack_top: u64) -> bool {
    let tramp_phys = AP_TRAMPOLINE_FALLBACK_PHYS;
    let tramp_virt = crate::mm::phys_to_virt(tramp_phys);
    let start_ptr = core::ptr::addr_of!(ap_tramp_start);
    let end_ptr = core::ptr::addr_of!(ap_tramp_end);
    let len = (end_ptr as usize).saturating_sub(start_ptr as usize);
    if len == 0 || len > 0x180 {
        return false;
    }
    unsafe {
        core::ptr::write_bytes(tramp_virt as *mut u8, 0, 4096);
        core::ptr::copy_nonoverlapping(start_ptr, tramp_virt as *mut u8, len);

        let pm32_off = (core::ptr::addr_of!(ap_tramp_pm32) as usize) - (start_ptr as usize);
        let lm64_off = (core::ptr::addr_of!(ap_tramp_lm64) as usize) - (start_ptr as usize);
        let pm32_patch_off =
            (core::ptr::addr_of!(ap_tramp_pm32_patch) as usize) - (start_ptr as usize);
        let ebx_patch_off =
            (core::ptr::addr_of!(ap_tramp_ebx_patch) as usize) - (start_ptr as usize);
        let lm64_patch_off =
            (core::ptr::addr_of!(ap_tramp_lm64_patch) as usize) - (start_ptr as usize);

        core::ptr::write_unaligned(
            (tramp_virt + pm32_patch_off) as *mut u32,
            (tramp_phys as u32) + (pm32_off as u32),
        );
        core::ptr::write_unaligned((tramp_virt + ebx_patch_off) as *mut u32, tramp_phys as u32);
        core::ptr::write_unaligned(
            (tramp_virt + lm64_patch_off) as *mut u32,
            (tramp_phys as u32) + (lm64_off as u32),
        );

        core::ptr::write_unaligned((tramp_virt + 0x180) as *mut u64, cr3);
        core::ptr::write_unaligned((tramp_virt + 0x188) as *mut u64, stack_top);
        core::ptr::write_unaligned(
            (tramp_virt + 0x190) as *mut u64,
            core::ptr::addr_of!(ap1_asm_entry) as u64,
        );

        let gdt32: [u64; 3] = [0, 0x00CF_9B00_0000_FFFF, 0x00CF_9300_0000_FFFF];
        core::ptr::copy_nonoverlapping(
            gdt32.as_ptr() as *const u8,
            (tramp_virt + 0x200) as *mut u8,
            24,
        );
        core::ptr::write_unaligned((tramp_virt + 0x220) as *mut u16, 23);
        core::ptr::write_unaligned(
            (tramp_virt + 0x222) as *mut u32,
            (tramp_phys as u32) + 0x200,
        );

        let gdt64: [u64; 3] = [0, 0x00AF_9B00_0000_FFFF, 0x00CF_9300_0000_FFFF];
        core::ptr::copy_nonoverlapping(
            gdt64.as_ptr() as *const u8,
            (tramp_virt + 0x240) as *mut u8,
            24,
        );
        core::ptr::write_unaligned((tramp_virt + 0x260) as *mut u16, 23);
        core::ptr::write_unaligned((tramp_virt + 0x262) as *mut u64, tramp_phys + 0x240);
    }
    true
}

/// Wartet via `SIPI`, `200 µs`, `SIPI` auf `CURRENT_BOOT_AP_DONE`.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
unsafe fn send_sipi_and_wait(apic_id: u32, tsc_hz: u64) -> bool {
    let vec = (AP_TRAMPOLINE_FALLBACK_PHYS >> 12) as u8;
    let stall_ticks_200us = (tsc_hz / 5_000).max(50_000);
    let wait_limit_ticks = (tsc_hz / 40).max(10_000_000);

    unsafe { crate::arch::apic::send_sipi_u32(apic_id, vec) };
    let t0 = unsafe { core::arch::x86_64::_rdtsc() };
    while unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(t0) < stall_ticks_200us {
        if CURRENT_BOOT_AP_DONE.load(Ordering::Acquire) {
            return true;
        }
        core::hint::spin_loop();
    }
    if !CURRENT_BOOT_AP_DONE.load(Ordering::Acquire) {
        unsafe { crate::arch::apic::send_sipi_u32(apic_id, vec) };
    }
    let tw = unsafe { core::arch::x86_64::_rdtsc() };
    while unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(tw) < wait_limit_ticks {
        if CURRENT_BOOT_AP_DONE.load(Ordering::Acquire) {
            return true;
        }
        core::hint::spin_loop();
    }
    CURRENT_BOOT_AP_DONE.load(Ordering::Acquire)
}

/// Ermittelt die `CPUID.0BH`-/`01H`-/`04H`-Topologie, bereitet das `0x8000`-Trampolin vor
/// und sendet sofort das `INIT`-IPI für `AP1` (überlappt mit dem `10-ms`-HPET-Fenster!).
///
/// # Safety
/// Darf nur einmalig auf `BSP` bei `cli` nach `mm::init()` und `apic::init_lapic_and_ioapic()`
/// aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn begin_ap1_init(acpi: &AcpiInfo, bsp_apic_id: u32) -> Option<u32> {
    let topo = crate::arch::topology::detect_from_acpi(acpi, bsp_apic_id);
    crate::arch::topology::set_topology(topo);
    crate::proc::sched::configure_topology(&topo);
    ONLINE_CPUS_MASK.store(1, Ordering::Release);
    ONLINE_CPU_COUNT.store(1, Ordering::Release);

    let ap1_apic_id = topo.apic_id_of(1)?;
    let cr3 = crate::mm::kernel_efi_pml4_phys();
    if !is_trampoline_cr3_valid(cr3) {
        return None;
    }

    let (stack_bottom, stack_top, ist1_top) = alloc_ap_stacks()?;
    CURRENT_BOOT_CPU_IDX.store(1, Ordering::Release);
    CURRENT_BOOT_IST1_TOP.store(ist1_top, Ordering::Release);
    CURRENT_BOOT_STACK_BOTTOM.store(stack_bottom, Ordering::Release);
    CURRENT_BOOT_STACK_TOP.store(stack_top, Ordering::Release);
    CURRENT_BOOT_AP_DONE.store(false, Ordering::Release);

    if !unsafe { write_trampoline_page(cr3, stack_top) } {
        return None;
    }
    if !crate::mm::set_trampoline_rx(AP_TRAMPOLINE_FALLBACK_PHYS, true) {
        return None;
    }
    core::sync::atomic::fence(Ordering::SeqCst);

    // Paralleles `INIT`-IPI an **alle** MADT-APs (`AP1..AP_{N-1}`), damit sämtliche Kerne
    // das `10-ms`-HPET-Kalibrierfenster gemeinsam überlappen (`[TD-33]`).
    let (init_targets, target_count) = collect_parallel_init_targets(&topo);
    for &apic_id in &init_targets[..target_count] {
        unsafe { crate::arch::apic::send_init_ipi_u32(apic_id) };
    }
    Some(ap1_apic_id)
}

/// Schließt `AP1` ab und bootet anschließend alle weiteren MADT-aktivierten logischen CPUs
/// (`AP2..AP_{MAX_CPUS-1}`, inkl. Hyper-Threading-Siblings auf `2C/4T`-MacBooks!).
///
/// Da alle APs bereits in [`begin_ap1_init`] parallel ihr `INIT`-IPI vor dem `10-ms`-HPET-Fenster
/// erhalten haben, sind hier für `AP2..AP_{N-1}` keine weiteren `10-ms`-Blockierpausen nötig!
///
/// # Safety
/// Erfordert einen vorangehenden erfolgreichen Aufruf von [`begin_ap1_init`].
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn finish_all_aps_sipi(ap1_apic_id: u32, tsc_hz: u64) -> (bool, u32) {
    let ap1_ok = unsafe { send_sipi_and_wait(ap1_apic_id, tsc_hz) };
    let topo = crate::arch::topology::topology();
    let count = topo
        .logical_count
        .min(crate::arch::topology::MAX_LOGICAL_CPUS);
    let cr3 = crate::mm::kernel_efi_pml4_phys();

    for cpu_idx in 2..count {
        let Some(apic_id) = topo.apic_id_of(cpu_idx) else {
            continue;
        };
        if !is_trampoline_cr3_valid(cr3) {
            break;
        }
        let Some((stack_bottom, stack_top, ist1_top)) = alloc_ap_stacks() else {
            break;
        };
        // Trampolin-Seite kurz auf RW+NX, Stack-Top patchen, zurück auf R+X!
        let _ = crate::mm::set_trampoline_rx(AP_TRAMPOLINE_FALLBACK_PHYS, false);
        let tramp_virt = crate::mm::phys_to_virt(AP_TRAMPOLINE_FALLBACK_PHYS);
        unsafe {
            core::ptr::write_unaligned((tramp_virt + 0x188) as *mut u64, stack_top);
        }
        if !crate::mm::set_trampoline_rx(AP_TRAMPOLINE_FALLBACK_PHYS, true) {
            break;
        }
        CURRENT_BOOT_CPU_IDX.store(cpu_idx as u64, Ordering::Release);
        CURRENT_BOOT_IST1_TOP.store(ist1_top, Ordering::Release);
        CURRENT_BOOT_STACK_BOTTOM.store(stack_bottom, Ordering::Release);
        CURRENT_BOOT_STACK_TOP.store(stack_top, Ordering::Release);
        CURRENT_BOOT_AP_DONE.store(false, Ordering::Release);
        core::sync::atomic::fence(Ordering::SeqCst);

        // `INIT` + `10-ms`-Wait wurden bereits parallel für alle APs in `begin_ap1_init` erledigt.
        let _ = unsafe { send_sipi_and_wait(apic_id, tsc_hz) };
    }

    // Nach Abschluss aller AP-Starts Trampolin-Seite dauerhaft zurück auf RW+NX schalten!
    let _ = crate::mm::set_trampoline_rx(AP_TRAMPOLINE_FALLBACK_PHYS, false);
    (ap1_ok, online_cpu_count())
}

/// Host-No-Op-Stub für [`begin_ap1_init`].
///
/// # Safety
/// Keine Vorbedingungen auf Host-Plattformen.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub unsafe fn begin_ap1_init(_acpi: &AcpiInfo, _bsp_apic_id: u32) -> Option<u32> {
    None
}

/// Host-No-Op-Stub für [`finish_all_aps_sipi`].
///
/// # Safety
/// Keine Vorbedingungen auf Host-Plattformen.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub unsafe fn finish_all_aps_sipi(_ap1_apic_id: u32, _tsc_hz: u64) -> (bool, u32) {
    (false, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trampoline_cr3_rejects_above_4gib_and_zero() {
        assert!(!is_trampoline_cr3_valid(0));
        assert!(!is_trampoline_cr3_valid(0x0000_0000_0000_0FFF));
        assert!(!is_trampoline_cr3_valid(0x0000_0001_0000_0000));
        assert!(!is_trampoline_cr3_valid(0x0000_0001_4004_E000));
        assert!(is_trampoline_cr3_valid(0x0000_0000_0010_0000));
        assert!(is_trampoline_cr3_valid(0x0000_0000_FFFF_F000));
    }

    #[test]
    fn ap_stack_guard_and_parallel_init_plan_handles_oom_rollback() {
        // 1. Gut-Fall: Kernel-Stack + IST1-Stack erhalten jeweils eigene 4-KiB-Guard-Pages.
        let mut next_phys = 0x0020_0000u64;
        let mut freed: alloc::vec::Vec<(u64, usize)> = alloc::vec::Vec::new();
        let mut unmapped: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
        let ok = alloc_ap_stacks_with(
            |pages| {
                let p = next_phys;
                next_phys += (pages as u64) * 4096;
                Some(p)
            },
            |p, pages| freed.push((p, pages)),
            |g| {
                unmapped.push(g);
                true
            },
            |p| 0xFFFF_8000_0000_0000 + p,
        )
        .expect("gut-fall muss gelingen");
        assert!(freed.is_empty());
        assert_eq!(
            unmapped,
            alloc::vec![ok.kstack_guard_phys, ok.ist1_guard_phys]
        );
        assert_eq!(ok.kstack_top - ok.kstack_bottom, AP_STACK_SIZE as u64);
        assert_eq!(ok.ist1_top - ok.ist1_bottom, AP_IST1_STACK_SIZE as u64);
        assert_eq!(
            ok.ist1_bottom,
            0xFFFF_8000_0000_0000 + ok.ist1_guard_phys + 4096
        );

        // 2. OOM beim zweiten Schritt (`ist1_block`) muss `kstack_block` sauber zurückgeben!
        let mut step = 0usize;
        let mut freed_oom: alloc::vec::Vec<(u64, usize)> = alloc::vec::Vec::new();
        let res_oom = alloc_ap_stacks_with(
            |pages| {
                step += 1;
                if step == 1 {
                    assert_eq!(pages, AP_KSTACK_ALLOC_PAGES);
                    Some(0x0040_0000)
                } else {
                    None
                }
            },
            |p, pages| freed_oom.push((p, pages)),
            |_| true,
            |p| p,
        );
        assert!(res_oom.is_none());
        assert_eq!(
            freed_oom,
            alloc::vec![(0x0040_0000 + 4096, AP_KSTACK_ALLOC_PAGES - 1)]
        );

        // 3. Fehler beim Unmap der `IST1`-Guard-Page muss beide Blöcke zurückrollen!
        let mut unmap_calls = 0usize;
        let mut freed_unmap: alloc::vec::Vec<(u64, usize)> = alloc::vec::Vec::new();
        let res_unmap = alloc_ap_stacks_with(
            |pages| {
                if pages == AP_KSTACK_ALLOC_PAGES {
                    Some(0x0050_0000)
                } else {
                    Some(0x0060_0000)
                }
            },
            |p, pages| freed_unmap.push((p, pages)),
            |_| {
                unmap_calls += 1;
                unmap_calls == 1
            },
            |p| p,
        );
        assert!(res_unmap.is_none());
        assert_eq!(
            freed_unmap,
            alloc::vec![
                (0x0060_0000, AP_IST1_ALLOC_PAGES),
                (0x0050_0000 + 4096, AP_KSTACK_ALLOC_PAGES - 1),
            ]
        );

        // 4. Paralleler INIT-Plan für 4 logische CPUs (2C/4T): genau 3 AP-Ziele (`AP1..AP3`).
        let mut topo = crate::arch::topology::TopologyInfo::single_core(0);
        topo.logical_count = 4;
        topo.phys_core_count = 2;
        topo.smt_enabled = true;
        for (i, apic_id) in [0u32, 2, 1, 3].into_iter().enumerate() {
            topo.entries[i].apic_id = apic_id;
            topo.entries[i].enabled = true;
        }
        let (targets, n) = collect_parallel_init_targets(&topo);
        assert_eq!(n, 3);
        assert_eq!(&targets[..3], &[2, 1, 3]);
    }
}
