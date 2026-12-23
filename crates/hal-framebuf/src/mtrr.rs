//! x86/x86_64-MTRR-Diagnose zur Prüfung des Framebuffer-Cache-Typs (`Write-Combining`).

/// MTRR-Speichertypen gemäß Intel SDM Vol. 3A, Kap. 11.11.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MtrrMemType {
    /// Uncacheable (`0x00`) – sehr langsam für Framebuffer.
    Uc,
    /// Write-Combining (`0x01`) – optimal für GOP-Framebuffer.
    Wc,
    /// Write-Through (`0x04`).
    Wt,
    /// Write-Protect (`0x05`).
    Wp,
    /// Write-Back (`0x06`).
    Wb,
    /// Unbekannter / reservierter Typwert.
    Other(u8),
}

impl MtrrMemType {
    /// Wandelt den 8-Bit-MTRR-Typwert in eine lesbare Variante um.
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Uc,
            1 => Self::Wc,
            4 => Self::Wt,
            5 => Self::Wp,
            6 => Self::Wb,
            other => Self::Other(other),
        }
    }

    /// Kurzer Diagnosename für `boot.log`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Uc => "UC (Uncacheable)",
            Self::Wc => "WC (Write-Combining)",
            Self::Wt => "WT (Write-Through)",
            Self::Wp => "WP (Write-Protect)",
            Self::Wb => "WB (Write-Back)",
            Self::Other(_) => "Unbekannt",
        }
    }
}

/// Ergebnis der x86/x86_64-MTRR-Diagnose für den GOP-Framebuffer.
#[derive(Clone, Copy, Debug)]
pub struct FramebufferCacheInfo {
    /// Ob die CPU MTRRs unterstützt und `IA32_MTRR_DEF_TYPE.E` gesetzt ist.
    pub mtrr_enabled: bool,
    /// Anzahl der Variable-Range-MTRRs (`IA32_MTRR_CAP.VCNT`).
    pub vcnt: u8,
    /// Effektiver Default-MTRR-Speichertyp.
    pub default_type: MtrrMemType,
    /// Effektiver Speichertyp für die Framebuffer-Basisadresse.
    pub fb_type: MtrrMemType,
    /// `true`, wenn ein Variable-Range-MTRR den Bereich `fb_base` abdeckt.
    pub matched_var_range: bool,
    /// Basisadresse des passenden Variable-Range-MTRR (falls vorhanden).
    pub range_base: u64,
    /// Maske des passenden Variable-Range-MTRR (falls vorhanden).
    pub range_mask: u64,
}

#[cfg(all(
    any(target_arch = "x86", target_arch = "x86_64"),
    not(test),
    any(target_os = "uefi", target_os = "none")
))]
#[inline]
unsafe fn read_msr(msr: u32) -> u64 {
    let low: u32;
    let high: u32;
    unsafe {
        core::arch::asm!(
            "rdmsr",
            in("ecx") msr,
            out("eax") low,
            out("edx") high,
            options(nomem, nostack, preserves_flags)
        );
    }
    ((high as u64) << 32) | (low as u64)
}

/// Prüft per `CPUID` und `RDMSR`, ob die Firmware den GOP-/UGA-Framebuffer als
/// `Write-Combining (WC)` in den Variable-Range-MTRRs gemappt hat.
///
/// Auf Host-/Test-Targets liefert diese Funktion `None`, da `RDMSR`
/// Ring 0 erfordert.
pub fn inspect_framebuffer_caching(fb_base: u64, _fb_size: u64) -> Option<FramebufferCacheInfo> {
    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        not(test),
        any(target_os = "uefi", target_os = "none")
    ))]
    {
        // Prüfe CPUID.01H:EDX[12] (MTRR-Unterstützung).
        #[cfg(target_arch = "x86_64")]
        let cpuid1 = core::arch::x86_64::__cpuid(1);
        #[cfg(target_arch = "x86")]
        let cpuid1 = core::arch::x86::__cpuid(1);
        if (cpuid1.edx & (1 << 12)) == 0 {
            return None;
        }

        const IA32_MTRR_CAP: u32 = 0xFE;
        const IA32_MTRR_DEF_TYPE: u32 = 0x2FF;
        const IA32_MTRR_PHYSBASE0: u32 = 0x200;

        let cap = unsafe { read_msr(IA32_MTRR_CAP) };
        let vcnt = (cap & 0xFF) as u8;
        let def_type = unsafe { read_msr(IA32_MTRR_DEF_TYPE) };
        let mtrr_enabled = (def_type & (1 << 11)) != 0;
        let default_type = MtrrMemType::from_u8((def_type & 0xFF) as u8);

        if !mtrr_enabled {
            return Some(FramebufferCacheInfo {
                mtrr_enabled: false,
                vcnt,
                default_type,
                fb_type: MtrrMemType::Uc,
                matched_var_range: false,
                range_base: 0,
                range_mask: 0,
            });
        }

        let mut matched = false;
        let mut matched_type = default_type;
        let mut matched_base = 0u64;
        let mut matched_mask = 0u64;

        // Intel SDM Vorrang bei überlappenden MTRRs: UC > WC > WT/WP/WB.
        let mut best_prio = 255u8;
        let type_prio = |t: u8| -> u8 {
            match t {
                0 => 0, // UC hat höchste Priorität
                1 => 1, // WC
                _ => 2,
            }
        };

        let addr_mask = 0x000F_FFFF_FFFF_F000u64;
        for i in 0..vcnt.min(16) as u32 {
            let base = unsafe { read_msr(IA32_MTRR_PHYSBASE0 + i * 2) };
            let mask = unsafe { read_msr(IA32_MTRR_PHYSBASE0 + i * 2 + 1) };
            if (mask & (1 << 11)) == 0 {
                continue;
            }
            let m = mask & addr_mask;
            let b = base & addr_mask;
            if (fb_base & m) == (b & m) {
                let raw_t = (base & 0xFF) as u8;
                let prio = type_prio(raw_t);
                if !matched || prio < best_prio {
                    matched = true;
                    best_prio = prio;
                    matched_type = MtrrMemType::from_u8(raw_t);
                    matched_base = b;
                    matched_mask = m;
                }
            }
        }

        Some(FramebufferCacheInfo {
            mtrr_enabled: true,
            vcnt,
            default_type,
            fb_type: matched_type,
            matched_var_range: matched,
            range_base: matched_base,
            range_mask: matched_mask,
        })
    }
    #[cfg(not(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        not(test),
        any(target_os = "uefi", target_os = "none")
    )))]
    {
        let _ = fb_base;
        None
    }
}
