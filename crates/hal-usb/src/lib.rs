//! Eigenständige USB-HAL-Komponente für FerrumOS (`#![no_std]`).
//!
//! Hängt nach unten ausschließlich von `ferrum-common` ab und kapselt:
//! - USB-Chapter-9-Protokollstrukturen ([`ch9`])
//! - den Hub-Klassentreiber ([`hub`])
//! - den controllerunabhängigen `EP0`-Enumerator ([`enum_core`])
//! - modellspezifisch per Feature-Gate einbindbare Host-Controller-Treiber:
//!   - Feature `ehci`: Intel/Nvidia USB 2.0 EHCI (`A1181`, `A1278`, `A1425`)
//!   - Feature `xhci`: Intel/QEMU USB 3.0 xHCI (`A1278`, `A1425`, `A1502`, QEMU)
//!   - Feature `ohci`: Nvidia MCP79 USB 1.1 OHCI-Companion (`A1181`)

#![cfg_attr(not(test), no_std)]

pub mod ch9;
pub mod enum_core;
pub mod hid;
pub mod hub;

#[cfg(feature = "storage")]
pub mod bot;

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
    /// Funktion wird von diesem Controller oder Mock nicht unterstützt.
    Unsupported,
}

/// Maximale Anzahl gleichzeitiger `Interrupt-IN`-Pipes pro Host-Controller.
pub const MAX_INTERRUPT_PIPES_PER_HC: usize = 4;

/// Maximale Anzahl gleichzeitiger Mass-Storage-Bulk-Paare (`IN`+`OUT`) pro Host-Controller.
pub const MAX_BULK_PAIRS_PER_HC: usize = 4;

/// Opaque Handle für eine geöffnete `Bulk-IN`/`Bulk-OUT`-Pipe-Kombination (USB-BOT).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbBulkPairHandle(pub u8);

/// Konfigurationsparameter zum Öffnen einer `Bulk-IN`/`Bulk-OUT`-Pipe-Kombination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbBulkPairConfig {
    /// USB-Geräteadresse (bzw. Hardware-Slot-ID bei `xHCI`).
    pub dev_addr: u8,
    /// Physischer Pfad inkl. Split-Transaction-TT-Informationen.
    pub route: UsbRouteInfo,
    /// Ausgehandelte Verbindungsgeschwindigkeit.
    pub speed: UsbSpeed,
    /// `Bulk-IN`-Endpoint-Nummer (`1..=15`, ohne Richtungsbit `0x80`).
    pub in_ep_num: u8,
    /// Maximale Paketgröße des `Bulk-IN`-Endpoints (`64`, `512` oder `1024`).
    pub in_max_packet: u16,
    /// SuperSpeed `bMaxBurst` für `Bulk-IN` (`0..=15`).
    pub in_max_burst: u8,
    /// `Bulk-OUT`-Endpoint-Nummer (`1..=15`).
    pub out_ep_num: u8,
    /// Maximale Paketgröße des `Bulk-OUT`-Endpoints (`64`, `512` oder `1024`).
    pub out_max_packet: u16,
    /// SuperSpeed `bMaxBurst` für `Bulk-OUT` (`0..=15`).
    pub out_max_burst: u8,
}

/// Opaque Handle für eine geöffnete `Interrupt-IN`-Pipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbPipeHandle(pub u8);

/// Konfigurationsparameter zum Öffnen einer periodischen `Interrupt-IN`-Pipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsbInterruptPipeConfig {
    /// USB-Geräteadresse (bzw. Hardware-Slot-ID bei `xHCI`).
    pub dev_addr: u8,
    /// Physischer Pfad inkl. Split-Transaction-TT-Informationen.
    pub route: UsbRouteInfo,
    /// Ausgehandelte Verbindungsgeschwindigkeit.
    pub speed: UsbSpeed,
    /// Endpoint-Nummer `1..=15` (ohne Richtungsbit `0x80`).
    pub ep_num: u8,
    /// Maximale Paketgröße (`1..=64` Bytes für Boot-HID).
    pub max_packet_size: u16,
    /// Rohwert `bInterval` aus dem Endpoint-Descriptor.
    pub interval_raw: u8,
}

