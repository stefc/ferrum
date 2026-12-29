//! Live-Stack-Sentinel (`0xAA55_AA55_AA55_AA55`) und High-Watermark-Scanner
//! für den `16-KiB`-`BSP`-Kernel-Stack, den `32-KiB`-`IST1`-`#DF`-Stack und den
//! ab Phase 4 aktiven `16-KiB`-`AP1`-Stack (Backlog §4).

use core::sync::atomic::{AtomicU64, Ordering};

/// 64-Bit-Sentinel-Muster zum Vorfüllen unbenutzter Stack-Wörter.
pub const STACK_SENTINEL: u64 = 0xAA55_AA55_AA55_AA55;

/// Sicherheitsabstand unterhalb des aktuellen `RSP` beim Vorfüllen (in Bytes).
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const RSP_SAFETY_MARGIN: usize = 128;

/// Maximale Anzahl verfolgter CPUs für AP-Stack-Sentinels (`BSP=0`, `AP1..AP7`).
const MAX_PROBE_CPUS: usize = 8;

static AP_STACK_BOTTOM: [AtomicU64; MAX_PROBE_CPUS] = [const { AtomicU64::new(0) }; MAX_PROBE_CPUS];
static AP_STACK_TOP: [AtomicU64; MAX_PROBE_CPUS] = [const { AtomicU64::new(0) }; MAX_PROBE_CPUS];

/// Messergebnis einer Stack-High-Watermark-Prüfung (in Bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StackWatermark {
    /// Gesamte Stack-Größe (exkl. ungemappter Guard-Page).
    pub total_bytes: usize,
    /// Maximal jemals überschriebene Bytes vom Stack-Top abwärts gemessen.
    pub used_bytes: usize,
    /// Unberührter Headroom bis `__stack_bottom` / Guard-Page.
    pub free_headroom_bytes: usize,
    /// `true`, wenn der Stack-Bereich mit Sentinels geprüft werden konnte.
    pub valid: bool,
}

/// Durchsucht ein 8-Byte-Wort-Slice ab Index `0` (niedrigste Adresse = Guard-Page-Seite)
/// bis zum ersten Wort ungleich [`STACK_SENTINEL`].
///
/// Reine, host-testbare Funktion ohne Unsafe-Code oder Heap-Allokation.
pub fn scan_watermark_in_slice(words: &[u64]) -> StackWatermark {
    let total_bytes = words.len().saturating_mul(core::mem::size_of::<u64>());
    if words.is_empty() {
        return StackWatermark::default();
    }
    let first_touched = words
        .iter()
        .position(|&w| w != STACK_SENTINEL)
        .unwrap_or(words.len());
    let free_headroom_bytes = first_touched.saturating_mul(core::mem::size_of::<u64>());
    let used_bytes = total_bytes.saturating_sub(free_headroom_bytes);
    StackWatermark {
        total_bytes,
        used_bytes,
        free_headroom_bytes,
        valid: true,
    }
}

/// Registriert die Stack-Grenzen eines beliebigen Online-APs (`cpu_idx` in `1..MAX_PROBE_CPUS`).
#[allow(dead_code)]
pub fn register_ap_stack_bounds(cpu_idx: usize, bottom: u64, top: u64) {
    if cpu_idx > 0 && cpu_idx < MAX_PROBE_CPUS {
        AP_STACK_BOTTOM[cpu_idx].store(bottom, Ordering::Release);
        AP_STACK_TOP[cpu_idx].store(top, Ordering::Release);
    }
}

/// Registriert die Stack-Grenzen des zweiten CPU-Kerns (`AP1`, abwärtskompatibler Wrapper).
#[allow(dead_code)]
pub fn register_ap1_stack_bounds(bottom: u64, top: u64) {
    register_ap_stack_bounds(1, bottom, top);
}

/// Füllt den Stack-Bereich `[bottom, end)` (auf 8-Byte-Grenzen) mit [`STACK_SENTINEL`].
///
/// # Safety
/// Der Bereich `[bottom, end)` muss gemappt, beschreibbar und darf aktuell nicht
/// von aktiven Stack-Frames belegt sein.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
pub unsafe fn fill_sentinel_range(bottom: usize, end: usize) {
    let start = (bottom + 7) & !7usize;
    let limit = end & !7usize;
    if limit <= start {
        return;
    }
    let mut ptr = start as *mut u64;
    let end_ptr = limit as *mut u64;
    while ptr < end_ptr {
        // SAFETY: Aufrufer garantiert Gültigkeit des freien Stack-Bereichs.
        unsafe { ptr.write_volatile(STACK_SENTINEL) };
        ptr = unsafe { ptr.add(1) };
    }
}

