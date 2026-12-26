//! USB-Hub-Klassentreiber (`Class 0x09`) für USB-2.0- (`0x29`) und
//! USB-3.0-SuperSpeed-Hubs (`0x2A`).
//!
//! Unterstützt Hub-Initialisierung mit einmaligem `PwrOn2PwrGood`-Sammel-Wait
//! sowie verlustfreies Port-Resetting bei verbundenen Downstream-Geräten.

use crate::ch9::{SetupPacket, DESC_HUB, DESC_SUPERSPEED_HUB};
use crate::{UsbError, UsbHostController, UsbRouteInfo, UsbSpeed};
use ferrum_common::HalPlatform;

/// Hub-Port-Feature: `PORT_RESET` (`4`).
pub const HUB_FEATURE_PORT_RESET: u16 = 4;
/// Hub-Port-Feature: `PORT_POWER` (`8`).
pub const HUB_FEATURE_PORT_POWER: u16 = 8;
/// Hub-Port-Feature: `C_PORT_CONNECTION` (`16`).
pub const HUB_FEATURE_C_PORT_CONNECTION: u16 = 16;
/// Hub-Port-Feature: `C_PORT_RESET` (`20`).
pub const HUB_FEATURE_C_PORT_RESET: u16 = 20;

/// Port-Status-Bit: Gerät verbunden (`PORT_CONNECTION`).
pub const HUB_PORT_STATUS_CONNECTION: u16 = 1 << 0;
/// Port-Status-Bit: Port aktiviert (`PORT_ENABLE`).
pub const HUB_PORT_STATUS_ENABLE: u16 = 1 << 1;
/// Port-Status-Bit: Port im Reset (`PORT_RESET`).
pub const HUB_PORT_STATUS_RESET: u16 = 1 << 4;
/// Port-Status-Bit: Port-Stromversorgung aktiv (`PORT_POWER`).
pub const HUB_PORT_STATUS_POWER: u16 = 1 << 8;
/// Port-Status-Bit: Low-Speed-Gerät (`PORT_LOW_SPEED`).
pub const HUB_PORT_STATUS_LOW_SPEED: u16 = 1 << 9;
/// Port-Status-Bit: High-Speed-Gerät (`PORT_HIGH_SPEED`).
pub const HUB_PORT_STATUS_HIGH_SPEED: u16 = 1 << 10;

/// Port-Change-Bit: `C_PORT_CONNECTION`.
pub const HUB_PORT_CHANGE_CONNECTION: u16 = 1 << 0;
/// Port-Change-Bit: `C_PORT_RESET`.
pub const HUB_PORT_CHANGE_RESET: u16 = 1 << 4;

/// Geparster USB-2.0- (`0x29`) oder USB-3.0-SuperSpeed-Hub-Descriptor (`0x2A`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UsbHubDescriptor {
    /// Deskriptortyp (`0x29` = USB 2.0 Hub, `0x2A` = SuperSpeed Hub).
    pub desc_type: u8,
    /// Anzahl Downstream-Ports (`bNbrPorts`).
    pub num_ports: u8,
    /// `wHubCharacteristics` (Little-Endian).
    pub characteristics: u16,
    /// `bPwrOn2PwrGood` in `2 ms`-Einheiten.
    pub power_on_to_good_2ms: u8,
    /// TT Think Time (`Bits 6:5` bei USB-2.0-Hubs, `0` bei SuperSpeed).
    pub tt_think_time: u8,
}

impl UsbHubDescriptor {
    /// Parst einen USB-2.0- (`0x29`) oder USB-3.0-Hub-Descriptor (`0x2A`).
    pub fn parse(buf: &[u8]) -> Option<Self> {
        if buf.len() < 7 {
            return None;
        }
        let dlen = buf[0] as usize;
        let dtype = buf[1];
        if dlen < 7 || dlen > buf.len() {
            return None;
        }
        if dtype != DESC_HUB && dtype != DESC_SUPERSPEED_HUB {
            return None;
        }
        let num_ports = buf[2];
        let characteristics = u16::from_le_bytes([buf[3], buf[4]]);
        let power_on_to_good_2ms = buf[5];
        let tt_think_time = if dtype == DESC_HUB {
            ((characteristics >> 5) & 0x03) as u8
        } else {
            0
        };
        Some(Self {
            desc_type: dtype,
            num_ports,
            characteristics,
            power_on_to_good_2ms,
            tt_think_time,
        })
    }
}