/// Maximale unterstützte Hub-Tiefe hinter einem Root-Hub-Port.
pub const MAX_HUB_DEPTH: u8 = 4;

/// Vollständiger physischer Pfad vom Host-Controller bis zu einem USB-Gerät.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UsbRouteInfo {
    /// 1-basierter Root-Hub-Port am Host-Controller.
    pub root_port: u8,
    /// Hub-Tiefe (`0` = direkt am Root-Port, `1..=4` = hinter `depth` Hubs).
    pub depth: u8,
    /// 20-Bit-xHCI-Route-String (`4 Bit` pro Hub-Tier `0..=4`, Ports `> 15` auf `15` geclampt).
    pub route_string: u32,
    /// USB-Adresse des unmittelbaren Eltern-Hubs (`0` bei Root-Port).
    pub parent_hub_addr: u8,
    /// 1-basierter Downstream-Port am unmittelbaren Eltern-Hub (`0` bei Root-Port).
    pub parent_hub_port: u8,
    /// USB-Adresse des zuständigen High-Speed-Transaction-Translator-Hubs (`0` = kein Split nötig).
    pub tt_hub_addr: u8,
    /// Hardware-Slot-ID (für xHCI) des zuständigen High-Speed-TT-Hubs (`0` = keiner).
    pub tt_hub_slot: u8,
    /// 1-basierter Downstream-Port am zuständigen High-Speed-TT-Hub (`0` = keiner).
    pub tt_port: u8,
}

impl UsbRouteInfo {
    /// Erzeugt eine Route für ein Gerät direkt an einem 1-basierten Root-Hub-Port.
    pub const fn from_root_port(root_port: u8) -> Self {
        Self {
            root_port,
            depth: 0,
            route_string: 0,
            parent_hub_addr: 0,
            parent_hub_port: 0,
            tt_hub_addr: 0,
            tt_hub_slot: 0,
            tt_port: 0,
        }
    }

    /// Leitet die Kind-Route hinter einem Hub gemäß USB-2.0-§11.14-TT-Vererbungsregel ab.
    ///
    /// Liefert `None`, wenn `depth >= MAX_HUB_DEPTH` oder `hub_port == 0`.
    pub const fn child_route(
        self,
        parent_addr: u8,
        parent_slot: u8,
        parent_speed: UsbSpeed,
        hub_port: u8,
        child_speed: UsbSpeed,
    ) -> Option<Self> {
        if self.depth >= MAX_HUB_DEPTH || hub_port == 0 {
            return None;
        }
        let port_nibble = if hub_port > 15 {
            15u32
        } else {
            hub_port as u32
        };
        let route_string = self.route_string | (port_nibble << (4 * (self.depth as u32)));

        let (tt_hub_addr, tt_hub_slot, tt_port) = if self.tt_hub_addr != 0 {
            // TT eines weiter oben liegenden High-Speed-Hubs unverändert vererben.
            (self.tt_hub_addr, self.tt_hub_slot, self.tt_port)
        } else if matches!(parent_speed, UsbSpeed::High)
            && matches!(child_speed, UsbSpeed::Full | UsbSpeed::Low)
        {
            // Geschwindigkeitswechsel HS -> FS/LS findet genau hier statt.
            (parent_addr, parent_slot, hub_port)
        } else {
            (0, 0, 0)
        };

        Some(Self {
            root_port: self.root_port,
            depth: self.depth + 1,
            route_string,
            parent_hub_addr: parent_addr,
            parent_hub_port: hub_port,
            tt_hub_addr,
            tt_hub_slot,
            tt_port,
        })
    }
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

    /// Meldet `true`, wenn parallele Port-Resets ohne Default-Adresse-`0`-Kollision
    /// zulässig sind (z. B. `xHCI` mit Hardware-Slots). Klassische Controller (`EHCI`/`OHCI`)
    /// müssen strikt `false` liefern, damit niemals zwei Ports gleichzeitig auf Adresse `0`
    /// antworten!
    fn supports_parallel_port_reset(&self) -> bool {
        self.kind() == UsbControllerKind::Xhci
    }

