//! Asymmetrisches `AP1`-Bring-up (`AMP light`, Phase 4 / `[PERF-03]`).
//!
//! - Kompaktes `16 -> 32 -> 64-Bit`-Trampolin (`0` AVX/VEX/SSE4.1-Instruktionen — sicher auf
//!   `A1181` Core 2 Duo!).
//! - Überlappt die laut Intel-MP-Spec geforderte `10-ms`-`INIT`-Wartezeit direkt mit dem
//!   `10-ms`-HPET-Kalibrierfenster in [`crate::arch::timer::init_and_start`].
//! - Aktiviert auf `AP1` dieselbe Sicherheits-/Speicherkonfiguration wie auf `BSP`:
//!   eigene `GDT_AP1` + `TSS_AP1` (`IST1`), gemeinsame `IDT`, identisches `CR3`,
//!   `CR0.WP`, `IA32_EFER.NXE`, `IA32_PAT = 0x0007_0501_0007_0406` (per-logical-core!),
//!   `SSE2` immer und `CR4.OSXSAVE` + `XCR0 |= 0x7` strikt nach `CPUID.01H:ECX[26,28]`.

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use core::sync::atomic::AtomicU64;
use core::sync::atomic::{AtomicBool, Ordering};

use crate::arch::acpi::AcpiInfo;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const AP_TRAMPOLINE_FALLBACK_PHYS: u64 = 0x8000;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const AP_STACK_SIZE: usize = 16 * 1024;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const IA32_PAT_MSR: u32 = 0x277;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const IA32_PAT_FERRUM_WC: u64 = 0x0007_0501_0007_0406;
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const IA32_EFER_MSR: u32 = 0xC000_0080;

static AP1_ONLINE: AtomicBool = AtomicBool::new(false);
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static AP1_APIC_ID: AtomicU64 = AtomicU64::new(u64::MAX);
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static AP1_STACK_BOTTOM_SAVE: AtomicU64 = AtomicU64::new(0);
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static AP1_STACK_TOP_SAVE: AtomicU64 = AtomicU64::new(0);

/// Meldet `true`, sobald `AP1` erfolgreich gebootet wurde.
#[cfg_attr(not(test), allow(dead_code))]
#[inline]
pub fn is_ap1_online() -> bool {
    AP1_ONLINE.load(Ordering::Acquire)
}

/// Prüft, ob eine `CR3`-Basisadresse ohne Abschneiden im 32-Bit-Protected-Mode-Trampolin
/// (`mov cr3, eax`) von `AP1` geladen werden kann (`!= 0`, 4-KiB-aligned, `< 4 GiB`).
#[inline]
pub const fn is_trampoline_cr3_valid(cr3: u64) -> bool {
    let base = cr3 & !0xFFF;
    base != 0 && base < 0x1_0000_0000
}

/// Liefert die erste aktivierte, vom `BSP` verschiedene Local-APIC-ID aus der `MADT`.
///
/// Bevorzugt auf Dual-Core-MacBooks mit Hyper-Threading (`A1278`/`A1425`/`A1502`) einen
/// eigenständigen physischen Kern (`(apic_id ^ bsp_apic_id) >= 2`), bevor auf den
/// SMT-Sibling desselben Kerns zurückgefallen wird.
pub fn find_second_cpu_apic_id(acpi: &AcpiInfo, bsp_apic_id: u8) -> Option<u8> {
    let n = acpi.cpu_count.min(acpi.cpus.len());
    for cpu in &acpi.cpus[..n] {
        if cpu.enabled && cpu.apic_id != bsp_apic_id && (cpu.apic_id ^ bsp_apic_id) >= 2 {
            return Some(cpu.apic_id);
        }
    }
    for cpu in &acpi.cpus[..n] {
        if cpu.enabled && cpu.apic_id != bsp_apic_id {
            return Some(cpu.apic_id);
        }
    }
    None
}

