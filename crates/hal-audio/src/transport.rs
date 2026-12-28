//! Gemeinsamer HDA-MMIO-, CORB/RIRB-, Immediate-Command- und Ring-DMA-Transport.

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

use ferrum_common::{AudioHandoffState, AudioStrategyKind, HalPlatform, PciConfigBus, PcmSource};

use crate::strategy::{
    select_codec_strategy, select_controller_and_strategy, CodecVerbBus, HDA_FMT_48K_16BIT_STEREO,
    HDA_STREAM_TAG,
};

/// 4-Block-Ringpuffer: je 500 ms bei 48 kHz Stereo 16-Bit (= 96.000 Bytes), gesamt 2.000 ms.
pub const RING_BLOCKS: usize = 4;
const SAMPLE_RATE: usize = 48_000;
const CHANNELS: usize = 2;
const RING_BLOCK_FRAMES: usize = SAMPLE_RATE / 2;
const RING_BLOCK_SAMPLES: usize = RING_BLOCK_FRAMES * CHANNELS;
const RING_BLOCK_BYTES: usize = RING_BLOCK_SAMPLES * 2;
const RING_TOTAL_BYTES: usize = RING_BLOCK_BYTES * RING_BLOCKS;

/// Feingranulares Software-Pumping in 8 Teilscheiben pro 500-ms-Block (62,5 ms).
const SUB_SLICES_PER_BLOCK: usize = 8;
const SUB_SLICE_FRAMES: usize = RING_BLOCK_FRAMES / SUB_SLICES_PER_BLOCK;
const SUB_SLICE_SAMPLES: usize = SUB_SLICE_FRAMES * CHANNELS;
const SUB_SLICE_BYTES: usize = SUB_SLICE_SAMPLES * 2;
const SUB_SLICES_PER_PUMP: usize = 2;
const LPIB_POLL_INTERVAL_US: u64 = 5_000;

/// Maximale Anzahl gespeicherter PCI-HDA-Controller für Diagnose und Auswahl.
pub const MAX_HDA_DEVICES: usize = 4;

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

/// Gefundener Intel-HDA-PCI-Controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
            (0x10DE, 0x0AC0) => "Nvidia MCP79 HDA (A1181 / MacBook5,2)",
            (0x8086, 0x27D8) => "Intel ICH7-M HDA (A1181)",
            (0x8086, 0x284B) => "Intel ICH8-M HDA (A1181)",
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
                | (0x10DE, 0x0AC0)
                | (0x8086, 0x27D8)
                | (0x8086, 0x284B)
        )
    }
}

/// Diagnose-Bericht der Audio-HAL-Initialisierung.
#[derive(Clone, Copy, Debug)]
pub struct AudioDiagReport {
    pub pci: Option<HdaPciDevice>,
    pub all_pci: [Option<HdaPciDevice>; MAX_HDA_DEVICES],
    pub pci_count: usize,
    pub strategy: AudioStrategyKind,
    pub strategy_name: &'static str,
    pub statests: u16,
    pub codec_addr: Option<u8>,
    pub codec_vendor_id: u32,
    pub codec_subsystem_id: u32,
    pub afg_nid: u8,
    pub w_start: u8,
    pub w_count: u8,
    pub dbg_corb_rp: u16,
    pub dbg_corb_wp: u16,
    pub dbg_rirb_wp: u16,
    pub dbg_sts: u16,
    pub dbg_pci_cmd: u16,
    pub dbg_pmcsr: u16,
    pub dbg_cgctl: u32,
    pub dbg_cgctl_before: u32,
    pub dbg_devc: u16,
    pub dbg_devc_before: u16,
    pub dbg_pcie_cap: u8,
    pub dbg_gpio_data: u8,
    pub dbg_gctl: u32,
    pub dbg_corbctl: u8,
    pub dbg_rirbctl: u8,
    pub dbg_corbsize: u8,
    pub dbg_rirbsize: u8,
    pub dbg_ic_vid: u32,
    pub dbg_sts_before_ic: u16,
    pub dma_pci_io: bool,
    pub ctrl_cpu_addr: u64,
    pub ctrl_dma_addr: u64,
    pub pcm_cpu_addr: u64,
    pub pcm_dma_addr: u64,
    pub dbg_sd_ctl: u32,
    pub dbg_sd_sts: u8,
    pub initial_lpib_2ms: u32,
    pub used_immediate: bool,
    pub dac_count: u8,
    pub pin_count: u8,
    pub calibrated_tsc_hz: u64,
    pub status: AudioStatus,
}

impl AudioDiagReport {
    /// Erzeugt einen leeren Diagnose-Bericht.
    pub const fn empty(tsc_hz: u64) -> Self {
        Self {
            pci: None,
            all_pci: [None; MAX_HDA_DEVICES],
            pci_count: 0,
            strategy: AudioStrategyKind::None,
            strategy_name: "none",
            statests: 0,
            codec_addr: None,
            codec_vendor_id: 0,
            codec_subsystem_id: 0,
            afg_nid: 0,
            w_start: 0,
            w_count: 0,
            dbg_corb_rp: 0,
            dbg_corb_wp: 0,
            dbg_rirb_wp: 0,
            dbg_sts: 0,
            dbg_pci_cmd: 0,
            dbg_pmcsr: 0,
            dbg_cgctl: 0,
            dbg_cgctl_before: 0,
            dbg_devc: 0,
            dbg_devc_before: 0,
            dbg_pcie_cap: 0,
            dbg_gpio_data: 0,
            dbg_gctl: 0,
            dbg_corbctl: 0,
            dbg_rirbctl: 0,
            dbg_corbsize: 0,
            dbg_rirbsize: 0,
            dbg_ic_vid: 0,
            dbg_sts_before_ic: 0,
            dma_pci_io: false,
            ctrl_cpu_addr: 0,
            ctrl_dma_addr: 0,
            pcm_cpu_addr: 0,
            pcm_dma_addr: 0,
            dbg_sd_ctl: 0,
            dbg_sd_sts: 0,
            initial_lpib_2ms: 0,
            used_immediate: false,
            dac_count: 0,
            pin_count: 0,
            calibrated_tsc_hz: tsc_hz,
            status: AudioStatus::ControllerNotFound,
        }
    }
}

