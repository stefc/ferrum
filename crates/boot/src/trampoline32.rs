//! 32→64-Bit Long-Mode-Trampolin für `BOOTIA32.EFI` (`i686-unknown-uefi-sse2`).
//!
//! Baut vor `ExitBootServices()` ein 24 KiB großes 4-Level-Identity-Mapping für
//! `0x0000_0000 .. 0x1_0000_0000` (4 GiB) ausschließlich mit **2-MiB-HugePages**
//! (`PDE.PS = 1`, keine 1-GiB-Pages, da Core 2 Duo kein `PDPE1GB` besitzt) auf und
//! schaltet die CPU nach `ExitBootServices()` sauber in den 64-Bit Long Mode um.

#[cfg(target_arch = "x86")]
use crate::uefi::{allocate_dma_pages, BootServices};

/// Vorallozierte 6×4-KiB-Seitentabellen (`PML4`, `PDPT`, `4 × PD`) für 0..4 GiB Identity-Map.
#[cfg(target_arch = "x86")]
pub struct LongModeTables {
    pub pml4_phys: u32,
}

#[cfg(target_arch = "x86")]
const PAGE_P_RW: u64 = 0x03;
#[cfg(target_arch = "x86")]
const PDE_P_RW_PS: u64 = 0x83;
#[cfg(target_arch = "x86")]
const HUGE_2M: u64 = 2 * 1024 * 1024;

/// Alloziert und befüllt 6 4-KiB-Seiten (`24 KiB`) unterhalb von 4 GiB als
/// lückenloses `1:1`-Mapping (`0..4 GiB` via `2048 × 2-MiB-Pages`).
///
/// # Safety
/// `boot_services` muss vor `ExitBootServices()` gültig sein.
#[cfg(target_arch = "x86")]
pub unsafe fn prepare_identity_pagetables_4g(
    boot_services: *mut BootServices,
) -> Option<LongModeTables> {
    let base = unsafe { allocate_dma_pages(boot_services, 6) }?;
    if base > u32::MAX as u64 {
        return None;
    }
    let pml4 = base as *mut u64;
    let pdpt = (base + 4096) as *mut u64;
    unsafe {
        // PML4[0] -> PDPT
        pml4.write((base + 4096) | PAGE_P_RW);
        for i in 0..4usize {
            let pd_phys = base + ((2 + i) as u64) * 4096;
            pdpt.add(i).write(pd_phys | PAGE_P_RW);
            let pd = pd_phys as *mut u64;
            let gib_base = (i as u64) << 30;
            for j in 0..512usize {
                let phys = gib_base + (j as u64) * HUGE_2M;
                pd.add(j).write(phys | PDE_P_RW_PS);
            }
        }
    }
    Some(LongModeTables {
        pml4_phys: base as u32,
    })
}

/// Statische Übergangs-GDT für den Sprung in den 64-Bit Long Mode.
/// - `0x00`: Null-Deskriptor
/// - `0x08`: 64-Bit-Kernel-Code (`L = 1`, `P = 1`, `DPL = 0`, `Type = 0xA`)
/// - `0x10`: 64-Bit-Kernel-Data (`P = 1`, `DPL = 0`, `Type = 0x2`)
#[cfg(target_arch = "x86")]
#[repr(C, align(16))]
struct Gdt64([u64; 3]);

#[cfg(target_arch = "x86")]
static GDT64: Gdt64 = Gdt64([0, 0x00AF_9A00_0000_FFFF, 0x00CF_9200_0000_FFFF]);

#[cfg(target_arch = "x86")]
#[repr(C, packed)]
struct Gdtr32 {
    limit: u16,
    base: u32,
}

#[cfg(target_arch = "x86")]
#[repr(C)]
struct TrampolineArgs {
    pml4_phys: u32,
    kernel_entry: u32,
    boot_info_ptr: u32,
    gdtr_ptr: u32,
    target64_ptr: u32,
}