// Reines Baseline-x86-Trampolin (`16 -> 32 -> 64-Bit`) ohne jegliche SIMD-/AVX-/SSE4.1-Opcodes.
// Wird vor dem `SIPI` auf eine `4-KiB`-Seite `< 1 MiB` kopiert und dort gepatcht.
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
    // data32 ljmp 0x08:(tramp_phys + pm32_off)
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
    // mov ebx, tramp_phys
    ".byte 0xBB",
    "ap_tramp_ebx_patch:",
    ".long 0",
    "mov eax, cr4",
    "or eax, 0x20", // CR4.PAE = 1
    "mov cr4, eax",
    "mov eax, [ebx + 0x180]", // gemeinsames CR3 (32-Bit-Basis < 4 GiB)
    "mov cr3, eax",
    "mov ecx, 0xC0000080", // IA32_EFER
    "rdmsr",
    "or eax, 0x0900", // LME (8) | NXE (11)
    "wrmsr",
    "mov eax, cr0",
    "or eax, 0x80010000", // PG (31) | WP (16)
    "mov cr0, eax",
    "lgdt [ebx + 0x260]",
    // ljmp 0x08:(tramp_phys + lm64_off)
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
    "mov rsp, [rbx + 0x188]", // ap_stack_top
    "and rsp, -16",
    "mov rax, [rbx + 0x190]", // ap1_rust_entry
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
    // CR0: WP=1 (16), MP=1 (1), EM=0 (2).
    "mov rax, cr0",
    "or rax, 0x10002",
    "and rax, -5",
    "mov cr0, rax",
    // CR4: OSFXSR=1 (9), OSXMMEXCPT=1 (10) -> SSE2 immer vor erstem Rust-Prolog aktiv!
    "mov r8, cr4",
    "or r8, 0x600",
    // CPUID.01H:ECX[26] (XSAVE) UND [28] (AVX) -> OSXSAVE + XCR0 |= 0x7 vor erstem vxorps/vmovups!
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
    rust_entry = sym ap1_rust_entry,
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

/// Rust-Einstiegspunkt auf Kern 1 (`AP1`) unmittelbar nach dem `16->64-Bit`-Trampolin.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
extern "sysv64" fn ap1_rust_entry() -> ! {
    unsafe {
        crate::arch::gdt::init_ap1();
        crate::arch::idt::load_existing();

        // IA32_PAT ist ein per-logical-processor MSR (zwingend für PA4=WC auf AP1!).
        let pat_lo = IA32_PAT_FERRUM_WC as u32;
        let pat_hi = (IA32_PAT_FERRUM_WC >> 32) as u32;
        core::arch::asm!(
            "wrmsr",
            in("ecx") IA32_PAT_MSR,
            in("eax") pat_lo,
            in("edx") pat_hi,
            options(nomem, nostack, preserves_flags)
        );

        // EFER.NXE sicherstellen (falls Firmware zurückgesetzt hat).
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

        // CR0/CR4/SSE2/OSXSAVE/XCR0 wurden bereits in `ap1_asm_entry` vor jedem
        // compiler-generierten `xorps`/`vxorps` aktiviert!
        // Nach Verlassen des `0x8000`-Trampolins dauerhaft von `KERNEL_EFI_PML4` auf
        // `KERNEL_MASTER_PML4` (freie Lower Half `PML4[0..256] == 0`) wechseln.
        let master_cr3 = crate::mm::kernel_master_pml4_phys();
        if master_cr3 != 0 {
            core::arch::asm!(
                "mov cr3, {0}",
                in(reg) master_cr3,
                options(nostack, preserves_flags)
            );
        }
        // Per-Core Sicherheits-Features (SMEP/SMAP/PCIDE/FSGSBASE) & SYSCALL-MSRs auf AP1 aktivieren.
        crate::arch::cpu_caps::init_ap1();
        crate::arch::syscall::init_ap1();
        crate::arch::apic::enable_ap_lapic();

        // AP1-Stack-Grenzen + Sentinel registrieren.
        let sb = AP1_STACK_BOTTOM_SAVE.load(Ordering::Acquire);
        let st = AP1_STACK_TOP_SAVE.load(Ordering::Acquire);
        if sb != 0 && st > sb {
            crate::mm::stack_probe::register_ap1_stack_bounds(sb, st);
            let rsp: usize;
            core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags));
            if rsp > (sb as usize).saturating_add(128) && rsp <= st as usize {
                crate::mm::stack_probe::fill_sentinel_range(sb as usize, rsp - 128);
            }
        }
    }

    AP1_ONLINE.store(true, Ordering::Release);
    crate::media_worker::MEDIA_CHANNEL.mark_ap1_online();
    crate::media_worker::ap1_main_loop()
}