/// Statusergebnis der Audio-HAL-Initialisierung.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioStatus {
    ControllerNotFound,
    InvalidBar,
    DmaAllocFailed,
    ResetFailed,
    NoCodecFound,
    CorbRirbFailed,
    NoOutputStream,
    NoDacConfigured,
    StreamResetFailed,
    Streaming { init_us: u64, first_block_us: u64 },
}

#[repr(C)]
#[derive(Clone, Copy)]
struct BdlEntry {
    addr: u64,
    len: u32,
    ioc: u32,
}

/// Abstrakte Client-Schnittstelle des Audio-HAL für Bootloader und Kernel.
///
/// Spielt jede beliebige [`PcmSource`] über einen zyklischen 4×500-ms-Ringpuffer
/// per DMA ab. Nach dem Bootloader-Handoff kann der Kernel via
/// [`AudioOutput::resume_from_handoff`] nahtlos weiterpumpen.
pub struct AudioOutput {
    sd_base: usize,
    pcm_phys: u64,
    pci_bar0: u64,
    pci_bus: u8,
    pci_dev: u8,
    pci_func: u8,
    write_block: usize,
    write_slice: usize,
    primed_blocks: usize,
    refill_count: u64,
    strategy: AudioStrategyKind,
    volume_q15: u16,
    active: bool,
    pub last_render_us: u64,
    pub max_render_us: u64,
    pub max_gap_ms: u64,
    pub underrun_count: u64,
    last_pump_tsc: u64,
    next_lpib_poll_tsc: u64,
    tsc_hz: u64,
}

impl AudioOutput {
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

    /// Kalibrierte TSC-Frequenz in Hertz (`0` = unbekannt).
    #[inline]
    pub fn tsc_hz(&self) -> u64 {
        self.tsc_hz
    }

    /// Initialisiert den besten HDA-Controller über die passende Strategie, rendert
    /// initial Block `0` (`500 ms`) mit voller Q15-Lautstärke (`32768` = `1.0`),
    /// startet den DMA-Ringpuffer und prüft bis zu `2 ms` lang, ob `SD_LPIB > 0` anläuft.
    pub fn start(
        platform: &mut dyn HalPlatform,
        pci: &mut dyn PciConfigBus,
        source: &mut dyn PcmSource,
        tsc_hz: u64,
    ) -> (AudioDiagReport, Option<Self>) {
        Self::start_with_volume(platform, pci, source, tsc_hz, 32_768)
    }