    /// Stößt ein Port-Reset auf `port` an (für überlapptes Reset-Warten auf `xHCI`).
    /// Standardmäßig ein No-Op (`Ok(false)`), sodass `complete_port_reset` auf
    /// `reset_and_enable_port` zurückfällt.
    fn begin_port_reset(&mut self, port: u8, plat: &mut dyn HalPlatform) -> Result<bool, UsbError> {
        let _ = (port, plat);
        Ok(false)
    }

    /// Schließt ein zuvor per [`Self::begin_port_reset`] gestartetes Port-Reset ab.
    fn complete_port_reset(
        &mut self,
        port: u8,
        plat: &mut dyn HalPlatform,
    ) -> Result<UsbSpeed, UsbError> {
        self.reset_and_enable_port(port, plat)
    }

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

    /// Routenfähige Variante von [`Self::assign_hardware_address`] für Multi-Tier-Hubs.
    fn assign_hardware_address_routed(
        &mut self,
        route: UsbRouteInfo,
        speed: UsbSpeed,
        desired_addr: u8,
        max_packet0: u16,
        plat: &mut dyn HalPlatform,
    ) -> Result<Option<u8>, UsbError> {
        self.assign_hardware_address(route.root_port, speed, desired_addr, max_packet0, plat)
    }