/// Bereitet das `AP1`-Trampolin `< 1 MiB` und den guard-geschützten `16-KiB`-Stack vor
/// und sendet sofort das `INIT`-IPI (sodass die `10-ms`-Wartezeit mit der HPET-Kalibrierung
/// überlappt!). Liefert `Some(ap1_apic_id)` bei gestartetem Bring-up.
///
/// # Safety
/// Darf nur einmalig auf `BSP` bei `cli` nach `mm::init()` und `apic::init_lapic_and_ioapic()`
/// aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn begin_ap1_init(acpi: &AcpiInfo, bsp_apic_id: u8) -> Option<u8> {
    let ap_id = find_second_cpu_apic_id(acpi, bsp_apic_id)?;

    // `AP1` startet im 16->32->64-Bit-Trampolin @ `0x8000` (Lower Half `1:1`) und benötigt
    // dafür `KERNEL_EFI_PML4` (< 4 GiB, `ZoneDma32Only` für `mov cr3, eax`!). Nach Eintritt
    // in `ap1_rust_entry` (Higher Half) wechselt `AP1` auf `KERNEL_MASTER_PML4`.
    let cr3 = crate::mm::kernel_efi_pml4_phys();
    if !is_trampoline_cr3_valid(cr3) {
        return None;
    }

    // 8 Seiten (32 KiB) holen: Seite 0 = ungemappte Guard-Page, Seiten 1..5 = 16-KiB-AP1-Stack.
    let stack_block = crate::mm::alloc_pages(8)?;
    let guard_phys = stack_block;
    let stack_bottom = crate::mm::phys_to_virt(stack_block + 4096) as u64;
    let stack_top = stack_bottom + AP_STACK_SIZE as u64;
    if !crate::mm::unmap_4k_guard(guard_phys) {
        crate::mm::free_pages(stack_block, 8);
        return None;
    }
    AP1_STACK_BOTTOM_SAVE.store(stack_bottom, Ordering::Release);
    AP1_STACK_TOP_SAVE.store(stack_top, Ordering::Release);

    let tramp_phys = AP_TRAMPOLINE_FALLBACK_PHYS;
    let tramp_virt = crate::mm::phys_to_virt(tramp_phys);
    let start_ptr = core::ptr::addr_of!(ap_tramp_start);
    let end_ptr = core::ptr::addr_of!(ap_tramp_end);
    let len = (end_ptr as usize).saturating_sub(start_ptr as usize);
    if len == 0 || len > 0x180 {
        return None;
    }

    unsafe {
        // Gesamte 4-KiB-Trampolin-Seite über die Direct Physical Map nullen und Code kopieren.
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

        // Parameterblock bei +0x180
        core::ptr::write_unaligned((tramp_virt + 0x180) as *mut u64, cr3);
        core::ptr::write_unaligned((tramp_virt + 0x188) as *mut u64, stack_top);
        core::ptr::write_unaligned(
            (tramp_virt + 0x190) as *mut u64,
            core::ptr::addr_of!(ap1_asm_entry) as u64,
        );

        // GDT32 @ +0x200, GDTR32 @ +0x220 (Accessed-Bit 0x01 gesetzt -> kein Write auf R+X-Seite!)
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

        // GDT64 @ +0x240, GDTR64 @ +0x260 (Accessed-Bit 0x01 gesetzt -> kein Write auf R+X-Seite!)
        let gdt64: [u64; 3] = [0, 0x00AF_9B00_0000_FFFF, 0x00CF_9300_0000_FFFF];
        core::ptr::copy_nonoverlapping(
            gdt64.as_ptr() as *const u8,
            (tramp_virt + 0x240) as *mut u8,
            24,
        );
        core::ptr::write_unaligned((tramp_virt + 0x260) as *mut u16, 23);
        core::ptr::write_unaligned((tramp_virt + 0x262) as *mut u64, tramp_phys + 0x240);

        // W^X-konform: Trampolin-Seite erst nach dem Befüllen von RW+NX auf R+X schalten,
        // sonst faultet `AP1` sofort beim ersten Instruction-Fetch nach `CR0.PG = 1 | EFER.NXE = 1`!
        if !crate::mm::set_trampoline_rx(tramp_phys, true) {
            return None;
        }
        core::sync::atomic::fence(Ordering::SeqCst);
        crate::arch::apic::send_init_ipi(ap_id);
    }

    AP1_APIC_ID.store(ap_id as u64, Ordering::Release);
    Some(ap_id)
}

