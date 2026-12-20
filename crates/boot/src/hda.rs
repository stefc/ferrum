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
use crate::uefi::{allocate_dma_pages, allocate_pages_any, free_dma_pages, stall_us, BootServices};
use ferrum_common::audio_dt::{Song, CHANNELS, SAMPLE_RATE};

/// 4-Block-Ringpuffer: je 500 ms bei 48 kHz Stereo 16-Bit (= 96.000 Bytes), gesamt 2.000 ms.
/// Dadurch bleibt beim Nachfüllen stets mindestens 1.000 ms Sicherheitsabstand zu `LPIB`.
const RING_BLOCKS: usize = 4;
const RING_BLOCK_FRAMES: usize = SAMPLE_RATE / 2;
const RING_BLOCK_SAMPLES: usize = RING_BLOCK_FRAMES * CHANNELS;
const RING_BLOCK_BYTES: usize = RING_BLOCK_SAMPLES * 2;
const RING_TOTAL_BYTES: usize = RING_BLOCK_BYTES * RING_BLOCKS;

/// Feingranulares Software-Pumping in 8 Teilscheiben pro 500-ms-Block
/// (3.000 Stereo-Frames = 62,5 ms = 12.000 Bytes).
const SUB_SLICES_PER_BLOCK: usize = 8;
const SUB_SLICE_FRAMES: usize = RING_BLOCK_FRAMES / SUB_SLICES_PER_BLOCK;
const SUB_SLICE_SAMPLES: usize = SUB_SLICE_FRAMES * CHANNELS;
const SUB_SLICE_BYTES: usize = SUB_SLICE_SAMPLES * 2;
const SUB_SLICES_PER_PUMP: usize = 2;
/// MMIO-Drosselintervall für `SD_LPIB`-Abfragen, wenn kein freier Block vorliegt (5 ms).
const LPIB_POLL_INTERVAL_US: u64 = 5_000;

/// Maximale Anzahl gespeicherter PCI-HDA-Controller für Diagnose und Auswahl.
pub const MAX_HDA_DEVICES: usize = 4;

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
const REG_ICOI: usize = 0x60;
const REG_ICII: usize = 0x64;
const REG_ICIS: usize = 0x68;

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
            (0x8086, 0x0A0C) | (0x8086, 0x0C0C) | (0x8086, 0x0D0C) => {
                "Intel Haswell HDMI Display Audio"
            }
            (0x8086, 0x160C) => "Intel Broadwell HDMI Display Audio",
            (0x8086, 0x293E) => "Intel ICH9 HDA (QEMU)",
            (0x8086, 0x2668) => "Intel ICH6 HDA (QEMU)",
            _ => "Generischer Intel-HDA-Controller",
        }
    }

    pub fn is_hdmi_audio(&self) -> bool {
        matches!(
            (self.vendor_id, self.device_id),
            (0x8086, 0x0A0C) | (0x8086, 0x0C0C) | (0x8086, 0x0D0C) | (0x8086, 0x160C)
        )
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
    pub all_pci: [Option<HdaPciDevice>; MAX_HDA_DEVICES],
    pub pci_count: usize,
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
    pub dbg_pci_cmd: u16,
    pub dbg_pmcsr: u16,
    pub dbg_gctl: u32,
    pub dbg_corbctl: u8,
    pub dbg_rirbctl: u8,
    pub dbg_corbsize: u8,
    pub dbg_rirbsize: u8,
    pub dbg_ic_vid: u32,
    pub used_immediate: bool,
    pub dac_count: u8,
    pub pin_count: u8,
    pub calibrated_tsc_hz: u64,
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
    Streaming { init_us: u64, first_block_us: u64 },
}

/// Nicht-blockierender Intel-HDA-Ring-DMA-Hintergrundplayer für den prozeduralen
/// Song `audio_dt::Song`.
///
/// Da UEFI keine präemptiven Threads bereitstellt, spielt der HDA-Controller den
/// zyklischen 4×500-ms-PCM-Ringpuffer autonom per DMA ab, während die CPU über
/// `pump()` die jeweils verlassenen Blöcke in 62,5-ms-Teilscheiben nachfüttert.
pub struct BackgroundAudio {
    sd_base: usize,
    pcm_phys: u64,
    song: *mut Song,
    write_block: usize,
    write_slice: usize,
    primed_blocks: usize,
    refill_count: u64,
    active: bool,
    pub last_render_us: u64,
    pub max_render_us: u64,
    pub max_gap_ms: u64,
    pub underrun_count: u64,
    last_pump_tsc: u64,
    next_lpib_poll_tsc: u64,
    tsc_hz: u64,
}

impl BackgroundAudio {
    /// Liest den aktuellen `RDTSC`-Zähler.
    #[inline]
    fn rdtsc() -> u64 {
        #[cfg(target_arch = "x86_64")]
        {
            unsafe { core::arch::x86_64::_rdtsc() }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            0
        }
    }

