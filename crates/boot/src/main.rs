//! UEFI-Bootloader für FerrumOS (`x86_64-unknown-uefi`).
//!
//! Milestone M2 (Sprint 2):
//! - Minimaler, abhängigkeitsfreier UEFI-Start (inkl. Apple-EFI-Console-Control)
//! - Persistentes Offline-Boot-Log (`<timestamp>-boot.log`) auf dem Boot-Volume
//! - Boot-Modus: Default = grafischer Bootscreen (ohne Tastendruck, sofortige
//!   Ausgangsseite mit schrittweisem Layer-Fade-In); `Esc` beim Start = Textkonsolen-Boot
//! - Prozeduraler, endlos animierter GOP-Bootscreen (`ϜerrumΩΣ` mit statischem Glow
//!   und dezenter, synchroner Bold/Normal/Italic-Transformation auf `Ϝ`, `Ω`, `Σ`)
//! - Persistente Speicherung der gemessenen Bootdauer in `"ferrum_boot_duration"`
//! - Gemeinsame `RDTSC`-Zeitbasis + `#[repr(C)]` Shared State (`BootAnimState`) für
//!   späteren nahtlosen Übergang in den Kernel (M3)

#![no_std]
#![no_main]

mod elf64;
mod fs_boot;
mod hal_platform;
mod hw_dump;
mod sysinfo;
#[cfg(target_arch = "x86")]
mod trampoline32;
mod uefi;
mod uga;

use core::fmt::Write;
use core::panic::PanicInfo;

use ferrum_common::audio_dt::Song;
use ferrum_common::splash::{BootScreenRenderer, ColorMasks};
use ferrum_common::{
    AudioHandoffState, BootInfo, BootMode, HardwareTarget, NvramBootHandoff, PixelFormat,
    FERRUM_BOOT_ABI_VERSION, FERRUM_BOOT_MAGIC, FERRUM_VERSION, FERRUM_VERSION_LABEL,
};
use ferrum_hal::audio::{codec_description, AudioOutput, AudioStatus};
use ferrum_hal::bus::pci::X86PortPciBus;
use ferrum_hal::framebuf::LinearFramebuffer;
use ferrum_hal::nvram::{
    chime_muted, chime_volume, compute_boot_progress, decode_boot_time_ms, fmt_hex_u8_or_na,
    get_chime, should_play_available_asset, volume_to_gain_q15, EfiGetVariableReader, NvramReader,
    DEFAULT_FIRST_BOOT_EST_MS, EFI_VAR_NV_BS_RT,
};
use ferrum_hal::HalPlatform;
use hal_platform::UefiHalPlatform;
use sysinfo::{
    cpu_supports_long_mode, detect_hardware_target, kernel_filename, read_cpu_info,
    read_smbios_info,
};
#[cfg(target_pointer_width = "64")]
use uefi::{allocate_dma_pages, runtime_set_variable_addr};
use uefi::{
    allocate_pages_any, allocate_pages_at, color, ensure_graphics_console, ensure_text_console,
    find_acpi_rsdp, find_smbios_table, get_memory_map_raw, locate_gop, poll_boot_key,
    query_memory_stats, query_variable_info, read_boot_file_to_pages, read_efi_time,
    runtime_get_variable_addr, stall_us, write_boot_log, write_boot_log_opts, BootKeyEvent,
    BootLogStatus, Console, ConsoleControlResult, GopFramebuffer, Handle, QueryVarInfoResult,
    Status, SystemTable, EFI_SUCCESS,
};

/// Kleiner Stack-Textpuffer für `no_std`-Formatierung ohne Heap.
struct StackBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackBuf<N> {
    const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }

    fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl<const N: usize> Write for StackBuf<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let bytes = s.as_bytes();
        let avail = N.saturating_sub(self.len);
        let n = bytes.len().min(avail);
        self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
        Ok(())
    }
}

/// Schreibt formatierte Ausgaben gleichzeitig auf die UEFI-Konsole und in den Boot-Log-Puffer.
struct MirrorOut<'a, 'b, const N: usize> {
    console: Option<&'a mut Console<'b>>,
    log: &'a mut StackBuf<N>,
}

impl<const N: usize> Write for MirrorOut<'_, '_, N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        if let Some(ref mut con) = self.console {
            let _ = con.write_str(s);
        }
        let _ = self.log.write_str(s);
        Ok(())
    }
}

impl<const N: usize> MirrorOut<'_, '_, N> {
    fn set_attribute(&mut self, attr: usize) {
        if let Some(ref mut con) = self.console {
            con.set_attribute(attr);
        }
    }
}

/// Schreibt eine nullterminierte UTF-16-Zeichenkette auf Konsole (falls aktiv) und als
/// vereinfachtes ASCII/UTF-8 ins Boot-Log.
///
/// # Safety
/// `ptr` muss null oder eine gültige, nullterminierte UTF-16-Zeichenkette sein.
unsafe fn write_utf16_mirrored<const N: usize>(out: &mut MirrorOut<'_, '_, N>, ptr: *const u16) {
    if ptr.is_null() {
        return;
    }
    if let Some(ref mut con) = out.console {
        unsafe { con.write_utf16_cstr(ptr) };
    }
    let mut cur = ptr;
    for _ in 0..128 {
        let unit = unsafe { *cur };
        if unit == 0 {
            break;
        }
        if unit < 0x80 {
            let b = [unit as u8];
            if let Ok(s) = core::str::from_utf8(&b) {
                let _ = out.log.write_str(s);
            }
        } else {
            let _ = out.log.write_str("?");
        }
        cur = unsafe { cur.add(1) };
    }
}

// Reiner Integer-Prolog für x86_64-UEFI (SSE2-Baseline + dynamische AVX-Freischaltung).
// Auf Core-2-Duo-CPUs ohne AVX/XSAVE (z. B. MacBook5,2) wird OSXSAVE/XGETBV sauber
// übersprungen; auf Ivy Bridge / Broadwell (A1278–A1502) wird AVX 1.0 weiterhin voll aktiviert.
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".global efi_start",
    "efi_start:",
    // `rcx` (`image_handle`) und `rdx` (`system_table`) über `cpuid`/`xgetbv` retten.
    "mov r8, rcx",
    "mov r9, rdx",
    // CR0: EM (Bit 2) und TS (Bit 3) löschen, MP (Bit 1) setzen.
    "mov rax, cr0",
    "and rax, ~((1 << 2) | (1 << 3))",
    "or rax, (1 << 1)",
    "mov cr0, rax",
    // CR4: OSFXSR (Bit 9) und OSXMMEXCPT (Bit 10) immer aktivieren (SSE/SSE2).
    "mov rax, cr4",
    "or rax, ((1 << 9) | (1 << 10))",
    "mov cr4, rax",
    // Prüfen, ob CPU XSAVE (ECX Bit 26) und AVX (ECX Bit 28) unterstützt.
    "mov eax, 1",
    "cpuid",
    "test ecx, (1 << 26)",
    "jz .Lskip_avx",
    "test ecx, (1 << 28)",
    "jz .Lskip_avx",
    // CR4.OSXSAVE (Bit 18) setzen und XCR0: x87 (0), SSE (1), AVX (2) freischalten.
    "mov rax, cr4",
    "or rax, (1 << 18)",
    "mov cr4, rax",
    "xor ecx, ecx",
    "xgetbv",
    "or eax, 0x7",
    "xsetbv",
    ".Lskip_avx:",
    // Argumente wiederherstellen und direkt in `efi_main` springen.
    "mov rcx, r8",
    "mov rdx, r9",
    "jmp {efi_main}",
    efi_main = sym efi_main,
);

// Reiner Integer-Prolog für IA-32-UEFI (BOOTIA32.EFI, Core 2 Duo SSE2, kein AVX/XSAVE).
#[cfg(target_arch = "x86")]
core::arch::global_asm!(
    ".global _efi_start",
    "_efi_start:",
    "pushad",
    // Prüfen, ob CPU SSE (EDX Bit 25) und SSE2 (EDX Bit 26) unterstützt.
    "mov eax, 1",
    "cpuid",
    "test edx, (1 << 25)",
    "jz .Lno_sse2",
    "test edx, (1 << 26)",
    "jz .Lno_sse2",
    // CR0: EM (Bit 2) und TS (Bit 3) löschen, MP (Bit 1) setzen.
    "mov eax, cr0",
    "and eax, ~((1 << 2) | (1 << 3))",
    "or eax, (1 << 1)",
    "mov cr0, eax",
    // CR4: OSFXSR (Bit 9) und OSXMMEXCPT (Bit 10) setzen (ohne OSXSAVE/XGETBV!).
    "mov eax, cr4",
    "or eax, ((1 << 9) | (1 << 10))",
    "mov cr4, eax",
    "popad",
    "jmp {efi_main}",
    ".Lno_sse2:",
    "cli",
    "hlt",
    "jmp .Lno_sse2",
    efi_main = sym efi_main,
);

/// Liest `CR0`, `CR4` und (falls `OSXSAVE` aktiv ist) `XCR0` für die Diagnose im Boot-Log.
#[cfg(target_arch = "x86_64")]
fn read_fp_control_regs() -> (u64, u64, u64) {
    let cr0: u64;
    let cr4: u64;
    let xcr0: u64;
    unsafe {
        core::arch::asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack, preserves_flags));
        core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags));
        if (cr4 & (1 << 18)) != 0 {
            let lo: u32;
            let hi: u32;
            core::arch::asm!(
                "xgetbv",
                in("ecx") 0u32,
                out("eax") lo,
                out("edx") hi,
                options(nomem, nostack, preserves_flags)
            );
            xcr0 = ((hi as u64) << 32) | (lo as u64);
        } else {
            xcr0 = 0;
        }
    }
    (cr0, cr4, xcr0)
}

#[cfg(target_arch = "x86")]
fn read_fp_control_regs() -> (u64, u64, u64) {
    let cr0: u32;
    let cr4: u32;
    unsafe {
        core::arch::asm!("mov {}, cr0", out(reg) cr0, options(nomem, nostack, preserves_flags));
        core::arch::asm!("mov {}, cr4", out(reg) cr4, options(nomem, nostack, preserves_flags));
    }
    (cr0 as u64, cr4 as u64, 0)
}

#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
fn read_fp_control_regs() -> (u64, u64, u64) {
    (0, 0, 0)
}

/// Liest den x86/x86_64 Time-Stamp Counter (`rdtsc`).
#[inline]
fn read_tsc() -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: `rdtsc` ist auf x86_64 immer verfügbar und verändert keinen Speicher.
        unsafe { core::arch::x86_64::_rdtsc() }
    }
    #[cfg(target_arch = "x86")]
    {
        unsafe { core::arch::x86::_rdtsc() }
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    {
        0
    }
}

/// Kalibriert die TSC-Frequenz (`Hz`) als Fallback über `BootServices::Stall(10_000)` (10 ms).
///
/// # Safety
/// `boot_services` muss vor `ExitBootServices` gültig sein.
unsafe fn calibrate_tsc_hz(boot_services: *mut uefi::BootServices) -> u64 {
    let t0 = read_tsc();
    unsafe { stall_us(boot_services, 10_000) };
    let t1 = read_tsc();
    let delta = t1.wrapping_sub(t0);
    if delta >= 10_000 {
        delta.saturating_mul(100)
    } else {
        0
    }
}

fn pixel_format_name(format: PixelFormat) -> &'static str {
    match format {
        PixelFormat::Rgb => "RGBR (32-Bit)",
        PixelFormat::Bgr => "BGRR (32-Bit)",
        PixelFormat::Bitmask => "Bitmask (32-Bit)",
    }
}

/// Die 6 Boot-Stages (jeweils erster Satz vor `:` auf Englisch, nummeriert `1.` bis `6.`).
const BOOT_STAGES: [(&str, &str); 6] = [
    (
        "1. Collecting hardware data",
        "Querying GOP framebuffer and ACPI RSDP...",
    ),
    (
        "2. Loading kernel from disk",
        "Reading kernel image and executable segments...",
    ),
    (
        "3. Preparing handoff struct (BootInfo)",
        "Populating repr(C) BootInfo structure...",
    ),
    (
        "4. Fetching final memory map and exiting UEFI",
        "Reserving buffer and calling ExitBootServices...",
    ),
    (
        "5. Exiting UEFI & handing off MemoryMap",
        "Transferring control to kernel entry point...",
    ),
    (
        "6. Entering kernel protection & heap setup",
        "Initializing CPU gates, buddy/SLUB and PAT...",
    ),
];

