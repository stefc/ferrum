//! UEFI-Bootloader für FerrumOS (`x86_64-unknown-uefi`).
//!
//! Milestone M1 (Sprint 1):
//! - Minimaler, abhängigkeitsfreier UEFI-Start
//! - Ausgabe von „Hello FerrumOS!“ über die UEFI-Konsole (`Simple Text Output`)
//! - Anzeige von Firmware-Vendor & -Revision zur Prüfung auf QEMU / MacBook Pro A1278

#![no_std]
#![no_main]

mod audio;
mod hda;
mod sysinfo;
mod uefi;

use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_common::HardwareTarget;
use hda::{codec_description, detect_and_play_chime, ChimeStatus};
use sysinfo::{read_cpu_info, read_smbios_info};
use uefi::{
    color, ensure_text_console, query_memory_stats, Console, ConsoleControlResult, Handle, Status,
    SystemTable,
};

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

    // SAFETY: `st.boot_services` stammt aus dem aktiven `EFI_SYSTEM_TABLE` vor `ExitBootServices`.
    // Apple EFI (z. B. A1278) startet im Grafikmodus – ohne Wechsel auf Textmodus bleibt `con_out` unsichtbar.
    let cc_result = unsafe { ensure_text_console(st.boot_services) };
    let mem_stats = unsafe { query_memory_stats(st.boot_services) };
    let cpu = read_cpu_info();
    // SAFETY: `st.configuration_table` und `st.number_of_table_entries` stammen aus dem aktiven `EFI_SYSTEM_TABLE`.
    let smbios = unsafe { read_smbios_info(st.configuration_table, st.number_of_table_entries) };

    // SAFETY: `st.con_out` stammt aus dem aktiven `EFI_SYSTEM_TABLE` vor `ExitBootServices`.
    if let Some(mut console) = unsafe { Console::from_raw(st.con_out) } {
        console.reset(false);
        console.set_attribute(color::attribute(color::WHITE, color::BG_BLACK));
        console.clear();
        console.enable_cursor(true);

        console.set_attribute(color::attribute(color::LIGHT_CYAN, color::BG_BLACK));
        let _ = writeln!(console, "========================================");
        let _ = writeln!(console, "  Hello FerrumOS v{}!", env!("CARGO_PKG_VERSION"));
        let _ = writeln!(console, "========================================");

        console.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));
        let _ = writeln!(console);
        let _ = writeln!(console, "Milestone:       M1 (UEFI Console OK)");
        let _ = writeln!(
            console,
            "Start-Target:    MacBook Pro {:?}",
            HardwareTarget::A1278
        );

        let _ = write!(console, "Firmware Vendor: ");
        // SAFETY: `st.firmware_vendor` ist laut UEFI-Spezifikation nullterminiertes UTF-16.
        unsafe { console.write_utf16_cstr(st.firmware_vendor) };
        let _ = writeln!(console, " (rev 0x{:08X})", st.firmware_revision);

        let _ = writeln!(console, "UEFI Revision:   0x{:08X}", st.hdr.revision);
        let _ = write!(console, "Console Control: ");
        let _ = match cc_result {
            ConsoleControlResult::NotPresent => writeln!(console, "nicht vorhanden (OK)"),
            ConsoleControlResult::SwitchedToText => writeln!(console, "auf Textmodus umgeschaltet"),
            ConsoleControlResult::SetModeFailed(code) => {
                writeln!(console, "Fehler (0x{:X})", code)
            }
            ConsoleControlResult::Unavailable => writeln!(console, "BootServices n/v"),
        };

        let _ = writeln!(console);
        console.set_attribute(color::attribute(color::LIGHT_CYAN, color::BG_BLACK));
        let _ = writeln!(console, "--- Erkannte Hardware ---");
        console.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));

        if let Some(ref info) = smbios {
            let _ = writeln!(
                console,
                "Modell:          {}",
                if info.product_name.is_empty() {
                    "unbekannt"
                } else {
                    info.product_name.as_str()
                }
            );
            if !info.manufacturer.is_empty() {
                let _ = writeln!(console, "Hersteller:      {}", info.manufacturer.as_str());
            }
            if !info.board_product.is_empty() {
                let _ = writeln!(console, "Board-ID:        {}", info.board_product.as_str());
            }
            let _ = writeln!(
                console,
                "SMBIOS Version:  {}.{}",
                info.version_major, info.version_minor
            );
        } else {
            let _ = writeln!(console, "Modell:          SMBIOS nicht gefunden");
        }

        let _ = writeln!(
            console,
            "CPU:             {}",
            if !cpu.brand.is_empty() {
                cpu.brand.as_str()
            } else if !cpu.vendor.is_empty() {
                cpu.vendor.as_str()
            } else {
                "unbekannt"
            }
        );

        if let Some(ref info) = smbios {
            if info.total_ram_mib > 0 {
                let _ = writeln!(console, "RAM (SMBIOS):    {} MiB", info.total_ram_mib);
            }
        }
        if let Some(stats) = mem_stats {
            let total_mib = stats.total_usable_bytes / (1024 * 1024);
            let free_mib = stats.conventional_free_bytes / (1024 * 1024);
            let _ = writeln!(
                console,
                "RAM (UEFI Map):  {} MiB (frei: {} MiB)",
                total_mib, free_mib
            );
        } else {
            let _ = writeln!(console, "RAM (UEFI Map):  nicht verfuegbar");
        }

        let _ = writeln!(console);
        console.set_attribute(color::attribute(color::LIGHT_CYAN, color::BG_BLACK));
        let _ = writeln!(console, "--- Audio (PCI / Intel HDA) ---");
        console.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));

        // SAFETY: `st.boot_services` ist vor `ExitBootServices` gültig.
        let chime = unsafe { detect_and_play_chime(st.boot_services) };
        if let Some(dev) = chime.pci {
            let _ = writeln!(
                console,
                "PCI-Soundchip:   [{:02X}:{:02X}.{:X}] {:04X}:{:04X}",
                dev.bus, dev.dev, dev.func, dev.vendor_id, dev.device_id
            );
            let _ = writeln!(console, "Controller:      {}", dev.description());
            let _ = writeln!(
                console,
                "MacBook-Treffer: {}",
                if dev.is_known_macbook() {
                    "ja (A1278/A1425/A1502)"
                } else {
                    "nein (generischer HDA-Pfad)"
                }
            );
            let _ = writeln!(console, "BAR0:            0x{:08X}", dev.bar0);
        } else {
            let _ = writeln!(console, "PCI-Soundchip:   nicht gefunden");
        }

        if let Some(cad) = chime.codec_addr {
            let _ = writeln!(
                console,
                "HDA-Codec:       #{} {:04X}:{:04X} ({})",
                cad,
                (chime.codec_vendor_id >> 16) & 0xFFFF,
                chime.codec_vendor_id & 0xFFFF,
                codec_description(chime.codec_vendor_id)
            );
            let _ = writeln!(
                console,
                "Ausgaenge:       {} DAC(s), {} Pin(s) (AFG={} Widgets={}..+{})",
                chime.dac_count, chime.pin_count, chime.afg_nid, chime.w_start, chime.w_count
            );
        }
        if chime.pci.is_some() {
            let _ = writeln!(
                console,
                "HDA-Diag:        STATESTS=0x{:04X} CORB rp={} wp={} RIRB wp={} STS=0x{:04X}",
                chime.statests,
                chime.dbg_corb_rp,
                chime.dbg_corb_wp,
                chime.dbg_rirb_wp,
                chime.dbg_sts
            );
        }

        let _ = write!(console, "Startup-Chime:   ");
        let _ = match chime.status {
            ChimeStatus::ControllerNotFound => writeln!(console, "uebersprungen (kein HDA)"),
            ChimeStatus::InvalidBar => writeln!(console, "Fehler (ungueltige BAR0)"),
            ChimeStatus::DmaAllocFailed => writeln!(console, "Fehler (DMA-Allokation)"),
            ChimeStatus::ResetFailed => writeln!(console, "Fehler (Controller-Reset)"),
            ChimeStatus::NoCodecFound => writeln!(console, "Fehler (kein Codec in STATESTS)"),
            ChimeStatus::CorbRirbFailed => writeln!(console, "Fehler (CORB/RIRB-Init)"),
            ChimeStatus::NoOutputStream => writeln!(console, "Fehler (kein Output-Stream)"),
            ChimeStatus::NoDacConfigured => writeln!(console, "Fehler (kein analoger DAC)"),
            ChimeStatus::StreamResetFailed => writeln!(console, "Fehler (Stream-Reset)"),
            ChimeStatus::Played {
                elapsed_ms,
                lpib_end,
            } => writeln!(
                console,
                "F#-Akkord abgespielt ({} ms, LPIB={})",
                elapsed_ms, lpib_end
            ),
        };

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