#[cfg(target_arch = "x86")]
core::arch::global_asm!(
    ".global _ferrum_lm_trampoline",
    "_ferrum_lm_trampoline:",
    "cli",
    "mov edi, [esp + 4]",
    // 1. Ggf. aktives 32-Bit-Paging deaktivieren (CR0.PG = 0).
    "mov eax, cr0",
    "and eax, 0x7FFFFFFF",
    "mov cr0, eax",
    // 2. PAE (Bit 5), OSFXSR (Bit 9) und OSXMMEXCPT (Bit 10) in CR4 setzen.
    "mov eax, cr4",
    "or eax, 0x620",
    "mov cr4, eax",
    // 3. Neue PML4 in CR3 laden.
    "mov eax, [edi]",
    "mov cr3, eax",
    // 4. IA32_EFER (0xC000_0080): LME (Bit 8) setzen.
    "mov ecx, 0xC0000080",
    "rdmsr",
    "or eax, 0x100",
    "wrmsr",
    // 5. CR0: EM (Bit 2) und TS (Bit 3) löschen; PG (31), MP (1) und PE (0) setzen.
    "mov eax, cr0",
    "and eax, 0xFFFFFFF3",
    "or eax, 0x80000003",
    "mov cr0, eax",
    // 6. 64-Bit-GDT laden (`args.gdtr_ptr`).
    "mov eax, [edi + 12]",
    "lgdt [eax]",
    // 7. Far-Return-Ziel, Entry & BootInfo laden (`edi` wird danach für arg1 frei).
    "push 0x08",
    "push dword ptr [edi + 16]",
    "mov esi, [edi + 4]",
    "mov edx, [edi + 8]",
    "retf",
    ".code64",
    ".global _ferrum_lm_target64",
    "_ferrum_lm_target64:",
    "mov ax, 0x10",
    "mov ds, ax",
    "mov es, ax",
    "mov ss, ax",
    "xor ax, ax",
    "mov fs, ax",
    "mov gs, ax",
    // `esi` = 64-Bit-Einstiegspunkt, `edx` = `boot_info_ptr` (beide zero-extended).
    "mov edi, edx",
    "jmp rsi",
    ".code32",
);

#[cfg(target_arch = "x86")]
extern "C" {
    fn ferrum_lm_trampoline(args: *const TrampolineArgs) -> !;
    fn ferrum_lm_target64();
}

/// Schaltet von 32-Bit Protected Mode (IA-32 EFI) in den 64-Bit Long Mode um und
/// springt nach `kernel_entry(boot_info_ptr)` (System V AMD64 ABI, `rdi = boot_info_ptr`).
///
/// # Safety
/// - Darf ausschließlich **nach** erfolgreichem `ExitBootServices()` mit `cli` aufgerufen werden.
/// - `tables.pml4_phys` muss ein gültiges 4-Level-Identity-Mapping für Code, Stack,
///   `GDT64`, `kernel_entry` und `boot_info_ptr` enthalten.
/// - `kernel_entry` und `boot_info_ptr` müssen unterhalb von 4 GiB liegen.
#[cfg(target_arch = "x86")]
pub unsafe fn enter_long_mode_and_jump(
    tables: LongModeTables,
    kernel_entry: u32,
    boot_info_ptr: u32,
) -> ! {
    let gdtr = Gdtr32 {
        limit: (core::mem::size_of::<Gdt64>() - 1) as u16,
        base: core::ptr::addr_of!(GDT64) as u32,
    };
    let args = TrampolineArgs {
        pml4_phys: tables.pml4_phys,
        kernel_entry,
        boot_info_ptr,
        gdtr_ptr: core::ptr::addr_of!(gdtr) as u32,
        target64_ptr: ferrum_lm_target64 as *const () as usize as u32,
    };
    unsafe { ferrum_lm_trampoline(&args) }
}
