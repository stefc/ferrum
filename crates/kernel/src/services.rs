//! Feingranulare `IrqSpinLock`-Kapselung für geteilte Kernel-Services (`[TD-18]`)
//! sowie `BootStageTimeline` für `bootchart` (Phase 3) und `AP1`-Synchronisation (Phase 4).
//!
//! ## Zyklenfreie Lock-Ordnung (Deadlock-Freiheit für `AP1` & M11-Syscalls)
//! 1. Hardware-IRQ-Stubs (`0x30`, `0x40..=0x4F`) greifen **niemals** einen Spinlock
//!    (nur `Atomic*`-Flags wie `TIMER_TICKS_MS` / `PCI_IRQ_PENDING`).
//! 2. Im Kernel-Kontext gilt bei verschachtelten Locks strikt die Reihenfolge:
//!    `VFS_LOCK` → `STORAGE/USB` → `PCI_BUS` → `BUDDY_ALLOC` → `PAGING_STATS`.
//! 3. `TTY_SESSIONS_LOCK` wird **niemals** während blockierender Disk-I/O gehalten;
//!    Ausgaben werden kurz gepuffert und erst nach Abschluss der I/O geschrieben.
//! 4. `BOOT_STAGE_TIMELINE` ist ein Leaf-Lock (darf niemals ein anderes Lock greifen).

use crate::mm::sync::IrqSpinLock;

/// Definierte Messpunkte entlang des Boot-Pfads (in chronologischer Reihenfolge).
#[repr(usize)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootStage {
    /// UEFI-Bootloader-Zeit von `efi_main` bis zum Eintritt in `kernel_main`.
    Bootloader = 0,
    /// GDT/TSS/IDT und Stack-Sentinels stehen.
    Protection = 1,
    /// Buddy, 4-Level-Paging (`PAT-WC`) und SLUB aktiv.
    MemoryPatWc = 2,
    /// ACPI, Reclaim, APIC/IOAPIC und 1000-Hz-Timer aktiv.
    AcpiIrq = 3,
    /// AP1-Atlas-Prebake-Kickoff und Prozess-/SMP-Basis bereit.
    SmpBringup = 4,
    /// Intel-VT-d-/IOMMU-Initialisierung und Boot-Module eingelesen.
    VtdIommu = 5,
    /// Audio-DMA-Handoff / Ring-3-`audio-drv.elf`-Start abgeschlossen.
    AudioHandoff = 6,
    /// PCI-/PCIe-Scan (`MCFG`-ECAM + `DMAR`) abgeschlossen.
    PciScan = 7,
    /// USB-Enumeration (`xHCI -> EHCI -> OHCI`) abgeschlossen.
    UsbEnum = 8,
    /// Block-Storage (`AHCI`/`NVMe`/`USB-BOT`) abgeschlossen.
    Storage = 9,
    /// Deduplizierter VFS-Auto-Mount (`/boot/efi`, `/mnt/data`) abgeschlossen.
    AutoMount = 10,
    /// Alle Treiber & VFS bereit (`kernel_ready_ms`).
    KernelReady = 11,
    /// `GlyphAtlas` und erstes Panel im RAM vorgebacken.
    HudPrebake = 12,
    /// Nord-Panel magnetisch eingerastet (`ui_settled_ms`).
    UiSettled = 13,
}

impl BootStage {
    pub const COUNT: usize = 14;

    pub const fn all() -> [Self; Self::COUNT] {
        [
            Self::Bootloader,
            Self::Protection,
            Self::MemoryPatWc,
            Self::AcpiIrq,
            Self::SmpBringup,
            Self::VtdIommu,
            Self::AudioHandoff,
            Self::PciScan,
            Self::UsbEnum,
            Self::Storage,
            Self::AutoMount,
            Self::KernelReady,
            Self::HudPrebake,
            Self::UiSettled,
        ]
    }

