//! ACPI-gesteuertes System-Power-Management (`reboot` & `poweroff`).

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
use crate::arch::acpi::AcpiAddrSpace;
use crate::arch::acpi::AcpiInfo;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
const SLP_EN: u16 = 1 << 13;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn outb(port: u16, val: u8) {
    unsafe {
        core::arch::asm!(
            "out dx, al",
            in("dx") port,
            in("al") val,
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn outw(port: u16, val: u16) {
    unsafe {
        core::arch::asm!(
            "out dx, ax",
            in("dx") port,
            in("ax") val,
            options(nomem, nostack, preserves_flags)
        );
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
unsafe fn inb(port: u16) -> u8 {
    let val: u8;
    unsafe {
        core::arch::asm!(
            "in al, dx",
            in("dx") port,
            out("al") val,
            options(nomem, nostack, preserves_flags)
        );
    }
    val
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline]
fn spin_wait(iters: u32) {
    for _ in 0..iters {
        core::hint::spin_loop();
    }
}

#[inline]
fn halt_loop() -> ! {
    loop {
        #[cfg(target_arch = "x86_64")]
        unsafe {
            core::arch::asm!("cli; hlt", options(nomem, nostack, preserves_flags));
        }
        #[cfg(not(target_arch = "x86_64"))]
        core::hint::spin_loop();
    }
}

/// Führt einen System-Neustart über ACPI `FADT.RESET_REG`, PCI `0xCF9` oder
/// den 8042-Keyboard-Controller aus. Kehrt niemals zurück.
pub fn reboot(acpi: &AcpiInfo) -> ! {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        core::arch::asm!("cli", options(nomem, nostack, preserves_flags));

        // 1. Primärpfad: ACPI FADT RESET_REG.
        if let Some(reg) = acpi.fadt.reset_reg {
            match reg.space {
                AcpiAddrSpace::SystemIo if reg.address > 0 && reg.address <= u16::MAX as u64 => {
                    outb(reg.address as u16, acpi.fadt.reset_value);
                    spin_wait(1_000_000);
                }
                AcpiAddrSpace::SystemMemory
                    if reg.address != 0 && crate::mm::map_mmio_uc(reg.address, 4096) =>
                {
                    core::ptr::write_volatile(
                        crate::mm::phys_to_virt(reg.address) as *mut u8,
                        acpi.fadt.reset_value,
                    );
                    spin_wait(1_000_000);
                }
                _ => {}
            }
        }

        // 2. Fallback 1: PCI Reset Control Register (0xCF9).
        outb(0xCF9, 0x02);
        spin_wait(50_000);
        outb(0xCF9, 0x06);
        spin_wait(1_000_000);

        // 3. Fallback 2: 8042 Keyboard Controller Reset (0xFE -> 0x64).
        for _ in 0..10_000 {
            if (inb(0x64) & 0x02) == 0 {
                break;
            }
        }
        outb(0x64, 0xFE);
        spin_wait(1_000_000);
    }

    let _ = acpi;
    halt_loop()
}

/// Fährt das System über ACPI S5 (`PM1a_CNT`/`PM1b_CNT`) sauber herunter.
/// Auf QEMU Q35/PIIX4 dienen `0x604` und `0xB004` als Fallback. Kehrt niemals zurück.
pub fn poweroff(acpi: &AcpiInfo) -> ! {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe {
        core::arch::asm!("cli", options(nomem, nostack, preserves_flags));

        // 1. Primärpfad: ACPI S5 über DSDT `\_S5_` + FADT `PM1a_CNT` / `PM1b_CNT`.
        if acpi.fadt.pm1a_cnt_port != 0 && acpi.fadt.pm1a_cnt_port <= u16::MAX as u32 {
            if let Some(typa) = acpi.fadt.s5_slp_typa {
                let val_a = ((typa as u16) << 10) | SLP_EN;
                outw(acpi.fadt.pm1a_cnt_port as u16, val_a);
            }
        }
        if acpi.fadt.pm1b_cnt_port != 0 && acpi.fadt.pm1b_cnt_port <= u16::MAX as u32 {
            if let Some(typb) = acpi.fadt.s5_slp_typb {
                let val_b = ((typb as u16) << 10) | SLP_EN;
                outw(acpi.fadt.pm1b_cnt_port as u16, val_b);
            }
        }
        spin_wait(500_000);

        // 2. Fallbacks für QEMU / Bochs.
        outw(0x604, 0x2000);
        spin_wait(100_000);
        outw(0xB004, 0x2000);
    }

    let _ = acpi;
    halt_loop()
}