fn progress_messages(progress: f32) -> (&'static str, &'static str) {
    let idx = ((progress.clamp(0.0, 0.999) * 6.0) as usize).min(BOOT_STAGES.len() - 1);
    BOOT_STAGES[idx]
}

/// Leitet ein kurzes, FAT32-freundliches Modell-Präfix für `<MODELL>-<YYYYMMDD-HHMMSS>-boot.log` ab.
fn model_log_prefix(smbios: Option<&sysinfo::SmbiosInfo>) -> &'static str {
    let Some(smbios) = smbios else {
        return "HOST";
    };
    let prod = smbios.product_name.as_str();
    match prod {
        "MacBook1,1" | "MacBook2,1" | "MacBook3,1" | "MacBook4,1" | "MacBook5,2" => "A1181",
        "MacBookPro8,1" | "MacBookPro9,2" => "A1278",
        "MacBookPro10,2" => "A1425",
        "MacBookPro11,1" | "MacBookPro12,1" => "A1502",
        "MacBookPro14,1" | "MacBookPro14,2" => "A1708",
        _ if !sysinfo::cpu_supports_avx() => "A1181",
        _ if smbios.manufacturer.as_str().contains("QEMU") => "QEMU",
        _ if prod.starts_with("MacBookPro") => "MBP",
        _ if prod.starts_with("MacBookAir") => "MBA",
        _ if prod.starts_with("MacBook") => "MB",
        _ => "HOST",
    }
}

/// Formatiert `<MODELL>-<YYYYMMDD-HHMMSS>-boot.log` in ASCII- und UTF-16LE-Puffer.
fn format_log_filename(
    runtime_services: *mut uefi::RuntimeServices,
    smbios: Option<&sysinfo::SmbiosInfo>,
) -> (StackBuf<48>, [u16; 48]) {
    let prefix = model_log_prefix(smbios);
    let mut ascii = StackBuf::<48>::new();
    if let Some(t) = unsafe { read_efi_time(runtime_services) } {
        let _ = write!(
            ascii,
            "{}-{:04}{:02}{:02}-{:02}{:02}{:02}-boot.log",
            prefix, t.year, t.month, t.day, t.hour, t.minute, t.second
        );
    } else {
        let _ = write!(ascii, "{}-00000000-000000-boot.log", prefix);
    }

    let mut utf16 = [0u16; 48];
    for (i, &b) in ascii.as_bytes().iter().enumerate() {
        if i + 1 >= utf16.len() {
            break;
        }
        utf16[i] = b as u16;
    }
    (ascii, utf16)
}

/// Führt den prozeduralen GOP-Bootscreen inkl. Fortschrittsbalken, NVRAM-Messung,
/// `#[repr(C)]` Shared State (`BootAnimState`) und gemeinsamer `RDTSC`-Zeitbasis aus.
///
/// # Safety
/// `st` muss eine gültige `EFI_SYSTEM_TABLE` vor `ExitBootServices` sein.
struct BackgroundAudio {
    output: AudioOutput,
    song: *mut Song,
    platform: UefiHalPlatform,
}

impl BackgroundAudio {
    fn pump(&mut self) {
        // SAFETY: `self.song` wurde in `allocate_pages_any` initialisiert und bleibt leben.
        let song = unsafe { &mut *self.song };
        self.output.pump(song, &self.platform);
    }

    #[inline]
    fn max_render_us(&self) -> u64 {
        self.output.max_render_us
    }

    #[inline]
    fn max_gap_ms(&self) -> u64 {
        self.output.max_gap_ms
    }

    #[inline]
    fn underrun_count(&self) -> u64 {
        self.output.underrun_count
    }

    /// Exportiert den laufenden Audio-Zustand inkl. `Song`-Adresse für den Kernel.
    fn handoff_state(&self) -> AudioHandoffState {
        let mut st = self.output.handoff_state();
        st.song_addr = self.song as u64;
        st
    }
}

unsafe fn start_background_audio(
    boot_services: *mut uefi::BootServices,
    tsc_hz: u64,
    prefer_direct_dma: bool,
    volume_q15: u16,
) -> (
    ferrum_hal::audio::AudioDiagReport,
    Option<BackgroundAudio>,
    (bool, usize, usize, u8),
) {
    let mut platform = unsafe { UefiHalPlatform::new(boot_services, prefer_direct_dma) };
    let mut pci = X86PortPciBus;
    let song_pages = core::mem::size_of::<Song>().div_ceil(4096);
    let Some(song_addr) = platform.alloc_pages(song_pages) else {
        let mut rep = ferrum_hal::audio::AudioDiagReport::empty(tsc_hz);
        rep.status = AudioStatus::DmaAllocFailed;
        return (rep, None, (false, 0, 0, 0));
    };
    let song_ptr = song_addr as usize as *mut Song;
    unsafe {
        Song::init_in_place(song_ptr);
        (*song_ptr).seek_initial_hit();
    }
    let song_ref = unsafe { &mut *song_ptr };
    let (report, maybe_out) =
        AudioOutput::start_with_volume(&mut platform, &mut pci, song_ref, tsc_hz, volume_q15);
    let pci_io_diag = (
        platform.pci_io_found,
        platform.last_alloc_status,
        platform.last_map_status,
        platform.pci_io_ok_count,
    );
    let player = maybe_out.map(|output| BackgroundAudio {
        output,
        song: song_ptr,
        platform,
    });
    if player.is_none() {
        platform.free_pages(song_addr, song_pages);
    }
    (report, player, pci_io_diag)
}

/// Kodiert einen ASCII-Pfad als nullterminiertes UTF-16LE-Array für `EFI_FILE_PROTOCOL::Open`.
fn encode_utf16_path<const N: usize>(prefix: &str, name: &str) -> [u16; N] {
    let mut out = [0u16; N];
    for (idx, &b) in prefix
        .as_bytes()
        .iter()
        .chain(name.as_bytes().iter())
        .enumerate()
    {
        if idx + 1 >= N {
            break;
        }
        out[idx] = b as u16;
    }
    out
}

/// Baut vor `ExitBootServices()` auf 64-Bit-UEFI kompakte Bootstrap-Seitentabellen
/// strikt unterhalb von `4 GiB` (`ZoneDma32`) mit `2-MiB`-HugePages auf:
/// - `PML4[0]`: `1:1`-Identity für alle aktiven `1-GiB`-Bereiche (inkl. `0..4 GiB`, UEFI-Map,
///   Bootloader-Code/Stack, Handoff-Puffer & GOP) für den `mov cr3`-Übergang.
/// - `PML4[256]`: Direct Physical Map ab `0xFFFF_8000_0000_0000` (teilt dieselbe `PDPT`).
/// - `PML4[511]` / `PDPT[510]`: Higher-Half-Kernel-Alias `0xFFFF_FFFF_8000_0000 .. +1 GiB`
///   auf physisch `0..1 GiB` (deckt den Kernel @ `0xFFFF_FFFF_8400_0000` -> `0x0400_0000`).
///
/// # Safety
/// `st.boot_services` muss vor `ExitBootServices()` gültig sein; `mmap_addr` muss auf
/// einen beschreibbaren Puffer mit `mmap_cap` Bytes zeigen.
#[cfg(target_arch = "x86_64")]
#[allow(clippy::too_many_arguments)]
unsafe fn prepare_bootstrap_higher_half_x64(
    st: &SystemTable,
    gop: &GopFramebuffer,
    anim: &ferrum_common::BootAnimState,
    audio: &AudioHandoffState,
    loaded: &elf64::Elf64Summary,
    bi_addr: u64,
    mmap_addr: u64,
    mmap_cap: usize,
    rsdp_addr: u64,
    smbios_addr: u64,
    runtime_services_addr: u64,
    get_variable_addr: u64,
    set_variable_addr: u64,
) -> Option<u64> {
    const PAGE_P_RW: u64 = 0x03;
    const PDE_P_RW_PS: u64 = 0x83;
    const HUGE_2M: u64 = 2 * 1024 * 1024;
    const GIB: u64 = 1u64 << 30;

    if loaded.phys_load_end > GIB {
        return None;
    }

    // `MAXPHYADDR` über `CPUID.80000008H:EAX[7:0]` ermitteln (Fallback `36` Bit = 64 GiB).
    let max_ext = core::arch::x86_64::__cpuid(0x8000_0000).eax;
    let max_phys_bits = if max_ext >= 0x8000_0008 {
        let bits = (core::arch::x86_64::__cpuid(0x8000_0008).eax & 0xFF) as u8;
        if (36..=52).contains(&bits) {
            bits
        } else {
            36
        }
    } else {
        36
    };
    let max_gib = (1u64 << (max_phys_bits - 30)).min(512) as usize;
    let max_phys_limit = (max_gib as u64) << 30;

    let mut needs_gib = [false; 512];
    // 0..4 GiB immer mappen (Kernel, <4-GiB-DMA, PCI-MMIO32, GOP32, Boot-Code).
    for slot in needs_gib.iter_mut().take(4.min(max_gib)) {
        *slot = true;
    }

    let mut mark_range = |start: u64, len: u64| {
        if len == 0 || start >= max_phys_limit {
            return;
        }
        let end = start.saturating_add(len).min(max_phys_limit);
        if end <= start {
            return;
        }
        let first = (start >> 30) as usize;
        let last = ((end - 1) >> 30) as usize;
        for slot in needs_gib
            .iter_mut()
            .take(last.min(max_gib - 1) + 1)
            .skip(first)
        {
            *slot = true;
        }
    };

    // Vorab-Memory-Map lesen, damit auch RAM/UEFI-Bereiche oberhalb von 4 GiB (z. B. `-m 5G` /
    // 16-GiB-MacBooks) vollständig in `PML4[0]` und `PML4[256]` abgedeckt sind.
    if let Ok((map_len, _key, desc_size, _ver)) =
        unsafe { get_memory_map_raw(st.boot_services, mmap_addr as usize as *mut u8, mmap_cap) }
    {
        if desc_size >= 40 {
            let count = map_len / desc_size;
            for i in 0..count {
                let ptr = (mmap_addr as usize + i * desc_size) as *const u8;
                let phys_start = unsafe { (ptr.add(8) as *const u64).read_unaligned() };
                let num_pages = unsafe { (ptr.add(24) as *const u64).read_unaligned() };
                if num_pages > 0 {
                    mark_range(phys_start, num_pages.saturating_mul(4096));
                }
            }
        }
    }

    // Explizite Sicherheits-Markierungen für alle Handoff-Puffer, MMIO, Code & Stack.
    let stack_probe: u64 = 0;
    let cur_rsp = core::ptr::addr_of!(stack_probe) as u64;
    let cur_rip = try_load_and_jump_kernel as *const () as usize as u64;
    mark_range(cur_rsp & !0xFFF, 0x10_0000);
    mark_range(cur_rip & !0xFFF, 0x20_0000);
    mark_range(gop.info.base, gop.info.size);
    mark_range(bi_addr, 4096);
    mark_range(mmap_addr, mmap_cap as u64);
    mark_range(anim.backbuffer_addr, anim.backbuffer_bytes);
    mark_range(anim.scratch_addr, anim.scratch_bytes);
    let sprite_bytes = (anim.logo_sprite_w as u64)
        .saturating_mul(anim.logo_sprite_h as u64)
        .saturating_mul(4);
    mark_range(anim.logo_gear_addr, sprite_bytes);
    mark_range(anim.logo_crab_addr, sprite_bytes);
    mark_range(audio.sd_base, 4096);
    mark_range(audio.pci_bar0, 16 * 1024);
    mark_range(audio.pcm_phys, audio.ring_total_bytes);
    mark_range(audio.song_addr, core::mem::size_of::<Song>() as u64);
    mark_range(rsdp_addr, 4096);
    mark_range(smbios_addr, 64 * 1024);
    mark_range(runtime_services_addr, 4096);
    mark_range(get_variable_addr, 4096);
    mark_range(set_variable_addr, 4096);

    let pml4_phys = unsafe { allocate_dma_pages(st.boot_services, 1) }?;
    let pdpt_id_phys = unsafe { allocate_dma_pages(st.boot_services, 1) }?;
    let pdpt_hh_phys = unsafe { allocate_dma_pages(st.boot_services, 1) }?;
    if pml4_phys > u32::MAX as u64
        || pdpt_id_phys > u32::MAX as u64
        || pdpt_hh_phys > u32::MAX as u64
    {
        return None;
    }

    let pml4 = pml4_phys as usize as *mut u64;
    let pdpt_id = pdpt_id_phys as usize as *mut u64;
    let pdpt_hh = pdpt_hh_phys as usize as *mut u64;

    for (gib, &needed) in needs_gib.iter().enumerate().take(max_gib) {
        if !needed {
            continue;
        }
        let pd_phys = unsafe { allocate_dma_pages(st.boot_services, 1) }?;
        let pd = pd_phys as usize as *mut u64;
        let gib_base = (gib as u64) << 30;
        for j in 0..512usize {
            let phys = gib_base + (j as u64) * HUGE_2M;
            unsafe { pd.add(j).write(phys | PDE_P_RW_PS) };
        }
        unsafe { pdpt_id.add(gib).write(pd_phys | PAGE_P_RW) };
        if gib == 0 {
            // 0xFFFF_FFFF_8000_0000 .. 0xFFFF_FFFF_BFFF_FFFF -> physisch 0..1 GiB.
            unsafe { pdpt_hh.add(510).write(pd_phys | PAGE_P_RW) };
        }
    }

    unsafe {
        // PML4[0]: 1:1 Identity für den unmittelbaren `mov cr3`-Übergang.
        pml4.add(0).write(pdpt_id_phys | PAGE_P_RW);
        // PML4[256]: Direct Physical Map (`0xFFFF_8000_0000_0000 + phys`).
        pml4.add(256).write(pdpt_id_phys | PAGE_P_RW);
        // PML4[511]: Higher-Half Kernel (`0xFFFF_FFFF_8000_0000 .. +1 GiB`).
        pml4.add(511).write(pdpt_hh_phys | PAGE_P_RW);
    }
    Some(pml4_phys)
}

