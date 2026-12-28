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

/// Verknüpft die Direct Physical Map (`0xFFFF_8000_0000_0000 .. +4 GiB`, `PML4[256]`)
/// direkt mit der bestehenden `0..4 GiB`-`PDPT` aus `PML4[0]`.
///
/// # Safety
/// `tables.pml4_phys` muss über [`prepare_identity_pagetables_4g`] erzeugt worden sein.
#[cfg(target_arch = "x86")]
pub unsafe fn link_direct_physmap_4g(tables: &LongModeTables) {
    let pml4 = tables.pml4_phys as *mut u64;
    unsafe {
        let entry0 = pml4.read();
        pml4.add(256).write(entry0);
    }
}

/// Ergänzt ein Higher-Half-Alias-Mapping (`2-MiB`-HugePages) in den
/// 32→64-Bit-Übergangstabellen, damit Higher-Half-Kernel (`0xFFFF_FFFF_8400_0000`,
/// `virt_base >= 0xFFFF_8000_0000_0000`) direkt von `BOOTIA32.EFI` angesprungen werden können.
///
/// # Safety
/// `boot_services` muss vor `ExitBootServices()` gültig sein; `tables.pml4_phys` muss
/// bereits über [`prepare_identity_pagetables_4g`] angelegt worden sein.
#[cfg(target_arch = "x86")]
pub unsafe fn map_higher_half_alias_2m(
    boot_services: *mut BootServices,
    tables: &LongModeTables,
    hh_virt_start: u64,
    phys_start: u64,
    span_bytes: u64,
) -> bool {
    if hh_virt_start < 0xFFFF_8000_0000_0000 || span_bytes == 0 {
        return true;
    }
    let pml4 = tables.pml4_phys as *mut u64;
    let mut cur_v = hh_virt_start & !(HUGE_2M - 1);
    let mut cur_p = phys_start & !(HUGE_2M - 1);
    let end_v = hh_virt_start
        .saturating_add(span_bytes)
        .saturating_add(HUGE_2M - 1)
        & !(HUGE_2M - 1);

    while cur_v < end_v {
        let i4 = ((cur_v >> 39) & 0x1FF) as usize;
        let i3 = ((cur_v >> 30) & 0x1FF) as usize;
        let i2 = ((cur_v >> 21) & 0x1FF) as usize;

        let e4 = unsafe { pml4.add(i4).read() };
        let pdpt_phys = if (e4 & 1) != 0 {
            e4 & 0x000F_FFFF_FFFF_F000
        } else {
            let Some(p) = (unsafe { allocate_dma_pages(boot_services, 1) }) else {
                return false;
            };
            if p > u32::MAX as u64 {
                return false;
            }
            unsafe {
                core::ptr::write_bytes(p as *mut u8, 0, 4096);
                pml4.add(i4).write(p | PAGE_P_RW);
            }
            p
        };
        let pdpt = pdpt_phys as usize as *mut u64;
        let e3 = unsafe { pdpt.add(i3).read() };
        let pd_phys = if (e3 & 1) != 0 {
            e3 & 0x000F_FFFF_FFFF_F000
        } else {
            let Some(p) = (unsafe { allocate_dma_pages(boot_services, 1) }) else {
                return false;
            };
            if p > u32::MAX as u64 {
                return false;
            }
            unsafe {
                core::ptr::write_bytes(p as *mut u8, 0, 4096);
                pdpt.add(i3).write(p | PAGE_P_RW);
            }
            p
        };
        let pd = pd_phys as usize as *mut u64;
        unsafe { pd.add(i2).write(cur_p | PDE_P_RW_PS) };
        cur_v = cur_v.wrapping_add(HUGE_2M);
        cur_p = cur_p.wrapping_add(HUGE_2M);
    }
    true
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
    pml4_phys: u32,     // Offset 0
    boot_info_ptr: u32, // Offset 4
    kernel_entry: u64,  // Offset 8 (volle 64-Bit-Einstiegsadresse für Higher-Half-Kernel)
    gdtr_ptr: u32,      // Offset 16
    target64_ptr: u32,  // Offset 20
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
    "mov eax, [edi + 16]",
    "lgdt [eax]",
    // 7. Far-Return in `.code64`; `edi` zeigt weiter zero-extended auf `TrampolineArgs`.
    "push 0x08",
    "push dword ptr [edi + 20]",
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
    // Volle 64-Bit-Einstiegsadresse (`[rdi + 8]`) und `boot_info_ptr` (`[rdi + 4]`) laden.
    "mov rsi, qword ptr [rdi + 8]",
    "mov edi, dword ptr [rdi + 4]",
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
/// Akzeptiert bereits volle 64-Bit-Einstiegsadressen (`kernel_entry: u64`) für Higher-Half-Kernel.
///
/// # Safety
/// - Darf ausschließlich **nach** erfolgreichem `ExitBootServices()` mit `cli` aufgerufen werden.
/// - `tables.pml4_phys` muss ein gültiges 4-Level-Mapping für Code, Stack,
///   `GDT64`, `kernel_entry` und `boot_info_ptr` enthalten.
/// - `boot_info_ptr` muss unterhalb von 4 GiB liegen.
#[cfg(target_arch = "x86")]
pub unsafe fn enter_long_mode_and_jump(
    tables: LongModeTables,
    kernel_entry: u64,
    boot_info_ptr: u32,
) -> ! {
    let gdtr = Gdtr32 {
        limit: (core::mem::size_of::<Gdt64>() - 1) as u16,
        base: core::ptr::addr_of!(GDT64) as u32,
    };
    let args = TrampolineArgs {
        pml4_phys: tables.pml4_phys,
        boot_info_ptr,
        kernel_entry,
        gdtr_ptr: core::ptr::addr_of!(gdtr) as u32,
        target64_ptr: ferrum_lm_target64 as *const () as usize as u32,
    };
    unsafe { ferrum_lm_trampoline(&args) }
}
