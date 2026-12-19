//! Minimaler PCI-Scan und Intel-HDA-Ausgabetreiber für den FerrumOS-Startup-Chime.
//!
//! Prüft den PCI-Bus auf bekannte Intel-HDA-Soundcontroller (insbesondere
//! MacBook Pro A1278 / A1425 / A1502 sowie QEMU `ich9-intel-hda`), initialisiert
//! CORB/RIRB sowie den ersten Codec (inkl. Cirrus-CS4206-GPIO-Fixup für A1278)
//! und spielt einmalig den 3-Sekunden-F#-Akkord aus `audio.rs` ab.

use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

use crate::audio::{generate_startup_chime, TOTAL_SAMPLES};
use crate::uefi::{allocate_dma_pages, free_dma_pages, stall_us, BootServices};

const PCI_CONFIG_ADDR: u16 = 0xCF8;
const PCI_CONFIG_DATA: u16 = 0xCFC;

// HDA-MMIO-Register (Intel HDA Spec Rev 1.0a)
const REG_GCAP: usize = 0x00;
const REG_GCTL: usize = 0x08;
const REG_STATESTS: usize = 0x0E;
const REG_CORBLBASE: usize = 0x40;
const REG_CORBUBASE: usize = 0x44;
const REG_CORBWP: usize = 0x48;
const REG_CORBRP: usize = 0x4A;
const REG_CORBCTL: usize = 0x4C;
const REG_CORBSTS: usize = 0x4D;
const REG_CORBSIZE: usize = 0x4E;
const REG_RIRBLBASE: usize = 0x50;
const REG_RIRBUBASE: usize = 0x54;
const REG_RIRBWP: usize = 0x58;
const REG_RINTCNT: usize = 0x5A;
const REG_RIRBCTL: usize = 0x5C;
const REG_RIRBSTS: usize = 0x5D;
const REG_RIRBSIZE: usize = 0x5E;

// Stream-Descriptor-Offsets (relativ zu `0x80 + idx * 0x20`)
const SD_CTL: usize = 0x00;
const SD_STS: usize = 0x03;
const SD_LPIB: usize = 0x04;
const SD_CBL: usize = 0x08;
const SD_LVI: usize = 0x0C;
const SD_FMT: usize = 0x12;
const SD_BDPL: usize = 0x18;
const SD_BDPU: usize = 0x1C;

// 48 kHz, 16-Bit, 2 Kanäle (Stereo)
const HDA_FMT_48K_16BIT_STEREO: u16 = 0x0011;
const HDA_STREAM_TAG: u32 = 1;

// Cirrus Logic CS4206/CS4207 (MacBook Pro A1278 / A1425)
const CODEC_CS4206: u32 = 0x1013_4206;
const CODEC_CS4207: u32 = 0x1013_4207;
const CODEC_CS4208: u32 = 0x1013_4208;

/// Gefundener Intel-HDA-PCI-Controller.
#[derive(Clone, Copy, Debug)]
pub struct HdaPciDevice {
    pub bus: u8,
    pub dev: u8,
    pub func: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub bar0: u64,
}

impl HdaPciDevice {
    /// Kurze Beschreibung für bekannte Apple-MacBook- und QEMU-Controller.
    pub fn description(&self) -> &'static str {
        match (self.vendor_id, self.device_id) {
            (0x8086, 0x1C20) => "Intel 6 Series HDA (A1278 2011 / MBP8,1)",
            (0x8086, 0x1E20) => "Intel 7 Series HDA (A1278 2012 / MBP9,2, A1425)",
            (0x8086, 0x8C20) => "Intel 8 Series HDA (A1502 / MBP11,x)",
            (0x8086, 0x9C20) => "Intel 8 Series Lynx Point-LP HDA (A1502 2013/2014)",
            (0x8086, 0x9CA0) => "Intel Wildcat Point-LP HDA (A1502 2015)",
            (0x8086, 0x293E) => "Intel ICH9 HDA (QEMU)",
            (0x8086, 0x2668) => "Intel ICH6 HDA (QEMU)",
            _ => "Generischer Intel-HDA-Controller",
        }
    }

    pub fn is_known_macbook(&self) -> bool {
        matches!(
            (self.vendor_id, self.device_id),
            (0x8086, 0x1C20)
                | (0x8086, 0x1E20)
                | (0x8086, 0x8C20)
                | (0x8086, 0x9C20)
                | (0x8086, 0x9CA0)
        )
    }
}

/// Ergebnis der Codec-Erkennung und Wiedergabe.
#[derive(Clone, Copy, Debug)]
pub struct ChimeReport {
    pub pci: Option<HdaPciDevice>,
    pub statests: u16,
    pub codec_addr: Option<u8>,
    pub codec_vendor_id: u32,
    pub afg_nid: u8,
    pub w_start: u8,
    pub w_count: u8,
    pub dbg_corb_rp: u16,
    pub dbg_corb_wp: u16,
    pub dbg_rirb_wp: u16,
    pub dbg_sts: u16,
    pub dac_count: u8,
    pub pin_count: u8,
    pub status: ChimeStatus,
}