/// Extrahiert den `YYYYMMDD-HHMMSS`-Zeitstempel aus `log_name_utf16` (`<MODELL>-YYYYMMDD-HHMMSS-boot.log`)
/// für `BootInfo::boot_time_packed` (`[UX-12]` `#58`), damit `*-boot.log` und `*-kernel.log`
/// exakt denselben Zeitstempel tragen.
fn parse_packed_ts_from_log_name(log_name_utf16: &[u16; 48]) -> u64 {
    let mut ascii = [0u8; 48];
    let mut len = 0usize;
    for &u in log_name_utf16 {
        if u == 0 {
            break;
        }
        ascii[len] = if u < 128 { u as u8 } else { b'?' };
        len += 1;
    }
    let s = &ascii[..len];
    // Suche Pattern `YYYYMMDD-HHMMSS` (15 Bytes)
    let parse_n = |sl: &[u8]| -> Option<u16> {
        let mut v = 0u16;
        for &b in sl {
            if !b.is_ascii_digit() {
                return None;
            }
            v = v.checked_mul(10)?.checked_add((b - b'0') as u16)?;
        }
        Some(v)
    };
    if len >= 15 {
        for i in 0..=(len - 15) {
            if s[i + 8] == b'-' {
                if let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(sec)) = (
                    parse_n(&s[i..i + 4]),
                    parse_n(&s[i + 4..i + 6]),
                    parse_n(&s[i + 6..i + 8]),
                    parse_n(&s[i + 9..i + 11]),
                    parse_n(&s[i + 11..i + 13]),
                    parse_n(&s[i + 13..i + 15]),
                ) {
                    if y >= 2000 && (1..=12).contains(&mo) && (1..=31).contains(&d) {
                        return ferrum_common::pack_boot_timestamp(
                            y, mo as u8, d as u8, h as u8, mi as u8, sec as u8,
                        );
                    }
                }
            }
        }
    }
    0
}