/// Ergebnis eines erfolgreichen Hub-Port-Resets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubPortResetOutcome {
    /// 1-basierter Downstream-Port des Hubs.
    pub port: u8,
    /// Erkannte Verbindungsgeschwindigkeit des Downstream-Geräts.
    pub speed: UsbSpeed,
}

/// Initialisiert einen Hub, konfiguriert seinen Controller-Slot (bei `xHCI`),
/// sendet ggf. `SET_HUB_DEPTH` (bei SuperSpeed), schaltet auf allen Ports
/// `PORT_POWER` ein und wartet einmalig die gesamte `PwrOn2PwrGood`-Zeit ab.
pub fn init_hub_and_power_ports(
    hc: &mut dyn UsbHostController,
    hub_route: UsbRouteInfo,
    hub_addr: u8,
    hub_speed: UsbSpeed,
    hub_max_packet0: u16,
    plat: &mut dyn HalPlatform,
) -> Result<UsbHubDescriptor, UsbError> {
    let mut desc_buf = [0u8; 16];
    let primary_type = if hub_speed == UsbSpeed::Super {
        DESC_SUPERSPEED_HUB
    } else {
        DESC_HUB
    };

    let desc_res = hc.control_transfer_routed(
        hub_route,
        hub_addr,
        hub_speed,
        hub_max_packet0,
        SetupPacket::get_hub_descriptor(primary_type, desc_buf.len() as u16),
        &mut desc_buf,
        true,
        plat,
    );

    let n = match desc_res {
        Ok(n) => n,
        Err(_) if primary_type == DESC_SUPERSPEED_HUB => hc.control_transfer_routed(
            hub_route,
            hub_addr,
            hub_speed,
            hub_max_packet0,
            SetupPacket::get_hub_descriptor(DESC_HUB, desc_buf.len() as u16),
            &mut desc_buf,
            true,
            plat,
        )?,
        Err(err) => return Err(err),
    };

    let desc = UsbHubDescriptor::parse(&desc_buf[..n]).ok_or(UsbError::ProtocolError)?;
    let port_limit = desc.num_ports.min(15);

    // Controller-spezifische Hub-Slot-Konfiguration (xHCI: Configure Endpoint).
    hc.configure_hub(hub_addr, port_limit, desc.tt_think_time, plat)?;

    // Bei USB-3.0-SuperSpeed-Hubs muss SET_HUB_DEPTH übermittelt werden.
    if hub_speed == UsbSpeed::Super {
        let mut empty = [];
        hc.control_transfer_routed(
            hub_route,
            hub_addr,
            hub_speed,
            hub_max_packet0,
            SetupPacket::set_hub_depth(hub_route.depth as u16),
            &mut empty,
            false,
            plat,
        )?;
    }

    // Stromversorgung auf allen Ports einschalten und einmalig gemeinsam warten.
    let mut empty = [];
    for port in 1..=port_limit {
        let _ = hc.control_transfer_routed(
            hub_route,
            hub_addr,
            hub_speed,
            hub_max_packet0,
            SetupPacket::set_hub_port_feature(port, HUB_FEATURE_PORT_POWER),
            &mut empty,
            false,
            plat,
        );
    }

    let wait_us = (desc.power_on_to_good_2ms as u64 * 2_000).max(20_000);
    plat.stall_us(wait_us);

    Ok(desc)
}