    pub const fn code(self) -> &'static str {
        match self {
            Self::Bootloader => "BOO",
            Self::Protection => "IDT",
            Self::MemoryPatWc => "MEM",
            Self::AcpiIrq => "IRQ",
            Self::SmpBringup => "SMP",
            Self::VtdIommu => "VTD",
            Self::AudioHandoff => "AUD",
            Self::PciScan => "PCI",
            Self::UsbEnum => "USB",
            Self::Storage => "STO",
            Self::AutoMount => "VFS",
            Self::KernelReady => "SYS",
            Self::HudPrebake => "HUD",
            Self::UiSettled => "GUI",
        }
    }

    /// Paletten-Index in `assets/icons.webp` (`0..14`).
    pub const fn icon_index(self) -> u8 {
        match self {
            Self::Bootloader => 0,
            Self::Protection => 1,
            Self::MemoryPatWc => 2,
            Self::AcpiIrq => 3,
            Self::SmpBringup => 4,
            Self::VtdIommu => 5,
            Self::AudioHandoff => 6,
            Self::PciScan => 7,
            Self::UsbEnum => 8,
            Self::Storage => 9,
            Self::AutoMount => 10,
            Self::KernelReady => 11,
            Self::HudPrebake => 12,
            Self::UiSettled => 14,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Bootloader => "Bootloader",
            Self::Protection => "GDT/IDT/TSS",
            Self::MemoryPatWc => "MM/PAT-WC/SLUB",
            Self::AcpiIrq => "ACPI/APIC/IRQ",
            Self::SmpBringup => "SMP/AP1-Bringup",
            Self::VtdIommu => "VT-d/IOMMU-Init",
            Self::AudioHandoff => "Audio-Handoff",
            Self::PciScan => "PCIe/ECAM-Scan",
            Self::UsbEnum => "USB-Stack",
            Self::Storage => "Block-Storage",
            Self::AutoMount => "VFS-AutoMount",
            Self::KernelReady => "Kernel-Ready",
            Self::HudPrebake => "HUD/Atlas-Bake",
            Self::UiSettled => "UI-Settled",
        }
    }
}

/// Fester, heapfreier Zeitstempel-Ring für alle Bootphasen (`RDTSC`-basiert).
#[derive(Clone, Copy, Debug)]
pub struct BootStageTimeline {
    pub boot_start_tsc: u64,
    pub tsc_hz: u64,
    pub stamps_tsc: [u64; BootStage::COUNT],
}

impl BootStageTimeline {
    pub const fn empty() -> Self {
        Self {
            boot_start_tsc: 0,
            tsc_hz: 0,
            stamps_tsc: [0; BootStage::COUNT],
        }
    }

    /// Initialisiert die gemeinsame `RDTSC`-Zeitbasis aus `BootInfo`.
    pub fn init(&mut self, boot_start_tsc: u64, tsc_hz: u64) {
        self.boot_start_tsc = boot_start_tsc;
        self.tsc_hz = tsc_hz;
        self.stamps_tsc = [0; BootStage::COUNT];
    }

    /// Zeichnet den Zeitstempel einer Bootphase genau einmal (monotonic) auf.
    pub fn record(&mut self, stage: BootStage, now_tsc: u64) {
        let idx = stage as usize;
        if idx < BootStage::COUNT && self.stamps_tsc[idx] == 0 {
            self.stamps_tsc[idx] = now_tsc;
        }
    }

    /// Liefert die seit `boot_start_tsc` verstrichenen Mikrosekunden für `stage`.
    pub fn stage_us(&self, stage: BootStage) -> Option<u64> {
        let ts = self.stamps_tsc[stage as usize];
        if ts == 0 || self.tsc_hz == 0 {
            return None;
        }
        let ticks = ts.wrapping_sub(self.boot_start_tsc);
        Some(((ticks as u128).saturating_mul(1_000_000) / self.tsc_hz as u128) as u64)
    }

    /// Liefert die seit `boot_start_tsc` verstrichenen Millisekunden für `stage`.
    pub fn stage_ms(&self, stage: BootStage) -> Option<u64> {
        let ts = self.stamps_tsc[stage as usize];
        if ts == 0 || self.tsc_hz == 0 {
            return None;
        }
        let ticks = ts.wrapping_sub(self.boot_start_tsc);
        Some(((ticks as u128).saturating_mul(1_000) / self.tsc_hz as u128) as u64)
    }

    /// Liefert `kernel_ready_ms` (Zeitpunkt, ab dem Treiber & VFS bereit sind).
    #[allow(dead_code)]
    pub fn kernel_ready_ms(&self) -> Option<u64> {
        self.stage_ms(BootStage::KernelReady)
    }

    /// Liefert `ui_settled_ms` (Zeitpunkt, ab dem das Nord-Panel eingerastet ist).
    #[allow(dead_code)]
    pub fn ui_settled_ms(&self) -> Option<u64> {
        self.stage_ms(BootStage::UiSettled)
    }
}

/// Globales Leaf-Lock für Bootphasen-Zeitstempel (sicher von `BSP` und `AP1`).
pub static BOOT_STAGE_TIMELINE: IrqSpinLock<BootStageTimeline> =
    IrqSpinLock::new(BootStageTimeline::empty());

/// Kurzer, lock-sicherer Ringpuffer für Log-Zeilen aus `AP1` oder künftigen Syscall-Services
/// (`CAP_TTY_OUT`), sodass `TTY_SESSIONS_LOCK` niemals über Disk-I/O gehalten werden muss.
pub const SERVICE_LOG_CAP: usize = 16;
pub const SERVICE_LOG_LINE_MAX: usize = 160;