/// Lädt den modellspezifischen ELF64-Kernel vom Boot-Volume (`\EFI\BOOT\<name>` oder `\<name>`),
/// validiert ihn per `xmas-elf`, lädt alle `PT_LOAD`-Segmente in den Hauptspeicher,
/// führt `ExitBootServices()` aus und springt zu `kernel_entry(&boot_info)`.
///
/// Gibt bei einem Ladefehler eine kurze Fehlerbegründung zurück (kehrt bei Erfolg niemals zurück).
#[allow(clippy::too_many_arguments)]
unsafe fn try_load_and_jump_kernel(
    image_handle: Handle,
    st: &SystemTable,
    target: HardwareTarget,
    boot_mode: BootMode,
    gop: &GopFramebuffer,
    anim_state: &ferrum_common::BootAnimState,
    nvram_handoff: &NvramBootHandoff,
    bg_audio: &mut Option<BackgroundAudio>,
    log_name_utf16: &[u16; 48],
    boot_log: &mut StackBuf<2560>,
) -> &'static str {
    let kname = kernel_filename(target);
    let path_ferrumos = encode_utf16_path::<64>("\\EFI\\FerrumOS\\", kname);
    let path_efi = encode_utf16_path::<64>("\\EFI\\BOOT\\", kname);
    let path_root = encode_utf16_path::<64>("\\", kname);
    let bg_audio_ptr: *mut Option<BackgroundAudio> = bg_audio;

    let (file_addr, file_len, file_pages) = match unsafe {
        read_boot_file_to_pages(
            image_handle,
            st.boot_services,
            path_ferrumos.as_ptr(),
            || {
                if let Some(ref mut player) = *bg_audio_ptr {
                    player.pump();
                }
            },
        )
    } {
        Ok(res) => res,
        Err(_) => match unsafe {
            read_boot_file_to_pages(image_handle, st.boot_services, path_efi.as_ptr(), || {
                if let Some(ref mut player) = *bg_audio_ptr {
                    player.pump();
                }
            })
        } {
            Ok(res) => res,
            Err(_) => match unsafe {
                read_boot_file_to_pages(image_handle, st.boot_services, path_root.as_ptr(), || {
                    if let Some(ref mut player) = *bg_audio_ptr {
                        player.pump();
                    }
                })
            } {
                Ok(res) => res,
                Err(status) => {
                    let _ = writeln!(
                        boot_log,
                        "kernel: '{}' nicht gefunden (0x{:X})",
                        kname, status
                    );
                    return "kernel file not found";
                }
            },
        },
    };

    let file_slice =
        unsafe { core::slice::from_raw_parts(file_addr as usize as *const u8, file_len) };
    let expected_target = ferrum_common::kimg::KernelTargetId::from_hardware_target(target);
    let allow_unsigned = !cfg!(feature = "require-signed-kernel");
    let pubkey = &ferrum_common::EMBEDDED_KERNEL_SIGNING_PUBKEY;
    let img_kind = match ferrum_common::kimg::verify_and_inspect_kernel(
        file_slice,
        expected_target,
        pubkey,
        allow_unsigned,
    ) {
        Ok(k) => k,
        Err(err) => {
            if !st.boot_services.is_null() {
                unsafe {
                    let _ = ((*st.boot_services).free_pages)(file_addr, file_pages);
                }
            }
            let (log_msg, ui_msg) = match err {
                ferrum_common::kimg::KernelImageError::SignatureInvalid => (
                    "Kernel-Signatur ungueltig (Ed25519)",
                    "Kernel-Signatur ungueltig (Ed25519)",
                ),
                ferrum_common::kimg::KernelImageError::TargetMismatch => (
                    "Kernel-Target passt nicht zum MacBook-Modell",
                    "kernel target mismatch",
                ),
                ferrum_common::kimg::KernelImageError::UnsignedRejected => (
                    "Unsignierter Kernel im Strict-Mode abgelehnt",
                    "unsigned kernel rejected",
                ),
                _ => (
                    "unbekanntes oder defektes Image-Format",
                    "invalid kernel format",
                ),
            };
            let _ = writeln!(boot_log, "kernel: {} ({})", log_msg, kname);
            return ui_msg;
        }
    };

    let (elf_addr, elf_len, elf_pages, lz4_info) = match img_kind {
        ferrum_common::kimg::KernelImageKind::RawElf64 => (file_addr, file_len, file_pages, None),
        ferrum_common::kimg::KernelImageKind::Lz4(hdr) => {
            let raw_len = hdr.uncompressed_size as usize;
            let raw_pages = raw_len.div_ceil(4096);
            let Some(raw_addr) = (unsafe { allocate_pages_any(st.boot_services, raw_pages) })
            else {
                if !st.boot_services.is_null() {
                    unsafe {
                        let _ = ((*st.boot_services).free_pages)(file_addr, file_pages);
                    }
                }
                let _ = writeln!(
                    boot_log,
                    "kernel: LZ4-Zielpuffer ({} Seiten) fehlgeschlagen",
                    raw_pages
                );
                return "kernel lz4 alloc failed";
            };
            let raw_slice =
                unsafe { core::slice::from_raw_parts_mut(raw_addr as usize as *mut u8, raw_len) };
            let t0 = read_tsc();
            let unpack_res = ferrum_common::kimg::unpack_lz4_kernel(file_slice, raw_slice);
            let t1 = read_tsc();
            if let Some(ref mut player) = bg_audio {
                player.pump();
            }
            if !st.boot_services.is_null() {
                unsafe {
                    let _ = ((*st.boot_services).free_pages)(file_addr, file_pages);
                }
            }
            if unpack_res.is_err() {
                if !st.boot_services.is_null() {
                    unsafe {
                        let _ = ((*st.boot_services).free_pages)(raw_addr, raw_pages);
                    }
                }
                let _ = writeln!(
                    boot_log,
                    "kernel: LZ4-Entpacken/CRC-32 fehlgeschlagen ({})",
                    kname
                );
                return "kernel lz4 unpack/crc failed";
            }
            let decomp_us = if anim_state.tsc_hz > 0 {
                ((t1.wrapping_sub(t0) as u128 * 1_000_000) / anim_state.tsc_hz as u128) as u64
            } else {
                0
            };
            (
                raw_addr,
                raw_len,
                raw_pages,
                Some((hdr.uncompressed_crc32, decomp_us, false, "legacy")),
            )
        }
        ferrum_common::kimg::KernelImageKind::Lz4V2(hdr) => {
            let raw_len = hdr.uncompressed_size as usize;
            let raw_pages = raw_len.div_ceil(4096);
            let Some(raw_addr) = (unsafe { allocate_pages_any(st.boot_services, raw_pages) })
            else {
                if !st.boot_services.is_null() {
                    unsafe {
                        let _ = ((*st.boot_services).free_pages)(file_addr, file_pages);
                    }
                }
                let _ = writeln!(
                    boot_log,
                    "kernel: LZ4-Zielpuffer ({} Seiten) fehlgeschlagen",
                    raw_pages
                );
                return "kernel lz4 alloc failed";
            };
            let raw_slice =
                unsafe { core::slice::from_raw_parts_mut(raw_addr as usize as *mut u8, raw_len) };
            let t0 = read_tsc();
            let unpack_res = ferrum_common::kimg::unpack_verified_v2(file_slice, &hdr, raw_slice);
            let t1 = read_tsc();
            if let Some(ref mut player) = bg_audio {
                player.pump();
            }
            if !st.boot_services.is_null() {
                unsafe {
                    let _ = ((*st.boot_services).free_pages)(file_addr, file_pages);
                }
            }
            if unpack_res.is_err() {
                if !st.boot_services.is_null() {
                    unsafe {
                        let _ = ((*st.boot_services).free_pages)(raw_addr, raw_pages);
                    }
                }
                let _ = writeln!(
                    boot_log,
                    "kernel: LZ4-Entpacken/CRC-32 fehlgeschlagen ({})",
                    kname
                );
                return "kernel lz4 unpack/crc failed";
            }
            let decomp_us = if anim_state.tsc_hz > 0 {
                ((t1.wrapping_sub(t0) as u128 * 1_000_000) / anim_state.tsc_hz as u128) as u64
            } else {
                0
            };
            (
                raw_addr,
                raw_len,
                raw_pages,
                Some((
                    hdr.uncompressed_crc32,
                    decomp_us,
                    true,
                    hdr.target_id.as_str(),
                )),
            )
        }
    };

    let elf_slice = unsafe { core::slice::from_raw_parts(elf_addr as usize as *const u8, elf_len) };
    let summary = match elf64::inspect_elf64(elf_slice) {
        Ok(s) => s,
        Err(_) => {
            if !st.boot_services.is_null() {
                unsafe {
                    let _ = ((*st.boot_services).free_pages)(elf_addr, elf_pages);
                }
            }
            let _ = writeln!(
                boot_log,
                "kernel: ELF64-Pruefung fehlgeschlagen ({})",
                kname
            );
            return "invalid elf64";
        }
    };

    let load_pages = summary.total_mem_bytes.div_ceil(4096);
    let base_offset = if summary.is_pie {
        let Some(addr) = (unsafe { allocate_pages_any(st.boot_services, load_pages) }) else {
            if !st.boot_services.is_null() {
                unsafe {
                    let _ = ((*st.boot_services).free_pages)(elf_addr, elf_pages);
                }
            }
            let _ = writeln!(
                boot_log,
                "kernel: Allokation ({} Seiten) fehlgeschlagen",
                load_pages
            );
            return "kernel alloc failed";
        };
        addr.wrapping_sub(summary.phys_load_start)
    } else {
        if unsafe { allocate_pages_at(st.boot_services, summary.phys_load_start, load_pages) }
            .is_none()
        {
            if !st.boot_services.is_null() {
                unsafe {
                    let _ = ((*st.boot_services).free_pages)(elf_addr, elf_pages);
                }
            }
            let _ = writeln!(
                boot_log,
                "kernel: AllocateAddress @ 0x{:X} ({} Seiten) fehlgeschlagen",
                summary.phys_load_start, load_pages
            );
            return "kernel fixed alloc failed";
        }
        0
    };

    let loaded = match unsafe { elf64::load_elf64_segments(elf_slice, base_offset) } {
        Ok(l) => l,
        Err(_) => {
            if !st.boot_services.is_null() {
                unsafe {
                    let _ = ((*st.boot_services).free_pages)(elf_addr, elf_pages);
                }
            }
            let _ = writeln!(boot_log, "kernel: PT_LOAD kopieren fehlgeschlagen");
            return "kernel load failed";
        }
    };

    if !st.boot_services.is_null() {
        unsafe {
            let _ = ((*st.boot_services).free_pages)(elf_addr, elf_pages);
        }
    }

    let _ = writeln!(boot_log, "--- Kernel-Handoff ---");
    if let Some((crc32, decomp_us, signed_v2, target_str)) = lz4_info {
        if signed_v2 {
            let _ = writeln!(
                boot_log,
                "kernel: {} FRLZ4K v2 (Ed25519 OK, target={}, pubkey={:02x}{:02x}{:02x}{:02x}..., lz4 {} -> {} B, crc32=0x{:08X}, {} us, {} PT_LOAD) [0x{:X}..0x{:X}] entry=0x{:X}",
                kname,
                target_str,
                pubkey[0],
                pubkey[1],
                pubkey[2],
                pubkey[3],
                file_len,
                elf_len,
                crc32,
                decomp_us,
                loaded.load_segments,
                loaded.phys_load_start,
                loaded.phys_load_end,
                loaded.entry_vaddr
            );
        } else {
            let _ = writeln!(
                boot_log,
                "kernel: {} FRLZ4K v1 (unsigned dev/ci build, lz4 {} -> {} B, crc32=0x{:08X}, {} us, {} PT_LOAD) [0x{:X}..0x{:X}] entry=0x{:X}",
                kname,
                file_len,
                elf_len,
                crc32,
                decomp_us,
                loaded.load_segments,
                loaded.phys_load_start,
                loaded.phys_load_end,
                loaded.entry_vaddr
            );
        }
    } else {
        let _ = writeln!(
            boot_log,
            "kernel: {} (raw {} B, {} PT_LOAD) [0x{:X}..0x{:X}] entry=0x{:X}",
            kname,
            elf_len,
            loaded.load_segments,
            loaded.phys_load_start,
            loaded.phys_load_end,
            loaded.entry_vaddr
        );
    }
    // Eindeutige RTC-Zeitstempel-Logs (`!= *-00000000-*`) direkt per `CREATE` ohne
    // vorherigen `Open(READ|WRITE)`-LFN-Root-Scan anlegen (`A1181` Apple-EFI-1.10-Fix).
    let is_fallback_zero_ts = log_name_utf16
        .windows(10)
        .any(|w| w == [45, 48, 48, 48, 48, 48, 48, 48, 48, 45]); // "-00000000-"
    let _ = unsafe {
        write_boot_log_opts(
            image_handle,
            st.boot_services,
            log_name_utf16.as_ptr(),
            boot_log.as_bytes(),
            is_fallback_zero_ts,
        )
    };

    // Vor `ExitBootServices()` alle vorhandenen signierten Ring-3-Treiber-ELFs aus
    // `\EFI\FERRUM\DRV\*.elf` rein über `EFI_SIMPLE_FILE_SYSTEM_PROTOCOL` in `EfiLoaderData < 4 GiB`
    // laden (`BootInfo` ABI v8 — 0 B USB-/Storage-/FS-Treibercode im Bootloader).
    let preloaded_mods = unsafe {
        fs_boot::preload_driver_modules(image_handle, st.boot_services, || {
            if let Some(ref mut player) = bg_audio {
                player.pump();
            }
        })
    };
    if preloaded_mods.count > 0 || preloaded_mods.addr != 0 {
        let g = preloaded_mods.boot_part_guid;
        let _ = writeln!(
            boot_log,
            "boot_modules: count={} addr=0x{:X} bytes={} boot_lba={} boot_guid={:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            preloaded_mods.count,
            preloaded_mods.addr,
            preloaded_mods.total_bytes,
            preloaded_mods.boot_part_start_lba,
            g[3], g[2], g[1], g[0], g[5], g[4], g[7], g[6], g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15]
        );
    }

    // BootInfo und Memory-Map-Puffer VOR dem finalen GetMemoryMap allozieren.
    let bi_pages = core::mem::size_of::<BootInfo>().div_ceil(4096);
    let Some(bi_addr) = (unsafe { allocate_pages_any(st.boot_services, bi_pages) }) else {
        return "boot_info alloc failed";
    };
    let mmap_pages = 16usize; // 64 KiB Puffer für UEFI-Memory-Map
    let mmap_cap = mmap_pages * 4096;
    let Some(mmap_addr) = (unsafe { allocate_pages_any(st.boot_services, mmap_pages) }) else {
        return "mmap alloc failed";
    };

    // Vor dem Handoff-Snapshot alle 4×500-ms-Ringpuffer-Blöcke (2,0 s Vorlauf) voll nachfüttern,
    // damit auch beim schnellen Single-Pass-Splash (< 300 ms auf A1502) kein Underrun vor Step 8
    // auftritt — und danach `player.pump()` NICHT mehr ohne Update von `BootInfo.audio` aufrufen!
    if let Some(ref mut player) = bg_audio {
        for _ in 0..4 {
            player.pump();
        }
    }

    let audio_state = bg_audio
        .as_ref()
        .map(|a| a.handoff_state())
        .unwrap_or_else(AudioHandoffState::empty);

    let rsdp_addr = unsafe { find_acpi_rsdp(st) };
    let smbios_addr = unsafe { find_smbios_table(st) };
    // Auf 32-Bit-EFI dürfen Runtime-Services-Funktionszeiger im 64-Bit-Kernel
    // nicht direkt angesprungen werden (32-Bit-IA32-Maschinencode → #GP/Crash).
    #[cfg(target_pointer_width = "64")]
    let (runtime_services_addr, get_variable_addr, set_variable_addr) = (
        st.runtime_services as usize as u64,
        unsafe { runtime_get_variable_addr(st.runtime_services) },
        unsafe { runtime_set_variable_addr(st.runtime_services) },
    );
    #[cfg(target_pointer_width = "32")]
    let (runtime_services_addr, get_variable_addr, set_variable_addr) = (0u64, 0u64, 0u64);

    // 32→64-Bit Long-Mode-Seitentabellen (24 KiB, 2-MiB-HugePages) inkl. Direct Physical Map
    // (`0xFFFF_8000_0000_0000`) & Higher-Half-Kernel-Alias (`0xFFFF_FFFF_8000_0000`) anlegen.
    #[cfg(target_arch = "x86")]
    let lm_tables = {
        let Some(tables) =
            (unsafe { trampoline32::prepare_identity_pagetables_4g(st.boot_services) })
        else {
            return "long-mode pagetable alloc failed";
        };
        unsafe { trampoline32::link_direct_physmap_4g(&tables) };
        let hh_span = loaded.phys_load_end.max(256 * 1024 * 1024);
        if !unsafe {
            trampoline32::map_higher_half_alias_2m(
                st.boot_services,
                &tables,
                0xFFFF_FFFF_8000_0000,
                0,
                hh_span,
            )
        } {
            return "higher-half alias pagetable alloc failed";
        }
        tables
    };
    #[cfg(target_arch = "x86")]
    if loaded.phys_load_end > u32::MAX as u64 || bi_addr > u32::MAX as u64 {
        return "64-bit handoff address above 4 GiB";
    }

    // Auf 64-Bit-UEFI vor `ExitBootServices()` Bootstrap-Higher-Half-Seitentabellen (< 4 GiB)
    // aufbauen: Identity `0..max_phys` (`PML4[0]`), Direct Physical Map `0xFFFF_8000_0000_0000`
    // (`PML4[256]`) und Higher-Half-Kernel-Alias `0xFFFF_FFFF_8000_0000..+1 GiB` (`PML4[511]`).
    #[cfg(target_arch = "x86_64")]
    let Some(bootstrap_pml4) = (unsafe {
        prepare_bootstrap_higher_half_x64(
            st,
            gop,
            anim_state,
            &audio_state,
            &loaded,
            bi_addr,
            mmap_addr,
            mmap_cap,
            rsdp_addr,
            smbios_addr,
            runtime_services_addr,
            get_variable_addr,
            set_variable_addr,
        )
    }) else {
        return "higher-half bootstrap pagetable alloc failed";
    };

    let _ = writeln!(
        boot_log,
        "handoff: rsdp=0x{:X} smbios=0x{:X} mode={:?} efi_bits={}",
        rsdp_addr,
        smbios_addr,
        boot_mode,
        usize::BITS
    );

    let boot_info_ptr = bi_addr as usize as *mut BootInfo;
    unsafe {
        boot_info_ptr.write(BootInfo {
            magic: FERRUM_BOOT_MAGIC,
            abi_version: FERRUM_BOOT_ABI_VERSION,
            struct_size: core::mem::size_of::<BootInfo>() as u32,
            framebuffer: gop.info,
            has_framebuffer: true,
            efi_pointer_width: usize::BITS as u8,
            _pad_fb: [0; 6],
            anim: *anim_state,
            audio: audio_state,
            memory_map_ptr: mmap_addr,
            memory_map_len: 0,
            memory_map_desc_size: 0,
            memory_map_desc_version: 0,
            _pad_mmap: 0,
            rsdp_addr,
            smbios_addr,
            kernel_load_start: loaded.phys_load_start,
            kernel_load_end: loaded.phys_load_end,
            runtime_services_addr,
            get_variable_addr,
            set_variable_addr,
            nvram: *nvram_handoff,
            target,
            boot_mode,
            boot_modules_addr: preloaded_mods.addr,
            boot_modules_bytes: preloaded_mods.total_bytes,
            boot_time_packed: parse_packed_ts_from_log_name(log_name_utf16),
            boot_pre_handoff_ms: anim_state.elapsed_ms(read_tsc()).unwrap_or(0),
        });
    }

    // Interrupts sperren und strikte Retry-Schleife für GetMemoryMap -> ExitBootServices.
    let bs = unsafe { &*st.boot_services };
    unsafe { core::arch::asm!("cli", options(nomem, nostack, preserves_flags)) };
    for _ in 0..8 {
        let Ok((map_len, map_key, desc_size, desc_version)) = (unsafe {
            get_memory_map_raw(st.boot_services, mmap_addr as usize as *mut u8, mmap_cap)
        }) else {
            continue;
        };
        unsafe {
            (*boot_info_ptr).memory_map_len = map_len as u64;
            (*boot_info_ptr).memory_map_desc_size = desc_size as u64;
            (*boot_info_ptr).memory_map_desc_version = desc_version;
        }
        if (bs.exit_boot_services)(image_handle, map_key) == EFI_SUCCESS {
            #[cfg(target_arch = "x86_64")]
            {
                unsafe {
                    core::arch::asm!(
                        "mov cr3, {pml4}",
                        pml4 = in(reg) bootstrap_pml4,
                        options(nostack, preserves_flags),
                    );
                }
                let entry: unsafe extern "sysv64" fn(*const BootInfo) -> ! =
                    unsafe { core::mem::transmute(loaded.entry_vaddr as usize) };
                unsafe { entry(boot_info_ptr as *const BootInfo) };
            }
            #[cfg(target_arch = "x86")]
            {
                unsafe {
                    trampoline32::enter_long_mode_and_jump(
                        lm_tables,
                        loaded.entry_vaddr,
                        boot_info_ptr as u32,
                    );
                }
            }
        }
    }

    unsafe { core::arch::asm!("sti", options(nomem, nostack, preserves_flags)) };
    "ExitBootServices failed"
}

