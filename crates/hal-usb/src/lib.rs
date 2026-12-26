//! Eigenständige USB-HAL-Komponente für FerrumOS (`#![no_std]`).
//!
//! Hängt nach unten ausschließlich von `ferrum-common` ab und kapselt:
//! - USB-Chapter-9-Protokollstrukturen ([`ch9`])
//! - den controllerunabhängigen `EP0`-Enumerator ([`enum_core`])
//! - modellspezifisch per Feature-Gate einbindbare Host-Controller-Treiber:
//!   - Feature `ehci`: Intel/Nvidia USB 2.0 EHCI (`A1181`, `A1278`, `A1425`)
//!   - Feature `xhci`: Intel/QEMU USB 3.0 xHCI (`A1278`, `A1425`, `A1502`, QEMU)
//!   - Feature `ohci`: Nvidia MCP79 USB 1.1 OHCI-Companion (`A1181`)

#![cfg_attr(not(test), no_std)]

pub mod ch9;
pub mod enum_core;

#[cfg(feature = "ehci")]
pub mod ehci;
#[cfg(feature = "ohci")]
pub mod ohci;
#[cfg(feature = "xhci")]
pub mod xhci;

use ch9::SetupPacket;
use ferrum_common::HalPlatform;

/// Bauart eines USB-Host-Controllers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbControllerKind {
    /// USB 1.1 Open Host Controller Interface (`ProgIF 0x10`).
    Ohci,
    /// USB 2.0 Enhanced Host Controller Interface (`ProgIF 0x20`).
    Ehci,
    /// USB 3.x eXtensible Host Controller Interface (`ProgIF 0x30`).
    Xhci,
}

impl UsbControllerKind {
    /// Kurzer Klartextname für Logs und HUD-Anzeige.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ohci => "OHCI",
            Self::Ehci => "EHCI",
            Self::Xhci => "xHCI",
        }
    }
}

/// Ausgehandelte USB-Verbindungsgeschwindigkeit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbSpeed {
    /// Low-Speed (`1.5 Mbit/s`).
    Low,
    /// Full-Speed (`12 Mbit/s`).
    Full,
    /// High-Speed (`480 Mbit/s`).
    High,
    /// SuperSpeed (`5 Gbit/s`).
    Super,
}

impl UsbSpeed {
    /// Standard-`bMaxPacketSize0` vor dem ersten 8-Byte-Device-Descriptor-Read.
    pub const fn default_ep0_max_packet(self) -> u16 {
        match self {
            Self::Low | Self::Full => 8,
            Self::High => 64,
            Self::Super => 512,
        }
    }

    /// Kurzbezeichnung für Diagnosen und Shell-Ausgaben.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "LS",
            Self::Full => "FS",
            Self::High => "HS",
            Self::Super => "SS",
        }
    }
}

/// Aktueller Zustand eines Root-Hub-Ports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UsbPortStatus {
    /// Gerät physisch verbunden.
    pub connected: bool,
    /// Port ist aktiviert (bereit für Transfers).
    pub enabled: bool,
    /// Port-Stromversorgung aktiv.
    pub powered: bool,
    /// Port befindet sich im Reset.
    pub reset: bool,
    /// Port wurde an einen Companion-Controller (`OHCI`/`UHCI`) übergeben.
    pub owner_companion: bool,
    /// Optional vorläufig erkannte Geschwindigkeit (z. B. nach Reset).
    pub speed_hint: Option<UsbSpeed>,
}

/// Fehlercodes der USB-Host-Controller-Schicht.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsbError {
    /// Zeitüberschreitung beim Warten auf Hardware-Antwort.
    Timeout,
    /// Gerät hat den Transfer mit `STALL` beendet.
    Stall,
    /// Babble-Fehler (mehr Daten als erwartet).
    Babble,
    /// Allgemeiner Bus- oder Transaktionsfehler.
    TransactionError,
    /// DMA-Datenpuffer-Fehler (Overrun/Underrun).
    DataBufferError,
    /// Kein freier Hardware-Slot verfügbar (z. B. xHCI `MaxSlots`).
    NoSlots,
    /// Port wurde an einen Companion-Controller übergeben (`EHCI -> OHCI`).
    HandedOffToCompanion,
    /// DMA-Seitenallokation unterhalb von 4 GiB fehlgeschlagen.
    DmaAllocFailed,
    /// Host-Controller ist angehalten oder im Fehlerzustand.
    ControllerHalted,
    /// Ungültige 1-basierte Port-Nummer.
    InvalidPort,
    /// Übergebener Puffer ist zu klein.
    BufferTooSmall,
    /// Unerwartete oder fehlerhafte Controller-/Protokollantwort.
    ProtocolError,
}

/// Einheitliches Trait für alle USB-Host-Controller (`EHCI`, `xHCI`, `OHCI`).
///
/// Durch die optionalen Default-Hooks [`Self::assign_hardware_address`] und
/// [`Self::update_ep0_max_packet`] deckt derselbe `EP0`-Enumerator sowohl
/// klassische Controller (`EHCI`/`OHCI` über Adresse `0` + `SET_ADDRESS`) als
/// auch Slot-basierte Controller (`xHCI` mit `Enable Slot` / `Address Device` /
/// `Evaluate Context`) ab.
pub trait UsbHostController {
    /// Liefert die Bauart dieses Host-Controllers.
    fn kind(&self) -> UsbControllerKind;

