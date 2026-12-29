//! 64-Bit-GDT und TSS (mit `IST1`-Stack für `#DF` und `RSP0` für Ring-3-Wechsel) für FerrumOS.
//!
//! Layout (`7 × u64` = `56 B`, `SYSRET`-kompatibel bei `IA32_STAR[63:48] = 0x0010`):
//! - Selektor `0x00`: Null-Deskriptor
//! - Selektor `0x08`: Kernel-Code (`CS`, 64-Bit, Ring 0)
//! - Selektor `0x10`: Kernel-Data (`DS`/`ES`/`SS`, Ring 0)
//! - Selektor `0x18` (`0x1B` in Ring 3): User-Data (`DS`/`ES`/`SS`, Ring 3, `DPL=3`)
//! - Selektor `0x20` (`0x23` in Ring 3): User-Code (`CS`, 64-Bit `L=1`, Ring 3, `DPL=3`)
//! - Selektor `0x28`: 64-Bit-TSS-Deskriptor (`16 B`, belegt Einträge 5 und 6)

use core::mem::size_of;

/// Selektor für das Kernel-Code-Segment (Ring 0, 64-Bit).
pub const KERNEL_CODE_SELECTOR: u16 = 0x08;
/// Selektor für das Kernel-Data-Segment (Ring 0).
pub const KERNEL_DATA_SELECTOR: u16 = 0x10;
/// Selektor für das User-Data-Segment (Ring 3, `0x18 | RPL 3 = 0x1B`).
#[cfg_attr(not(test), allow(dead_code))]
pub const USER_DATA_SELECTOR: u16 = 0x18 | 3;
/// Selektor für das User-Code-Segment (Ring 3, 64-Bit, `0x20 | RPL 3 = 0x23`).
#[cfg_attr(not(test), allow(dead_code))]
pub const USER_CODE_SELECTOR: u16 = 0x20 | 3;
/// Selektor für das Task State Segment (TSS, Einträge 5..=6 ab Offset `0x28`).
pub const TSS_SELECTOR: u16 = 0x28;

/// Größe des dedizierten `#DF`-Interrupt-Stacks (`IST1`, 32 KiB, 16-Byte-aligned).
const DOUBLE_FAULT_STACK_SIZE: usize = 32 * 1024;

#[repr(C, align(16))]
struct AlignedStack<const N: usize>([u8; N]);

static mut DOUBLE_FAULT_STACK: AlignedStack<DOUBLE_FAULT_STACK_SIZE> =
    AlignedStack([0; DOUBLE_FAULT_STACK_SIZE]);

/// 64-Bit Task State Segment (`TSS`, 104 Bytes).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct TaskStateSegment {
    _reserved1: u32,
    pub privilege_stack_table: [u64; 3],
    _reserved2: u64,
    pub interrupt_stack_table: [u64; 7],
    _reserved3: u64,
    _reserved4: u16,
    pub iomap_base: u16,
}

impl TaskStateSegment {
    pub const fn empty() -> Self {
        Self {
            _reserved1: 0,
            privilege_stack_table: [0; 3],
            _reserved2: 0,
            interrupt_stack_table: [0; 7],
            _reserved3: 0,
            _reserved4: 0,
            iomap_base: size_of::<Self>() as u16,
        }
    }
}

/// Global Descriptor Table (`7 × u64` = `56 Bytes`, `SYSRET`-kompatibel).
#[repr(C, align(8))]
pub struct GlobalDescriptorTable {
    entries: [u64; 7],
}

impl GlobalDescriptorTable {
    pub const fn empty() -> Self {
        Self { entries: [0; 7] }
    }

    /// Konfiguriert Null-, Kernel-Code/Data-, User-Data/Code- und 16-Byte-TSS-Deskriptor.
    pub const fn with_tss(tss_base: u64) -> Self {
        let tss_limit = (size_of::<TaskStateSegment>() - 1) as u64;
        let (tss_low, tss_high) = encode_tss_descriptor(tss_base, tss_limit);
        Self {
            entries: [
                0,
                KERNEL_CODE_DESC,
                KERNEL_DATA_DESC,
                USER_DATA_DESC,
                USER_CODE_DESC,
                tss_low,
                tss_high,
            ],
        }
    }
}