    #[inline]
    fn ticks_to_ms(&self, ticks: u64) -> u64 {
        if self.tsc_hz == 0 {
            return 0;
        }
        ((ticks as u128).saturating_mul(1000) / self.tsc_hz as u128) as u64
    }

    #[inline]
    fn ticks_to_us(ticks: u64, tsc_hz: u64) -> u64 {
        if tsc_hz == 0 {
            return 0;
        }
        ((ticks as u128).saturating_mul(1_000_000) / tsc_hz as u128) as u64
    }

    /// Kalibrierte TSC-Frequenz in Hz (`0`, falls nicht verfügbar).
    #[inline]
    #[allow(dead_code)]
    pub fn tsc_hz(&self) -> u64 {
        self.tsc_hz
    }

    /// Initialisiert Intel HDA, kalibriert optional `tsc_hz` überlappt während des
    /// `AFG -> D0`-Waits (`10 ms`), rendert initial nur Block `0` (`500 ms` ab
    /// `seek_initial_hit()`) und startet sofort die zyklische DMA-Wiedergabe.
    ///
    /// # Safety
    /// `boot_services` muss vor `ExitBootServices` gültig sein.
    pub unsafe fn start(
        boot_services: *mut BootServices,
        mut tsc_hz: u64,
    ) -> (ChimeReport, Option<Self>) {
        let init_start_tsc = Self::rdtsc();
        let mut report = ChimeReport {
            pci: None,
            all_pci: [None; MAX_HDA_DEVICES],
            pci_count: 0,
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
            dbg_pci_cmd: 0,
            dbg_pmcsr: 0,
            dbg_gctl: 0,
            dbg_corbctl: 0,
            dbg_rirbctl: 0,
            dbg_corbsize: 0,
            dbg_rirbsize: 0,
            dbg_ic_vid: 0,
            used_immediate: false,
            dac_count: 0,
            pin_count: 0,
            calibrated_tsc_hz: tsc_hz,
            status: ChimeStatus::ControllerNotFound,
        };

        let (all_pci, pci_count) = find_all_hda_controllers();
        report.all_pci = all_pci;
        report.pci_count = pci_count;
        let Some(dev) = choose_best_hda_controller(&all_pci[..pci_count]) else {
            return (report, None);
        };
        report.pci = Some(dev);

        if dev.bar0 == 0 || dev.bar0 > 0xFFFF_FFFF_FFFF_0000 {
            report.status = ChimeStatus::InvalidBar;
            return (report, None);
        }

        // PCI Power-Management prüfen und Controller ggf. aus D3hot nach D0 wecken.
        let pmcsr = unsafe { ensure_pci_power_d0(boot_services, &dev) };
        report.dbg_pmcsr = pmcsr;

        // PCI Memory Space (Bit 1) & Bus Master (Bit 2) aktivieren.
        let cmd = pci_read_u16(dev.bus, dev.dev, dev.func, 0x04);
        pci_write_u16(dev.bus, dev.dev, dev.func, 0x04, cmd | 0x0006);
        report.dbg_pci_cmd = pci_read_u16(dev.bus, dev.dev, dev.func, 0x04);

        // Intel PCH: TCSEL auf TC0 setzen (DMA-Kohärenz).
        if dev.vendor_id == 0x8086 {
            let tcsel = pci_read_u8(dev.bus, dev.dev, dev.func, 0x44);
            pci_write_u8(dev.bus, dev.dev, dev.func, 0x44, tcsel & !0x07);
        }

        let Some(ctrl_page) = (unsafe { allocate_dma_pages(boot_services, 1) }) else {
            report.status = ChimeStatus::DmaAllocFailed;
            return (report, None);
        };

        // Ringpuffer: 2 × 500 ms Stereo 16-Bit @ 48 kHz = 192.000 Bytes (= 47 Seiten).
        let pcm_pages = RING_TOTAL_BYTES.div_ceil(4096);
        let Some(pcm_phys) = (unsafe { allocate_dma_pages(boot_services, pcm_pages) }) else {
            unsafe { free_dma_pages(boot_services, ctrl_page, 1) };
            report.status = ChimeStatus::DmaAllocFailed;
            return (report, None);
        };

        // `Song`-Instanz (~13 KiB) direkt in eigenen Pages anlegen (niemals auf UEFI-Stack!).
        let song_pages = core::mem::size_of::<Song>().div_ceil(4096);
        let Some(song_addr) = (unsafe { allocate_pages_any(boot_services, song_pages) }) else {
            unsafe {
                free_dma_pages(boot_services, pcm_phys, pcm_pages);
                free_dma_pages(boot_services, ctrl_page, 1);
            }
            report.status = ChimeStatus::DmaAllocFailed;
            return (report, None);
        };
        let song_ptr = song_addr as *mut Song;
        unsafe { Song::init_in_place(song_ptr) };

        let bar0 = dev.bar0 as usize;
        if !(unsafe { reset_controller(boot_services, bar0) }) {
            unsafe { capture_hda_debug(bar0, &mut report) };
            report.status = ChimeStatus::ResetFailed;
            unsafe {
                free_dma_pages(boot_services, pcm_phys, pcm_pages);
                free_dma_pages(boot_services, ctrl_page, 1);
            }
            return (report, None);
        }

        let statests = unsafe { mmio_read_u16(bar0, REG_STATESTS) };
        report.statests = statests;
        if statests == 0 {
            unsafe { capture_hda_debug(bar0, &mut report) };
            report.status = ChimeStatus::NoCodecFound;
            unsafe {
                free_dma_pages(boot_services, pcm_phys, pcm_pages);
                free_dma_pages(boot_services, ctrl_page, 1);
            }
            return (report, None);
        }

        let corb_phys = ctrl_page;
        let rirb_phys = ctrl_page + 1024;
        let bdl_phys = ctrl_page + 3072;
        unsafe { flush_cache_range(ctrl_page as *const u8, 4096) };
        let Some(mut ring) = (unsafe { CorbRirb::init(boot_services, bar0, corb_phys, rirb_phys) })
        else {
            unsafe { capture_hda_debug(bar0, &mut report) };
            report.status = ChimeStatus::CorbRirbFailed;
            unsafe {
                free_dma_pages(boot_services, pcm_phys, pcm_pages);
                free_dma_pages(boot_services, ctrl_page, 1);
            }
            return (report, None);
        };

        // Cirrus-Codec (MacBook) bevorzugen, sonst ersten gefundenen Codec wählen.
        let mut chosen_cad: Option<u8> = None;
        let mut chosen_vendor = 0u32;
        let mut fallback_cad: Option<u8> = None;
        let mut fallback_vendor = 0u32;
        for cad in 0..15u8 {
            if (statests & (1u16 << cad)) == 0 {
                continue;
            }
            let mut vid = ring
                .send_verb(boot_services, cad, 0, 0xF00, 0x00)
                .unwrap_or(0);
            // Diagnose & Fallback: Wenn CORB/RIRB auf Wildcat Point-LP (A1502) nicht
            // antwortet, Immediate Command (ICOI/ICII/ICIS) testen und ggf. nutzen.
            if vid == 0 {
                if let Some(ic_vid) = immediate_verb(boot_services, bar0, cad, 0, 0xF00, 0x00) {
                    report.dbg_ic_vid = ic_vid;
                    if ic_vid != 0 {
                        vid = ic_vid;
                        ring.use_immediate = true;
                        report.used_immediate = true;
                    }
                }
            }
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
                capture_hda_debug(bar0, &mut report);
                ring.stop();
                free_dma_pages(boot_services, pcm_phys, pcm_pages);
                free_dma_pages(boot_services, ctrl_page, 1);
            }
            report.status = ChimeStatus::NoCodecFound;
            return (report, None);
        };
        let vendor_id = if chosen_cad.is_some() {
            chosen_vendor
        } else {
            fallback_vendor
        };
        report.codec_addr = Some(cad);
        report.codec_vendor_id = vendor_id;