struct HwDumpContext<'a> {
    hw_prefix: &'a str,
    target: HardwareTarget,
    smbios: Option<&'a sysinfo::SmbiosInfo>,
    cpu: &'a sysinfo::CpuInfo,
    gop: Option<&'a GopFramebuffer>,
    tsc_hz: u64,
    done: bool,
    cached: bool,
    written_ok: bool,
}

/// Führt den Read-Only-Hardware-YAML-Dump (`<MODELL>-hardware.yaml`) höchstens einmalig vor
/// `ExitBootServices()` aus (`Esc`-Konsolenmodus oder explizites `RefreshHwDump` per `F2`).
unsafe fn maybe_write_hw_inventory(
    image_handle: Handle,
    st: &SystemTable,
    ctx: &mut HwDumpContext<'_>,
    force_hw_dump: bool,
    bg_audio: &mut Option<BackgroundAudio>,
    boot_log: &mut StackBuf<2560>,
) {
    if ctx.done {
        return;
    }
    ctx.done = true;
    if let Some(ref mut player) = bg_audio {
        player.pump();
    }
    let hw_cached = !force_hw_dump
        && unsafe { hw_dump::check_existing_hw_inventory_version(image_handle, st, ctx.hw_prefix) };
    if hw_cached {
        ctx.cached = true;
        let _ = writeln!(boot_log, "hw_dump: cached (skip)");
    } else {
        let hw_status = unsafe {
            hw_dump::write_hardware_inventory(
                image_handle,
                st,
                ctx.hw_prefix,
                ctx.target,
                ctx.smbios,
                ctx.cpu,
                ctx.gop,
                ctx.tsc_hz,
            )
        };
        ctx.written_ok = matches!(hw_status, BootLogStatus::Written);
        let _ = writeln!(
            boot_log,
            "{}-hardware.yaml: {}",
            ctx.hw_prefix,
            if ctx.written_ok { "ok" } else { "n/a" }
        );
    }
    if let Some(ref mut player) = bg_audio {
        player.pump();
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn run_gop_bootscreen(
    image_handle: Handle,
    st: &SystemTable,
    target: HardwareTarget,
    boot_mode: BootMode,
    gop: GopFramebuffer,
    boot_entry_tsc: u64,
    expected_duration_ms: u64,
    nvram_handoff: &NvramBootHandoff,
    tsc_hz: u64,
    bg_audio: &mut Option<BackgroundAudio>,
    hw_ctx: &mut HwDumpContext<'_>,
    log_name_utf16: &[u16; 48],
    boot_log: &mut StackBuf<2560>,
) -> Option<BootKeyEvent> {
    let width = gop.info.width as usize;
    let height = gop.info.height as usize;
    let pixels = width.checked_mul(height)?;
    let bb_bytes = pixels.checked_mul(4)?;
    let bb_pages = bb_bytes.div_ceil(4096);

    let bb_addr = unsafe { allocate_pages_any(st.boot_services, bb_pages) }?;
    let hero_pixels = BootScreenRenderer::hero_scratch_pixels(width, height);
    let hero_pages = hero_pixels.checked_mul(4)?.div_ceil(4096);
    let hero_addr = unsafe { allocate_pages_any(st.boot_services, hero_pages) }?;
    let (_, _, logo_pixels) = BootScreenRenderer::logo_sprite_dims(height);
    let logo_pages = logo_pixels.checked_mul(4)?.div_ceil(4096);
    let gear_addr = unsafe { allocate_pages_any(st.boot_services, logo_pages) }?;
    let crab_addr = unsafe { allocate_pages_any(st.boot_services, logo_pages) }?;
    // SAFETY: Alle vier Puffer wurden exklusiv mit passender Größe alloziert (`prev_buffer` entfällt!).
    let backbuffer =
        unsafe { core::slice::from_raw_parts_mut(bb_addr as usize as *mut u32, pixels) };
    let hero_scratch =
        unsafe { core::slice::from_raw_parts_mut(hero_addr as usize as *mut u32, hero_pixels) };
    let logo_gear =
        unsafe { core::slice::from_raw_parts_mut(gear_addr as usize as *mut u32, logo_pixels) };
    let logo_crab =
        unsafe { core::slice::from_raw_parts_mut(crab_addr as usize as *mut u32, logo_pixels) };

    // Referenzzeitpunkt `t = 0.0` für die gemeinsame `RDTSC`-Zeitbasis (Eintritt in `efi_main`).
    let boot_start_tsc = boot_entry_tsc;
    let splash_init_t0 = read_tsc();
    let splash_target_ms = expected_duration_ms.saturating_sub(1_050).max(250);
    let mut fallback_ms: u64 = 0;

    // Apple EFI: in den Grafikmodus wechseln, damit kein Text-Cursor den Framebuffer übermalt.
    let _ = unsafe { ensure_graphics_console(st.boot_services) };

    let masks = ColorMasks {
        red: gop.red_mask,
        green: gop.green_mask,
        blue: gop.blue_mask,
    };

    // Phase 1: Sofortige Ausgangsseite + schrittweises Smooth-Fade-In aller Layer
    // (vom schnellsten zum aufwendigsten), dabei laufen Stages `1.` bis `5.` sichtbar durch.
    // `on_step` (Fade-Pacing) und `on_pump` (Audio-Nachfüttern ohne Stall) sind bewusst getrennt!
    let init_stages = [
        BOOT_STAGES[0],
        BOOT_STAGES[1],
        BOOT_STAGES[2],
        BOOT_STAGES[3],
        BOOT_STAGES[4],
    ];
    let bg_audio_ptr: *mut Option<BackgroundAudio> = bg_audio;
    let mut polled_key = BootKeyEvent::None;
    let polled_key_ptr: *mut BootKeyEvent = &mut polled_key;
    let mut fb_sink = unsafe { LinearFramebuffer::from_info(gop.info) }?;
    let boot_fgf_bytes = unsafe { fs_boot::load_boot_fgf_bytes(image_handle, st.boot_services) };
    let mut renderer = BootScreenRenderer::init_fast_single_pass(
        backbuffer,
        hero_scratch,
        logo_gear,
        logo_crab,
        &mut fb_sink,
        width,
        height,
        gop.info.format,
        masks,
        FERRUM_VERSION_LABEL,
        &init_stages,
        compute_boot_progress(
            if tsc_hz > 0 {
                ((splash_init_t0.wrapping_sub(boot_start_tsc) as u128 * 1_000) / tsc_hz as u128)
                    as u64
            } else {
                0
            }
            .saturating_add(160),
            splash_target_ms,
        )
        .min(0.65),
        || unsafe {
            if let Some(ref mut player) = *bg_audio_ptr {
                player.pump();
            }
            if *polled_key_ptr == BootKeyEvent::None {
                let k = poll_boot_key(st.con_in);
                if k != BootKeyEvent::None {
                    *polled_key_ptr = k;
                }
            }
        },
    );

    if let Some(fgf_bytes) = boot_fgf_bytes {
        match renderer.set_boot_fgf(fgf_bytes) {
            Ok(hdr) => {
                let _ = writeln!(
                    boot_log,
                    "boot_fgf: loaded ({} B, {} glyphs, Tier {}, CRC-32=0x{:08X})",
                    fgf_bytes.len(),
                    hdr.glyph_count,
                    hdr.max_file_tier,
                    hdr.crc32
                );
            }
            Err(_) => {
                let _ = writeln!(
                    boot_log,
                    "boot_fgf: invalid (fallback to static spline font)"
                );
            }
        }
    } else {
        let _ = writeln!(
            boot_log,
            "boot_fgf: not found (fallback to static spline font)"
        );
    }

    let splash_init_ms = if tsc_hz > 0 {
        ((read_tsc().wrapping_sub(splash_init_t0) as u128 * 1_000) / tsc_hz as u128) as u64
    } else {
        0
    };
    let prev_saved_kib = (bb_pages.saturating_mul(4096)) / 1024;
    let _ = writeln!(boot_log, "--- Grafik-Perf ---");
    let _ = writeln!(
        boot_log,
        "splash_init_ms: {} ms (single-pass WB-RAM, {} KiB prev_buffer eingespart)",
        splash_init_ms, prev_saved_kib
    );

    // Shared State (`#[repr(C)]`) für nahtlose Übergabe über `ExitBootServices()` (M3).
    let mut anim_state = renderer.initial_anim_state(boot_start_tsc, tsc_hz, expected_duration_ms);
    let now_after_init = read_tsc();
    if let Some(ms) = anim_state.elapsed_ms(now_after_init) {
        let est = compute_boot_progress(ms, splash_target_ms);
        anim_state.progress = anim_state.progress.max(est).clamp(0.0, 1.0);
    }
    let frame_step_us: usize = 16_000;
    let mut logged_ticks = false;
    let mut done_msg = StackBuf::<64>::new();

    // Späte Boot-Tastenabfrage (kombiniert mit während `init_layered` gepollter Taste).
    if polled_key == BootKeyEvent::None {
        polled_key = unsafe { poll_boot_key(st.con_in) };
    }
    if boot_mode == BootMode::Graphics && polled_key == BootKeyEvent::Esc {
        return Some(BootKeyEvent::Esc);
    }
    if polled_key == BootKeyEvent::RefreshHwDump {
        unsafe {
            maybe_write_hw_inventory(image_handle, st, hw_ctx, true, bg_audio, boot_log);
        }
    }
    let mut final_boot_mode = boot_mode;
    if final_boot_mode == BootMode::Graphics {
        final_boot_mode = match polled_key {
            BootKeyEvent::FaultBp => BootMode::FaultTestBp,
            BootKeyEvent::FaultPanic => BootMode::FaultTestPanic,
            BootKeyEvent::FaultPf => BootMode::FaultTestPf,
            BootKeyEvent::Esc | BootKeyEvent::RefreshHwDump | BootKeyEvent::None => final_boot_mode,
        };
    }

    // Einmaliger Versuch: modellspezifischen ELF64-Kernel laden, ExitBootServices ausführen
    // und in den Kernel springen (Log wird darin genau einmalig geflusht).
    let kernel_err = unsafe {
        try_load_and_jump_kernel(
            image_handle,
            st,
            target,
            final_boot_mode,
            &gop,
            &anim_state,
            nvram_handoff,
            bg_audio,
            log_name_utf16,
            boot_log,
        )
    };
    let _ = writeln!(boot_log, "Fallback auf Bootscreen-Loop: {}", kernel_err);
    let _ = unsafe {
        write_boot_log(
            image_handle,
            st.boot_services,
            log_name_utf16.as_ptr(),
            boot_log.as_bytes(),
        )
    };

    // Zone-3-Cache (statischer Glow + statische `errum`-Fills) nur im UEFI-Fallback-Loop aufbauen,
    // damit im normalen Kernel-Boot weder ~150-250 ms Rechenzeit noch mehrere MiB RAM anfallen.
    let title_cache_px = BootScreenRenderer::title_cache_pixels(width, height);
    if title_cache_px > 0 {
        if let Some(cache_pages) = title_cache_px.checked_mul(4).map(|b| b.div_ceil(4096)) {
            if let (Some(glow_addr), Some(static_addr)) = (
                unsafe { allocate_pages_any(st.boot_services, cache_pages) },
                unsafe { allocate_pages_any(st.boot_services, cache_pages) },
            ) {
                let glow_buf = unsafe {
                    core::slice::from_raw_parts_mut(glow_addr as usize as *mut u32, title_cache_px)
                };
                let static_buf = unsafe {
                    core::slice::from_raw_parts_mut(
                        static_addr as usize as *mut u32,
                        title_cache_px,
                    )
                };
                renderer.enable_title_cache(glow_buf, static_buf, &mut || {
                    if let Some(ref mut player) = unsafe { &mut *bg_audio_ptr } {
                        player.pump();
                    }
                });
                if let Some(greek_addr) =
                    unsafe { allocate_pages_any(st.boot_services, cache_pages) }
                {
                    let greek_buf = unsafe {
                        core::slice::from_raw_parts_mut(
                            greek_addr as usize as *mut u32,
                            title_cache_px,
                        )
                    };
                    renderer.enable_greek_cache(greek_buf);
                }
            }
        }
    }

    let mut fallback_title = StackBuf::<64>::new();
    let _ = write!(fallback_title, "6. Fallback: {}", kernel_err);

    // Phase 2: Endlose deterministische `RDTSC`-Animation (Funken, Swirl-Pulse,
    // Ladebalken-Schimmer sowie synchrone, dezente Transformation auf `Ϝ`, `Ω`, `Σ`).
    loop {
        if let Some(ref mut player) = bg_audio {
            player.pump();
        }
        let now_tsc = read_tsc();
        let now_ms = anim_state.elapsed_ms(now_tsc).unwrap_or(fallback_ms);
        let target_p = compute_boot_progress(now_ms, splash_target_ms);
        anim_state.progress = anim_state.progress.max(target_p).clamp(0.0, 1.0);

        let (line1, line2) = if now_ms >= splash_target_ms {
            done_msg.len = 0;
            let avg_us = renderer.avg_tick_us(tsc_hz);
            let max_us = renderer.max_tick_us(tsc_hz);
            if let Some(ref player) = bg_audio {
                let _ = write!(
                    done_msg,
                    "Init {}ms tick {}/{}us | Audio r={}us gap={}ms ur={}",
                    splash_init_ms,
                    avg_us,
                    max_us,
                    player.max_render_us(),
                    player.max_gap_ms(),
                    player.underrun_count()
                );
            } else {
                let _ = write!(
                    done_msg,
                    "Boot {}ms | Init {}ms tick {}/{}us",
                    now_ms, splash_init_ms, avg_us, max_us
                );
            }
            (fallback_title.as_str(), done_msg.as_str())
        } else {
            progress_messages(anim_state.progress)
        };

        // SAFETY: Framebuffer-Größe wurde durch `locate_gop` validiert.
        renderer.tick(&mut fb_sink, &mut anim_state, now_tsc, line1, line2);
        if !logged_ticks && renderer.tick_count() >= 60 {
            let avg_us = renderer.avg_tick_us(tsc_hz);
            let max_us = renderer.max_tick_us(tsc_hz);
            if let Some(ref player) = bg_audio {
                let _ = writeln!(
                    boot_log,
                    "tick_60: avg={} us max={} us | Audio r={} us gap={} ms ur={}",
                    avg_us,
                    max_us,
                    player.max_render_us(),
                    player.max_gap_ms(),
                    player.underrun_count()
                );
            } else {
                let _ = writeln!(boot_log, "tick_60: avg={} us max={} us", avg_us, max_us);
            }
            let _ = unsafe {
                write_boot_log(
                    image_handle,
                    st.boot_services,
                    log_name_utf16.as_ptr(),
                    boot_log.as_bytes(),
                )
            };
            logged_ticks = true;
        }
        unsafe { stall_us(st.boot_services, frame_step_us) };
        fallback_ms = fallback_ms.saturating_add(16);
    }
}

/// UEFI-Einstiegspunkt (`EFI/BOOT/BOOTX64.EFI`).
///
/// # Safety
/// Darf nur von der UEFI-Firmware mit einem gültigen `EFI_SYSTEM_TABLE`-Zeiger
/// (vor `ExitBootServices`) aufgerufen werden.
#[no_mangle]
pub unsafe extern "efiapi" fn efi_main(
    image_handle: Handle,
    system_table: *mut SystemTable,
) -> Status {
    if system_table.is_null() {
        halt_forever();
    }

    // Frühester Messstart der gesamten Bootdauer (Eintritt in `efi_main`).
    let boot_entry_tsc = read_tsc();

    // Runtime-AVX-Dispatch nur aktivieren, wenn `efi_start` sowohl `CR4.OSXSAVE`
    // als auch `XCR0[x87|SSE|AVX]` tatsächlich freigeschaltet hat.
    let (_, cr4_boot, xcr0_boot) = read_fp_control_regs();
    let avx_runtime_ok = (cr4_boot & (1 << 18)) != 0 && (xcr0_boot & 0x7) == 0x7;
    ferrum_common::audio_dt::set_runtime_avx(avx_runtime_ok);
    ferrum_hal::framebuf::set_runtime_avx(avx_runtime_ok);

    // SAFETY: Die UEFI-Firmware übergibt einen gültigen `EFI_SYSTEM_TABLE`-Pointer.
    let st = unsafe { &*system_table };

    // SMBIOS vor Audio-Start lesen, damit Ivy Bridge (A1278/A1425) direktes <4-GiB-DMA
    // in `EfiLoaderData` nutzt und A1181 erkannt wird (vorerst ohne Audio).
    // SAFETY: `st.configuration_table` und `st.number_of_table_entries` stammen aus dem aktiven `EFI_SYSTEM_TABLE`.
    let smbios = unsafe { read_smbios_info(st.configuration_table, st.number_of_table_entries) };
    let target = detect_hardware_target(smbios.as_ref());

    // MacBook1,1 (Core Duo, reine 32-Bit-CPU ohne Long Mode) sauber mit Diagnose stoppen.
    if !cpu_supports_long_mode() {
        let _ = unsafe { ensure_text_console(st.boot_services) };
        let mut msg = StackBuf::<256>::new();
        let _ = writeln!(msg, "=== FerrumOS v{} (BOOTIA32.EFI) ===", FERRUM_VERSION);
        let _ = writeln!(
            msg,
            "Abbruch: CPU unterstuetzt keinen 64-Bit Long Mode (z. B. MacBook1,1 Core Duo)."
        );
        let (_, log_name_utf16) = format_log_filename(st.runtime_services, smbios.as_ref());
        let _ = unsafe {
            write_boot_log(
                image_handle,
                st.boot_services,
                log_name_utf16.as_ptr(),
                msg.as_bytes(),
            )
        };
        if let Some(mut con) = unsafe { Console::from_raw(st.con_out) } {
            con.reset(false);
            con.set_attribute(color::attribute(color::WHITE, color::BG_BLACK));
            con.clear();
            con.enable_cursor(true);
            let _ = con.write_str(msg.as_str());
        }
        halt_forever();
    }

    // Früh prüfen, ob der Benutzer eine Boot-Taste gedrückt hat (`Esc`, `F8`, `F9`, `Del`/`⌫`).
    let mut boot_key = unsafe { poll_boot_key(st.con_in) };
    let mut console_mode = boot_key == BootKeyEvent::Esc;

    let prefer_direct_dma = matches!(
        target,
        HardwareTarget::A1278 | HardwareTarget::A1425 | HardwareTarget::A1181
    );

    // Einmaliges Read-Only-Lesen von `BootConfig`, `ChimeVolume` sowie der 3 Rohbytes von
    // `GeoPosition` vor `ExitBootServices()` (ohne `h3o`, vermeidet frühe Runtime-NVRAM-Aufrufe).
    let get_var_addr = unsafe { runtime_get_variable_addr(st.runtime_services) };
    let nvram_reader = NvramReader::new(EfiGetVariableReader::new(get_var_addr));
    let mut nvram_handoff = nvram_reader.read_boot_settings();
    nvram_reader.preload_geo_raw(&mut nvram_handoff);

    let expected_duration_ms =
        decode_boot_time_ms(nvram_handoff.boot_config).unwrap_or(DEFAULT_FIRST_BOOT_EST_MS);
    let play_boot_audio =
        should_play_available_asset(nvram_handoff.boot_config, nvram_handoff.chime_volume);
    let audio_volume_q15 = volume_to_gain_q15(nvram_handoff.chime_volume);

    // Sofortiger Start von Intel HDA nur bei aktivem Chime1 + unmuted + Volume > 0.
    // SAFETY: `st.boot_services` ist vor `ExitBootServices` gültig.
    let (chime, mut bg_audio, pci_io_diag) = if play_boot_audio {
        unsafe { start_background_audio(st.boot_services, 0, prefer_direct_dma, audio_volume_q15) }
    } else {
        (
            ferrum_hal::audio::AudioDiagReport::empty(0),
            None,
            (false, 0, 0, 0),
        )
    };
    let mut tsc_hz = chime.calibrated_tsc_hz;
    if tsc_hz == 0 {
        tsc_hz = unsafe { calibrate_tsc_hz(st.boot_services) };
    }

    // SAFETY: `st.boot_services` stammt aus dem aktiven `EFI_SYSTEM_TABLE` vor `ExitBootServices`.
    let mem_stats = unsafe { query_memory_stats(st.boot_services) };
    if let Some(ref mut player) = bg_audio {
        player.pump();
    }
    let cpu = read_cpu_info();
    if let Some(ref mut player) = bg_audio {
        player.pump();
    }
    let (gop, fb_source_label, fb_pci_id) = match unsafe { locate_gop(st.boot_services) } {
        Some(fb) => (Some(fb), "GOP", None),
        None => match unsafe { uga::locate_uga_framebuffer(st.boot_services) } {
            Some(uga_fb) => (
                Some(uga_fb.gop),
                uga_fb.source_label,
                Some((uga_fb.pci_vendor, uga_fb.pci_device)),
            ),
            None => (None, "n/v", None),
        },
    };
    if let Some(ref mut player) = bg_audio {
        player.pump();
    }
    // Nicht-blockierender Tastencheck (das eigentliche Polling läuft überlappt in `init_layered`).
    if boot_key == BootKeyEvent::None {
        let k = unsafe { poll_boot_key(st.con_in) };
        if k != BootKeyEvent::None {
            boot_key = k;
            if k == BootKeyEvent::Esc {
                console_mode = true;
            }
        }
    }

    let mut boot_log = StackBuf::<2560>::new();
    let (log_name, log_name_utf16) = format_log_filename(st.runtime_services, smbios.as_ref());

    // SAFETY: `st.con_out` stammt aus dem aktiven `EFI_SYSTEM_TABLE` vor `ExitBootServices`.
    let mut maybe_console = unsafe { Console::from_raw(st.con_out) };
    // Bei fehlendem GOP automatisch auf Textkonsole zurückfallen.
    if gop.is_none() {
        console_mode = true;
    }

    // Apple EFI: Nur im Konsolenmodus explizit in den Textmodus wechseln.
    let cc_result = if console_mode {
        let cc = unsafe { ensure_text_console(st.boot_services) };
        if let Some(ref mut con) = maybe_console {
            con.reset(false);
            con.set_attribute(color::attribute(color::WHITE, color::BG_BLACK));
            con.clear();
            con.enable_cursor(true);
        }
        cc
    } else {
        ConsoleControlResult::NotPresent
    };

    {
        // Im grafischen Default-Modus werden die Diagnosedaten still ins Boot-Log geschrieben;
        // im `Esc`-Konsolenmodus zusätzlich auf `con_out`.
        let mut out = MirrorOut {
            console: if console_mode {
                maybe_console.as_mut()
            } else {
                None
            },
            log: &mut boot_log,
        };

        out.set_attribute(color::attribute(color::LIGHT_CYAN, color::BG_BLACK));
        let _ = writeln!(out, "=== Hello FerrumOS v{} (M2) ===", FERRUM_VERSION);
        out.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));
        let loader_label = if cfg!(target_pointer_width = "32") {
            "BOOTIA32.EFI (32-bit -> 64-bit long mode)"
        } else {
            "BOOTX64.EFI (64-bit)"
        };
        let _ = writeln!(out, "Loader: {}", loader_label);
        let _ = writeln!(
            out,
            "Target: MacBook {:?} -> Kernel: {} | UEFI 0x{:08X}",
            target,
            kernel_filename(target),
            st.hdr.revision
        );
        let _ = write!(out, "Firmware: ");
        // SAFETY: `st.firmware_vendor` ist laut UEFI-Spezifikation nullterminiertes UTF-16.
        unsafe { write_utf16_mirrored(&mut out, st.firmware_vendor) };
        let _ = write!(out, " (0x{:08X}) | CC: ", st.firmware_revision);
        let _ = match cc_result {
            ConsoleControlResult::NotPresent => writeln!(out, "n/v (OK)"),
            ConsoleControlResult::SwitchedToText => writeln!(out, "Textmodus"),
            ConsoleControlResult::SetModeFailed(code) => writeln!(out, "Err 0x{:X}", code),
            ConsoleControlResult::Unavailable => writeln!(out, "BS n/v"),
        };

        out.set_attribute(color::attribute(color::LIGHT_CYAN, color::BG_BLACK));
        let _ = writeln!(out, "--- Hardware ---");
        out.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));

        if let Some(ref info) = smbios {
            let _ = writeln!(
                out,
                "Modell: {} | {} | SMBIOS {}.{}",
                if info.product_name.is_empty() {
                    "unbekannt"
                } else {
                    info.product_name.as_str()
                },
                if info.manufacturer.is_empty() {
                    "-"
                } else {
                    info.manufacturer.as_str()
                },
                info.version_major,
                info.version_minor
            );
            if !info.board_product.is_empty() {
                let _ = writeln!(out, "Board:  {}", info.board_product.as_str());
            }
        } else {
            let _ = writeln!(out, "Modell: SMBIOS nicht gefunden");
        }

        let _ = writeln!(
            out,
            "CPU:    {}",
            if !cpu.brand.is_empty() {
                cpu.brand.as_str()
            } else if !cpu.vendor.is_empty() {
                cpu.vendor.as_str()
            } else {
                "unbekannt"
            }
        );

        if let Some(stats) = mem_stats {
            let total_mib = stats.total_usable_bytes / (1024 * 1024);
            let free_mib = stats.conventional_free_bytes / (1024 * 1024);
            let _ = writeln!(out, "RAM:    {} MiB (frei: {} MiB)", total_mib, free_mib);
        } else {
            let _ = writeln!(out, "RAM:    nicht verfuegbar");
        }

        out.set_attribute(color::attribute(color::LIGHT_CYAN, color::BG_BLACK));
        let _ = writeln!(out, "--- Grafik (GOP) ---");
        out.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));

        if let Some(fb) = gop {
            if let Some((ven, dev)) = fb_pci_id {
                let _ = writeln!(
                    out,
                    "FB ({} [{:04X}:{:04X}]): {}x{} (Stride {} px) | {} @ 0x{:X}",
                    fb_source_label,
                    ven,
                    dev,
                    fb.info.width,
                    fb.info.height,
                    fb.info.stride,
                    pixel_format_name(fb.info.format),
                    fb.info.base
                );
            } else {
                let _ = writeln!(
                    out,
                    "FB ({}): {}x{} (Stride {} px) | {} @ 0x{:X}",
                    fb_source_label,
                    fb.info.width,
                    fb.info.height,
                    fb.info.stride,
                    pixel_format_name(fb.info.format),
                    fb.info.base
                );
            }
            let fb_size = (fb.info.stride as u64)
                .saturating_mul(fb.info.height as u64)
                .saturating_mul(4);
            if let Some(cache) =
                ferrum_hal::framebuf::inspect_framebuffer_caching(fb.info.base, fb_size)
            {
                let _ = writeln!(
                    out,
                    "GOP-Cache (MTRR): {} | mtrr={} vcnt={} match={} def={} base=0x{:X} mask=0x{:X}",
                    cache.fb_type.as_str(),
                    if cache.mtrr_enabled { "an" } else { "aus" },
                    cache.vcnt,
                    if cache.matched_var_range { "ja" } else { "nein" },
                    cache.default_type.as_str(),
                    cache.range_base,
                    cache.range_mask
                );
            } else {
                let _ = writeln!(out, "GOP-Cache (MTRR): n/v");
            }
        } else {
            let _ = writeln!(out, "GOP:    nicht verfuegbar");
        }

        let (cr0, cr4, xcr0) = read_fp_control_regs();
        let fp_label = if avx_runtime_ok {
            "AVX (Runtime aktiviert)"
        } else if cfg!(target_feature = "sse2") {
            "SSE2 (Hardware-FP)"
        } else {
            "Soft-Float"
        };
        let _ = writeln!(
            out,
            "FP-Modus:         {} | CR0=0x{:X} CR4=0x{:X} XCR0=0x{:X}",
            fp_label, cr0, cr4, xcr0
        );
        if tsc_hz > 0 {
            let _ = writeln!(
                out,
                "TSC-Zeitbasis:    {} MHz ({} Hz)",
                tsc_hz / 1_000_000,
                tsc_hz
            );
        } else {
            let _ = writeln!(out, "TSC-Zeitbasis:    Fallback (nicht kalibriert)");
        }

        out.set_attribute(color::attribute(color::LIGHT_CYAN, color::BG_BLACK));
        let _ = writeln!(out, "--- NVRAM ---");
        out.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));

        let mut hex_bc = [0u8; 4];
        let mut hex_vol = [0u8; 4];
        let bc_hex = fmt_hex_u8_or_na(
            nvram_handoff.boot_config_status,
            nvram_handoff.boot_config,
            &mut hex_bc,
        );
        let vol_hex = fmt_hex_u8_or_na(
            nvram_handoff.chime_volume_status,
            nvram_handoff.chime_volume,
            &mut hex_vol,
        );
        let _ = writeln!(
            out,
            "NVRAM BootConfig:  {} ({}, Ziel: {} ms)",
            bc_hex,
            get_chime(nvram_handoff.boot_config).label(),
            expected_duration_ms
        );
        let _ = writeln!(
            out,
            "NVRAM ChimeVolume: {} ({}, Vol {}/127)",
            vol_hex,
            if chime_muted(nvram_handoff.chime_volume) {
                "muted"
            } else {
                "aktiv"
            },
            chime_volume(nvram_handoff.chime_volume)
        );
        match unsafe { query_variable_info(st.runtime_services, EFI_VAR_NV_BS_RT) } {
            QueryVarInfoResult::Ok {
                max_storage,
                remaining_storage,
                max_variable,
            } => {
                let _ = writeln!(out, "QueryVariableInfo (0x{:X}):", EFI_VAR_NV_BS_RT);
                let _ = writeln!(
                    out,
                    "  MaximumVariableStorageSize:   {} Bytes ({} KiB)",
                    max_storage,
                    max_storage / 1024
                );
                let _ = writeln!(
                    out,
                    "  RemainingVariableStorageSize: {} Bytes ({} KiB)",
                    remaining_storage,
                    remaining_storage / 1024
                );
                let _ = writeln!(
                    out,
                    "  MaximumVariableSize:          {} Bytes ({} KiB)",
                    max_variable,
                    max_variable / 1024
                );
            }
            QueryVarInfoResult::Unavailable => {
                let _ = writeln!(
                    out,
                    "QueryVariableInfo (0x{:X}): n/a (UEFI 0x{:08X} < 2.0)",
                    EFI_VAR_NV_BS_RT, st.hdr.revision
                );
                let _ = writeln!(out, "  MaximumVariableStorageSize:   n/a");
                let _ = writeln!(out, "  RemainingVariableStorageSize: n/a");
                let _ = writeln!(out, "  MaximumVariableSize:          n/a");
            }
            QueryVarInfoResult::Failed(code) => {
                let _ = writeln!(
                    out,
                    "QueryVariableInfo (0x{:X}): n/a (Status 0x{:X})",
                    EFI_VAR_NV_BS_RT, code
                );
                let _ = writeln!(out, "  MaximumVariableStorageSize:   n/a");
                let _ = writeln!(out, "  RemainingVariableStorageSize: n/a");
                let _ = writeln!(out, "  MaximumVariableSize:          n/a");
            }
        }

        out.set_attribute(color::attribute(color::LIGHT_CYAN, color::BG_BLACK));
        let _ = writeln!(out, "--- Audio (Intel HDA) ---");
        out.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));

        if chime.pci_count > 1 {
            let _ = writeln!(out, "HDA-Scan ({} Controller):", chime.pci_count);
            for dev in chime.all_pci.iter().take(chime.pci_count).flatten() {
                let _ = writeln!(
                    out,
                    "  [{:02X}:{:02X}.{:X}] {:04X}:{:04X} ({})",
                    dev.bus,
                    dev.dev,
                    dev.func,
                    dev.vendor_id,
                    dev.device_id,
                    dev.description()
                );
            }
        }
        if let Some(dev) = chime.pci {
            let _ = writeln!(
                out,
                "PCI:    [{:02X}:{:02X}.{:X}] {:04X}:{:04X} ({})",
                dev.bus,
                dev.dev,
                dev.func,
                dev.vendor_id,
                dev.device_id,
                dev.description()
            );
            if dev.is_known_macbook() {
                let _ = writeln!(out, "MacBook-Treffer: ja (A1181/A1278/A1425/A1502)");
            }
        } else {
            let _ = writeln!(out, "PCI:    nicht gefunden");
        }
        if let Some(cad) = chime.codec_addr {
            let _ = writeln!(
                out,
                "Codec:  #{} {:04X}:{:04X} ({})",
                cad,
                (chime.codec_vendor_id >> 16) & 0xFFFF,
                chime.codec_vendor_id & 0xFFFF,
                codec_description(chime.codec_vendor_id)
            );
            let _ = writeln!(
                out,
                "Strategie: {} | SSID={:04X}:{:04X} | CGCTL=0x{:X}->0x{:X} DEVC(cap 0x{:X})=0x{:X}->0x{:X} GPIO=0x{:X} LPIB_2ms={}",
                chime.strategy_name,
                (chime.codec_subsystem_id >> 16) & 0xFFFF,
                chime.codec_subsystem_id & 0xFFFF,
                chime.dbg_cgctl_before,
                chime.dbg_cgctl,
                chime.dbg_pcie_cap,
                chime.dbg_devc_before,
                chime.dbg_devc,
                chime.dbg_gpio_data,
                chime.initial_lpib_2ms
            );
            let _ = writeln!(
                out,
                "DMA:    pci_io={} (direct={} found={} ok={} alloc=0x{:X} map=0x{:X}) CTRL=0x{:X}(cpu=0x{:X}) PCM=0x{:X}(cpu=0x{:X}) SD_CTL=0x{:X} SD_STS=0x{:X} STS_preIC=0x{:X}",
                if chime.dma_pci_io { "ja" } else { "nein" },
                if prefer_direct_dma { "ja" } else { "nein" },
                if pci_io_diag.0 { "ja" } else { "nein" },
                pci_io_diag.3,
                pci_io_diag.1,
                pci_io_diag.2,
                chime.ctrl_dma_addr,
                chime.ctrl_cpu_addr,
                chime.pcm_dma_addr,
                chime.pcm_cpu_addr,
                chime.dbg_sd_ctl,
                chime.dbg_sd_sts,
                chime.dbg_sts_before_ic
            );
            let _ = writeln!(
                out,
                "Routing: AFG={} DAC={} Pin={} STATESTS=0x{:X}{}",
                chime.afg_nid,
                chime.dac_count,
                chime.pin_count,
                chime.statests,
                if chime.used_immediate {
                    " (via IC)"
                } else {
                    ""
                }
            );
        }
        if chime.pci.is_some()
            && (chime.dac_count == 0 || chime.codec_vendor_id == 0 || chime.used_immediate)
        {
            let bar0 = chime.pci.map(|d| d.bar0).unwrap_or(0);
            let _ = writeln!(
                out,
                "HDA-Dbg: BAR0=0x{:X} CMD=0x{:X} PM=0x{:X} GCTL=0x{:X}",
                bar0, chime.dbg_pci_cmd, chime.dbg_pmcsr, chime.dbg_gctl
            );
            let _ = writeln!(
                out,
                "CORB/RIRB: RP=0x{:X} WP=0x{:X} RWP=0x{:X} CTL=0x{:X}/0x{:X} SZ=0x{:X}/0x{:X} STS=0x{:X} IC=0x{:X}",
                chime.dbg_corb_rp,
                chime.dbg_corb_wp,
                chime.dbg_rirb_wp,
                chime.dbg_corbctl,
                chime.dbg_rirbctl,
                chime.dbg_corbsize,
                chime.dbg_rirbsize,
                chime.dbg_sts,
                chime.dbg_ic_vid
            );
        }
        let _ = write!(out, "Chime:  ");
        let _ = match chime.status {
            AudioStatus::ControllerNotFound => writeln!(out, "uebersprungen (kein HDA)"),
            AudioStatus::InvalidBar => writeln!(out, "Fehler (ungueltige BAR0)"),
            AudioStatus::DmaAllocFailed => writeln!(out, "Fehler (DMA-Allokation)"),
            AudioStatus::ResetFailed => writeln!(out, "Fehler (Controller-Reset)"),
            AudioStatus::NoCodecFound => writeln!(out, "Fehler (kein Codec in STATESTS)"),
            AudioStatus::CorbRirbFailed => writeln!(out, "Fehler (CORB/RIRB-Init)"),
            AudioStatus::NoOutputStream => writeln!(out, "Fehler (kein Output-Stream)"),
            AudioStatus::NoDacConfigured => writeln!(out, "Fehler (kein analoger DAC)"),
            AudioStatus::StreamResetFailed => writeln!(out, "Fehler (Stream-Reset)"),
            AudioStatus::Streaming {
                init_us,
                first_block_us,
            } => writeln!(
                out,
                "D.T. Ring-DMA 4x500ms aktiv (Init {} us, Block0 {} us / 500 ms Audio)",
                init_us, first_block_us
            ),
        };
    }

    // Bei erkanntem `Esc` vor dem Log-Flush optional den 220-ms-Chirp abspielen.
    if console_mode && boot_key == BootKeyEvent::Esc {
        unsafe {
            play_esc_feedback_if_enabled(
                &mut bg_audio,
                &nvram_handoff,
                st.boot_services,
                &mut boot_log,
            );
        }
    }

    // Vollständiges Read-Only-Hardware-Inventar (`<MODELL>-hardware.yaml`) nur im
    // `Esc`-Konsolenmodus oder bei explizitem `RefreshHwDump` (`F2`) vor `ExitBootServices()`.
    let mut hw_ctx = HwDumpContext {
        hw_prefix: model_log_prefix(smbios.as_ref()),
        target,
        smbios: smbios.as_ref(),
        cpu: &cpu,
        gop: gop.as_ref(),
        tsc_hz,
        done: false,
        cached: false,
        written_ok: false,
    };
    if console_mode || boot_key == BootKeyEvent::RefreshHwDump {
        unsafe {
            maybe_write_hw_inventory(
                image_handle,
                st,
                &mut hw_ctx,
                boot_key == BootKeyEvent::RefreshHwDump,
                &mut bg_audio,
                &mut boot_log,
            );
        }
    }

    // Boot-Log im Konsolenmodus sofort auf das FAT32-Volume schreiben;
    // im Grafikpfad erfolgt genau ein einzelner Flush kurz vor `ExitBootServices`.
    let mut log_status = if console_mode {
        unsafe {
            write_boot_log(
                image_handle,
                st.boot_services,
                log_name_utf16.as_ptr(),
                boot_log.as_bytes(),
            )
        }
    } else {
        BootLogStatus::Unavailable
    };
    if let Some(ref mut player) = bg_audio {
        player.pump();
    }

    // Letzte Chance auf Boot-Tasten direkt vor dem Wechsel in den Grafikmodus.
    let mut printed_full_boot_log = false;
    if !console_mode {
        let k = unsafe { poll_boot_key(st.con_in) };
        if k == BootKeyEvent::Esc {
            boot_key = k;
            console_mode = true;
            let _ = unsafe { ensure_text_console(st.boot_services) };
            unsafe {
                play_esc_feedback_if_enabled(
                    &mut bg_audio,
                    &nvram_handoff,
                    st.boot_services,
                    &mut boot_log,
                );
                maybe_write_hw_inventory(
                    image_handle,
                    st,
                    &mut hw_ctx,
                    false,
                    &mut bg_audio,
                    &mut boot_log,
                );
            }
            log_status = unsafe {
                write_boot_log(
                    image_handle,
                    st.boot_services,
                    log_name_utf16.as_ptr(),
                    boot_log.as_bytes(),
                )
            };
            if let Some(ref mut con) = maybe_console {
                con.reset(false);
                con.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));
                con.clear();
                con.enable_cursor(true);
                let _ = con.write_str(boot_log.as_str());
                printed_full_boot_log = true;
            }
        } else if k != BootKeyEvent::None {
            boot_key = k;
            if k == BootKeyEvent::RefreshHwDump {
                unsafe {
                    maybe_write_hw_inventory(
                        image_handle,
                        st,
                        &mut hw_ctx,
                        true,
                        &mut bg_audio,
                        &mut boot_log,
                    );
                }
            }
        }
    }

    if console_mode {
        if let Some(ref mut con) = maybe_console {
            if !printed_full_boot_log && hw_ctx.done {
                let _ = writeln!(
                    con,
                    "Hardware-YAML: {}-hardware.yaml -> {}",
                    hw_ctx.hw_prefix,
                    if hw_ctx.cached {
                        "cached (skip)"
                    } else if hw_ctx.written_ok {
                        "gespeichert (OK)"
                    } else {
                        "n/v"
                    }
                );
            }
            let _ = write!(con, "Boot-Log: {} -> ", log_name.as_str());
            let _ = match log_status {
                BootLogStatus::Written => writeln!(con, "gespeichert (OK)"),
                BootLogStatus::LoadedImageFailed(c) => writeln!(con, "LoadedImage Err 0x{:X}", c),
                BootLogStatus::FileSystemFailed(c) => writeln!(con, "SimpleFS Err 0x{:X}", c),
                BootLogStatus::OpenVolumeFailed(c) => writeln!(con, "OpenVolume Err 0x{:X}", c),
                BootLogStatus::OpenFileFailed(c) => writeln!(con, "OpenFile Err 0x{:X}", c),
                BootLogStatus::WriteFailed(c) => writeln!(con, "Write Err 0x{:X}", c),
                BootLogStatus::Unavailable => writeln!(con, "n/v"),
            };
            con.set_attribute(color::attribute(color::WHITE, color::BG_BLACK));
            let _ = writeln!(
                con,
                "Konsolen-Bootmodus aktiv (Esc beim Start erkannt oder kein GOP)."
            );
            con.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));
        }
        halt_with_audio(bg_audio);
    }

    // Grafischer Default-Bootvorgang: Cursor sofort abschalten und Layered-Bootscreen starten.
    if let Some(ref mut con) = maybe_console {
        con.enable_cursor(false);
    }

    let boot_mode = match boot_key {
        BootKeyEvent::Esc => BootMode::Console,
        BootKeyEvent::FaultBp => BootMode::FaultTestBp,
        BootKeyEvent::FaultPanic => BootMode::FaultTestPanic,
        BootKeyEvent::FaultPf => BootMode::FaultTestPf,
        BootKeyEvent::None | BootKeyEvent::RefreshHwDump => BootMode::Graphics,
    };

    if let Some(fb) = gop {
        let result = unsafe {
            run_gop_bootscreen(
                image_handle,
                st,
                target,
                boot_mode,
                fb,
                boot_entry_tsc,
                expected_duration_ms,
                &nvram_handoff,
                tsc_hz,
                &mut bg_audio,
                &mut hw_ctx,
                &log_name_utf16,
                &mut boot_log,
            )
        };
        match result {
            Some(BootKeyEvent::Esc) => {
                unsafe {
                    play_esc_feedback_if_enabled(
                        &mut bg_audio,
                        &nvram_handoff,
                        st.boot_services,
                        &mut boot_log,
                    );
                    maybe_write_hw_inventory(
                        image_handle,
                        st,
                        &mut hw_ctx,
                        false,
                        &mut bg_audio,
                        &mut boot_log,
                    );
                }
                let _ = unsafe { ensure_text_console(st.boot_services) };
                let _ = unsafe {
                    write_boot_log(
                        image_handle,
                        st.boot_services,
                        log_name_utf16.as_ptr(),
                        boot_log.as_bytes(),
                    )
                };
                if let Some(ref mut con) = maybe_console {
                    con.reset(false);
                    con.set_attribute(color::attribute(color::LIGHT_GRAY, color::BG_BLACK));
                    con.clear();
                    con.enable_cursor(true);
                    let _ = con.write_str(boot_log.as_str());
                    let _ = writeln!(con, "Konsolen-Bootmodus aktiv (Esc beim Start erkannt).");
                }
            }
            None => {
                let _ = unsafe { ensure_text_console(st.boot_services) };
                let _ = unsafe {
                    write_boot_log(
                        image_handle,
                        st.boot_services,
                        log_name_utf16.as_ptr(),
                        boot_log.as_bytes(),
                    )
                };
                if let Some(ref mut con) = maybe_console {
                    con.enable_cursor(true);
                    let _ = con.write_str(boot_log.as_str());
                    let _ = writeln!(con, "Fehler: Backbuffer-Allokation fehlgeschlagen.");
                }
            }
            Some(_) => {}
        }
    }

    halt_with_audio(bg_audio)
}