/// 64-Bit-Kernel-Code-Deskriptor (`P=1, DPL=0, S=1, Type=0xA, L=1`).
pub const KERNEL_CODE_DESC: u64 = 0x00AF_9A00_0000_FFFF;
/// 64-Bit-Kernel-Data-Deskriptor (`P=1, DPL=0, S=1, Type=0x2, G=1, D/B=1`).
pub const KERNEL_DATA_DESC: u64 = 0x00CF_9200_0000_FFFF;
/// 64-Bit-User-Data-Deskriptor (`P=1, DPL=3, S=1, Type=0x2, G=1, D/B=1`).
pub const USER_DATA_DESC: u64 = 0x00CF_F200_0000_FFFF;
/// 64-Bit-User-Code-Deskriptor (`P=1, DPL=3, S=1, Type=0xA, L=1, G=1`).
pub const USER_CODE_DESC: u64 = 0x00AF_FA00_0000_FFFF;

/// Kodiert einen 16-Byte-64-Bit-TSS-Systemdeskriptor (`Type = 0x9`, `P = 1`, `DPL = 0`).
pub const fn encode_tss_descriptor(base: u64, limit: u64) -> (u64, u64) {
    let low = (limit & 0xFFFF)
        | ((base & 0x00FF_FFFF) << 16)
        | (0x89u64 << 40) // Present, DPL=0, Available 64-bit TSS
        | ((limit & 0x000F_0000) << 32)
        | ((base & 0xFF00_0000) << 32);
    let high = base >> 32;
    (low, high)
}

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct DescriptorTablePointer {
    limit: u16,
    base: u64,
}

static mut TSS: TaskStateSegment = TaskStateSegment::empty();
static mut GDT: GlobalDescriptorTable = GlobalDescriptorTable::empty();

/// Maximale Anzahl gleichzeitig unterstützter AP-Kerne (`AP1..=AP7`, gesamt `8` CPUs mit `BSP`).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub const MAX_AP_CPUS: usize = 7;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static mut TSS_AP: [TaskStateSegment; MAX_AP_CPUS] =
    [const { TaskStateSegment::empty() }; MAX_AP_CPUS];
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
static mut GDT_AP: [GlobalDescriptorTable; MAX_AP_CPUS] =
    [const { GlobalDescriptorTable::empty() }; MAX_AP_CPUS];

/// Liefert die `(bottom, top)`-Byte-Grenzen des dedizierten `32-KiB`-`IST1`-`#DF`-Stacks
/// für die Sentinel-Initialisierung und Live-Watermark-Diagnose.
pub fn double_fault_stack_bounds() -> (usize, usize) {
    let bottom = unsafe { core::ptr::addr_of!(DOUBLE_FAULT_STACK.0) as usize };
    let top = (bottom + DOUBLE_FAULT_STACK_SIZE) & !0xFusize;
    (bottom, top)
}

/// Aktualisiert `TSS.privilege_stack_table[0]` (`RSP0`) auf dem `BSP`, damit Hardware-IRQs
/// und CPU-Exceptions aus Ring 3 stets auf dem Kernel-Stack des aktiven Prozesses landen.
#[cfg_attr(not(test), allow(dead_code))]
pub fn set_kernel_rsp0(rsp0: u64) {
    unsafe {
        let pst_ptr = core::ptr::addr_of_mut!(TSS.privilege_stack_table) as *mut u64;
        core::ptr::write_unaligned(pst_ptr, rsp0);
    }
}

/// Liest den aktuell im `BSP`-TSS hinterlegten `RSP0`-Wert.
#[cfg_attr(not(test), allow(dead_code))]
pub fn kernel_rsp0() -> u64 {
    unsafe {
        let pst_ptr = core::ptr::addr_of!(TSS.privilege_stack_table) as *const u64;
        core::ptr::read_unaligned(pst_ptr)
    }
}

