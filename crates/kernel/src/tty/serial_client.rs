//! `SerialTtyClient` für `COM1` (`0x3F8`) inkl. 16550-UART-Presence-Check.
//!
//! Auf der Text-/Seriellkonsole wird gemäß Repo-Regel immer `FerrumOS` (ASCII)
//! ausgegeben (niemals `ϜerrumΩΣ`).

/// Prüft über das 16550-Scratch-Register (`0x3FF`), ob `COM1` physisch vorhanden ist.
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
pub fn probe_com1_present() -> bool {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        let scr_port: u16 = 0x3FF;
        let orig: u8;
        core::arch::asm!(
            "in al, dx",
            out("al") orig,
            in("dx") scr_port,
            options(nomem, nostack, preserves_flags)
        );
        core::arch::asm!(
            "out dx, al",
            in("dx") scr_port,
            in("al") 0xA5u8,
            options(nomem, nostack, preserves_flags)
        );
        let readback: u8;
        core::arch::asm!(
            "in al, dx",
            out("al") readback,
            in("dx") scr_port,
            options(nomem, nostack, preserves_flags)
        );
        core::arch::asm!(
            "out dx, al",
            in("dx") scr_port,
            in("al") orig,
            options(nomem, nostack, preserves_flags)
        );
        readback == 0xA5
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        false
    }
}

/// Liest nicht-blockierend ein Byte von `COM1` (`0x3F8`), falls vorhanden (`LSR.DR == 1`).
#[cfg_attr(not(all(target_arch = "x86_64", target_os = "none")), allow(dead_code))]
pub fn try_read_com1_byte() -> Option<u8> {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        let lsr: u8;
        core::arch::asm!(
            "in al, dx",
            out("al") lsr,
            in("dx") 0x3FDu16,
            options(nomem, nostack, preserves_flags)
        );
        if (lsr & 0x01) == 0 || lsr == 0xFF {
            return None;
        }
        let data: u8;
        core::arch::asm!(
            "in al, dx",
            out("al") data,
            in("dx") 0x3F8u16,
            options(nomem, nostack, preserves_flags)
        );
        Some(data)
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        None
    }
}

/// Status-Client für den seriellen TTY-Anschluss (`COM1`).
pub struct SerialTtyClient {
    pub present: bool,
}

impl SerialTtyClient {
    pub fn probe() -> Self {
        Self {
            present: probe_com1_present(),
        }
    }
}
