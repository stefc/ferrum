//! UEFI-Bootloader für FerrumOS (`x86_64-unknown-uefi`).
//!
//! Milestone M1 (Sprint 1):
//! - Minimaler, abhängigkeitsfreier UEFI-Start
//! - Ausgabe von „Hello FerrumOS!“ über die UEFI-Konsole (`Simple Text Output`)
//! - Anzeige von Firmware-Vendor & -Revision zur Prüfung auf QEMU / MacBook Pro A1278

#![no_std]
#![no_main]

mod uefi;

use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_common::HardwareTarget;
use uefi::{color, Console, Handle, Status, SystemTable};

/// UEFI-Einstiegspunkt (`EFI/BOOT/BOOTX64.EFI`).
///
/// # Safety
/// Darf nur von der UEFI-Firmware mit einem gültigen `EFI_SYSTEM_TABLE`-Zeiger
/// (vor `ExitBootServices`) aufgerufen werden.
#[no_mangle]
pub unsafe extern "efiapi" fn efi_main(
    _image_handle: Handle,
    system_table: *mut SystemTable,
) -> Status {
    if system_table.is_null() {
        halt_forever();
    }

    // SAFETY: Die UEFI-Firmware übergibt einen gültigen `EFI_SYSTEM_TABLE`-Pointer.
    let st = unsafe { &*system_table };

    // SAFETY: `st.con_out` stammt aus dem aktiven `EFI_SYSTEM_TABLE` vor `ExitBootServices`.
    if let Some(mut console) = unsafe { Console::from_raw(st.con_out) } {
        console.set_attribute(color::attribute(color::WHITE, color::BG_BLACK));
        console.clear();

        console.set_attribute(color::attribute(color::LIGHT_CYAN, color::BG_BLACK));
        let _ = writeln!(console, "========================================");
        let _ = writeln!(console, "  Hello FerrumOS!");
        let _ = writeln!(console, "========================================");

        console.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));
        let _ = writeln!(console);
        let _ = writeln!(console, "Milestone:       M1 (UEFI Console OK)");
        let _ = writeln!(
            console,
            "Initial Target:  MacBook Pro {:?}",
            HardwareTarget::A1278
        );

        let _ = write!(console, "Firmware Vendor: ");
        // SAFETY: `st.firmware_vendor` ist laut UEFI-Spezifikation nullterminiertes UTF-16.
        unsafe { console.write_utf16_cstr(st.firmware_vendor) };
        let _ = writeln!(console, " (rev 0x{:08X})", st.firmware_revision);

        let _ = writeln!(console, "UEFI Revision:   0x{:08X}", st.hdr.revision);
        let _ = writeln!(console);
        let _ = writeln!(console, "System bereit (kein ExitBootServices in M1).");
        let _ = writeln!(console, "Zum Beenden ausschalten oder neu starten.");
    }

    halt_forever()
}

fn halt_forever() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    halt_forever()
}
