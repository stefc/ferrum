//! Per-Prozess `FXSAVE`/`XSAVE`/`XSAVEOPT`-Zustandssicherung für Ring-3-Preemption & Kontextwechsel.
//!
//! Hardware-Matrix:
//! - **`A1181` (Core 2 Duo):** ausschließlich `FXSAVE64` / `FXRSTOR64` (`512 B`, SSE2;
//!   `XSAVE`/`XSAVEOPT`/`XRSTOR` werden auf `target-a1181` per `cfg` vollständig ausgeschlossen!).
//! - **`A1278` / `A1425` / `A1502` / `A1708`:** bevorzugt `XSAVEOPT64` (wenn `CPUID.0DH.1:EAX[0]`),
//!   sonst `XSAVE64` / `XRSTOR64` mit `XCR0 = 0x7` (x87 + SSE + AVX), strikt hinter `CPUID`- und
//!   Bereichsgrößen-Prüfung (`xsave_area_bytes <= FPU_AREA_BYTES`) mit automatischem `FXSAVE64`-Fallback.
//!
//! Im synchronen Register-IPC (`sys_call` / `sys_reply`) wird kein `FXSAVE`/`XSAVE` ausgeführt;
//! der Sicherungs-/Wiederherstellungspfad greift gezielt beim Ring-0 ↔ Ring-3-Eintritt sowie bei
//! Preemption-Wechseln zwischen zwei Ring-3-Prozessen.

/// Größe eines 64-Byte-aligned FPU-/SSE-/AVX-Sicherungsbereichs (`>= 832 B` für `XCR0 = 0x7`).
pub const FPU_AREA_BYTES: usize = 1024;

/// Standard-x87-Control-Word (`FCW = 0x037F`: 64-Bit-Präzision, alle Exceptions maskiert).
pub const DEFAULT_X87_FCW: u16 = 0x037F;
/// Standard-SSE-MXCSR (`0x1F80`: Round-to-Nearest, alle SIMD-Exceptions maskiert).
pub const DEFAULT_SSE_MXCSR: u32 = 0x1F80;

/// Initialisiert einen 64-Byte-aligned FPU-/SIMD-Puffer (`>= 1024 B`) in einen sauberen,
/// deterministischen IEEE-754-Startzustand (garantiert `0` Register-Leak aus Vorgängerprozessen!).
///
/// # Safety
/// `area_virt` muss mindestens `64-Byte`-aligned sein und auf mindestens [`FPU_AREA_BYTES`]
/// exklusive, beschreibbare Bytes zeigen.
pub unsafe fn init_clean_fpu_area(area_virt: usize) {
    debug_assert_eq!(area_virt & 63, 0);
    let ptr = area_virt as *mut u8;
    unsafe {
        core::ptr::write_bytes(ptr, 0, FPU_AREA_BYTES);
        // Legacy-FXSAVE/XSAVE-Header: FCW @ +0, MXCSR @ +24.
        core::ptr::write_unaligned(ptr as *mut u16, DEFAULT_X87_FCW);
        core::ptr::write_unaligned(ptr.add(24) as *mut u32, DEFAULT_SSE_MXCSR);
        // XSAVE-Header @ +512: xstate_bv = 0x7 (x87|SSE|AVX sauber aus Null-Zustand laden)
        // nur wenn XSAVE aktiv ist; bei xstate_bv=0 initialisiert XRSTOR SSE/AVX-Regs auf 0,
        // xstate_bv=0x3 lädt FCW+MXCSR aus dem Legacy-Bereich und nullt YMM-Upper-Halves!
        core::ptr::write_unaligned(ptr.add(512) as *mut u64, 0x3u64);
    }
}

/// Prüft beim Booten, ob die per `CPUID.0DH.0:EBX` gemeldete `XSAVE`-Größe in [`FPU_AREA_BYTES`] passt.
#[inline]
pub const fn is_xsave_area_supported(xsave_area_bytes: u32) -> bool {
    (xsave_area_bytes as usize) <= FPU_AREA_BYTES
}

/// Auswahl der FPU-Sicherungsinstruktion anhand von [`crate::arch::cpu_caps::CpuSecurityCaps`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub enum FpuSaveMode {
    Fxsave,
    Xsave,
    XsaveOpt,
}

/// Bestimmt rein funktional die sichere FPU-Sicherungsinstruktion (unit-testbar).
#[inline]
#[cfg_attr(not(test), allow(dead_code))]
pub const fn select_fpu_save_mode(
    has_xsave: bool,
    has_avx: bool,
    has_xsaveopt: bool,
    xsave_area_bytes: u32,
) -> FpuSaveMode {
    if has_xsave && has_avx && is_xsave_area_supported(xsave_area_bytes) {
        if has_xsaveopt {
            FpuSaveMode::XsaveOpt
        } else {
            FpuSaveMode::Xsave
        }
    } else {
        FpuSaveMode::Fxsave
    }
}

