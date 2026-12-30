//! HID-Boot-Keyboard-Bindung, Interrupt-IN-Polling und LED-Synchronisation für `usb-drv`.

use ferrum_common::drv_ipc::{UsbHidTransitionWire, MAX_USB_HID_BATCH};
use ferrum_hal_usb::ch9::{InterfaceClass, UsbConfigSummary};
use ferrum_hal_usb::enum_core::UsbDeviceSummary;
use ferrum_hal_usb::hid::{
    hid_set_idle, hid_set_protocol, hid_set_report_leds, HidBootKeyboard, HidKeyTransition,
};
use ferrum_hal_usb::{
    UsbError, UsbHostController, UsbInterruptPipeConfig, UsbPipeHandle, UsbRouteInfo, UsbSpeed,
};
use ferrum_user_rt::hal_plat::UserHalPlatform;

use crate::hc::HcEntry;

pub struct BoundKeyboard {
    pub hc_idx: usize,
    pub dev_addr: u8,
    pub route: UsbRouteInfo,
    pub speed: UsbSpeed,
    pub max_packet0: u16,
    pub iface_num: u8,
    pub max_packet: u16,
    pub pipe: UsbPipeHandle,
    pub state: HidBootKeyboard,
    pub led_mask: u8,
    pub report_count: u64,
}

pub fn try_bind_keyboard(
    ci: usize,
    dev: &UsbDeviceSummary,
    hc: &mut dyn UsbHostController,
    plat: &mut UserHalPlatform,
) -> Option<Result<BoundKeyboard, UsbError>> {
    let summary = UsbConfigSummary {
        total_length: 0,
        configuration_value: dev.config_value,
        num_interfaces: dev.interface_count,
        num_endpoints: 0,
        iface_class: dev.interfaces[0].iface_class,
        iface_subclass: dev.interfaces[0].iface_subclass,
        iface_protocol: dev.interfaces[0].iface_protocol,
        class_kind: dev.iface_class,
        interfaces: dev.interfaces,
        interface_count: dev.interface_count,
    };
    let kbd_iface = summary
        .find_hid_keyboard_interface(dev.vendor_id)
        .or_else(|| {
            if dev.iface_class == InterfaceClass::HidKeyboard && dev.interface_count > 0 {
                Some(dev.interfaces[0])
            } else {
                None
            }
        })?;
    let ep = kbd_iface.interrupt_in_ep?;
    let max_pkt = ep.max_packet_size.clamp(1, 64);
    let iface_num = kbd_iface.interface_number;
    let mut empty = [0u8; 0];
    let _ = hc.control_transfer_routed(
        dev.route,
        dev.address,
        dev.speed,
        dev.max_packet0,
        hid_set_protocol(iface_num, true),
        &mut empty,
        false,
        plat,
    );
    let _ = hc.control_transfer_routed(
        dev.route,
        dev.address,
        dev.speed,
        dev.max_packet0,
        hid_set_idle(iface_num, 0, 0),
        &mut empty,
        false,
        plat,
    );
    let mut led_buf = [0u8; 1];
    let _ = hc.control_transfer_routed(
        dev.route,
        dev.address,
        dev.speed,
        dev.max_packet0,
        hid_set_report_leds(iface_num),
        &mut led_buf,
        false,
        plat,
    );
    let cfg = UsbInterruptPipeConfig {
        dev_addr: dev.address,
        route: dev.route,
        speed: dev.speed,
        ep_num: ep.number(),
        max_packet_size: max_pkt,
        interval_raw: ep.interval,
    };
    Some(hc.open_interrupt_in(cfg, plat).map(|pipe| BoundKeyboard {
        hc_idx: ci,
        dev_addr: dev.address,
        route: dev.route,
        speed: dev.speed,
        max_packet0: dev.max_packet0,
        iface_num,
        max_packet: max_pkt,
        pipe,
        state: HidBootKeyboard::new(dev.vendor_id == 0x05AC),
        led_mask: 0,
        report_count: 0,
    }))
}

pub fn poll_hid_batch(
    controllers: &mut [HcEntry],
    keyboards: &mut [BoundKeyboard],
    xfer_ptr: *mut u8,
    target_led: u8,
    sync_led: bool,
    plat: &mut UserHalPlatform,
) -> usize {
    let mut out_cnt = 0usize;
    let mut report = [0u8; 64];
    let mut transitions = [HidKeyTransition {
        usage: 0,
        pressed: false,
        modifiers: 0,
        is_apple: false,
        apple_fn: false,
    }; 16];

    for kbd in keyboards.iter_mut() {
        let Some(entry) = controllers.get_mut(kbd.hc_idx) else {
            continue;
        };
        let hc = entry.hc.as_ctrl_mut();
        let read_len = (kbd.max_packet as usize).clamp(8, report.len());
        if let Ok(Some(n)) = hc.poll_interrupt_in(kbd.pipe, &mut report[..read_len], plat) {
            if n >= 8 {
                kbd.report_count = kbd.report_count.saturating_add(1);
                let cnt = kbd.state.diff_report(&report[..n], &mut transitions);
                if !xfer_ptr.is_null() {
                    for tr in &transitions[..cnt] {
                        if out_cnt >= MAX_USB_HID_BATCH {
                            break;
                        }
                        let wire = UsbHidTransitionWire {
                            usage: tr.usage,
                            pressed: u8::from(tr.pressed),
                            modifiers: tr.modifiers,
                            is_apple: u8::from(tr.is_apple),
                            apple_fn: u8::from(tr.apple_fn),
                            _pad: [0; 3],
                        };
                        let bytes = wire.to_le_bytes();
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                bytes.as_ptr(),
                                xfer_ptr.add(out_cnt * UsbHidTransitionWire::SIZE),
                                UsbHidTransitionWire::SIZE,
                            );
                        }
                        out_cnt += 1;
                    }
                }
            }
        }
    }

    if sync_led {
        for kbd in keyboards.iter_mut() {
            if kbd.led_mask == target_led {
                continue;
            }
            if let Some(entry) = controllers.get_mut(kbd.hc_idx) {
                let mut led_buf = [target_led];
                let _ = entry.hc.as_ctrl_mut().control_transfer_routed(
                    kbd.route,
                    kbd.dev_addr,
                    kbd.speed,
                    kbd.max_packet0,
                    hid_set_report_leds(kbd.iface_num),
                    &mut led_buf,
                    false,
                    plat,
                );
                kbd.led_mask = target_led;
            }
        }
    }

    out_cnt
}