    /// Konfiguriert einen enumerierten Hub beim Host-Controller (`xHCI`: `Hub = 1`, `num_ports`, `TTT`).
    fn configure_hub(
        &mut self,
        dev_addr: u8,
        num_ports: u8,
        tt_think_time: u8,
        plat: &mut dyn HalPlatform,
    ) -> Result<(), UsbError> {
        let _ = (dev_addr, num_ports, tt_think_time, plat);
        Ok(())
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

    /// Routenfähige Variante von [`Self::control_transfer`] (inkl. Split-Transaction-TT-Routing).
    #[allow(clippy::too_many_arguments)]
    fn control_transfer_routed(
        &mut self,
        route: UsbRouteInfo,
        dev_addr: u8,
        speed: UsbSpeed,
        max_packet0: u16,
        setup: SetupPacket,
        data: &mut [u8],
        direction_in: bool,
        plat: &mut dyn HalPlatform,
    ) -> Result<usize, UsbError> {
        self.control_transfer(
            route.root_port,
            dev_addr,
            speed,
            max_packet0,
            setup,
            data,
            direction_in,
            plat,
        )
    }

    /// Öffnet eine periodische, nicht-blockierende `Interrupt-IN`-Pipe.
    fn open_interrupt_in(
        &mut self,
        cfg: UsbInterruptPipeConfig,
        plat: &mut dyn HalPlatform,
    ) -> Result<UsbPipeHandle, UsbError> {
        let _ = (cfg, plat);
        Err(UsbError::Unsupported)
    }

    /// Fragt eine geöffnete `Interrupt-IN`-Pipe strikt nicht-blockierend ab (`0 µs` Wait bei `NAK`).
    fn poll_interrupt_in(
        &mut self,
        pipe: UsbPipeHandle,
        out: &mut [u8],
        plat: &mut dyn HalPlatform,
    ) -> Result<Option<usize>, UsbError> {
        let _ = (pipe, out, plat);
        Err(UsbError::Unsupported)
    }

    /// Schließt eine zuvor geöffnete `Interrupt-IN`-Pipe und gibt den Schedule-Slot frei.
    fn close_interrupt_pipe(&mut self, pipe: UsbPipeHandle, plat: &mut dyn HalPlatform) {
        let _ = (pipe, plat);
    }

    /// Baut alle aktiven Controller-Hardware-Slots ab (z. B. `xHCI` vor einem Bus-Rescan)
    /// und gibt zugehörige DMA-Seiten frei; liefert die Anzahl abgebauter Slots.
    fn teardown_all_slots(&mut self, plat: &mut dyn HalPlatform) -> usize {
        let _ = plat;
        0
    }

    /// Öffnet ein `Bulk-IN`/`Bulk-OUT`-Pipe-Paar für USB-Mass-Storage (`BOT`).
    #[cfg(feature = "storage")]
    fn open_bulk_pair(
        &mut self,
        cfg: UsbBulkPairConfig,
        plat: &mut dyn HalPlatform,
    ) -> Result<UsbBulkPairHandle, UsbError> {
        let _ = (cfg, plat);
        Err(UsbError::Unsupported)
    }

    /// Führt einen synchronen Bulk-Transfer direkt auf physischen DMA-Seiten (`ZoneDma32`) aus.
    #[cfg(feature = "storage")]
    #[allow(clippy::too_many_arguments)]
    fn bulk_transfer(
        &mut self,
        pair: UsbBulkPairHandle,
        direction_in: bool,
        buf_phys: u64,
        len: usize,
        timeout_ms: u32,
        plat: &mut dyn HalPlatform,
    ) -> Result<usize, UsbError> {
        let _ = (pair, direction_in, buf_phys, len, timeout_ms, plat);
        Err(UsbError::Unsupported)
    }

    /// Setzt einen gestallten Bulk-Endpoint zurück (`Reset Endpoint` + `CLEAR_FEATURE(HALT)`).
    #[cfg(feature = "storage")]
    fn clear_bulk_halt(
        &mut self,
        pair: UsbBulkPairHandle,
        direction_in: bool,
        max_packet0: u16,
        plat: &mut dyn HalPlatform,
    ) -> Result<(), UsbError> {
        let _ = (pair, direction_in, max_packet0, plat);
        Err(UsbError::Unsupported)
    }

    /// Schließt ein zuvor geöffnetes Bulk-Pipe-Paar und gibt dessen DMA-Seiten frei.
    #[cfg(feature = "storage")]
    fn close_bulk_pair(&mut self, pair: UsbBulkPairHandle, plat: &mut dyn HalPlatform) {
        let _ = (pair, plat);
    }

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

#[cfg(test)]
mod route_tests {
    use super::*;

    #[test]
    fn inherits_high_speed_tt_across_downstream_full_speed_hub() {
        // A1278-Kaskade:
        // Root P1 [HS] -> Hub1 Addr 1 [HS], P3 -> Hub2 Addr 2 [HS], P2
        // -> Hub3 Addr 3 [FS], P4 -> Keyboard [FS]
        let root = UsbRouteInfo::from_root_port(1);
        let hub1 = root
            .child_route(0, 0, UsbSpeed::High, 0, UsbSpeed::High)
            .is_none();
        assert!(hub1);

        let hub2 = root
            .child_route(1, 1, UsbSpeed::High, 3, UsbSpeed::High)
            .expect("Hub2");
        assert_eq!(hub2.depth, 1);
        assert_eq!(hub2.route_string, 0x0003);
        assert_eq!(hub2.tt_hub_addr, 0);

        let hub3 = hub2
            .child_route(2, 2, UsbSpeed::High, 2, UsbSpeed::Full)
            .expect("Hub3");
        assert_eq!(hub3.depth, 2);
        assert_eq!(hub3.route_string, 0x0023);
        assert_eq!(hub3.tt_hub_addr, 2);
        assert_eq!(hub3.tt_hub_slot, 2);
        assert_eq!(hub3.tt_port, 2);

        let kb = hub3
            .child_route(3, 3, UsbSpeed::Full, 4, UsbSpeed::Full)
            .expect("Keyboard");
        assert_eq!(kb.depth, 3);
        assert_eq!(kb.route_string, 0x0423);
        assert_eq!(kb.root_port, 1);
        assert_eq!(kb.parent_hub_addr, 3);
        assert_eq!(kb.parent_hub_port, 4);
        assert_eq!(kb.tt_hub_addr, 2);
        assert_eq!(kb.tt_hub_slot, 2);
        assert_eq!(kb.tt_port, 2);

        // Tier 4 ist noch erlaubt; Tier 5 liefert None.
        let tier4 = kb
            .child_route(4, 4, UsbSpeed::Full, 18, UsbSpeed::Low)
            .expect("Tier 4");
        assert_eq!(tier4.depth, MAX_HUB_DEPTH);
        assert_eq!(tier4.route_string, 0xF423);
        assert_eq!(tier4.tt_hub_addr, 2);
        assert!(tier4
            .child_route(5, 5, UsbSpeed::Low, 1, UsbSpeed::Low)
            .is_none());
    }
}