/// Sichert den aktuellen FPU-/SSE-(/AVX-)Zustand in `dst_virt` (`64-Byte`-aligned).
///
/// # Safety
/// `dst_virt` muss 64-Byte-aligned sein und mindestens [`FPU_AREA_BYTES`] Bytes umfassen.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
pub unsafe fn save_fpu_state(dst_virt: usize) {
    debug_assert_eq!(dst_virt & 63, 0);
    #[cfg(not(feature = "target-a1181"))]
    {
        let c = crate::arch::cpu_caps::caps();
        match select_fpu_save_mode(c.has_xsave, c.has_avx, c.has_xsaveopt, c.xsave_area_bytes) {
            FpuSaveMode::XsaveOpt => {
                unsafe {
                    core::arch::asm!(
                        "xsaveopt64 [{ptr}]",
                        ptr = in(reg) dst_virt,
                        in("eax") 0x7u32,
                        in("edx") 0u32,
                        options(nostack, preserves_flags)
                    );
                }
                return;
            }
            FpuSaveMode::Xsave => {
                unsafe {
                    core::arch::asm!(
                        "xsave64 [{ptr}]",
                        ptr = in(reg) dst_virt,
                        in("eax") 0x7u32,
                        in("edx") 0u32,
                        options(nostack, preserves_flags)
                    );
                }
                return;
            }
            FpuSaveMode::Fxsave => {}
        }
    }
    unsafe {
        core::arch::asm!(
            "fxsave64 [{ptr}]",
            ptr = in(reg) dst_virt,
            options(nostack, preserves_flags)
        );
    }
}

/// Host-No-Op-Stub für [`save_fpu_state`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn save_fpu_state(_dst_virt: usize) {}

/// Stellt den FPU-/SSE-(/AVX-)Zustand aus `src_virt` (`64-Byte`-aligned) wieder her.
///
/// # Safety
/// `src_virt` muss 64-Byte-aligned sein und ein gültiges `FXSAVE`/`XSAVE`-Image enthalten.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
pub unsafe fn restore_fpu_state(src_virt: usize) {
    debug_assert_eq!(src_virt & 63, 0);
    #[cfg(not(feature = "target-a1181"))]
    {
        let c = crate::arch::cpu_caps::caps();
        if c.has_xsave && c.has_avx && is_xsave_area_supported(c.xsave_area_bytes) {
            unsafe {
                core::arch::asm!(
                    "xrstor64 [{ptr}]",
                    ptr = in(reg) src_virt,
                    in("eax") 0x7u32,
                    in("edx") 0u32,
                    options(nostack, preserves_flags)
                );
            }
            return;
        }
    }
    unsafe {
        core::arch::asm!(
            "fxrstor64 [{ptr}]",
            ptr = in(reg) src_virt,
            options(nostack, preserves_flags)
        );
    }
}

/// Host-No-Op-Stub für [`restore_fpu_state`].
///
/// # Safety
/// Identischer Sicherheitsvertrag wie die Bare-Metal-Implementierung.
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub unsafe fn restore_fpu_state(_src_virt: usize) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C, align(64))]
    struct AlignedFpuBuf([u8; FPU_AREA_BYTES]);

    #[test]
    fn clean_fpu_area_sets_default_fcw_mxcsr_and_zeroes_registers() {
        let mut buf = AlignedFpuBuf([0xEEu8; FPU_AREA_BYTES]);
        unsafe { init_clean_fpu_area(buf.0.as_mut_ptr() as usize) };
        let fcw = u16::from_le_bytes([buf.0[0], buf.0[1]]);
        let mxcsr = u32::from_le_bytes([buf.0[24], buf.0[25], buf.0[26], buf.0[27]]);
        let xstate_bv = u64::from_le_bytes(buf.0[512..520].try_into().unwrap());
        assert_eq!(fcw, DEFAULT_X87_FCW);
        assert_eq!(mxcsr, DEFAULT_SSE_MXCSR);
        assert_eq!(xstate_bv, 0x3);
        // XMM-Registerbereich (Offset 160..416) muss komplett genullt sein.
        assert!(buf.0[160..416].iter().all(|&b| b == 0));
    }

    #[test]
    fn fpu_save_mode_respects_xsaveopt_and_area_bound() {
        assert_eq!(
            select_fpu_save_mode(false, false, false, 512),
            FpuSaveMode::Fxsave
        );
        assert_eq!(
            select_fpu_save_mode(true, false, true, 576),
            FpuSaveMode::Fxsave
        );
        assert_eq!(
            select_fpu_save_mode(true, true, false, 832),
            FpuSaveMode::Xsave
        );
        assert_eq!(
            select_fpu_save_mode(true, true, true, 832),
            FpuSaveMode::XsaveOpt
        );
        // Überlaufende XSAVE-Größe fällt sicher auf FXSAVE zurück.
        assert_eq!(
            select_fpu_save_mode(true, true, true, 2048),
            FpuSaveMode::Fxsave
        );
        assert!(is_xsave_area_supported(832));
        assert!(is_xsave_area_supported(FPU_AREA_BYTES as u32));
        assert!(!is_xsave_area_supported(FPU_AREA_BYTES as u32 + 64));
    }
}