    /// Wie [`AudioOutput::start`], skaliert alle gerenderten Samples jedoch zusätzlich
    /// mit einem Q15-Festkomma-Gain (`0..=32768`, z. B. aus NVRAM `ChimeVolume`).
    pub fn start_with_volume(
        platform: &mut dyn HalPlatform,
        pci: &mut dyn PciConfigBus,
        source: &mut dyn PcmSource,
        mut tsc_hz: u64,
        volume_q15: u16,
    ) -> (AudioDiagReport, Option<Self>) {
        let volume_q15 = volume_q15.min(32_768);
        let init_start_tsc = platform.read_tsc();
        let mut report = AudioDiagReport::empty(tsc_hz);

        let (all_pci, pci_count) = find_all_hda_controllers(pci);
        report.all_pci = all_pci;
        report.pci_count = pci_count;

        let Some((dev, ctrl_strategy)) = select_controller_and_strategy(&all_pci[..pci_count])
        else {
            return (report, None);
        };
        report.pci = Some(dev);
        report.strategy = ctrl_strategy.kind();
        report.strategy_name = ctrl_strategy.name();

        if dev.bar0 == 0 || dev.bar0 > 0xFFFF_FFFF_FFFF_0000 {
            report.status = AudioStatus::InvalidBar;
            return (report, None);
        }

        ctrl_strategy.prepare_controller(platform, pci, &dev, &mut report);

        platform.set_dma_device(0, dev.bus, dev.dev, dev.func);

        let Some((ctrl_cpu, ctrl_dma)) = platform.alloc_dma_buffer(1) else {
            report.status = AudioStatus::DmaAllocFailed;
            return (report, None);
        };
        let used_pci_io = platform.dma_used_pci_io();

        let pcm_pages = RING_TOTAL_BYTES.div_ceil(4096);
        let Some((pcm_cpu, pcm_dma)) = platform.alloc_dma_buffer(pcm_pages) else {
            platform.free_dma_buffer(ctrl_cpu, ctrl_dma, 1);
            report.status = AudioStatus::DmaAllocFailed;
            return (report, None);
        };
        report.dma_pci_io = used_pci_io && platform.dma_used_pci_io();
        report.ctrl_cpu_addr = ctrl_cpu;
        report.ctrl_dma_addr = ctrl_dma;
        report.pcm_cpu_addr = pcm_cpu;
        report.pcm_dma_addr = pcm_dma;

        let bar0 = platform.mmio_virt(dev.bar0);
        if !(unsafe { reset_controller(platform, bar0) }) {
            unsafe { capture_hda_debug(bar0, &mut report) };
            report.status = AudioStatus::ResetFailed;
            platform.free_dma_buffer(pcm_cpu, pcm_dma, pcm_pages);
            platform.free_dma_buffer(ctrl_cpu, ctrl_dma, 1);
            return (report, None);
        }

        let statests = unsafe { mmio_read_u16(bar0, REG_STATESTS) };
        report.statests = statests;
        if statests == 0 {
            unsafe { capture_hda_debug(bar0, &mut report) };
            report.status = AudioStatus::NoCodecFound;
            platform.free_dma_buffer(pcm_cpu, pcm_dma, pcm_pages);
            platform.free_dma_buffer(ctrl_cpu, ctrl_dma, 1);
            return (report, None);
        }

        let corb_cpu = ctrl_cpu;
        let corb_dma = ctrl_dma;
        let rirb_cpu = ctrl_cpu + 1024;
        let rirb_dma = ctrl_dma + 1024;
        let bdl_cpu = ctrl_cpu + 3072;
        let bdl_dma = ctrl_dma + 3072;
        unsafe { flush_cache_range(ctrl_cpu as *const u8, 4096) };

        let corbrp_self_clear = dev.vendor_id == 0x10DE;
        let Some(mut ring) = (unsafe {
            CorbRirb::init(
                platform,
                bar0,
                corb_cpu,
                corb_dma,
                rirb_cpu,
                rirb_dma,
                corbrp_self_clear,
            )
        }) else {
            unsafe { capture_hda_debug(bar0, &mut report) };
            report.status = AudioStatus::CorbRirbFailed;
            platform.free_dma_buffer(pcm_cpu, pcm_dma, pcm_pages);
            platform.free_dma_buffer(ctrl_cpu, ctrl_dma, 1);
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
            let mut vid = ring.send_verb(platform, cad, 0, 0xF00, 0x00).unwrap_or(0);
            if vid == 0 {
                // Status (z. B. CMEI = Bit 0 in CORBSTS) vor dem Abschalten festhalten.
                report.dbg_sts_before_ic = ((unsafe { mmio_read_u8(bar0, REG_CORBSTS) } as u16)
                    << 8)
                    | (unsafe { mmio_read_u8(bar0, REG_RIRBSTS) } as u16);
                if let Some(ic_vid) = immediate_verb(platform, bar0, cad, 0, 0xF00, 0x00) {
                    report.dbg_ic_vid = ic_vid;
                    if ic_vid != 0 {
                        vid = ic_vid;
                        // HDA-Spec Kap. 3.4: CORB/RIRB müssen im Immediate-Command-Modus
                        // gestoppt sein, sonst konkurrieren RIRB-Writes und CMEI bleibt aktiv.
                        unsafe {
                            ring.stop_and_wait(platform);
                            mmio_write_u8(bar0, REG_CORBSTS, 0x01);
                            mmio_write_u8(bar0, REG_RIRBSTS, 0x05);
                        }
                        ring.use_immediate = true;
                        report.used_immediate = true;
                    }
                }
            }
            if fallback_cad.is_none() {
                fallback_cad = Some(cad);
                fallback_vendor = vid;
            }
            let vid_hi = vid >> 16;
            if vid_hi == 0x1013 {
                chosen_cad = Some(cad);
                chosen_vendor = vid;
                break;
            }
            // Realtek (u. a. MacBook5,2 ALC885/ALC889A) gegenüber unbekannten/HDMI-Codecs bevorzugen.
            if vid_hi == 0x10EC && chosen_cad.is_none() {
                chosen_cad = Some(cad);
                chosen_vendor = vid;
            }
        }

        let Some(cad) = chosen_cad.or(fallback_cad) else {
            unsafe {
                capture_hda_debug(bar0, &mut report);
                ring.stop();
            }
            platform.free_dma_buffer(pcm_cpu, pcm_dma, pcm_pages);
            platform.free_dma_buffer(ctrl_cpu, ctrl_dma, 1);
            report.status = AudioStatus::NoCodecFound;
            return (report, None);
        };
        let vendor_id = if chosen_cad.is_some() {
            chosen_vendor
        } else {
            fallback_vendor
        };
        // HDA-Spec Kap. 7.3.3.31: GET_SUBSYSTEM_ID ist Verb 0xF20 (Param 0x00)
        // auf der Audio Function Group (typ. NID 0x01), nicht GET_PARAMETERS(0xF00, 0x01).
        let subsystem_id = ring.send_verb(platform, cad, 1, 0xF20, 0x00).unwrap_or(0);
        report.codec_addr = Some(cad);
        report.codec_vendor_id = vendor_id;
        report.codec_subsystem_id = subsystem_id;

        // Zweistufige Strategie-Auswahl: Codec-Spezialisierung übersteuert Controller-Fallback.
        let active_strategy = select_codec_strategy(vendor_id, subsystem_id, ctrl_strategy);
        report.strategy = active_strategy.kind();
        report.strategy_name = active_strategy.name();

        let cfg = active_strategy.configure_codec(
            platform,
            &mut ring,
            cad,
            vendor_id,
            subsystem_id,
            tsc_hz,
            &mut report,
        );
        if tsc_hz == 0 && cfg.measured_tsc_hz > 0 {
            tsc_hz = cfg.measured_tsc_hz;
        }
        report.calibrated_tsc_hz = tsc_hz;
        report.afg_nid = cfg.afg_nid;
        report.w_start = cfg.w_start;
        report.w_count = cfg.w_count;
        report.dac_count = cfg.dac_count;
        report.pin_count = cfg.pin_count;
        report.dbg_gpio_data = cfg.gpio_data;
        unsafe { capture_hda_debug(bar0, &mut report) };

        if cfg.dac_count == 0 {
            unsafe { ring.stop() };
            platform.free_dma_buffer(pcm_cpu, pcm_dma, pcm_pages);
            platform.free_dma_buffer(ctrl_cpu, ctrl_dma, 1);
            report.status = AudioStatus::NoDacConfigured;
            return (report, None);
        }

        let gcap = unsafe { mmio_read_u16(bar0, REG_GCAP) };
        let iss = ((gcap >> 8) & 0x0F) as usize;
        let oss = ((gcap >> 12) & 0x0F) as usize;
        if oss == 0 {
            unsafe { ring.stop() };
            platform.free_dma_buffer(pcm_cpu, pcm_dma, pcm_pages);
            platform.free_dma_buffer(ctrl_cpu, ctrl_dma, 1);
            report.status = AudioStatus::NoOutputStream;
            return (report, None);
        }
        let sd_base = bar0 + 0x80 + iss * 0x20;

        // Early-DMA-Start: Block 0 (500 ms) rendern, Blöcke 1..3 nullen.
        let t0 = platform.read_tsc();
        let pcm_block0 =
            unsafe { core::slice::from_raw_parts_mut(pcm_cpu as *mut i16, RING_BLOCK_SAMPLES) };
        source.render_i16(pcm_block0);
        scale_pcm_q15(pcm_block0, volume_q15);
        unsafe {
            core::ptr::write_bytes(
                (pcm_cpu + RING_BLOCK_BYTES as u64) as *mut u8,
                0,
                RING_BLOCK_BYTES * (RING_BLOCKS - 1),
            );
            flush_cache_range(pcm_cpu as *const u8, RING_TOTAL_BYTES);
        }
        fence(Ordering::SeqCst);
        let first_block_us = Self::ticks_to_us(platform.read_tsc().wrapping_sub(t0), tsc_hz);

        // Stream stoppen & zurücksetzen (24-Bit-SD_CTL ohne SD_STS zu berühren).
        unsafe {
            sd_write_ctl(sd_base, 0);
            sd_write_ctl(sd_base, 0x01);
        }
        let mut ok = false;
        for _ in 0..500 {
            if (unsafe { sd_read_ctl(sd_base) } & 0x01) != 0 {
                ok = true;
                break;
            }
            platform.stall_us(10);
        }
        if !ok {
            report.status = AudioStatus::StreamResetFailed;
            return (report, None);
        }
        unsafe { sd_write_ctl(sd_base, 0x00) };
        ok = false;
        for _ in 0..500 {
            if (unsafe { sd_read_ctl(sd_base) } & 0x01) == 0 {
                ok = true;
                break;
            }
            platform.stall_us(10);
        }
        if !ok {
            report.status = AudioStatus::StreamResetFailed;
            return (report, None);
        }

        unsafe { mmio_write_u8(sd_base, SD_STS, 0x1C) };
        let bdl = bdl_cpu as *mut BdlEntry;
        unsafe {
            for b in 0..RING_BLOCKS {
                write_volatile(
                    bdl.add(b),
                    BdlEntry {
                        addr: pcm_dma + (b * RING_BLOCK_BYTES) as u64,
                        len: RING_BLOCK_BYTES as u32,
                        ioc: 0,
                    },
                );
            }
            flush_cache_range(bdl_cpu as *const u8, RING_BLOCKS * 16);
        }
        fence(Ordering::SeqCst);

        unsafe {
            mmio_write_u32(sd_base, SD_BDPL, bdl_dma as u32);
            mmio_write_u32(sd_base, SD_BDPU, (bdl_dma >> 32) as u32);
            mmio_write_u32(sd_base, SD_CBL, RING_TOTAL_BYTES as u32);
            mmio_write_u16(sd_base, SD_LVI, (RING_BLOCKS - 1) as u16);
            mmio_write_u16(sd_base, SD_FMT, HDA_FMT_48K_16BIT_STEREO);
            fence(Ordering::SeqCst);
            sd_write_ctl(sd_base, (HDA_STREAM_TAG << 20) | 0x02);
        }

        // Bis zu 2 ms prüfen, ob SD_LPIB > 0 tatsächlich anläuft.
        let mut lpib_probe = 0u32;
        for _ in 0..20 {
            platform.stall_us(100);
            lpib_probe = unsafe { mmio_read_u32(sd_base, SD_LPIB) };
            if lpib_probe > 0 {
                break;
            }
        }
        report.initial_lpib_2ms = lpib_probe;
        report.dbg_sd_ctl = unsafe { sd_read_ctl(sd_base) };
        report.dbg_sd_sts = unsafe { mmio_read_u8(sd_base, SD_STS) };

        let start_tsc = platform.read_tsc();
        let init_us = Self::ticks_to_us(start_tsc.wrapping_sub(init_start_tsc), tsc_hz);
        report.status = AudioStatus::Streaming {
            init_us,
            first_block_us,
        };

        (
            report,
            Some(Self {
                sd_base,
                pcm_phys: pcm_cpu,
                pci_bar0: dev.bar0,
                pci_bus: dev.bus,
                pci_dev: dev.dev,
                pci_func: dev.func,
                write_block: 1,
                write_slice: 0,
                primed_blocks: 1,
                refill_count: 1,
                strategy: active_strategy.kind(),
                volume_q15,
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

    /// Übernimmt einen bereits laufenden Ring-DMA-Stream aus dem Bootloader-Handoff.
    pub fn resume_from_handoff(state: &AudioHandoffState, now_tsc: u64) -> Option<Self> {
        if !state.active || state.sd_base == 0 || state.pcm_phys == 0 {
            return None;
        }
        Some(Self {
            sd_base: state.sd_base as usize,
            pcm_phys: state.pcm_phys,
            pci_bar0: state.pci_bar0,
            pci_bus: state.pci_bus,
            pci_dev: state.pci_dev,
            pci_func: state.pci_func,
            write_block: (state.write_block as usize) % RING_BLOCKS,
            write_slice: (state.write_slice as usize) % SUB_SLICES_PER_BLOCK,
            primed_blocks: (state.primed_blocks as usize).min(RING_BLOCKS),
            refill_count: state.refill_count,
            strategy: state.strategy,
            volume_q15: state.volume_q15.min(32_768),
            active: true,
            last_render_us: 0,
            max_render_us: 0,
            max_gap_ms: 0,
            underrun_count: 0,
            last_pump_tsc: now_tsc,
            next_lpib_poll_tsc: now_tsc,
            tsc_hz: state.tsc_hz,
        })
    }

    /// Exportiert den aktuellen Stream-Zustand für die Übergabe an den Kernel.
    pub fn handoff_state(&self) -> AudioHandoffState {
        AudioHandoffState {
            sd_base: self.sd_base as u64,
            pcm_phys: self.pcm_phys,
            song_addr: 0,
            pci_bar0: self.pci_bar0,
            ring_total_bytes: RING_TOTAL_BYTES as u64,
            ring_blocks: RING_BLOCKS as u32,
            write_block: self.write_block as u32,
            write_slice: self.write_slice as u32,
            primed_blocks: self.primed_blocks as u32,
            refill_count: self.refill_count,
            tsc_hz: self.tsc_hz,
            strategy: self.strategy,
            volume_q15: self.volume_q15,
            _pad: 0,
            pci_bus: self.pci_bus,
            pci_dev: self.pci_dev,
            pci_func: self.pci_func,
            active: self.active,
            _pad_end: [0; 4],
        }
    }

    /// Kooperatives Nachfüttern des 4×500-ms-DMA-Ringpuffers in 62,5-ms-Teilscheiben.
    pub fn pump(&mut self, source: &mut dyn PcmSource, platform: &dyn HalPlatform) {
        if !self.active {
            return;
        }
        let now = platform.read_tsc();
        let gap_ms = self.ticks_to_ms(now.wrapping_sub(self.last_pump_tsc));
        if gap_ms > self.max_gap_ms {
            self.max_gap_ms = gap_ms;
        }
        if gap_ms >= 1000 {
            self.underrun_count = self.underrun_count.saturating_add(1);
        }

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

            let t0 = platform.read_tsc();
            source.render_i16(dst);
            scale_pcm_q15(dst, self.volume_q15);
            unsafe { flush_cache_range(dst_ptr as *const u8, SUB_SLICE_BYTES) };
            fence(Ordering::SeqCst);
            let dt_us = Self::ticks_to_us(platform.read_tsc().wrapping_sub(t0), self.tsc_hz);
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
        self.next_lpib_poll_tsc = platform.read_tsc();
        self.last_pump_tsc = self.next_lpib_poll_tsc;
    }

    /// Stoppt den aktiven DMA-Stream sauber.
    pub fn stop(&mut self) {
        if !self.active {
            return;
        }
        unsafe {
            sd_write_ctl(self.sd_base, 0);
            mmio_write_u8(self.sd_base, SD_STS, 0x1C);
        }
        self.active = false;
    }

    /// Aktuelle Hardware-Position `SD_LPIB` im Ringpuffer.
    pub fn lpib(&self) -> u32 {
        if !self.active {
            return 0;
        }
        unsafe { mmio_read_u32(self.sd_base, SD_LPIB) }
    }

    /// Aktueller 24-Bit-Wert von `SD_CTL` (z. B. `0x140002` wenn `RUN` aktiv ist).
    pub fn sd_ctl(&self) -> u32 {
        if !self.active {
            return 0;
        }
        unsafe { sd_read_ctl(self.sd_base) }
    }

    /// Stellt sicher, dass `PCI COMMAND` (`MSE | BME`), `BAR0`, `TCSEL` und
    /// `SD_CTL.RUN` nach `ExitBootServices()` aktiv sind (behebt `0xFFFFFFFF`-MMIO-Reads
    /// auf MacBook Pro A1278).
    ///
    /// Gibt `true` zurück, wenn der Controller reaktiviert werden musste.
    pub fn ensure_pci_mmio_ready(
        &self,
        pci: &mut dyn PciConfigBus,
        platform: &mut dyn HalPlatform,
    ) -> bool {
        if !self.active || self.pci_bar0 == 0 {
            return false;
        }
        let mut fixed = false;
        let cmd_dw = pci.read_u32(self.pci_bus, self.pci_dev, self.pci_func, 0x04);
        let cmd = (cmd_dw & 0xFFFF) as u16;
        if cmd != 0xFFFF && (cmd & 0x0006) != 0x0006 {
            let new_cmd = (cmd_dw & !0xFFFF) | ((cmd | 0x0006) as u32);
            pci.write_u32(self.pci_bus, self.pci_dev, self.pci_func, 0x04, new_cmd);
            fixed = true;
        }

        // Prüfen, ob BAR0 gelöscht oder verändert wurde.
        let bar_lo = pci.read_u32(self.pci_bus, self.pci_dev, self.pci_func, 0x10);
        let bar_hi = pci.read_u32(self.pci_bus, self.pci_dev, self.pci_func, 0x14);
        let cur_bar = (((bar_hi as u64) << 32) | (bar_lo as u64)) & !0xFu64;
        if bar_lo != 0xFFFF_FFFF && cur_bar != self.pci_bar0 {
            let flags = bar_lo & 0xF;
            pci.write_u32(
                self.pci_bus,
                self.pci_dev,
                self.pci_func,
                0x10,
                (self.pci_bar0 as u32 & !0xF) | flags,
            );
            pci.write_u32(
                self.pci_bus,
                self.pci_dev,
                self.pci_func,
                0x14,
                (self.pci_bar0 >> 32) as u32,
            );
            fixed = true;
        }

        // Falls MMIO weiterhin 0xFFFFFFFF liefert, Power-Management prüfen (D3hot -> D0).
        if self.lpib() == u32::MAX {
            let mut cap_ptr =
                (pci.read_u32(self.pci_bus, self.pci_dev, self.pci_func, 0x34) & 0xFC) as u8;
            for _ in 0..16 {
                if cap_ptr < 0x40 {
                    break;
                }
                let cap_hdr = pci.read_u32(self.pci_bus, self.pci_dev, self.pci_func, cap_ptr);
                let cap_id = (cap_hdr & 0xFF) as u8;
                if cap_id == 0x01 {
                    let pmcsr =
                        pci.read_u32(self.pci_bus, self.pci_dev, self.pci_func, cap_ptr + 4);
                    if (pmcsr & 0x03) != 0 {
                        pci.write_u32(
                            self.pci_bus,
                            self.pci_dev,
                            self.pci_func,
                            cap_ptr + 4,
                            pmcsr & !0x03,
                        );
                        platform.stall_us(10_000);
                        fixed = true;
                    }
                    break;
                }
                cap_ptr = ((cap_hdr >> 8) & 0xFC) as u8;
            }
        }

        // TCSEL (Reg 0x44) wieder auf TC0 stellen.
        let tc = pci.read_u32(self.pci_bus, self.pci_dev, self.pci_func, 0x44);
        if tc != 0xFFFF_FFFF && (tc & 0x07) != 0 {
            pci.write_u32(self.pci_bus, self.pci_dev, self.pci_func, 0x44, tc & !0x07);
            fixed = true;
        }

        if self.ensure_stream_running() {
            fixed = true;
        }
        fixed
    }

    /// Stellt sicher, dass `SD_CTL.RUN` (Bit 1) nach `ExitBootServices()` noch gesetzt ist.
    /// Gibt `true` zurück, wenn der Stream reaktiviert werden musste.
    pub fn ensure_stream_running(&self) -> bool {
        if !self.active {
            return false;
        }
        let ctl = unsafe { sd_read_ctl(self.sd_base) };
        if (ctl & 0x02) == 0 {
            let target = if (ctl & 0x00F0_0000) != 0 {
                ctl | 0x02
            } else {
                (HDA_STREAM_TAG << 20) | 0x02
            };
            unsafe { sd_write_ctl(self.sd_base, target) };
            return true;
        }
        false
    }

    /// Anzahl der bereits nachgefüllten 500-ms-Blöcke.
    pub fn refills(&self) -> u64 {
        self.refill_count
    }
}

/// Durchsucht den PCI-Bus nach allen Intel-HDA-Audiocontrollern (Klasse `0x04`, Unterklasse `0x03`).
pub fn find_all_hda_controllers(
    pci: &dyn PciConfigBus,
) -> ([Option<HdaPciDevice>; MAX_HDA_DEVICES], usize) {
    let mut found = [None; MAX_HDA_DEVICES];
    let mut count = 0usize;
    let mut bus0_has_analog = false;

    for bus in 0..=255u8 {
        for dev in 0..32u8 {
            let id0 = pci.read_u32(bus, dev, 0, 0x00);
            if (id0 & 0xFFFF) == 0xFFFF {
                continue;
            }
            let header_type = ((pci.read_u32(bus, dev, 0, 0x0C) >> 16) & 0xFF) as u8;
            let max_func = if (header_type & 0x80) != 0 { 8 } else { 1 };
            for func in 0..max_func {
                let id = pci.read_u32(bus, dev, func, 0x00);
                let vendor_id = (id & 0xFFFF) as u16;
                if vendor_id == 0xFFFF {
                    continue;
                }
                let device_id = ((id >> 16) & 0xFFFF) as u16;
                let class_reg = pci.read_u32(bus, dev, func, 0x08);
                let class = ((class_reg >> 24) & 0xFF) as u8;
                let subclass = ((class_reg >> 16) & 0xFF) as u8;

                if class == 0x04 && subclass == 0x03 {
                    let bar0_low = pci.read_u32(bus, dev, func, 0x10);
                    let mut bar0 = (bar0_low & !0x0F) as u64;
                    if (bar0_low & 0x06) == 0x04 {
                        let bar0_high = pci.read_u32(bus, dev, func, 0x14);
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

unsafe fn reset_controller(platform: &mut dyn HalPlatform, bar0: usize) -> bool {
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
        platform.stall_us(20);
    }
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
        platform.stall_us(10);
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
        platform.stall_us(10);
    }
    if !up {
        return false;
    }

    platform.stall_us(600);
    for _ in 0..50 {
        if unsafe { mmio_read_u16(bar0, REG_STATESTS) } != 0 {
            platform.stall_us(200);
            break;
        }
        platform.stall_us(200);
    }
    true
}

unsafe fn capture_hda_debug(bar0: usize, report: &mut AudioDiagReport) {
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

fn immediate_verb(
    platform: &mut dyn HalPlatform,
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
        platform.stall_us(20);
    }
    if !ready {
        return None;
    }
    unsafe {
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
        platform.stall_us(50);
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
        platform: &mut dyn HalPlatform,
        bar0: usize,
        corb_cpu: u64,
        corb_dma: u64,
        rirb_cpu: u64,
        rirb_dma: u64,
        corbrp_self_clear: bool,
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
            platform.stall_us(20);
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
            mmio_write_u32(bar0, REG_CORBLBASE, corb_dma as u32);
            mmio_write_u32(bar0, REG_CORBUBASE, (corb_dma >> 32) as u32);
            mmio_write_u16(bar0, REG_CORBRP, 0x8000);
        }
        if corbrp_self_clear {
            // Nvidia-MCP79/89-Quirk (`AZX_DCAPS_CORBRP_SELF_CLEAR`, z. B. MacBook5,2 `10DE:0AC0`):
            // Bit 15 (`CORBRPRST`) löscht sich unmittelbar selbst zurück auf 0, ohne jemals 1
            // zurückzuliefern. Deshalb kurz warten und Bit 15 nur löschen, falls es noch steht.
            platform.stall_us(200);
            if (unsafe { mmio_read_u16(bar0, REG_CORBRP) } & 0x8000) != 0 {
                unsafe { mmio_write_u16(bar0, REG_CORBRP, 0x0000) };
                for _ in 0..500 {
                    if (unsafe { mmio_read_u16(bar0, REG_CORBRP) } & 0x8000) == 0 {
                        break;
                    }
                    platform.stall_us(20);
                }
            }
        } else {
            let mut set = false;
            for _ in 0..500 {
                if (unsafe { mmio_read_u16(bar0, REG_CORBRP) } & 0x8000) != 0 {
                    set = true;
                    break;
                }
                platform.stall_us(20);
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
                platform.stall_us(20);
            }
            if !clr {
                return None;
            }
        }

        unsafe {
            mmio_write_u16(bar0, REG_CORBWP, 0);
            mmio_write_u8(bar0, REG_RIRBSIZE, rirb_sel);
            mmio_write_u32(bar0, REG_RIRBLBASE, rirb_dma as u32);
            mmio_write_u32(bar0, REG_RIRBUBASE, (rirb_dma >> 32) as u32);
            mmio_write_u16(bar0, REG_RIRBWP, 0x8000);
            mmio_write_u16(bar0, REG_RINTCNT, 0x00FF);
            fence(Ordering::SeqCst);
            mmio_write_u8(bar0, REG_CORBCTL, 0x02);
            mmio_write_u8(bar0, REG_RIRBCTL, 0x02);
        }
        platform.stall_us(1_000);

        Some(Self {
            bar0,
            corb: corb_cpu as *mut u32,
            rirb: rirb_cpu as *const u64,
            corb_entries,
            rirb_entries,
            corb_wp: 0,
            rirb_rp: 0,
            use_immediate: false,
        })
    }

    unsafe fn stop(&self) {
        unsafe {
            mmio_write_u8(self.bar0, REG_CORBCTL, 0);
            mmio_write_u8(self.bar0, REG_RIRBCTL, 0);
        }
    }

    unsafe fn stop_and_wait(&self, platform: &mut dyn HalPlatform) {
        unsafe { self.stop() };
        for _ in 0..500 {
            let c = unsafe { mmio_read_u8(self.bar0, REG_CORBCTL) };
            let r = unsafe { mmio_read_u8(self.bar0, REG_RIRBCTL) };
            if (c & 0x02) == 0 && (r & 0x02) == 0 {
                break;
            }
            platform.stall_us(20);
        }
    }
}

impl CodecVerbBus for CorbRirb {
    fn send_verb(
        &mut self,
        platform: &mut dyn HalPlatform,
        cad: u8,
        nid: u8,
        verb: u16,
        param: u16,
    ) -> Option<u32> {
        if self.use_immediate {
            return immediate_verb(platform, self.bar0, cad, nid, verb, param);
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

        for _ in 0..5000 {
            let wp = (unsafe { mmio_read_u16(self.bar0, REG_RIRBWP) } as usize) % self.rirb_entries;
            if wp != self.rirb_rp {
                let next_rp = (self.rirb_rp + 1) % self.rirb_entries;
                unsafe { flush_cache_range(self.rirb.add(next_rp) as *const u8, 8) };
                let entry = unsafe { read_volatile(self.rirb.add(next_rp)) };
                self.rirb_rp = next_rp;
                unsafe { mmio_write_u8(self.bar0, REG_RIRBSTS, 0x05) };
                return Some(entry as u32);
            }
            platform.stall_us(5);
        }
        None
    }

    fn send_verbs_batch(
        &mut self,
        platform: &mut dyn HalPlatform,
        cad: u8,
        verbs: &[(u8, u16, u16)],
    ) {
        if verbs.is_empty() {
            return;
        }
        if self.use_immediate {
            for &(nid, verb, param) in verbs {
                let _ = immediate_verb(platform, self.bar0, cad, nid, verb, param);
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
            platform.stall_us(5);
        }
        unsafe { mmio_write_u8(self.bar0, REG_RIRBSTS, 0x05) };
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

/// Liest das 24-Bit-Register `SD_CTL` (`0x00..=0x02`), ohne `SD_STS` (`0x03`) zu berühren.
#[inline]
unsafe fn sd_read_ctl(sd_base: usize) -> u32 {
    let lo = unsafe { mmio_read_u16(sd_base, SD_CTL) } as u32;
    let hi = unsafe { mmio_read_u8(sd_base, SD_CTL + 2) } as u32;
    lo | (hi << 16)
}

/// Schreibt das 24-Bit-Register `SD_CTL` (`0x00..=0x02`) als einzelnen 32-Bit-MMIO-Write.
/// Byte `0x03` (`SD_STS`) ist laut HDA-Spec RW1C/RO – eine `0` im obersten Byte lässt
/// Statusbits unberührt und vermeidet Probleme in Emulatoren (z. B. QEMU `ich9-intel-hda`).
#[inline]
unsafe fn sd_write_ctl(sd_base: usize, value: u32) {
    unsafe { mmio_write_u32(sd_base, SD_CTL, value & 0x00FF_FFFF) };
}

#[inline]
unsafe fn flush_cache_range(ptr: *const u8, len: usize) {
    #[cfg(target_arch = "x86_64")]
    {
        const LINE: usize = 64;
        let start = (ptr as usize) & !(LINE - 1);
        let end = (ptr as usize).saturating_add(len);
        let mut addr = start;
        while addr < end {
            unsafe {
                core::arch::asm!("clflush [{0}]", in(reg) addr, options(nostack, preserves_flags));
            }
            addr = addr.saturating_add(LINE);
        }
        unsafe {
            core::arch::asm!("mfence", options(nostack, preserves_flags));
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = (ptr, len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strategy::safe_gain_from_caps_with_fallback;

    struct MockPlatform {
        stalled_us: u64,
    }

    impl HalPlatform for MockPlatform {
        fn stall_us(&mut self, us: u64) {
            self.stalled_us += us;
        }
        fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn free_pages(&mut self, _phys: u64, _pages: usize) {}
        fn read_tsc(&self) -> u64 {
            1_000_000
        }
    }

    #[cfg(feature = "cirrus")]
    struct MockPciBus {
        regs: [u32; 64],
    }

    #[cfg(feature = "cirrus")]
    impl MockPciBus {
        fn new() -> Self {
            Self { regs: [0; 64] }
        }
    }

    #[cfg(feature = "cirrus")]
    impl PciConfigBus for MockPciBus {
        fn read_u32(&self, _bus: u8, _dev: u8, _func: u8, offset: u8) -> u32 {
            self.regs[(offset as usize / 4) & 63]
        }
        fn write_u32(&mut self, _bus: u8, _dev: u8, _func: u8, offset: u8, val: u32) {
            self.regs[(offset as usize / 4) & 63] = val;
        }
    }

    struct MockVerbBus {
        log: Vec<(u8, u16, u16)>,
        hp_plugged: bool,
    }

    impl MockVerbBus {
        fn new(hp_plugged: bool) -> Self {
            Self {
                log: Vec::new(),
                hp_plugged,
            }
        }
    }

    impl CodecVerbBus for MockVerbBus {
        fn send_verb(
            &mut self,
            _platform: &mut dyn HalPlatform,
            _cad: u8,
            nid: u8,
            verb: u16,
            param: u16,
        ) -> Option<u32> {
            self.log.push((nid, verb, param));
            match (nid, verb, param) {
                (0, 0xF00, 0x04) => Some((0x01 << 16) | 1), // AFG at 0x01
                (0x01, 0xF00, 0x05) => Some(0x01),          // Audio Function Group
                (0x01, 0xF00, 0x12) => Some((0x7F << 8) | 0x40), // AFG out amp: 0 dB = 0x40
                (0x01, 0xF00, 0x0D) => Some((0x3F << 8) | 0x20),
                (0x01, 0xF00, 0x04) => Some((0x02 << 16) | 2), // Start 0x02, count 2 (DAC + Pin test)
                (0x02, 0xF00, 0x09) => Some((0 << 20) | (1 << 2)), // DAC with out amp, NO override
                (0x03, 0xF00, 0x09) => Some((4 << 20) | (1 << 2)), // Pin complex
                (0x03, 0xF00, 0x0C) => Some((1 << 4) | (1 << 16)), // OUT + EAPD
                (0x03, 0xF1C, 0x00) => Some(0x9010_0110),      // Internal Speaker
                (0x10, 0xF09, 0x00) => {
                    if self.hp_plugged {
                        Some(1 << 31)
                    } else {
                        Some(0)
                    }
                }
                _ => Some(0),
            }
        }
    }

    #[test]
    fn afg_amp_caps_fallback_works() {
        let afg = Some((0x7F << 8) | 0x40);
        // Widget returns 0 / None -> fallback to AFG offset 0x40
        assert_eq!(safe_gain_from_caps_with_fallback(None, afg), 0x40);
        assert_eq!(safe_gain_from_caps_with_fallback(Some(0), afg), 0x40);
        // Widget overrides -> use widget offset
        assert_eq!(
            safe_gain_from_caps_with_fallback(Some((0x3F << 8) | 0x20), afg),
            0x20
        );
    }

    #[cfg(feature = "cirrus")]
    #[test]
    fn cirrus_prepare_and_configure_sequence() {
        use crate::strategy::cirrus::{
            CIRRUS_STRATEGY, CS4208_COEF_INIT, CS4208_VENDOR_NID, INTEL_HDA_CGCTL,
            INTEL_HDA_CGCTL_MISCBDCGE, INTEL_SCH_HDA_DEVC_NOSNOOP, PIN_SPDIF,
        };
        use crate::strategy::AudioChipStrategy;

        let mut plat = MockPlatform { stalled_us: 0 };
        let mut pci = MockPciBus::new();
        pci.write_u32(0, 0x1B, 0, INTEL_HDA_CGCTL, INTEL_HDA_CGCTL_MISCBDCGE);
        // PCI Status CapList-Bit (0x06 Bit 4) & Cap-Pointer (0x34 -> 0x60 = PCIe Cap 0x10)
        pci.write_u32(0, 0x1B, 0, 0x04, (1 << 4) << 16);
        pci.write_u32(0, 0x1B, 0, 0x34, 0x60);
        pci.write_u32(0, 0x1B, 0, 0x60, 0x10);
        pci.write_u32(0, 0x1B, 0, 0x68, INTEL_SCH_HDA_DEVC_NOSNOOP as u32);

        let dev = HdaPciDevice {
            bus: 0,
            dev: 0x1B,
            func: 0,
            vendor_id: 0x8086,
            device_id: 0x9CA0,
            bar0: 0x1000_0000,
        };
        let mut diag = AudioDiagReport::empty(1_000_000);
        CIRRUS_STRATEGY.prepare_controller(&mut plat, &mut pci, &dev, &mut diag);
        assert_eq!(
            pci.read_u32(0, 0x1B, 0, INTEL_HDA_CGCTL) & INTEL_HDA_CGCTL_MISCBDCGE,
            0
        );
        assert_eq!(diag.dbg_pcie_cap, 0x60);
        assert_eq!(
            pci.read_u32(0, 0x1B, 0, 0x68) & INTEL_SCH_HDA_DEVC_NOSNOOP as u32,
            0
        );

        let mut verbs = MockVerbBus::new(false);
        let cfg = CIRRUS_STRATEGY.configure_codec(
            &mut plat,
            &mut verbs,
            0,
            0x1013_4208,
            0x106B_7B00,
            1_000_000,
            &mut diag,
        );
        assert_eq!(cfg.dac_count, 1);
        assert_eq!(cfg.gpio_data, 0x01);
        assert!(verbs.log.contains(&(CS4208_VENDOR_NID, 0x703, 0x01)));
        for &(idx, val) in CS4208_COEF_INIT {
            assert!(verbs.log.contains(&(CS4208_VENDOR_NID, 0x500, idx)));
            assert!(verbs.log.contains(&(CS4208_VENDOR_NID, 0x400, val)));
        }
        assert!(verbs.log.contains(&(PIN_SPDIF, 0x707, 0x00)));
        assert!(verbs.log.contains(&(0x02, 0x300, 0xB000 | 0x40)));
        assert!(verbs.log.contains(&(0x01, 0x715, 0x01)));
    }

    #[cfg(feature = "intel-hda")]
    #[test]
    fn intel_hda_cs4206_gpio_sequence() {
        use crate::strategy::intel_hda::INTEL_HDA_STRATEGY;
        use crate::strategy::AudioChipStrategy;

        let mut plat = MockPlatform { stalled_us: 0 };
        let mut verbs = MockVerbBus::new(false);
        let mut diag = AudioDiagReport::empty(1_000_000);
        let cfg = INTEL_HDA_STRATEGY.configure_codec(
            &mut plat,
            &mut verbs,
            0,
            0x1013_4206,
            0,
            1_000_000,
            &mut diag,
        );
        assert_eq!(cfg.dac_count, 1);
        assert_eq!(cfg.gpio_data, 0x0E);
        assert!(verbs.log.contains(&(0x01, 0x716, 0x0E)));
        assert!(verbs.log.contains(&(0x01, 0x717, 0x0E)));
        assert!(verbs.log.contains(&(0x01, 0x715, 0x0E)));
        assert!(verbs.log.contains(&(0x02, 0x300, 0xB000 | 0x40)));
    }

    #[cfg(feature = "realtek")]
    #[test]
    fn realtek_alc885_gpio_sequence() {
        use crate::strategy::realtek::REALTEK_STRATEGY;
        use crate::strategy::AudioChipStrategy;

        let mut plat = MockPlatform { stalled_us: 0 };
        let mut verbs = MockVerbBus::new(false);
        let mut diag = AudioDiagReport::empty(1_000_000);
        assert_eq!(REALTEK_STRATEGY.kind(), AudioStrategyKind::Realtek);
        assert_eq!(REALTEK_STRATEGY.name(), "realtek-alc885");
        let cfg = REALTEK_STRATEGY.configure_codec(
            &mut plat,
            &mut verbs,
            0,
            0x10EC_0885,
            0x106B_0000,
            1_000_000,
            &mut diag,
        );
        assert_eq!(cfg.dac_count, 1);
        assert_eq!(cfg.gpio_data, 0x03);
        assert_eq!(diag.dbg_gpio_data, 0x03);
        assert!(verbs.log.contains(&(0x01, 0x716, 0x03)));
        assert!(verbs.log.contains(&(0x01, 0x717, 0x03)));
        assert!(verbs.log.contains(&(0x01, 0x715, 0x03)));
        assert!(verbs.log.contains(&(0x02, 0x300, 0xB000 | 0x40)));
    }

    #[test]
    fn resume_from_handoff_checks_active() {
        let empty = AudioHandoffState::empty();
        assert!(AudioOutput::resume_from_handoff(&empty, 0).is_none());

        let state = AudioHandoffState {
            sd_base: 0xDEAD_0000,
            pcm_phys: 0xBEEF_0000,
            song_addr: 0,
            pci_bar0: 0,
            ring_total_bytes: RING_TOTAL_BYTES as u64,
            ring_blocks: RING_BLOCKS as u32,
            write_block: 2,
            write_slice: 3,
            primed_blocks: 4,
            refill_count: 7,
            tsc_hz: 2_000_000_000,
            strategy: AudioStrategyKind::IntelHda,
            volume_q15: 20_000,
            _pad: 0,
            pci_bus: 0,
            pci_dev: 0x1B,
            pci_func: 0,
            active: true,
            _pad_end: [0; 4],
        };
        let out = AudioOutput::resume_from_handoff(&state, 123).unwrap();
        assert_eq!(out.refills(), 7);
        assert_eq!(out.handoff_state().write_block, 2);
        assert_eq!(out.handoff_state().strategy, AudioStrategyKind::IntelHda);
        assert_eq!(out.handoff_state().volume_q15, 20_000);
    }
}

/// Skaliert einen 16-Bit-PCM-Puffer mit einem Q15-Festkommafaktor (`0..=32768`).
#[inline]
fn scale_pcm_q15(samples: &mut [i16], volume_q15: u16) {
    if volume_q15 >= 32_768 {
        return;
    }
    if volume_q15 == 0 {
        samples.fill(0);
        return;
    }
    let gain = volume_q15 as i32;
    for s in samples.iter_mut() {
        *s = ((*s as i32 * gain) >> 15) as i16;
    }
}