/// Spielt bei aktiviertem und nicht stummgeschaltetem HDA-Audio einen kurzen,
/// pegelbegrenzten 220-ms-Bestätigungschirp (`F#4 -> C#5`) für die erkannte `Esc`-Taste.
///
/// # Safety
/// `boot_services` muss vor `ExitBootServices` gültig sein.
unsafe fn play_esc_feedback_if_enabled(
    bg_audio: &mut Option<BackgroundAudio>,
    nvram: &NvramBootHandoff,
    boot_services: *mut uefi::BootServices,
    boot_log: &mut StackBuf<2560>,
) {
    if chime_muted(nvram.chime_volume) || chime_volume(nvram.chime_volume) == 0 {
        return;
    }
    let Some(ref mut player) = bg_audio else {
        return;
    };
    let mut chirp = ferrum_common::synth::EscFeedbackSynth::new();
    // 220 ms Chirp kooperativ in den aktiven Ring-DMA-Stream pumpen (12 x 20 ms).
    for _ in 0..12 {
        player.output.pump(&mut chirp, &player.platform);
        unsafe { stall_us(boot_services, 20_000) };
    }
    let _ = writeln!(boot_log, "esc_feedback: chirp 220ms played");
}

fn halt_with_audio(mut bg_audio: Option<BackgroundAudio>) -> ! {
    loop {
        if let Some(ref mut player) = bg_audio {
            player.pump();
        }
        core::hint::spin_loop();
    }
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