/// Richtet GDT und TSS (inkl. `IST1`-Stack für `#DF` und User-Selektoren `0x1B`/`0x23`) ein
/// und lädt `GDTR`/`CS`/`DS`/`TR`.
///
/// # Safety
/// Darf nur im Ring-0-Kernel-Modus und bei deaktivierten Interrupts (`cli`) aufgerufen werden.
#[cfg(target_arch = "x86_64")]
pub unsafe fn init() {
    let (stack_start, stack_top) = double_fault_stack_bounds();
    let _ = stack_start;

    unsafe {
        TSS = TaskStateSegment::empty();
        TSS.interrupt_stack_table[0] = stack_top as u64;
        let tss_addr = core::ptr::addr_of!(TSS) as u64;
        GDT = GlobalDescriptorTable::with_tss(tss_addr);

        let gdtr = DescriptorTablePointer {
            limit: (size_of::<GlobalDescriptorTable>() - 1) as u16,
            base: core::ptr::addr_of!(GDT) as u64,
        };

        core::arch::asm!(
            "lgdt [{gdtr}]",
            // CS per Far-Return auf KERNEL_CODE_SELECTOR (0x08) umschalten.
            "push {cs}",
            "lea {tmp}, [rip + 2f]",
            "push {tmp}",
            "retfq",
            "2:",
            // Datensegmentregister auf KERNEL_DATA_SELECTOR (0x10) setzen.
            "mov ax, {ds:x}",
            "mov ds, ax",
            "mov es, ax",
            "mov ss, ax",
            "xor ax, ax",
            "mov fs, ax",
            "mov gs, ax",
            // TSS-Selektor (0x28) laden.
            "ltr {tss:x}",
            gdtr = in(reg) &gdtr,
            cs = const KERNEL_CODE_SELECTOR as u64,
            ds = in(reg) KERNEL_DATA_SELECTOR as u64,
            tss = in(reg) TSS_SELECTOR as u64,
            tmp = out(reg) _,
            out("ax") _,
        );
    }
}

#[cfg(not(target_arch = "x86_64"))]
pub unsafe fn init() {}

/// Aktualisiert `TSS.privilege_stack_table[0]` (`RSP0`) auf dem angegebenen logischen Kern.
#[cfg_attr(not(test), allow(dead_code))]
pub fn set_kernel_rsp0_for_cpu(cpu_idx: usize, rsp0: u64) {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        if cpu_idx == 0 {
            set_kernel_rsp0(rsp0);
        } else if cpu_idx <= MAX_AP_CPUS {
            unsafe {
                let pst_ptr =
                    core::ptr::addr_of_mut!(TSS_AP[cpu_idx - 1].privilege_stack_table) as *mut u64;
                core::ptr::write_unaligned(pst_ptr, rsp0);
            }
        }
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        let _ = cpu_idx;
        set_kernel_rsp0(rsp0);
    }
}

/// Richtet eine dedizierte 7-Einträge-GDT und TSS (inkl. eigenem `IST1`-Stack) für `AP_{cpu_idx}` ein.
///
/// # Safety
/// Darf ausschließlich auf `AP_{cpu_idx}` (`1..=7`) bei deaktivierten Interrupts (`cli`) aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub unsafe fn init_ap(cpu_idx: usize, ist1_stack_top: u64) {
    if cpu_idx == 0 || cpu_idx > MAX_AP_CPUS {
        return;
    }
    let slot = cpu_idx - 1;
    let stack_top = ist1_stack_top & !0xFu64;
    unsafe {
        TSS_AP[slot] = TaskStateSegment::empty();
        TSS_AP[slot].interrupt_stack_table[0] = stack_top;
        let tss_addr = core::ptr::addr_of!(TSS_AP[slot]) as u64;
        GDT_AP[slot] = GlobalDescriptorTable::with_tss(tss_addr);

        let gdtr = DescriptorTablePointer {
            limit: (size_of::<GlobalDescriptorTable>() - 1) as u16,
            base: core::ptr::addr_of!(GDT_AP[slot]) as u64,
        };

        core::arch::asm!(
            "lgdt [{gdtr}]",
            "push {cs}",
            "lea {tmp}, [rip + 2f]",
            "push {tmp}",
            "retfq",
            "2:",
            "mov ax, {ds:x}",
            "mov ds, ax",
            "mov es, ax",
            "mov ss, ax",
            "xor ax, ax",
            "mov fs, ax",
            "mov gs, ax",
            "ltr {tss:x}",
            gdtr = in(reg) &gdtr,
            cs = const KERNEL_CODE_SELECTOR as u64,
            ds = in(reg) KERNEL_DATA_SELECTOR as u64,
            tss = in(reg) TSS_SELECTOR as u64,
            tmp = out(reg) _,
            out("ax") _,
        );
    }
}