#[derive(Clone, Copy)]
pub struct ServiceLogEntry {
    pub len: u16,
    pub bytes: [u8; SERVICE_LOG_LINE_MAX],
}

impl ServiceLogEntry {
    pub const fn empty() -> Self {
        Self {
            len: 0,
            bytes: [0; SERVICE_LOG_LINE_MAX],
        }
    }

    pub fn as_str(&self) -> &str {
        let n = (self.len as usize).min(SERVICE_LOG_LINE_MAX);
        core::str::from_utf8(&self.bytes[..n]).unwrap_or("")
    }
}

/// Lock-sichere FIFO-Queue für `TTY_SESSIONS_LOCK`-Log-Meldungen (`AP1` → `BSP`).
pub struct TtyLogInbox {
    head: usize,
    #[allow(dead_code)]
    tail: usize,
    count: usize,
    entries: [ServiceLogEntry; SERVICE_LOG_CAP],
}

impl TtyLogInbox {
    pub const fn new() -> Self {
        Self {
            head: 0,
            tail: 0,
            count: 0,
            entries: [ServiceLogEntry::empty(); SERVICE_LOG_CAP],
        }
    }

    #[allow(dead_code)]
    pub fn push_str(&mut self, msg: &str) -> bool {
        if self.count >= SERVICE_LOG_CAP {
            return false;
        }
        let mut entry = ServiceLogEntry::empty();
        let n = msg.len().min(SERVICE_LOG_LINE_MAX);
        entry.bytes[..n].copy_from_slice(&msg.as_bytes()[..n]);
        entry.len = n as u16;
        self.entries[self.tail] = entry;
        self.tail = (self.tail + 1) % SERVICE_LOG_CAP;
        self.count += 1;
        true
    }

    pub fn pop(&mut self) -> Option<ServiceLogEntry> {
        if self.count == 0 {
            return None;
        }
        let entry = self.entries[self.head];
        self.head = (self.head + 1) % SERVICE_LOG_CAP;
        self.count -= 1;
        Some(entry)
    }
}

impl Default for TtyLogInbox {
    fn default() -> Self {
        Self::new()
    }
}

/// Geteilter, per `IrqSpinLock` geschützter Service-Kanal für `CAP_TTY_OUT`-Logs.
pub static TTY_LOG_INBOX: IrqSpinLock<TtyLogInbox> = IrqSpinLock::new(TtyLogInbox::new());

/// Dokumentierte Lock-Ebenen gemäß M10-Phase-2-Hierarchie (`ascending order only`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
#[allow(dead_code)]
pub enum KernelLockRank {
    Vfs = 1,
    StorageUsb = 2,
    PciBus = 3,
    BuddyAlloc = 4,
    PagingStats = 5,
    TtySessionsLeaf = 6,
    TimelineLeaf = 7,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_stage_timeline_records_monotonic_ms() {
        let mut tl = BootStageTimeline::empty();
        tl.init(1_000_000, 1_000_000_000); // 1 GHz = 1.000.000 ticks/ms
        tl.record(BootStage::Bootloader, 101_000_000);
        tl.record(BootStage::KernelReady, 1_201_000_000);
        // Zweites record überschreibt ersten Zeitstempel nicht.
        tl.record(BootStage::KernelReady, 9_999_000_000);
        tl.record(BootStage::UiSettled, 1_651_000_000);
        assert_eq!(tl.stage_ms(BootStage::Bootloader), Some(100));
        assert_eq!(tl.stage_us(BootStage::Bootloader), Some(100_000));
        assert_eq!(tl.kernel_ready_ms(), Some(1_200));
        assert_eq!(tl.ui_settled_ms(), Some(1_650));
        assert_eq!(tl.stage_ms(BootStage::PciScan), None);
    }

    #[test]
    fn tty_log_inbox_fifo_and_lock_order() {
        let mut inbox = TtyLogInbox::new();
        assert!(inbox.push_str("[AP1] ready\n"));
        assert!(inbox.push_str("[MM] ok\n"));
        assert_eq!(inbox.pop().unwrap().as_str(), "[AP1] ready\n");
        assert_eq!(inbox.pop().unwrap().as_str(), "[MM] ok\n");
        assert!(inbox.pop().is_none());
        assert!(KernelLockRank::Vfs < KernelLockRank::StorageUsb);
        assert!(KernelLockRank::StorageUsb < KernelLockRank::PciBus);
        assert!(KernelLockRank::PciBus < KernelLockRank::BuddyAlloc);
        assert!(KernelLockRank::BuddyAlloc < KernelLockRank::PagingStats);
    }
}