/// Liest die aktuelle Stack-Grenzen-Region als `StackWatermark`.
///
/// # Safety
/// `[bottom, top)` muss vollständig gemappt und 8-Byte-aligned sein.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
unsafe fn scan_range_watermark(bottom: usize, top: usize) -> StackWatermark {
    if top <= bottom {
        return StackWatermark::default();
    }
    let start = (bottom + 7) & !7usize;
    let limit = top & !7usize;
    if limit <= start {
        return StackWatermark::default();
    }
    let count = (limit - start) / core::mem::size_of::<u64>();
    let slice = unsafe { core::slice::from_raw_parts(start as *const u64, count) };
    scan_watermark_in_slice(slice)
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
extern "C" {
    static __stack_bottom: u8;
    static __stack_top: u8;
}

/// Füllt den aktuell unbenutzten unteren Teil des `16-KiB`-`BSP`-Kernel-Stacks
/// mit [`STACK_SENTINEL`] (lässt `RSP_SAFETY_MARGIN` unterhalb von `RSP` frei).
///
/// # Safety
/// Darf ausschließlich auf dem regulären `BSP`-Kernel-Stack aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
pub unsafe fn init_bsp_stack_sentinel() {
    let bottom = core::ptr::addr_of!(__stack_bottom) as usize;
    let top = core::ptr::addr_of!(__stack_top) as usize;
    let rsp: usize;
    unsafe {
        core::arch::asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags));
    }
    if rsp > bottom.saturating_add(RSP_SAFETY_MARGIN) && rsp <= top {
        unsafe { fill_sentinel_range(bottom, rsp - RSP_SAFETY_MARGIN) };
    }
}

/// Host-No-Op-Stub für [`init_bsp_stack_sentinel`].
///
/// # Safety
/// Keine Vorbedingungen auf Host-Plattformen.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn init_bsp_stack_sentinel() {}

/// Füllt den unbenutzten `32-KiB`-`IST1`-`#DF`-Stack mit [`STACK_SENTINEL`].
///
/// # Safety
/// Darf nicht während eines laufenden `#DF`-Handlers aufgerufen werden.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
pub unsafe fn init_ist1_stack_sentinel() {
    let (bottom, top) = crate::arch::gdt::double_fault_stack_bounds();
    unsafe { fill_sentinel_range(bottom, top) };
}

/// Host-No-Op-Stub für [`init_ist1_stack_sentinel`].
///
/// # Safety
/// Keine Vorbedingungen auf Host-Plattformen.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn init_ist1_stack_sentinel() {}

/// Misst den High-Watermark-Peak des `16-KiB`-`BSP`-Kernel-Stacks (Cold-Scan).
#[inline(never)]
pub fn scan_bsp_stack_watermark() -> StackWatermark {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        let bottom = core::ptr::addr_of!(__stack_bottom) as usize;
        let top = core::ptr::addr_of!(__stack_top) as usize;
        scan_range_watermark(bottom, top)
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        StackWatermark::default()
    }
}

/// Misst den High-Watermark-Peak des `32-KiB`-`IST1`-`#DF`-Stacks (Cold-Scan).
#[inline(never)]
pub fn scan_ist1_stack_watermark() -> StackWatermark {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        let (bottom, top) = crate::arch::gdt::double_fault_stack_bounds();
        scan_range_watermark(bottom, top)
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        StackWatermark::default()
    }
}

/// Misst den High-Watermark-Peak eines beliebigen Online-APs (`cpu_idx` in `1..MAX_PROBE_CPUS`).
#[inline(never)]
#[allow(dead_code)]
pub fn scan_ap_stack_watermark(cpu_idx: usize) -> StackWatermark {
    if cpu_idx == 0 || cpu_idx >= MAX_PROBE_CPUS {
        return StackWatermark::default();
    }
    let bottom = AP_STACK_BOTTOM[cpu_idx].load(Ordering::Acquire) as usize;
    let top = AP_STACK_TOP[cpu_idx].load(Ordering::Acquire) as usize;
    if bottom == 0 || top <= bottom {
        return StackWatermark::default();
    }
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        scan_range_watermark(bottom, top)
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        StackWatermark::default()
    }
}

/// Misst den High-Watermark-Peak des optionalen `AP1`-Kernel-Stacks (abwärtskompatibler Wrapper).
#[inline(never)]
#[allow(dead_code)]
pub fn scan_ap1_stack_watermark() -> StackWatermark {
    scan_ap_stack_watermark(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watermark_scanner_computes_exact_used_and_free_headroom() {
        // Leer
        assert!(!scan_watermark_in_slice(&[]).valid);

        // Komplett unberührt (alle 16 Wörter = 128 B = Sentinel)
        let clean = [STACK_SENTINEL; 16];
        let wm_clean = scan_watermark_in_slice(&clean);
        assert!(wm_clean.valid);
        assert_eq!(wm_clean.total_bytes, 128);
        assert_eq!(wm_clean.used_bytes, 0);
        assert_eq!(wm_clean.free_headroom_bytes, 128);

        // Halb belegt (ab Index 8 überschrieben -> 64 B frei, 64 B genutzt)
        let mut half = [STACK_SENTINEL; 16];
        half[8] = 0x1234_5678_9ABC_DEF0;
        let wm_half = scan_watermark_in_slice(&half);
        assert_eq!(wm_half.total_bytes, 128);
        assert_eq!(wm_half.free_headroom_bytes, 64);
        assert_eq!(wm_half.used_bytes, 64);

        // Fast voll (bereits Index 1 überschrieben -> 8 B Headroom, 120 B genutzt)
        let mut almost_full = [STACK_SENTINEL; 16];
        almost_full[1] = 0;
        let wm_full = scan_watermark_in_slice(&almost_full);
        assert_eq!(wm_full.free_headroom_bytes, 8);
        assert_eq!(wm_full.used_bytes, 120);
    }
}