        let (afg_nid, w_start, w_count, dac_count, pin_count, measured_tsc_hz) =
            configure_codec(boot_services, &mut ring, cad, vendor_id, tsc_hz);
        if tsc_hz == 0 && measured_tsc_hz > 0 {
            tsc_hz = measured_tsc_hz;
        }
        report.calibrated_tsc_hz = tsc_hz;
        report.afg_nid = afg_nid;
        report.w_start = w_start;
        report.w_count = w_count;
        report.dac_count = dac_count;
        report.pin_count = pin_count;
        unsafe { capture_hda_debug(bar0, &mut report) };

        if dac_count == 0 {
            unsafe {
                ring.stop();
                free_dma_pages(boot_services, pcm_phys, pcm_pages);
                free_dma_pages(boot_services, ctrl_page, 1);
            }
            report.status = ChimeStatus::NoDacConfigured;
            return (report, None);
        }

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
            return (report, None);
        }
        let sd_base = bar0 + 0x80 + iss * 0x20;

        // Early-DMA-Start: Einstieg bei 105 ms (4 ms vor erstem Schlag), initial nur Block 0
        // (500 ms) rendern und Blöcke 1..3 nullen, damit `DMA RUN` sofort anlaufen kann.
        let t0 = Self::rdtsc();
        unsafe { (*song_ptr).seek_initial_hit() };
        let pcm_block0 =
            unsafe { core::slice::from_raw_parts_mut(pcm_phys as *mut i16, RING_BLOCK_SAMPLES) };
        unsafe { (*song_ptr).render(pcm_block0) };
        unsafe {
            core::ptr::write_bytes(
                (pcm_phys + RING_BLOCK_BYTES as u64) as *mut u8,
                0,
                RING_BLOCK_BYTES * (RING_BLOCKS - 1),
            );
            flush_cache_range(pcm_phys as *const u8, RING_TOTAL_BYTES);
        }
        fence(Ordering::SeqCst);
        let first_block_us = Self::ticks_to_us(Self::rdtsc().wrapping_sub(t0), tsc_hz);

        // Stream stoppen & zurücksetzen, dann zyklischen 4-Block-BDL starten.
        unsafe {
            mmio_write_u32(sd_base, SD_CTL, 0);
            mmio_write_u32(sd_base, SD_CTL, 0x01);
        }
        let mut ok = false;
        for _ in 0..500 {
            if (unsafe { mmio_read_u32(sd_base, SD_CTL) } & 0x01) != 0 {
                ok = true;
                break;
            }
            unsafe { stall_us(boot_services, 10) };
        }
        if !ok {
            report.status = ChimeStatus::StreamResetFailed;
            return (report, None);
        }
        unsafe { mmio_write_u32(sd_base, SD_CTL, 0x00) };
        ok = false;
        for _ in 0..500 {
            if (unsafe { mmio_read_u32(sd_base, SD_CTL) } & 0x01) == 0 {
                ok = true;
                break;
            }
            unsafe { stall_us(boot_services, 10) };
        }
        if !ok {
            report.status = ChimeStatus::StreamResetFailed;
            return (report, None);
        }

        unsafe { mmio_write_u8(sd_base, SD_STS, 0x1C) };
        let bdl = bdl_phys as *mut BdlEntry;
        unsafe {
            for b in 0..RING_BLOCKS {
                write_volatile(
                    bdl.add(b),
                    BdlEntry {
                        addr: pcm_phys + (b * RING_BLOCK_BYTES) as u64,
                        len: RING_BLOCK_BYTES as u32,
                        ioc: 0,
                    },
                );
            }
            flush_cache_range(bdl_phys as *const u8, RING_BLOCKS * 16);
        }
        fence(Ordering::SeqCst);

        unsafe {
            mmio_write_u32(sd_base, SD_BDPL, bdl_phys as u32);
            mmio_write_u32(sd_base, SD_BDPU, (bdl_phys >> 32) as u32);
            mmio_write_u32(sd_base, SD_CBL, RING_TOTAL_BYTES as u32);
            mmio_write_u16(sd_base, SD_LVI, (RING_BLOCKS - 1) as u16);
            mmio_write_u16(sd_base, SD_FMT, HDA_FMT_48K_16BIT_STEREO);
            fence(Ordering::SeqCst);
            // Stream-Tag 1 + RUN setzen -> ab hier läuft DMA eigenständig im Hintergrund.
            mmio_write_u32(sd_base, SD_CTL, (HDA_STREAM_TAG << 20) | 0x02);
        }

        let start_tsc = Self::rdtsc();
        let init_us = Self::ticks_to_us(start_tsc.wrapping_sub(init_start_tsc), tsc_hz);
        report.status = ChimeStatus::Streaming {
            init_us,
            first_block_us,
        };
        (
            report,
            Some(Self {
                sd_base,
                pcm_phys,
                song: song_ptr,
                write_block: 1,
                write_slice: 0,
                primed_blocks: 1,
                refill_count: 1,
                active: true,
                last_render_us: first_block_us,
                max_render_us: first_block_us / SUB_SLICES_PER_BLOCK as u64,
                max_gap_ms: 0,
                underrun_count: 0,
                last_pump_tsc: start_tsc,
                next_lpib_poll_tsc: start_tsc,
                tsc_hz,
            }),
        )
    }

    /// Kooperatives Nachfüttern des 4×500-ms-DMA-Ringpuffers in 62,5-ms-Teilscheiben
    /// (`3.000` Stereo-Frames = `12.000` Bytes) mit MMIO-Drossel (`~5 ms`).
    pub fn pump(&mut self) {
        if !self.active {
            return;
        }
        let now = Self::rdtsc();
        let gap_ms = self.ticks_to_ms(now.wrapping_sub(self.last_pump_tsc));
        if gap_ms > self.max_gap_ms {
            self.max_gap_ms = gap_ms;
        }
        if gap_ms >= 1000 {
            self.underrun_count = self.underrun_count.saturating_add(1);
        }

        // MMIO-Drossel: Wenn zuletzt kein freier Block vorlag, `SD_LPIB` höchstens alle ~5 ms pollen.
        if self.tsc_hz > 0 && now < self.next_lpib_poll_tsc {
            return;
        }

        let lpib = unsafe { mmio_read_u32(self.sd_base, SD_LPIB) } as usize;
        let playing_block = (lpib / RING_BLOCK_BYTES) % RING_BLOCKS;
        let next_block = (playing_block + 1) % RING_BLOCKS;

        let is_blocked = |write_block: usize, primed_blocks: usize| {
            if primed_blocks < RING_BLOCKS {
                write_block == playing_block
            } else {
                write_block == playing_block || write_block == next_block
            }
        };

        if is_blocked(self.write_block, self.primed_blocks) {
            if self.tsc_hz > 0 {
                let interval_ticks = self
                    .tsc_hz
                    .saturating_mul(LPIB_POLL_INTERVAL_US)
                    .wrapping_div(1_000_000);
                self.next_lpib_poll_tsc = now.wrapping_add(interval_ticks);
            }
            self.last_pump_tsc = now;
            return;
        }

        // Bei >= 2 freien Blöcken (oder beim initialen Priming) automatisches Catch-up erlauben.
        let free_blocks = if self.primed_blocks < RING_BLOCKS {
            RING_BLOCKS - self.primed_blocks
        } else {
            (playing_block + RING_BLOCKS - self.write_block) % RING_BLOCKS
        };
        let budget_slices = if free_blocks >= 2 {
            SUB_SLICES_PER_BLOCK
        } else {
            SUB_SLICES_PER_PUMP
        };

        for _ in 0..budget_slices {
            if is_blocked(self.write_block, self.primed_blocks) {
                break;
            }
            let byte_off = self.write_block * RING_BLOCK_BYTES + self.write_slice * SUB_SLICE_BYTES;
            let dst_ptr = (self.pcm_phys + byte_off as u64) as *mut i16;
            let dst = unsafe { core::slice::from_raw_parts_mut(dst_ptr, SUB_SLICE_SAMPLES) };

            let t0 = Self::rdtsc();
            unsafe { (*self.song).render(dst) };
            unsafe { flush_cache_range(dst_ptr as *const u8, SUB_SLICE_BYTES) };
            fence(Ordering::SeqCst);
            let dt_us = Self::ticks_to_us(Self::rdtsc().wrapping_sub(t0), self.tsc_hz);
            self.last_render_us = dt_us;
            if dt_us > self.max_render_us {
                self.max_render_us = dt_us;
            }
            if dt_us >= 62_500 {
                self.underrun_count = self.underrun_count.saturating_add(1);
            }

            self.write_slice += 1;
            if self.write_slice == SUB_SLICES_PER_BLOCK {
                self.write_slice = 0;
                self.write_block = (self.write_block + 1) % RING_BLOCKS;
                if self.primed_blocks < RING_BLOCKS {
                    self.primed_blocks += 1;
                }
                self.refill_count = self.refill_count.saturating_add(1);
            }
        }
        self.next_lpib_poll_tsc = Self::rdtsc();
        self.last_pump_tsc = self.next_lpib_poll_tsc;
    }

    /// Aktuelle Hardware-Position `SD_LPIB` im Ringpuffer.
    #[allow(dead_code)]
    pub fn lpib(&self) -> u32 {
        if !self.active {
            return 0;
        }
        unsafe { mmio_read_u32(self.sd_base, SD_LPIB) }
    }

    /// Anzahl der bereits nachgefüllten 500-ms-Hälften.
    #[allow(dead_code)]
    pub fn refills(&self) -> u64 {
        self.refill_count
    }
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
#[allow(dead_code)]
pub unsafe fn detect_and_play_chime(boot_services: *mut BootServices) -> ChimeReport {
    let mut report = ChimeReport {
        pci: None,
        all_pci: [None; MAX_HDA_DEVICES],
        pci_count: 0,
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
        dbg_pci_cmd: 0,
        dbg_pmcsr: 0,
        dbg_gctl: 0,
        dbg_corbctl: 0,
        dbg_rirbctl: 0,
        dbg_corbsize: 0,
        dbg_rirbsize: 0,
        dbg_ic_vid: 0,
        used_immediate: false,
        dac_count: 0,
        pin_count: 0,
        calibrated_tsc_hz: 0,
        status: ChimeStatus::ControllerNotFound,
    };

    let (all_pci, pci_count) = find_all_hda_controllers();
    report.all_pci = all_pci;
    report.pci_count = pci_count;
    let Some(dev) = choose_best_hda_controller(&all_pci[..pci_count]) else {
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

    let (afg_nid, w_start, w_count, dac_count, pin_count, _) =
        configure_codec(boot_services, &mut ring, cad, vendor_id, 1);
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
    tsc_hz: u64,
) -> (u8, u8, u8, u8, u8, u64) {
    let Some(root_sub) = ring.send_verb(boot_services, cad, 0, 0xF00, 0x04) else {
        return (0xFE, 0, 0, 0, 0, tsc_hz);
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
        return (0xFD, fg_start, fg_count, 0, 0, tsc_hz);
    };

    // Audio Function Group in D0 (aktiv) versetzen und den 10-ms-Power-Up-Wait
    // überlappt für die TSC-Kalibrierung nutzen (falls noch nicht kalibriert).
    let _ = ring.send_verb(boot_services, cad, afg_nid, 0x705, 0x00);
    let measured_tsc_hz = if tsc_hz == 0 {
        let t0 = BackgroundAudio::rdtsc();
        unsafe { stall_us(boot_services, 10_000) };
        let delta = BackgroundAudio::rdtsc().wrapping_sub(t0);
        if delta >= 10_000 {
            delta.saturating_mul(100)
        } else {
            0
        }
    } else {
        unsafe { stall_us(boot_services, 10_000) };
        tsc_hz
    };

    // MacBook Pro A1278 / A1425 (Cirrus Logic CS4206/CS4207):
    // Interne Lautsprecher- und Kopfhörer-Endstufen hängen an GPIO1 (0x02), GPIO2 (0x04) & GPIO3 (0x08).
    // (MBP8,1/9,2 nutzt i. d. R. 0x0A, manche Varianten 0x0C; 0x0E deckt beide ab.)
    if matches!(vendor_id, CODEC_CS4206 | CODEC_CS4207) {
        let verbs = [
            (afg_nid, 0x716, 0x0E), // GPIO Enable Mask
            (afg_nid, 0x717, 0x0E), // GPIO Direction (Out)
            (afg_nid, 0x715, 0x0E), // GPIO Data (High)
        ];
        ring.send_verbs_batch(boot_services, cad, &verbs);
    } else if vendor_id == CODEC_CS4208 {
        // MacBook Pro A1502 (Cirrus Logic CS4208, MBP11,1 / MBP12,1):
        // Lautsprecher-Endstufe hängt laut ALSA `mbp11`/`gpio0`-Fixup an GPIO0 (0x01).
        let verbs = [
            (afg_nid, 0x716, 0x01), // GPIO Enable Mask
            (afg_nid, 0x717, 0x01), // GPIO Direction (Out)
            (afg_nid, 0x715, 0x01), // GPIO Data (High)
        ];
        ring.send_verbs_batch(boot_services, cad, &verbs);
    }

    let Some(sub_nodes) = ring.send_verb(boot_services, cad, afg_nid, 0xF00, 0x04) else {
        return (afg_nid, 0xFF, 0, 0, 0, measured_tsc_hz);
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
                // Stream-Tag 1, Kanal 0 + Format 48 kHz, 16-Bit, Stereo gebündelt senden
                let verbs = [
                    (nid, 0x706, (HDA_STREAM_TAG << 4) as u16),
                    (nid, 0x200, HDA_FMT_48K_16BIT_STEREO),
                ];
                ring.send_verbs_batch(boot_services, cad, &verbs);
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
                let mut batch = [(0u8, 0u16, 0u16); 3];
                let mut b_len = 0usize;
                batch[b_len] = (nid, 0x707, pin_ctl);
                b_len += 1;

                // Verbindung auf ersten gültigen Eingang (Index 0) sicherstellen, falls MUX vorhanden.
                if let Some(conn_len) = ring.send_verb(boot_services, cad, nid, 0xF00, 0x0E) {
                    if (conn_len & 0x7F) > 1 {
                        batch[b_len] = (nid, 0x701, 0x00);
                        b_len += 1;
                    }
                }

                // EAPD aktivieren, falls vorhanden
                if (pin_caps & (1 << 16)) != 0 {
                    batch[b_len] = (nid, 0x70C, 0x02);
                    b_len += 1;
                }
                ring.send_verbs_batch(boot_services, cad, &batch[..b_len]);
                if has_out_amp {
                    unmute_out_amp(boot_services, ring, cad, nid);
                }
                pin_count = pin_count.saturating_add(1);
            }
            _ => {}
        }
    }

    (
        afg_nid,
        w_start,
        w_count,
        dac_count,
        pin_count,
        measured_tsc_hz,
    )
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
    // CORB/RIRB stoppen und auf echten Stillstand der DMA-Bits warten.
    unsafe {
        mmio_write_u8(bar0, REG_CORBCTL, 0);
        mmio_write_u8(bar0, REG_RIRBCTL, 0);
    }
    for _ in 0..500 {
        let c = unsafe { mmio_read_u8(bar0, REG_CORBCTL) };
        let r = unsafe { mmio_read_u8(bar0, REG_RIRBCTL) };
        if (c & 0x02) == 0 && (r & 0x02) == 0 {
            break;
        }
        unsafe { stall_us(boot_services, 20) };
    }
    // Altes STATESTS vor dem Reset löschen (W1C), damit keine EFI-Altlasten übrig bleiben.
    unsafe {
        mmio_write_u16(bar0, REG_STATESTS, 0x7FFF);
        mmio_write_u32(bar0, REG_GCTL, 0);
    }
    let mut down = false;
    for _ in 0..5000 {
        if (unsafe { mmio_read_u32(bar0, REG_GCTL) } & 0x01) == 0 {
            down = true;
            break;
        }
        unsafe { stall_us(boot_services, 10) };
    }
    if !down {
        return false;
    }

    unsafe { mmio_write_u32(bar0, REG_GCTL, 0x01) };
    let mut up = false;
    for _ in 0..5000 {
        if (unsafe { mmio_read_u32(bar0, REG_GCTL) } & 0x01) != 0 {
            up = true;
            break;
        }
        unsafe { stall_us(boot_services, 10) };
    }
    if !up {
        return false;
    }

    // Wartezeit für Codec-Enumeration (HDA Spec: mind. 521 µs), dann aktiv auf STATESTS pollen.
    unsafe { stall_us(boot_services, 600) };
    for _ in 0..50 {
        if unsafe { mmio_read_u16(bar0, REG_STATESTS) } != 0 {
            // Kurzer Settle für eventuelle Zweit-Codecs.
            unsafe { stall_us(boot_services, 200) };
            break;
        }
        unsafe { stall_us(boot_services, 200) };
    }
    true
}