/// Prüft, ob am Downstream-Port `port` ein Gerät steckt (`PORT_CONNECTION`).
///
/// Ist `CCS == 0`, liefert die Funktion sofort `Ok(None)` ohne Wartezeit zurück.
/// Andernfalls führt sie `PORT_RESET` aus, wartet bis `PORT_RESET == 0` bzw.
/// `C_PORT_RESET == 1` (Timeout `100 ms`), löscht Change-Bits und bestimmt
/// die ausgehandelte [`UsbSpeed`].
pub fn reset_hub_port_if_connected(
    hc: &mut dyn UsbHostController,
    hub_route: UsbRouteInfo,
    hub_addr: u8,
    hub_speed: UsbSpeed,
    hub_max_packet0: u16,
    port: u8,
    plat: &mut dyn HalPlatform,
) -> Result<Option<UsbSpeed>, UsbError> {
    let mut st_buf = [0u8; 4];
    let n = hc.control_transfer_routed(
        hub_route,
        hub_addr,
        hub_speed,
        hub_max_packet0,
        SetupPacket::get_hub_port_status(port),
        &mut st_buf,
        true,
        plat,
    )?;
    if n < 4 {
        return Err(UsbError::ProtocolError);
    }

    let initial_status = u16::from_le_bytes([st_buf[0], st_buf[1]]);
    if (initial_status & HUB_PORT_STATUS_CONNECTION) == 0 {
        return Ok(None);
    }

    let mut empty = [];
    hc.control_transfer_routed(
        hub_route,
        hub_addr,
        hub_speed,
        hub_max_packet0,
        SetupPacket::set_hub_port_feature(port, HUB_FEATURE_PORT_RESET),
        &mut empty,
        false,
        plat,
    )?;

    let mut final_status = 0u16;
    let mut reset_done = false;
    for _ in 0..100 {
        plat.stall_us(1_000);
        let rn = hc.control_transfer_routed(
            hub_route,
            hub_addr,
            hub_speed,
            hub_max_packet0,
            SetupPacket::get_hub_port_status(port),
            &mut st_buf,
            true,
            plat,
        )?;
        if rn < 4 {
            return Err(UsbError::ProtocolError);
        }
        let st = u16::from_le_bytes([st_buf[0], st_buf[1]]);
        let ch = u16::from_le_bytes([st_buf[2], st_buf[3]]);
        if (st & HUB_PORT_STATUS_RESET) == 0 || (ch & HUB_PORT_CHANGE_RESET) != 0 {
            final_status = st;
            reset_done = true;
            break;
        }
    }
    if !reset_done {
        return Err(UsbError::Timeout);
    }

    // Change-Bits zurücksetzen und 10 ms Recovery abwarten.
    let _ = hc.control_transfer_routed(
        hub_route,
        hub_addr,
        hub_speed,
        hub_max_packet0,
        SetupPacket::clear_hub_port_feature(port, HUB_FEATURE_C_PORT_RESET),
        &mut empty,
        false,
        plat,
    );
    let _ = hc.control_transfer_routed(
        hub_route,
        hub_addr,
        hub_speed,
        hub_max_packet0,
        SetupPacket::clear_hub_port_feature(port, HUB_FEATURE_C_PORT_CONNECTION),
        &mut empty,
        false,
        plat,
    );
    plat.stall_us(10_000);

    let speed = if hub_speed == UsbSpeed::Super {
        UsbSpeed::Super
    } else if (final_status & HUB_PORT_STATUS_LOW_SPEED) != 0 {
        UsbSpeed::Low
    } else if (final_status & HUB_PORT_STATUS_HIGH_SPEED) != 0 {
        UsbSpeed::High
    } else {
        UsbSpeed::Full
    };

    Ok(Some(speed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_usb2_and_superspeed_hub_descriptors() {
        let usb2 = [9, DESC_HUB, 4, 0x29, 0x00, 50, 100, 0x00, 0xFF];
        let d2 = UsbHubDescriptor::parse(&usb2).expect("USB-2.0-Hub-Descriptor");
        assert_eq!(d2.desc_type, DESC_HUB);
        assert_eq!(d2.num_ports, 4);
        assert_eq!(d2.power_on_to_good_2ms, 50);
        assert_eq!(d2.tt_think_time, 1);

        let ss = [
            12,
            DESC_SUPERSPEED_HUB,
            4,
            0x09,
            0x00,
            25,
            0,
            0,
            0,
            0,
            0,
            0,
        ];
        let d3 = UsbHubDescriptor::parse(&ss).expect("SuperSpeed-Hub-Descriptor");
        assert_eq!(d3.desc_type, DESC_SUPERSPEED_HUB);
        assert_eq!(d3.num_ports, 4);
        assert_eq!(d3.power_on_to_good_2ms, 25);
        assert_eq!(d3.tt_think_time, 0);
    }
}