/// Host-No-Op-Stub für [`init_ap`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
#[allow(dead_code)]
pub unsafe fn init_ap(_cpu_idx: usize, _ist1_stack_top: u64) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tss_descriptor_encoding() {
        let base: u64 = 0xFFFF_FFFF_8401_2340;
        let limit: u64 = (size_of::<TaskStateSegment>() - 1) as u64;
        let (low, high) = encode_tss_descriptor(base, limit);
        assert_eq!(size_of::<TaskStateSegment>(), 104);
        assert_eq!(low & 0xFFFF, limit);
        assert_eq!((low >> 16) & 0x00FF_FFFF, base & 0x00FF_FFFF);
        assert_eq!((low >> 40) & 0xFF, 0x89);
        assert_eq!((low >> 56) & 0xFF, (base >> 24) & 0xFF);
        assert_eq!(high, base >> 32);
    }

    #[test]
    fn sysret_selector_math_and_tss_at_0x28() {
        // Intel SDM `IA32_STAR[63:48] = 0x0010`:
        // 64-Bit-`SYSRET` lädt SS = (STAR[63:48] + 8) | 3 und CS = (STAR[63:48] + 16) | 3.
        let star_sysret_base: u16 = KERNEL_DATA_SELECTOR;
        assert_eq!(star_sysret_base, 0x10);
        assert_eq!((star_sysret_base + 8) | 3, USER_DATA_SELECTOR);
        assert_eq!((star_sysret_base + 16) | 3, USER_CODE_SELECTOR);
        assert_eq!(USER_DATA_SELECTOR, 0x1B);
        assert_eq!(USER_CODE_SELECTOR, 0x23);

        // `SYSCALL` (`IA32_STAR[47:32] = 0x0008`): CS = 0x08, SS = 0x08 + 8 = 0x10.
        assert_eq!(KERNEL_CODE_SELECTOR, 0x08);
        assert_eq!(KERNEL_CODE_SELECTOR + 8, KERNEL_DATA_SELECTOR);

        // GDT umfasst 7 Einträge (56 B), TSS sitzt an Selektor 0x28 (Einträge 5..=6).
        assert_eq!(size_of::<GlobalDescriptorTable>(), 56);
        assert_eq!(TSS_SELECTOR, 0x28);

        let gdt = GlobalDescriptorTable::with_tss(0xFFFF_FFFF_8400_1000);
        assert_eq!(gdt.entries[0], 0);
        assert_eq!(gdt.entries[1], KERNEL_CODE_DESC);
        assert_eq!(gdt.entries[2], KERNEL_DATA_DESC);
        assert_eq!(gdt.entries[3], USER_DATA_DESC);
        assert_eq!(gdt.entries[4], USER_CODE_DESC);
        assert_ne!(gdt.entries[5], 0);
        assert_eq!(gdt.entries[6], 0xFFFF_FFFF);
    }

    #[test]
    fn kernel_rsp0_roundtrip() {
        set_kernel_rsp0(0xFFFF_8000_0500_4000);
        assert_eq!(kernel_rsp0(), 0xFFFF_8000_0500_4000);
        set_kernel_rsp0(0);
    }
}