/// Liest die wichtigsten HDA-MMIO-Diagnoseregister für das Boot-Log aus.
unsafe fn capture_hda_debug(bar0: usize, report: &mut ChimeReport) {
    report.dbg_gctl = unsafe { mmio_read_u32(bar0, REG_GCTL) };
    report.dbg_corbctl = unsafe { mmio_read_u8(bar0, REG_CORBCTL) };
    report.dbg_rirbctl = unsafe { mmio_read_u8(bar0, REG_RIRBCTL) };
    report.dbg_corbsize = unsafe { mmio_read_u8(bar0, REG_CORBSIZE) };
    report.dbg_rirbsize = unsafe { mmio_read_u8(bar0, REG_RIRBSIZE) };
    report.dbg_corb_rp = unsafe { mmio_read_u16(bar0, REG_CORBRP) };
    report.dbg_corb_wp = unsafe { mmio_read_u16(bar0, REG_CORBWP) };
    report.dbg_rirb_wp = unsafe { mmio_read_u16(bar0, REG_RIRBWP) };
    report.dbg_sts = ((unsafe { mmio_read_u8(bar0, REG_CORBSTS) } as u16) << 8)
        | (unsafe { mmio_read_u8(bar0, REG_RIRBSTS) } as u16);
}

/// Weckt einen PCI-HDA-Controller ggf. über die Power-Management-Capability (`0x01`)
/// aus `D1/D2/D3hot` nach `D0` und liefert den aktuellen `PMCSR`-Wert zurück.
unsafe fn ensure_pci_power_d0(boot_services: *mut BootServices, dev: &HdaPciDevice) -> u16 {
    let status = pci_read_u16(dev.bus, dev.dev, dev.func, 0x06);
    if (status & (1 << 4)) == 0 {
        return 0xFFFF;
    }
    let mut ptr = pci_read_u8(dev.bus, dev.dev, dev.func, 0x34) & 0xFC;
    for _ in 0..48 {
        if ptr == 0 || ptr == 0xFC {
            break;
        }
        let cap_id = pci_read_u8(dev.bus, dev.dev, dev.func, ptr);
        if cap_id == 0x01 {
            let pmcsr = pci_read_u16(dev.bus, dev.dev, dev.func, ptr.wrapping_add(4));
            if (pmcsr & 0x03) != 0 {
                pci_write_u16(
                    dev.bus,
                    dev.dev,
                    dev.func,
                    ptr.wrapping_add(4),
                    pmcsr & !0x03,
                );
                unsafe { stall_us(boot_services, 10_000) };
                return pci_read_u16(dev.bus, dev.dev, dev.func, ptr.wrapping_add(4));
            }
            return pmcsr;
        }
        ptr = pci_read_u8(dev.bus, dev.dev, dev.func, ptr.wrapping_add(1)) & 0xFC;
    }
    0xFFFF
}