#[derive(Clone, Copy, Debug)]
pub enum ChimeStatus {
    ControllerNotFound,
    InvalidBar,
    DmaAllocFailed,
    ResetFailed,
    NoCodecFound,
    CorbRirbFailed,
    NoOutputStream,
    NoDacConfigured,
    StreamResetFailed,
    Played { elapsed_ms: u32, lpib_end: u32 },
}

pub fn codec_description(vendor_id: u32) -> &'static str {
    match vendor_id {
        CODEC_CS4206 => "Cirrus Logic CS4206 (A1278/A1425)",
        CODEC_CS4207 => "Cirrus Logic CS4207",
        CODEC_CS4208 => "Cirrus Logic CS4208 (A1502)",
        0x1AF4_0012 => "QEMU HDA Output Codec",
        0x1AF4_0022 => "QEMU HDA Audio Codec",
        0x10EC_0269 | 0x10EC_0887 | 0x10EC_0888 => "Realtek HDA Codec",
        _ => "Unbekannter HDA-Codec",
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BdlEntry {
    addr: u64,
    len: u32,
    ioc: u32,
}

/// Sucht den ersten Intel-HDA-Controller auf dem PCI-Bus, initialisiert ihn und
/// spielt einmalig den Startup-Chime ab.
///
/// # Safety
/// `boot_services` muss ein gültiger Zeiger auf die aktive
/// `EFI_BOOT_SERVICES`-Tabelle (vor `ExitBootServices`) sein.
pub unsafe fn detect_and_play_chime(boot_services: *mut BootServices) -> ChimeReport {
    let mut report = ChimeReport {
        pci: None,
        statests: 0,
        codec_addr: None,
        codec_vendor_id: 0,
        afg_nid: 0,
        w_start: 0,
        w_count: 0,
        dbg_corb_rp: 0,
        dbg_corb_wp: 0,
        dbg_rirb_wp: 0,
        dbg_sts: 0,
        dac_count: 0,
        pin_count: 0,
        status: ChimeStatus::ControllerNotFound,
    };

    let Some(dev) = find_hda_controller() else {
        return report;
    };
    report.pci = Some(dev);

    if dev.bar0 == 0 || dev.bar0 > 0xFFFF_FFFF_FFFF_0000 {
        report.status = ChimeStatus::InvalidBar;
        return report;
    }

    // PCI Memory Space (Bit 1) & Bus Master (Bit 2) aktivieren
    let cmd = pci_read_u16(dev.bus, dev.dev, dev.func, 0x04);
    pci_write_u16(dev.bus, dev.dev, dev.func, 0x04, cmd | 0x0006);

    // Intel PCH (6/7/8 Series): Traffic Class Select (Reg 0x44) auf TC0 setzen,
    // damit HDA-DMA zuverlässig Cache-kohärent (snooped) liest.
    if dev.vendor_id == 0x8086 {
        let tcsel = pci_read_u8(dev.bus, dev.dev, dev.func, 0x44);
        pci_write_u8(dev.bus, dev.dev, dev.func, 0x44, tcsel & !0x07);
    }

    // DMA-Seite für CORB (0..1024), RIRB (1024..3072) und BDL (3072..4096)
    // SAFETY: Aufrufer garantiert gültigen `boot_services`-Pointer.
    let Some(ctrl_page) = (unsafe { allocate_dma_pages(boot_services, 1) }) else {
        report.status = ChimeStatus::DmaAllocFailed;
        return report;
    };

    // PCM-Puffer für 3s Stereo 16-Bit @ 48 kHz = 576.000 Bytes (= 141 Seiten)
    let pcm_samples = TOTAL_SAMPLES * 2;
    let pcm_bytes = pcm_samples * 2;
    let pcm_pages = pcm_bytes.div_ceil(4096);
    // SAFETY: Aufrufer garantiert gültigen `boot_services`-Pointer.
    let Some(pcm_phys) = (unsafe { allocate_dma_pages(boot_services, pcm_pages) }) else {
        unsafe { free_dma_pages(boot_services, ctrl_page, 1) };
        report.status = ChimeStatus::DmaAllocFailed;
        return report;
    };

    // SAFETY: `pcm_phys` wurde exklusiv mit `pcm_pages * 4096 >= pcm_bytes` alloziert.
    let pcm_slice = unsafe { core::slice::from_raw_parts_mut(pcm_phys as *mut i16, pcm_samples) };
    generate_startup_chime(pcm_slice);
    // CPU-Caches für DMA-Zugriffe durch echte Intel-PCH-Hardware sicher in RAM schreiben
    unsafe { flush_cache_range(pcm_phys as *const u8, pcm_bytes) };
    fence(Ordering::SeqCst);

    let bar0 = dev.bar0 as usize;

    // 1. Controller-Reset
    // SAFETY: BAR0 zeigt auf das MMIO-Fenster des gefundenen HDA-Controllers.
    let reset_ok = unsafe { reset_controller(boot_services, bar0) };
    if !reset_ok {
        report.status = ChimeStatus::ResetFailed;
        unsafe {
            free_dma_pages(boot_services, pcm_phys, pcm_pages);
            free_dma_pages(boot_services, ctrl_page, 1);
        }
        return report;
    }

    // 2. Alle in STATESTS gemeldeten Codecs prüfen
    let statests = unsafe { mmio_read_u16(bar0, REG_STATESTS) };
    report.statests = statests;
    if statests == 0 {
        report.status = ChimeStatus::NoCodecFound;
        unsafe {
            free_dma_pages(boot_services, pcm_phys, pcm_pages);
            free_dma_pages(boot_services, ctrl_page, 1);
        }
        return report;
    }

    // 3. CORB & RIRB initialisieren
    let corb_phys = ctrl_page;
    let rirb_phys = ctrl_page + 1024;
    let bdl_phys = ctrl_page + 3072; // 128-Byte-aligned innerhalb der 4-KiB-Seite

    unsafe { flush_cache_range(ctrl_page as *const u8, 4096) };
    let Some(mut ring) = (unsafe { CorbRirb::init(boot_services, bar0, corb_phys, rirb_phys) })
    else {
        report.status = ChimeStatus::CorbRirbFailed;
        unsafe {
            free_dma_pages(boot_services, pcm_phys, pcm_pages);
            free_dma_pages(boot_services, ctrl_page, 1);
        }
        return report;
    };

    // 4. Bevorzugt Cirrus-Codec (MacBook) oder ersten Codec in STATESTS wählen
    let mut chosen_cad: Option<u8> = None;
    let mut chosen_vendor = 0u32;
    let mut fallback_cad: Option<u8> = None;
    let mut fallback_vendor = 0u32;

    for cad in 0..15u8 {
        if (statests & (1u16 << cad)) == 0 {
            continue;
        }
        let vid = ring
            .send_verb(boot_services, cad, 0, 0xF00, 0x00)
            .unwrap_or(0);
        if fallback_cad.is_none() {
            fallback_cad = Some(cad);
            fallback_vendor = vid;
        }
        if (vid >> 16) == 0x1013 {
            chosen_cad = Some(cad);
            chosen_vendor = vid;
            break;
        }
    }

    let Some(cad) = chosen_cad.or(fallback_cad) else {
        unsafe {
            ring.stop();
            free_dma_pages(boot_services, pcm_phys, pcm_pages);
            free_dma_pages(boot_services, ctrl_page, 1);
        }
        report.status = ChimeStatus::NoCodecFound;
        return report;
    };
    let vendor_id = if chosen_cad.is_some() {
        chosen_vendor
    } else {
        fallback_vendor
    };
    report.codec_addr = Some(cad);
    report.codec_vendor_id = vendor_id;

    let (afg_nid, w_start, w_count, dac_count, pin_count) =
        configure_codec(boot_services, &mut ring, cad, vendor_id);
    report.afg_nid = afg_nid;
    report.w_start = w_start;
    report.w_count = w_count;
    report.dbg_corb_rp = unsafe { mmio_read_u16(bar0, REG_CORBRP) };
    report.dbg_corb_wp = unsafe { mmio_read_u16(bar0, REG_CORBWP) };
    report.dbg_rirb_wp = unsafe { mmio_read_u16(bar0, REG_RIRBWP) };
    report.dbg_sts = ((unsafe { mmio_read_u8(bar0, REG_CORBSTS) } as u16) << 8)
        | (unsafe { mmio_read_u8(bar0, REG_RIRBSTS) } as u16);
    report.dac_count = dac_count;
    report.pin_count = pin_count;

    if dac_count == 0 {
        unsafe {
            ring.stop();
            free_dma_pages(boot_services, pcm_phys, pcm_pages);
            free_dma_pages(boot_services, ctrl_page, 1);
        }
        report.status = ChimeStatus::NoDacConfigured;
        return report;
    }

    // 5. Ersten Output-Stream aus GCAP bestimmen und abspielen
    let gcap = unsafe { mmio_read_u16(bar0, REG_GCAP) };
    let iss = ((gcap >> 8) & 0x0F) as usize;
    let oss = ((gcap >> 12) & 0x0F) as usize;
    if oss == 0 {
        unsafe {
            ring.stop();
            free_dma_pages(boot_services, pcm_phys, pcm_pages);
            free_dma_pages(boot_services, ctrl_page, 1);
        }
        report.status = ChimeStatus::NoOutputStream;
        return report;
    }

    let sd_base = bar0 + 0x80 + iss * 0x20;
    report.status = unsafe { play_stream(boot_services, sd_base, bdl_phys, pcm_phys, pcm_bytes) };

    // 6. DMA sauber stoppen & Speicher freigeben
    unsafe {
        ring.stop();
        stall_us(boot_services, 5_000);
        free_dma_pages(boot_services, pcm_phys, pcm_pages);
        free_dma_pages(boot_services, ctrl_page, 1);
    }

    report
}

fn configure_codec(
    boot_services: *mut BootServices,
    ring: &mut CorbRirb,
    cad: u8,
    vendor_id: u32,
) -> (u8, u8, u8, u8, u8) {
    let Some(root_sub) = ring.send_verb(boot_services, cad, 0, 0xF00, 0x04) else {
        return (0xFE, 0, 0, 0, 0);
    };
    let fg_start = ((root_sub >> 16) & 0xFF) as u8;
    let fg_count = (root_sub & 0xFF) as u8;

    let mut afg: Option<u8> = None;
    for i in 0..fg_count {
        let nid = fg_start.wrapping_add(i);
        if let Some(fg_type) = ring.send_verb(boot_services, cad, nid, 0xF00, 0x05) {
            if (fg_type & 0xFF) == 0x01 {
                afg = Some(nid);
                break;
            }
        }
    }
    let Some(afg_nid) = afg else {
        return (0xFD, fg_start, fg_count, 0, 0);
    };

    // Audio Function Group in D0 (aktiv) versetzen
    let _ = ring.send_verb(boot_services, cad, afg_nid, 0x705, 0x00);
    unsafe { stall_us(boot_services, 10_000) };

    // MacBook Pro A1278 / A1425 (Cirrus Logic CS4206/CS4207):
    // Interne Lautsprecher- und Kopfhörer-Endstufen hängen an GPIO1 (0x02), GPIO2 (0x04) & GPIO3 (0x08).
    // (MBP8,1/9,2 nutzt i. d. R. 0x0A, manche Varianten 0x0C; 0x0E deckt beide ab.)
    if matches!(vendor_id, CODEC_CS4206 | CODEC_CS4207) {
        let _ = ring.send_verb(boot_services, cad, afg_nid, 0x716, 0x0E); // GPIO Enable Mask
        let _ = ring.send_verb(boot_services, cad, afg_nid, 0x717, 0x0E); // GPIO Direction (Out)
        let _ = ring.send_verb(boot_services, cad, afg_nid, 0x715, 0x0E); // GPIO Data (High)
    } else if vendor_id == CODEC_CS4208 {
        // MacBook Pro A1502 (Cirrus Logic CS4208, MBP11,1 / MBP12,1):
        // Lautsprecher-Endstufe hängt laut ALSA `mbp11`/`gpio0`-Fixup an GPIO0 (0x01).
        let _ = ring.send_verb(boot_services, cad, afg_nid, 0x716, 0x01); // GPIO Enable Mask
        let _ = ring.send_verb(boot_services, cad, afg_nid, 0x717, 0x01); // GPIO Direction (Out)
        let _ = ring.send_verb(boot_services, cad, afg_nid, 0x715, 0x01); // GPIO Data (High)
    }

    let Some(sub_nodes) = ring.send_verb(boot_services, cad, afg_nid, 0xF00, 0x04) else {
        return (afg_nid, 0xFF, 0, 0, 0);
    };
    let w_start = ((sub_nodes >> 16) & 0xFF) as u8;
    let w_count = (sub_nodes & 0xFF) as u8;

    let mut dac_count = 0u8;
    let mut pin_count = 0u8;

    for i in 0..w_count {
        let nid = w_start.wrapping_add(i);
        let Some(caps) = ring.send_verb(boot_services, cad, nid, 0xF00, 0x09) else {
            continue;
        };
        let wtype = (caps >> 20) & 0x0F;
        let is_digital = (caps & (1 << 9)) != 0;
        let has_power_ctl = (caps & (1 << 10)) != 0;
        let has_out_amp = (caps & (1 << 2)) != 0;
        let has_in_amp = (caps & (1 << 1)) != 0;

        if has_power_ctl {
            let _ = ring.send_verb(boot_services, cad, nid, 0x705, 0x00);
        }

        match wtype {
            // Audio Output (DAC)
            0 if !is_digital => {
                // Stream-Tag 1, Kanal 0
                let _ =
                    ring.send_verb(boot_services, cad, nid, 0x706, (HDA_STREAM_TAG << 4) as u16);
                // Format: 48 kHz, 16-Bit, Stereo
                let _ = ring.send_verb(boot_services, cad, nid, 0x200, HDA_FMT_48K_16BIT_STEREO);
                if has_out_amp {
                    unmute_out_amp(boot_services, ring, cad, nid);
                }
                dac_count = dac_count.saturating_add(1);
            }
            // Audio Mixer: Eingangsverstärker entmuten
            2 if has_in_amp => {
                let gain =
                    safe_gain_from_caps(ring.send_verb(boot_services, cad, nid, 0xF00, 0x0D));
                // Bit 14 = Set Input Amp, 13:12 = Left+Right, Bit 7 = 0 (Unmute)
                let _ = ring.send_verb(boot_services, cad, nid, 0x300, 0x7000 | gain);
            }
            // Pin Complex (Lautsprecher / Kopfhörer / Line Out)
            4 => {
                let pin_caps = ring
                    .send_verb(boot_services, cad, nid, 0xF00, 0x0C)
                    .unwrap_or(0);
                let output_capable = (pin_caps & (1 << 4)) != 0;
                if !output_capable {
                    continue;
                }
                let def_cfg = ring
                    .send_verb(boot_services, cad, nid, 0xF1C, 0x00)
                    .unwrap_or(0);
                let connectivity = (def_cfg >> 30) & 0x03;
                let def_dev = (def_cfg >> 20) & 0x0F;
                // Nur physisch verbundene analoge Ausgänge aktivieren (LineOut=0, Speaker=1, HP=2)
                if connectivity == 1 || !matches!(def_dev, 0..=2) {
                    continue;
                }

                let mut pin_ctl: u16 = 0x40; // OUT_EN
                if def_dev == 2 && (pin_caps & (1 << 3)) != 0 {
                    pin_ctl |= 0x80; // HP_EN
                }
                let _ = ring.send_verb(boot_services, cad, nid, 0x707, pin_ctl);

                // EAPD aktivieren, falls vorhanden
                if (pin_caps & (1 << 16)) != 0 {
                    let _ = ring.send_verb(boot_services, cad, nid, 0x70C, 0x02);
                }
                if has_out_amp {
                    unmute_out_amp(boot_services, ring, cad, nid);
                }
                pin_count = pin_count.saturating_add(1);
            }
            _ => {}
        }
    }

    (afg_nid, w_start, w_count, dac_count, pin_count)
}

fn unmute_out_amp(boot_services: *mut BootServices, ring: &mut CorbRirb, cad: u8, nid: u8) {
    let gain = safe_gain_from_caps(ring.send_verb(boot_services, cad, nid, 0xF00, 0x12));
    // Bit 15 = Set Output Amp, 13:12 = Left+Right, Bit 7 = 0 (Unmute)
    let _ = ring.send_verb(boot_services, cad, nid, 0x300, 0xB000 | gain);
}

fn safe_gain_from_caps(caps: Option<u32>) -> u16 {
    let Some(c) = caps else {
        return 0;
    };
    let offset = (c & 0x7F) as u16;
    let num_steps = ((c >> 8) & 0x7F) as u16;
    if num_steps == 0 {
        return 0;
    }
    if offset > 0 {
        // 0 dB (Referenzpegel, sauber ohne Übersteuerung)
        offset.min(num_steps)
    } else {
        (num_steps * 3) / 4
    }
}

unsafe fn play_stream(
    boot_services: *mut BootServices,
    sd_base: usize,
    bdl_phys: u64,
    pcm_phys: u64,
    pcm_bytes: usize,
) -> ChimeStatus {
    // Stream stoppen & zurücksetzen
    unsafe { mmio_write_u32(sd_base, SD_CTL, 0) };
    unsafe { mmio_write_u32(sd_base, SD_CTL, 0x01) }; // SRST = 1
    let mut ok = false;
    for _ in 0..500 {
        if (unsafe { mmio_read_u32(sd_base, SD_CTL) } & 0x01) != 0 {
            ok = true;
            break;
        }
        unsafe { stall_us(boot_services, 50) };
    }
    if !ok {
        return ChimeStatus::StreamResetFailed;
    }

    unsafe { mmio_write_u32(sd_base, SD_CTL, 0x00) }; // SRST = 0
    ok = false;
    for _ in 0..500 {
        if (unsafe { mmio_read_u32(sd_base, SD_CTL) } & 0x01) == 0 {
            ok = true;
            break;
        }
        unsafe { stall_us(boot_services, 50) };
    }
    if !ok {
        return ChimeStatus::StreamResetFailed;
    }

    // Statusbits löschen
    unsafe { mmio_write_u8(sd_base, SD_STS, 0x1C) };

    // 2 BDL-Einträge (HDA-Spec verlangt mindestens 2 Einträge)
    let half = (pcm_bytes / 2) as u32;
    let cbl = half * 2;
    let bdl = bdl_phys as *mut BdlEntry;
    unsafe {
        write_volatile(
            bdl,
            BdlEntry {
                addr: pcm_phys,
                len: half,
                ioc: 0,
            },
        );
        write_volatile(
            bdl.add(1),
            BdlEntry {
                addr: pcm_phys + half as u64,
                len: half,
                ioc: 0,
            },
        );
        flush_cache_range(bdl_phys as *const u8, 32);
    }
    fence(Ordering::SeqCst);

    unsafe {
        mmio_write_u32(sd_base, SD_BDPL, bdl_phys as u32);
        mmio_write_u32(sd_base, SD_BDPU, (bdl_phys >> 32) as u32);
        mmio_write_u32(sd_base, SD_CBL, cbl);
        mmio_write_u16(sd_base, SD_LVI, 1);
        mmio_write_u16(sd_base, SD_FMT, HDA_FMT_48K_16BIT_STEREO);
    }
    fence(Ordering::SeqCst);

    // Stream-Tag 1 + RUN setzen
    unsafe { mmio_write_u32(sd_base, SD_CTL, (HDA_STREAM_TAG << 20) | 0x02) };

    // Warten bis einmalig komplett abgespielt (max. 3,2 s)
    let mut prev_lpib = 0u32;
    let mut last_lpib = 0u32;
    let mut elapsed_ms = 0u32;
    for _ in 0..320 {
        unsafe { stall_us(boot_services, 10_000) };
        elapsed_ms = elapsed_ms.saturating_add(10);
        let cur = unsafe { mmio_read_u32(sd_base, SD_LPIB) };
        last_lpib = cur;
        if cur < prev_lpib || (elapsed_ms >= 2950 && cur >= cbl.saturating_sub(4096)) {
            break;
        }
        prev_lpib = cur;
    }

    // Stream sauber anhalten
    unsafe {
        mmio_write_u32(sd_base, SD_CTL, 0);
        mmio_write_u8(sd_base, SD_STS, 0x1C);
    }

    ChimeStatus::Played {
        elapsed_ms,
        lpib_end: last_lpib,
    }
}

unsafe fn reset_controller(boot_services: *mut BootServices, bar0: usize) -> bool {
    // Aus dem Reset nehmen / sauber zurücksetzen
    unsafe {
        mmio_write_u8(bar0, REG_CORBCTL, 0);
        mmio_write_u8(bar0, REG_RIRBCTL, 0);
        mmio_write_u32(bar0, REG_GCTL, 0);
    }
    let mut down = false;
    for _ in 0..1000 {
        if (unsafe { mmio_read_u32(bar0, REG_GCTL) } & 0x01) == 0 {
            down = true;
            break;
        }
        unsafe { stall_us(boot_services, 50) };
    }
    if !down {
        return false;
    }

    unsafe { mmio_write_u32(bar0, REG_GCTL, 0x01) };
    let mut up = false;
    for _ in 0..1000 {
        if (unsafe { mmio_read_u32(bar0, REG_GCTL) } & 0x01) != 0 {
            up = true;
            break;
        }
        unsafe { stall_us(boot_services, 50) };
    }
    if !up {
        return false;
    }

    // Wartezeit für Codec-Enumeration (HDA Spec: mind. 521 µs, sicherheitshalber 10 ms)
    unsafe { stall_us(boot_services, 10_000) };
    true
}

struct CorbRirb {
    bar0: usize,
    corb: *mut u32,
    rirb: *const u64,
    corb_entries: usize,
    rirb_entries: usize,
    corb_wp: usize,
    rirb_rp: usize,
}

impl CorbRirb {
    unsafe fn init(
        boot_services: *mut BootServices,
        bar0: usize,
        corb_phys: u64,
        rirb_phys: u64,
    ) -> Option<Self> {
        unsafe {
            mmio_write_u8(bar0, REG_CORBCTL, 0);
            mmio_write_u8(bar0, REG_RIRBCTL, 0);
            mmio_write_u8(bar0, REG_CORBSTS, 0x01);
            mmio_write_u8(bar0, REG_RIRBSTS, 0x05);
        }

        let (corb_sel, corb_entries) =
            choose_ring_size(unsafe { mmio_read_u8(bar0, REG_CORBSIZE) })?;
        let (rirb_sel, rirb_entries) =
            choose_ring_size(unsafe { mmio_read_u8(bar0, REG_RIRBSIZE) })?;

        unsafe {
            mmio_write_u8(bar0, REG_CORBSIZE, corb_sel);
            mmio_write_u32(bar0, REG_CORBLBASE, corb_phys as u32);
            mmio_write_u32(bar0, REG_CORBUBASE, (corb_phys >> 32) as u32);

            // CORBRP-Reset laut HDA-Spec
            mmio_write_u16(bar0, REG_CORBRP, 0x8000);
        }
        let mut set = false;
        for _ in 0..500 {
            if (unsafe { mmio_read_u16(bar0, REG_CORBRP) } & 0x8000) != 0 {
                set = true;
                break;
            }
            unsafe { stall_us(boot_services, 20) };
        }
        if !set {
            return None;
        }
        unsafe { mmio_write_u16(bar0, REG_CORBRP, 0x0000) };
        let mut clr = false;
        for _ in 0..500 {
            if (unsafe { mmio_read_u16(bar0, REG_CORBRP) } & 0x8000) == 0 {
                clr = true;
                break;
            }
            unsafe { stall_us(boot_services, 20) };
        }
        if !clr {
            return None;
        }

        unsafe {
            mmio_write_u16(bar0, REG_CORBWP, 0);

            mmio_write_u8(bar0, REG_RIRBSIZE, rirb_sel);
            mmio_write_u32(bar0, REG_RIRBLBASE, rirb_phys as u32);
            mmio_write_u32(bar0, REG_RIRBUBASE, (rirb_phys >> 32) as u32);
            mmio_write_u16(bar0, REG_RIRBWP, 0x8000); // RIRBWP zurücksetzen
            mmio_write_u16(bar0, REG_RINTCNT, 0x00FF); // 255 Antworten vor Interrupt (verhindert Throttle in QEMU & PCH)

            fence(Ordering::SeqCst);
            mmio_write_u8(bar0, REG_CORBCTL, 0x02); // CORB DMA Run
            mmio_write_u8(bar0, REG_RIRBCTL, 0x02); // RIRB DMA Run
            stall_us(boot_services, 1_000);
        }

        Some(Self {
            bar0,
            corb: corb_phys as *mut u32,
            rirb: rirb_phys as *const u64,
            corb_entries,
            rirb_entries,
            corb_wp: 0,
            rirb_rp: 0,
        })
    }

    fn send_verb(
        &mut self,
        boot_services: *mut BootServices,
        cad: u8,
        nid: u8,
        verb: u16,
        param: u16,
    ) -> Option<u32> {
        let cmd = ((cad as u32 & 0x0F) << 28)
            | ((nid as u32 & 0x7F) << 20)
            | ((verb as u32 & 0xFFF) << 8)
            | (param as u32 & 0xFFFF);

        let next_wp = (self.corb_wp + 1) % self.corb_entries;
        unsafe {
            write_volatile(self.corb.add(next_wp), cmd);
            flush_cache_range(self.corb.add(next_wp) as *const u8, 4);
            fence(Ordering::SeqCst);
            mmio_write_u16(self.bar0, REG_CORBWP, next_wp as u16);
        }
        self.corb_wp = next_wp;

        // Auf RIRB-Antwort warten (max. 25 ms)
        for _ in 0..500 {
            let wp = (unsafe { mmio_read_u16(self.bar0, REG_RIRBWP) } as usize) % self.rirb_entries;
            if wp != self.rirb_rp {
                let next_rp = (self.rirb_rp + 1) % self.rirb_entries;
                unsafe { flush_cache_range(self.rirb.add(next_rp) as *const u8, 8) };
                let entry = unsafe { read_volatile(self.rirb.add(next_rp)) };
                self.rirb_rp = next_rp;
                // RIRBSTS (Interrupt-/Overrun-Flags) quittieren
                unsafe { mmio_write_u8(self.bar0, REG_RIRBSTS, 0x05) };
                return Some(entry as u32);
            }
            unsafe { stall_us(boot_services, 50) };
        }
        None
    }

    unsafe fn stop(&self) {
        unsafe {
            mmio_write_u8(self.bar0, REG_CORBCTL, 0);
            mmio_write_u8(self.bar0, REG_RIRBCTL, 0);
        }
    }
}

fn choose_ring_size(reg: u8) -> Option<(u8, usize)> {
    let cap = reg >> 4;
    if (cap & 0x04) != 0 {
        Some((0x02, 256))
    } else if (cap & 0x02) != 0 {
        Some((0x01, 16))
    } else if (cap & 0x01) != 0 {
        Some((0x00, 2))
    } else {
        None
    }
}

/// Durchsucht den PCI-Bus nach dem ersten Intel-HDA-Audiocontroller (Klasse `0x04`, Unterklasse `0x03`).
pub fn find_hda_controller() -> Option<HdaPciDevice> {
    for bus in 0..=255u8 {
        for dev in 0..32u8 {
            let id0 = pci_read_u32(bus, dev, 0, 0x00);
            if (id0 & 0xFFFF) == 0xFFFF {
                continue;
            }
            let header_type = ((pci_read_u32(bus, dev, 0, 0x0C) >> 16) & 0xFF) as u8;
            let max_func = if (header_type & 0x80) != 0 { 8 } else { 1 };
            for func in 0..max_func {
                let id = pci_read_u32(bus, dev, func, 0x00);
                let vendor_id = (id & 0xFFFF) as u16;
                if vendor_id == 0xFFFF {
                    continue;
                }
                let device_id = ((id >> 16) & 0xFFFF) as u16;
                let class_reg = pci_read_u32(bus, dev, func, 0x08);
                let class = ((class_reg >> 24) & 0xFF) as u8;
                let subclass = ((class_reg >> 16) & 0xFF) as u8;

                if class == 0x04 && subclass == 0x03 {
                    let bar0_low = pci_read_u32(bus, dev, func, 0x10);
                    let mut bar0 = (bar0_low & !0x0F) as u64;
                    if (bar0_low & 0x06) == 0x04 {
                        let bar0_high = pci_read_u32(bus, dev, func, 0x14);
                        bar0 |= (bar0_high as u64) << 32;
                    }
                    return Some(HdaPciDevice {
                        bus,
                        dev,
                        func,
                        vendor_id,
                        device_id,
                        bar0,
                    });
                }
            }
        }
    }
    None
}

fn pci_config_addr(bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
    0x8000_0000
        | ((bus as u32) << 16)
        | ((dev as u32 & 0x1F) << 11)
        | ((func as u32 & 0x07) << 8)
        | ((offset as u32) & 0xFC)
}

fn pci_read_u32(bus: u8, dev: u8, func: u8, offset: u8) -> u32 {
    let addr = pci_config_addr(bus, dev, func, offset);
    unsafe {
        outl(PCI_CONFIG_ADDR, addr);
        inl(PCI_CONFIG_DATA)
    }
}

fn pci_read_u8(bus: u8, dev: u8, func: u8, offset: u8) -> u8 {
    let val = pci_read_u32(bus, dev, func, offset);
    let shift = ((offset & 3) * 8) as u32;
    ((val >> shift) & 0xFF) as u8
}

fn pci_write_u8(bus: u8, dev: u8, func: u8, offset: u8, value: u8) {
    let aligned = offset & 0xFC;
    let shift = ((offset & 3) * 8) as u32;
    let mask = !(0xFFu32 << shift);
    let cur = pci_read_u32(bus, dev, func, aligned);
    let next = (cur & mask) | ((value as u32) << shift);
    let addr = pci_config_addr(bus, dev, func, aligned);
    unsafe {
        outl(PCI_CONFIG_ADDR, addr);
        outl(PCI_CONFIG_DATA, next);
    }
}

fn pci_read_u16(bus: u8, dev: u8, func: u8, offset: u8) -> u16 {
    let val = pci_read_u32(bus, dev, func, offset);
    let shift = ((offset & 2) * 8) as u32;
    ((val >> shift) & 0xFFFF) as u16
}

fn pci_write_u16(bus: u8, dev: u8, func: u8, offset: u8, value: u16) {
    let aligned = offset & 0xFC;
    let shift = ((offset & 2) * 8) as u32;
    let mask = !(0xFFFFu32 << shift);
    let cur = pci_read_u32(bus, dev, func, aligned);
    let next = (cur & mask) | ((value as u32) << shift);
    let addr = pci_config_addr(bus, dev, func, aligned);
    unsafe {
        outl(PCI_CONFIG_ADDR, addr);
        outl(PCI_CONFIG_DATA, next);
    }
}

#[inline]
unsafe fn outl(port: u16, value: u32) {
    unsafe {
        asm!("out dx, eax", in("dx") port, in("eax") value, options(nomem, nostack, preserves_flags));
    }
}

#[inline]
unsafe fn inl(port: u16) -> u32 {
    let value: u32;
    unsafe {
        asm!("in eax, dx", out("eax") value, in("dx") port, options(nomem, nostack, preserves_flags));
    }
    value
}

#[inline]
unsafe fn mmio_read_u8(base: usize, offset: usize) -> u8 {
    unsafe { read_volatile((base + offset) as *const u8) }
}

#[inline]
unsafe fn mmio_write_u8(base: usize, offset: usize, value: u8) {
    unsafe { write_volatile((base + offset) as *mut u8, value) };
}

#[inline]
unsafe fn mmio_read_u16(base: usize, offset: usize) -> u16 {
    unsafe { read_volatile((base + offset) as *const u16) }
}

#[inline]
unsafe fn mmio_write_u16(base: usize, offset: usize, value: u16) {
    unsafe { write_volatile((base + offset) as *mut u16, value) };
}

#[inline]
unsafe fn mmio_read_u32(base: usize, offset: usize) -> u32 {
    unsafe { read_volatile((base + offset) as *const u32) }
}

#[inline]
unsafe fn mmio_write_u32(base: usize, offset: usize, value: u32) {
    unsafe { write_volatile((base + offset) as *mut u32, value) };
}

/// Schreibt Cachelines des Bereichs per `clflush` zurück in den Hauptspeicher
/// (wichtig für DMA-Kohärenz auf realen Intel-PCH-Controllern).
unsafe fn flush_cache_range(ptr: *const u8, len: usize) {
    const LINE: usize = 64;
    let start = (ptr as usize) & !(LINE - 1);
    let end = (ptr as usize).saturating_add(len);
    let mut addr = start;
    while addr < end {
        unsafe {
            asm!("clflush [{0}]", in(reg) addr, options(nostack, preserves_flags));
        }
        addr = addr.saturating_add(LINE);
    }
    unsafe {
        asm!("mfence", options(nostack, preserves_flags));
    }
}