/// Sendet nach der überlappten `10-ms`-Kalibrierung `SIPI`, `200 µs`, `SIPI` und wartet kurz
/// auf `AP1_ONLINE`.
///
/// # Safety
/// Erfordert einen vorangehenden erfolgreichen Aufruf von [`begin_ap1_init`].
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn finish_ap1_sipi(ap_id: u8, tsc_hz: u64) -> bool {
    let vec = (AP_TRAMPOLINE_FALLBACK_PHYS >> 12) as u8;
    let stall_ticks_200us = (tsc_hz / 5_000).max(50_000);
    let wait_limit_ticks = (tsc_hz / 40).max(10_000_000); // max. 25 ms

    unsafe { crate::arch::apic::send_sipi(ap_id, vec) };
    let t0 = unsafe { core::arch::x86_64::_rdtsc() };
    while unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(t0) < stall_ticks_200us {
        if AP1_ONLINE.load(Ordering::Acquire) {
            let _ = crate::mm::set_trampoline_rx(AP_TRAMPOLINE_FALLBACK_PHYS, false);
            return true;
        }
        core::hint::spin_loop();
    }
    if !AP1_ONLINE.load(Ordering::Acquire) {
        unsafe { crate::arch::apic::send_sipi(ap_id, vec) };
    }
    let tw = unsafe { core::arch::x86_64::_rdtsc() };
    while unsafe { core::arch::x86_64::_rdtsc() }.wrapping_sub(tw) < wait_limit_ticks {
        if AP1_ONLINE.load(Ordering::Acquire) {
            let _ = crate::mm::set_trampoline_rx(AP_TRAMPOLINE_FALLBACK_PHYS, false);
            return true;
        }
        core::hint::spin_loop();
    }
    let online = AP1_ONLINE.load(Ordering::Acquire);
    let _ = crate::mm::set_trampoline_rx(AP_TRAMPOLINE_FALLBACK_PHYS, false);
    online
}

/// Host-No-Op-Stub für [`begin_ap1_init`].
///
/// # Safety
/// Keine Vorbedingungen auf Host-Plattformen.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub unsafe fn begin_ap1_init(_acpi: &AcpiInfo, _bsp_apic_id: u8) -> Option<u8> {
    None
}

/// Host-No-Op-Stub für [`finish_ap1_sipi`].
///
/// # Safety
/// Keine Vorbedingungen auf Host-Plattformen.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub unsafe fn finish_ap1_sipi(_ap_id: u8, _tsc_hz: u64) -> bool {
    false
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
}