/// Sendet ein einzelnes HDA-Codec-Verb über das Immediate-Command-Interface (`ICOI/ICII/ICIS`).
/// Dient als Diagnose und Fallback, falls CORB/RIRB auf einem PCH-Controller hängt.
fn immediate_verb(
    boot_services: *mut BootServices,
    bar0: usize,
    cad: u8,
    nid: u8,
    verb: u16,
    param: u16,
) -> Option<u32> {
    let cmd = ((cad as u32 & 0x0F) << 28)
        | ((nid as u32 & 0x7F) << 20)
        | ((verb as u32 & 0xFFF) << 8)
        | (param as u32 & 0xFFFF);
    let mut ready = false;
    for _ in 0..500 {
        if (unsafe { mmio_read_u16(bar0, REG_ICIS) } & 0x01) == 0 {
            ready = true;
            break;
        }
        unsafe { stall_us(boot_services, 20) };
    }
    if !ready {
        return None;
    }
    unsafe {
        // Vorheriges IRV-Flag (Bit 1) quittieren, Kommando schreiben und ICB (Bit 0) starten.
        mmio_write_u16(bar0, REG_ICIS, 0x02);
        mmio_write_u32(bar0, REG_ICOI, cmd);
        fence(Ordering::SeqCst);
        mmio_write_u16(bar0, REG_ICIS, 0x01);
    }
    for _ in 0..500 {
        let icis = unsafe { mmio_read_u16(bar0, REG_ICIS) };
        if (icis & 0x02) != 0 && (icis & 0x01) == 0 {
            let resp = unsafe { mmio_read_u32(bar0, REG_ICII) };
            unsafe { mmio_write_u16(bar0, REG_ICIS, 0x02) };
            return Some(resp);
        }
        unsafe { stall_us(boot_services, 50) };
    }
    None
}