    /// Anzahl der Root-Hub-Ports (`1..=port_count()`).
    fn port_count(&self) -> u8;

    /// Liest den aktuellen Status des 1-basierten Root-Ports `port`.
    fn port_status(&self, port: u8) -> UsbPortStatus;

    /// Führt ein Port-Reset durch und aktiviert den Port.
    fn reset_and_enable_port(
        &mut self,
        port: u8,
        plat: &mut dyn HalPlatform,
    ) -> Result<UsbSpeed, UsbError>;

    /// Optionaler Hook für Controller mit Hardware-Slot-Adressierung (`xHCI`):
    /// Weist dem Gerät an `port` eine Adresse zu (`Some(assigned_addr)`).
    /// Liefert `Ok(None)` bei klassischen Controllern (`EHCI`/`OHCI` → Standard `SET_ADDRESS`).
    fn assign_hardware_address(
        &mut self,
        port: u8,
        speed: UsbSpeed,
        desired_addr: u8,
        max_packet0: u16,
        plat: &mut dyn HalPlatform,
    ) -> Result<Option<u8>, UsbError> {
        let _ = (port, speed, desired_addr, max_packet0, plat);
        Ok(None)
    }

    /// Aktualisiert nach dem ersten 8-Byte-Device-Descriptor die echte `EP0`-MaxPacketSize.
    fn update_ep0_max_packet(
        &mut self,
        dev_addr: u8,
        max_packet0: u16,
        plat: &mut dyn HalPlatform,
    ) -> Result<(), UsbError> {
        let _ = (dev_addr, max_packet0, plat);
        Ok(())
    }

    /// Führt einen USB-Control-Transfer auf Endpoint 0 aus.
    #[allow(clippy::too_many_arguments)]
    fn control_transfer(
        &mut self,
        port: u8,
        dev_addr: u8,
        speed: UsbSpeed,
        max_packet0: u16,
        setup: SetupPacket,
        data: &mut [u8],
        direction_in: bool,
        plat: &mut dyn HalPlatform,
    ) -> Result<usize, UsbError>;

    /// Quittiert Controller-Interrupt-Flags und gibt die gelesene Statusmaske zurück.
    fn ack_interrupts(&mut self) -> u32;
}

/// Liest ein 32-Bit-MMIO-Register volatil.
///
/// # Safety
/// `addr` muss auf ein gültiges, 4-Byte-ausgerichtetes MMIO-Register zeigen.
#[inline]
#[cfg(any(feature = "ehci", feature = "ohci", feature = "xhci"))]
pub(crate) unsafe fn mmio_read32(addr: u64) -> u32 {
    unsafe { core::ptr::read_volatile(addr as usize as *const u32) }
}

/// Schreibt ein 32-Bit-MMIO-Register volatil.
///
/// # Safety
/// `addr` muss auf ein gültiges, 4-Byte-ausgerichtetes MMIO-Register zeigen.
#[inline]
#[cfg(any(feature = "ehci", feature = "ohci", feature = "xhci"))]
pub(crate) unsafe fn mmio_write32(addr: u64, value: u32) {
    unsafe { core::ptr::write_volatile(addr as usize as *mut u32, value) }
}

/// Schreibt ein 64-Bit-MMIO-Register als zwei 32-Bit-Zugriffe (Low, dann High).
///
/// # Safety
/// `addr` muss auf ein gültiges, 8-Byte-ausgerichtetes MMIO-Register zeigen.
#[inline]
#[cfg(feature = "xhci")]
pub(crate) unsafe fn mmio_write64(addr: u64, value: u64) {
    unsafe {
        mmio_write32(addr, value as u32);
        mmio_write32(addr + 4, (value >> 32) as u32);
    }
}

/// Liest ein 8-Bit-MMIO-Register volatil.
///
/// # Safety
/// `addr` muss auf ein gültiges MMIO-Register zeigen.
#[inline]
#[cfg(feature = "ehci")]
pub(crate) unsafe fn mmio_read8(addr: u64) -> u8 {
    unsafe { core::ptr::read_volatile(addr as usize as *const u8) }
}

/// Schreibt Cachelines im Bereich `[addr, addr + len)` per `clflush` zurück und
/// synchronisiert mit `mfence` (reines SSE2, kompatibel mit Core 2 Duo / A1181).
///
/// # Safety
/// `[addr, addr + len)` muss auf lesbaren, abgebildeten DMA-Speicher zeigen.
#[cfg(any(feature = "ehci", feature = "ohci", feature = "xhci"))]
pub(crate) unsafe fn cache_flush_range(addr: u64, len: usize) {
    #[cfg(target_arch = "x86_64")]
    {
        if len == 0 {
            unsafe { core::arch::x86_64::_mm_mfence() };
            return;
        }
        let start = (addr as usize) & !63usize;
        let end = (addr as usize).saturating_add(len);
        let mut p = start;
        unsafe {
            core::arch::x86_64::_mm_mfence();
            while p < end {
                core::arch::x86_64::_mm_clflush(p as *const u8);
                p += 64;
            }
            core::arch::x86_64::_mm_mfence();
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = (addr, len);
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    }
}

/// Vollständige Speicherbarriere (`mfence` auf `x86_64`).
#[inline]
#[cfg(any(feature = "ehci", feature = "ohci", feature = "xhci"))]
pub(crate) fn memory_barrier() {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        core::arch::x86_64::_mm_mfence();
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    }
}