struct CorbRirb {
    bar0: usize,
    corb: *mut u32,
    rirb: *const u64,
    corb_entries: usize,
    rirb_entries: usize,
    corb_wp: usize,
    rirb_rp: usize,
    use_immediate: bool,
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
        }
        for _ in 0..500 {
            let c = unsafe { mmio_read_u8(bar0, REG_CORBCTL) };
            let r = unsafe { mmio_read_u8(bar0, REG_RIRBCTL) };
            if (c & 0x02) == 0 && (r & 0x02) == 0 {
                break;
            }
            unsafe { stall_us(boot_services, 20) };
        }
        unsafe {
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
            use_immediate: false,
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
        if self.use_immediate {
            return immediate_verb(boot_services, self.bar0, cad, nid, verb, param);
        }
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

        // Auf RIRB-Antwort warten (max. 25 ms, feines 5-µs-Polling)
        for _ in 0..5000 {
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
            unsafe { stall_us(boot_services, 5) };
        }
        None
    }

    /// Sendet mehrere reine Set-Verben gebündelt über den CORB-Ring und wartet gemeinsam
    /// auf die zugehörigen RIRB-Antworten.
    fn send_verbs_batch(
        &mut self,
        boot_services: *mut BootServices,
        cad: u8,
        verbs: &[(u8, u16, u16)],
    ) {
        if verbs.is_empty() {
            return;
        }
        if self.use_immediate {
            for &(nid, verb, param) in verbs {
                let _ = immediate_verb(boot_services, self.bar0, cad, nid, verb, param);
            }
            return;
        }
        let mut wp = self.corb_wp;
        for &(nid, verb, param) in verbs {
            let cmd = ((cad as u32 & 0x0F) << 28)
                | ((nid as u32 & 0x7F) << 20)
                | ((verb as u32 & 0xFFF) << 8)
                | (param as u32 & 0xFFFF);
            wp = (wp + 1) % self.corb_entries;
            unsafe {
                write_volatile(self.corb.add(wp), cmd);
                flush_cache_range(self.corb.add(wp) as *const u8, 4);
            }
        }
        unsafe {
            fence(Ordering::SeqCst);
            mmio_write_u16(self.bar0, REG_CORBWP, wp as u16);
        }
        self.corb_wp = wp;

        let mut drained = 0usize;
        for _ in 0..5000 {
            let rirb_wp =
                (unsafe { mmio_read_u16(self.bar0, REG_RIRBWP) } as usize) % self.rirb_entries;
            while self.rirb_rp != rirb_wp && drained < verbs.len() {
                let next_rp = (self.rirb_rp + 1) % self.rirb_entries;
                unsafe { flush_cache_range(self.rirb.add(next_rp) as *const u8, 8) };
                let _ = unsafe { read_volatile(self.rirb.add(next_rp)) };
                self.rirb_rp = next_rp;
                drained += 1;
            }
            if drained >= verbs.len() {
                break;
            }
            unsafe { stall_us(boot_services, 5) };
        }
        unsafe { mmio_write_u8(self.bar0, REG_RIRBSTS, 0x05) };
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

/// Durchsucht den PCI-Bus nach allen Intel-HDA-Audiocontrollern (Klasse `0x04`, Unterklasse `0x03`).
/// Fastpath: Wird bereits auf Bus `0` ein bekannter MacBook-PCH-Controller oder ein analoger
/// Nicht-HDMI-Controller gefunden, entfällt der Scan über Bus `1..=255`.
pub fn find_all_hda_controllers() -> ([Option<HdaPciDevice>; MAX_HDA_DEVICES], usize) {
    let mut found = [None; MAX_HDA_DEVICES];
    let mut count = 0usize;
    let mut bus0_has_analog = false;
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
                    let hda_dev = HdaPciDevice {
                        bus,
                        dev,
                        func,
                        vendor_id,
                        device_id,
                        bar0,
                    };
                    if bus == 0 && (hda_dev.is_known_macbook() || !hda_dev.is_hdmi_audio()) {
                        bus0_has_analog = true;
                    }
                    if count < MAX_HDA_DEVICES {
                        found[count] = Some(hda_dev);
                        count += 1;
                    }
                }
            }
        }
        if bus == 0 && bus0_has_analog {
            break;
        }
    }
    (found, count)
}

/// Bevorzugt bekannte interne MacBook-PCH-Controller (analog, z. B. A1502 `8086:9C20`/`9CA0`)
/// vor Haswell/Broadwell-HDMI-Audio (`00:03.0`, z. B. `8086:0A0C`/`0C0C`/`160C`).
pub fn choose_best_hda_controller(devices: &[Option<HdaPciDevice>]) -> Option<HdaPciDevice> {
    let mut non_hdmi: Option<HdaPciDevice> = None;
    let mut fallback: Option<HdaPciDevice> = None;
    for dev in devices.iter().flatten().copied() {
        if dev.is_known_macbook() {
            return Some(dev);
        }
        if !dev.is_hdmi_audio() && non_hdmi.is_none() {
            non_hdmi = Some(dev);
        }
        if fallback.is_none() {
            fallback = Some(dev);
        }
    }
    non_hdmi.or(fallback)
}

/// Durchsucht den PCI-Bus nach dem besten Intel-HDA-Audiocontroller.
#[allow(dead_code)]
pub fn find_hda_controller() -> Option<HdaPciDevice> {
    let (all, count) = find_all_hda_controllers();
    choose_best_hda_controller(&all[..count])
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
