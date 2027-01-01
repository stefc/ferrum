//! HID-Boot-Keyboard-Bindung, Interrupt-IN-Polling, Überlauf-Queue und LED-Synchronisation für `usb-drv`.

use ferrum_common::drv_ipc::{UsbHidTransitionWire, MAX_USB_HID_BATCH};
use ferrum_common::HalPlatform;
use ferrum_hal_usb::ch9::{InterfaceClass, UsbConfigSummary};
use ferrum_hal_usb::enum_core::UsbDeviceSummary;
use ferrum_hal_usb::hid::{
    hid_set_idle, hid_set_protocol, hid_set_report_leds, HidBootKeyboard, HidKeyTransition,
};
use ferrum_hal_usb::{
    UsbError, UsbHostController, UsbInterruptPipeConfig, UsbPipeHandle, UsbRouteInfo, UsbSpeed,
};

/// Kapazität des Überlauf-Ringpuffers pro gebundener HID-Tastatur.
pub const HID_PENDING_CAP: usize = 32;

/// Schwellenwert aufeinanderfolgender Endpoint-Fehler bis zum Zwangs-Release und Backoff.
pub const HID_ERROR_RESET_THRESHOLD: u8 = 3;

/// Maximaler Backoff-Exponent (`1 << 5 = 32` Poll-Zyklen).
pub const HID_MAX_BACKOFF_SHIFT: u8 = 5;

const EMPTY_TRANSITION: HidKeyTransition = HidKeyTransition {
    usage: 0,
    pressed: false,
    modifiers: 0,
    is_apple: false,
    apple_fn: false,
};

/// Abstrakter Zugriff auf einen aktiven USB-Host-Controller-Slot (`HcEntry` oder Test-Mock).
pub trait UsbControllerSlot {
    fn as_ctrl_mut(&mut self) -> &mut dyn UsbHostController;
}

/// Heap-freier FIFO-Ringpuffer für überlaufende [`HidKeyTransition`]s bei Batch-Überlauf.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HidTransitionRing {
    buf: [HidKeyTransition; HID_PENDING_CAP],
    head: u8,
    len: u8,
}

impl HidTransitionRing {
    /// Erzeugt einen leeren FIFO-Ringpuffer.
    pub const fn new() -> Self {
        Self {
            buf: [EMPTY_TRANSITION; HID_PENDING_CAP],
            head: 0,
            len: 0,
        }
    }

    /// Anzahl gepufferter Übergänge.
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// Liefert `true`, wenn keine gepufferten Übergänge vorliegen.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Reiht einen Übergang ein (`false`, wenn voll).
    pub fn push(&mut self, tr: HidKeyTransition) -> bool {
        if (self.len as usize) >= HID_PENDING_CAP {
            return false;
        }
        let tail = ((self.head as usize) + (self.len as usize)) % HID_PENDING_CAP;
        self.buf[tail] = tr;
        self.len += 1;
        true
    }

    /// Entnimmt den ältesten gepufferten Übergang.
    pub fn pop(&mut self) -> Option<HidKeyTransition> {
        if self.len == 0 {
            return None;
        }
        let tr = self.buf[self.head as usize];
        self.head = (((self.head as usize) + 1) % HID_PENDING_CAP) as u8;
        self.len -= 1;
        Some(tr)
    }
}

impl Default for HidTransitionRing {
    fn default() -> Self {
        Self::new()
    }
}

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
    pub pending: HidTransitionRing,
    pub consecutive_errors: u8,
    pub backoff_polls: u8,
    pub backoff_shift: u8,
}

pub fn try_bind_keyboard(
    ci: usize,
    dev: &UsbDeviceSummary,
    hc: &mut dyn UsbHostController,
    plat: &mut dyn HalPlatform,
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
        pending: HidTransitionRing::new(),
        consecutive_errors: 0,
        backoff_polls: 0,
        backoff_shift: 0,
    }))
}

fn write_transition_wire(xfer_ptr: *mut u8, out_cnt: &mut usize, tr: HidKeyTransition) {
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
            xfer_ptr.add(*out_cnt * UsbHidTransitionWire::SIZE),
            UsbHidTransitionWire::SIZE,
        );
    }
    *out_cnt += 1;
}

fn emit_or_buffer_transitions(
    kbd: &mut BoundKeyboard,
    transitions: &[HidKeyTransition],
    xfer_ptr: *mut u8,
    out_cnt: &mut usize,
) {
    if xfer_ptr.is_null() {
        return;
    }
    for &tr in transitions {
        if *out_cnt < MAX_USB_HID_BATCH {
            write_transition_wire(xfer_ptr, out_cnt, tr);
        } else {
            let _ = kbd.pending.push(tr);
        }
    }
}

pub fn poll_hid_batch<C: UsbControllerSlot>(
    controllers: &mut [C],
    keyboards: &mut [BoundKeyboard],
    xfer_ptr: *mut u8,
    target_led: u8,
    sync_led: bool,
    plat: &mut dyn HalPlatform,
) -> usize {
    let mut out_cnt = 0usize;
    let mut report = [0u8; 64];
    let mut transitions = [EMPTY_TRANSITION; 16];

    // 1. Zuerst gepufferte Überlauf-Transitions verlustfrei im FIFO ausliefern.
    if !xfer_ptr.is_null() {
        for kbd in keyboards.iter_mut() {
            while out_cnt < MAX_USB_HID_BATCH {
                let Some(tr) = kbd.pending.pop() else {
                    break;
                };
                write_transition_wire(xfer_ptr, &mut out_cnt, tr);
            }
        }
    }

    // 2. Interrupt-IN-Endpoints abfragen, solange Batch-Platz frei & kein Rückstau ansteht.
    for kbd in keyboards.iter_mut() {
        if !kbd.pending.is_empty() || (!xfer_ptr.is_null() && out_cnt >= MAX_USB_HID_BATCH) {
            continue;
        }
        if kbd.backoff_polls > 0 {
            kbd.backoff_polls -= 1;
            continue;
        }
        let Some(entry) = controllers.get_mut(kbd.hc_idx) else {
            continue;
        };
        let hc = entry.as_ctrl_mut();
        let read_len = (kbd.max_packet as usize).clamp(8, report.len());
        match hc.poll_interrupt_in(kbd.pipe, &mut report[..read_len], plat) {
            Ok(Some(n)) => {
                kbd.consecutive_errors = 0;
                kbd.backoff_polls = 0;
                kbd.backoff_shift = 0;
                if n >= 8 {
                    kbd.report_count = kbd.report_count.saturating_add(1);
                    let cnt = kbd.state.diff_report(&report[..n], &mut transitions);
                    emit_or_buffer_transitions(kbd, &transitions[..cnt], xfer_ptr, &mut out_cnt);
                }
            }
            Ok(None) => {
                kbd.consecutive_errors = 0;
                kbd.backoff_polls = 0;
                kbd.backoff_shift = 0;
            }
            Err(_) => {
                kbd.consecutive_errors = kbd.consecutive_errors.saturating_add(1);
                if kbd.consecutive_errors >= HID_ERROR_RESET_THRESHOLD {
                    let rel_cnt = kbd.state.drain_releases(&mut transitions);
                    emit_or_buffer_transitions(
                        kbd,
                        &transitions[..rel_cnt],
                        xfer_ptr,
                        &mut out_cnt,
                    );
                    kbd.backoff_shift = kbd
                        .backoff_shift
                        .saturating_add(1)
                        .min(HID_MAX_BACKOFF_SHIFT);
                    kbd.backoff_polls = 1u8 << kbd.backoff_shift;
                }
            }
        }
    }

    if sync_led {
        for kbd in keyboards.iter_mut() {
            if kbd.led_mask == target_led || kbd.backoff_polls > 0 {
                continue;
            }
            if let Some(entry) = controllers.get_mut(kbd.hc_idx) {
                let mut led_buf = [target_led];
                let _ = entry.as_ctrl_mut().control_transfer_routed(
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

#[cfg(test)]
mod tests {
    use super::*;
    use ferrum_hal_usb::ch9::SetupPacket;
    use ferrum_hal_usb::{UsbControllerKind, UsbPortStatus};

    struct DummyPlat;
    impl HalPlatform for DummyPlat {
        fn stall_us(&mut self, _us: u64) {}
        fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn free_pages(&mut self, _phys: u64, _pages: usize) {}
        fn read_tsc(&self) -> u64 {
            0
        }
    }

    struct MockHc {
        responses: [Result<Option<[u8; 8]>, UsbError>; 16],
        next_idx: usize,
        len: usize,
        poll_calls: usize,
    }

    impl MockHc {
        fn new(items: &[Result<Option<[u8; 8]>, UsbError>]) -> Self {
            let mut responses = [Ok(None); 16];
            let count = items.len().min(16);
            for (i, item) in items[..count].iter().enumerate() {
                responses[i] = *item;
            }
            Self {
                responses,
                next_idx: 0,
                len: count,
                poll_calls: 0,
            }
        }
    }

    impl UsbHostController for MockHc {
        fn kind(&self) -> UsbControllerKind {
            UsbControllerKind::Xhci
        }
        fn port_count(&self) -> u8 {
            1
        }
        fn port_status(&self, _port: u8) -> UsbPortStatus {
            UsbPortStatus::default()
        }
        fn reset_and_enable_port(
            &mut self,
            _port: u8,
            _plat: &mut dyn HalPlatform,
        ) -> Result<UsbSpeed, UsbError> {
            Ok(UsbSpeed::Full)
        }
        fn control_transfer(
            &mut self,
            _port: u8,
            _dev_addr: u8,
            _speed: UsbSpeed,
            _max_packet0: u16,
            _setup: SetupPacket,
            _data: &mut [u8],
            _direction_in: bool,
            _plat: &mut dyn HalPlatform,
        ) -> Result<usize, UsbError> {
            Ok(0)
        }
        fn poll_interrupt_in(
            &mut self,
            _pipe: UsbPipeHandle,
            out: &mut [u8],
            _plat: &mut dyn HalPlatform,
        ) -> Result<Option<usize>, UsbError> {
            self.poll_calls += 1;
            if self.next_idx >= self.len {
                return Ok(None);
            }
            let res = self.responses[self.next_idx];
            self.next_idx += 1;
            match res {
                Ok(Some(rep)) => {
                    let n = rep.len().min(out.len());
                    out[..n].copy_from_slice(&rep[..n]);
                    Ok(Some(n))
                }
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            }
        }
        fn ack_interrupts(&mut self) -> u32 {
            0
        }
    }

    impl UsbControllerSlot for MockHc {
        fn as_ctrl_mut(&mut self) -> &mut dyn UsbHostController {
            self
        }
    }

    fn test_keyboard(hc_idx: usize, is_apple: bool) -> BoundKeyboard {
        BoundKeyboard {
            hc_idx,
            dev_addr: 1,
            route: UsbRouteInfo::from_root_port(1),
            speed: UsbSpeed::Full,
            max_packet0: 8,
            iface_num: 0,
            max_packet: 8,
            pipe: UsbPipeHandle(0),
            state: HidBootKeyboard::new(is_apple),
            led_mask: 0,
            report_count: 0,
            pending: HidTransitionRing::new(),
            consecutive_errors: 0,
            backoff_polls: 0,
            backoff_shift: 0,
        }
    }

    fn read_wire(buf: &[u8], idx: usize) -> UsbHidTransitionWire {
        let off = idx * UsbHidTransitionWire::SIZE;
        let mut raw = [0u8; 8];
        raw.copy_from_slice(&buf[off..off + 8]);
        UsbHidTransitionWire::from_le_bytes(raw)
    }

    #[test]
    fn overflow_beyond_batch_limit_is_buffered_without_stuck_keys() {
        // Kbd 0 füllt 28 Batch-Slots über pending; Kbd 1 liefert 8 Transitions (6 Tasten + 2 Mods):
        // 4 passen noch in Batch 1, die restlichen 4 müssen in Kbd 1.pending landen und in Batch 2 folgen!
        let mut hcs = [
            MockHc::new(&[]),
            MockHc::new(&[
                Ok(Some([0x03, 0, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09])),
                Ok(Some([0, 0, 0, 0, 0, 0, 0, 0])),
            ]),
        ];
        let mut kbds = [test_keyboard(0, false), test_keyboard(1, false)];
        for i in 0..28u8 {
            assert!(kbds[0].pending.push(HidKeyTransition {
                usage: 0x10 + (i % 10),
                pressed: i % 2 == 0,
                modifiers: 0,
                is_apple: false,
                apple_fn: false,
            }));
        }

        let mut xfer = [0u8; MAX_USB_HID_BATCH * UsbHidTransitionWire::SIZE];
        let mut plat = DummyPlat;

        let cnt1 = poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat);
        assert_eq!(cnt1, MAX_USB_HID_BATCH);
        assert_eq!(kbds[1].pending.len(), 4);
        assert_eq!(read_wire(&xfer, 28).usage, 0xE0);
        assert_eq!(read_wire(&xfer, 29).usage, 0xE1);
        assert_eq!(read_wire(&xfer, 30).usage, 0x04);
        assert_eq!(read_wire(&xfer, 31).usage, 0x05);

        // Zweiter Poll: zuerst die 4 gepufferten Press-Transitions aus pending, danach die 8 Releases!
        let cnt2 = poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat);
        assert_eq!(cnt2, 12);
        assert!(kbds[1].pending.is_empty());
        assert_eq!(read_wire(&xfer, 0).usage, 0x06);
        assert!(read_wire(&xfer, 0).pressed != 0);
        assert_eq!(read_wire(&xfer, 3).usage, 0x09);
        assert!(read_wire(&xfer, 3).pressed != 0);
        for i in 4..12 {
            assert_eq!(read_wire(&xfer, i).pressed, 0);
        }
    }

    #[test]
    fn persistent_errors_drain_releases_apply_backoff_and_recover() {
        let mut hcs = [MockHc::new(&[
            Ok(Some([0x02, 0, 0x04, 0, 0, 0, 0, 0])), // LShift + 'a' gedrückt
            Err(UsbError::Babble),                    // Fehler 1 (noch kein Reset)
            Err(UsbError::TransactionError),          // Fehler 2 (noch kein Reset)
            Err(UsbError::Stall),                     // Fehler 3 -> drain_releases + Backoff=2
            Err(UsbError::Stall),                     // Fehler 4 nach Backoff -> Backoff=4
            Ok(Some([0, 0, 0x05, 0, 0, 0, 0, 0])),    // Recovery: 'b' gedrückt
        ])];
        let mut kbds = [test_keyboard(0, true)];
        let mut xfer = [0u8; MAX_USB_HID_BATCH * UsbHidTransitionWire::SIZE];
        let mut plat = DummyPlat;

        // Tick 0: LShift + 'a' gedrückt
        assert_eq!(
            poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat),
            2
        );

        // Tick 1 & 2: transiente Fehler belassen gehaltene Tasten
        assert_eq!(
            poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat),
            0
        );
        assert_eq!(kbds[0].consecutive_errors, 1);
        assert_eq!(
            poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat),
            0
        );
        assert_eq!(kbds[0].consecutive_errors, 2);

        // Tick 3: Schwellenwert 3 erreicht -> LShift & 'a' werden sauber losgelassen + Backoff 2
        let rel_cnt = poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat);
        assert_eq!(rel_cnt, 2);
        assert_eq!(read_wire(&xfer, 0).usage, 0xE1);
        assert_eq!(read_wire(&xfer, 0).pressed, 0);
        assert_eq!(read_wire(&xfer, 1).usage, 0x04);
        assert_eq!(read_wire(&xfer, 1).pressed, 0);
        assert_eq!(kbds[0].backoff_polls, 2);

        // Tick 4 & 5: Backoff aktiv, Controller wird nicht unnötig gepollt
        let calls_before_backoff = hcs[0].poll_calls;
        assert_eq!(
            poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat),
            0
        );
        assert_eq!(
            poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat),
            0
        );
        assert_eq!(hcs[0].poll_calls, calls_before_backoff);

        // Tick 6: Fehler 4 erhöht Backoff auf 4 ohne doppelte Releases
        assert_eq!(
            poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat),
            0
        );
        assert_eq!(hcs[0].poll_calls, calls_before_backoff + 1);
        assert_eq!(kbds[0].backoff_polls, 4);

        // Tick 7..10: 4 Backoff-Polls überspringen
        for _ in 0..4 {
            assert_eq!(
                poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat),
                0
            );
        }
        assert_eq!(hcs[0].poll_calls, calls_before_backoff + 1);

        // Tick 11: Controller liefert wieder Report -> Fehler/Backoff zurückgesetzt, 'b' kommt an
        let rec_cnt = poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat);
        assert_eq!(rec_cnt, 1);
        assert_eq!(read_wire(&xfer, 0).usage, 0x05);
        assert_eq!(read_wire(&xfer, 0).pressed, 1);
        assert_eq!(kbds[0].consecutive_errors, 0);
        assert_eq!(kbds[0].backoff_polls, 0);
        assert_eq!(kbds[0].backoff_shift, 0);
    }

    #[test]
    fn idle_nak_resets_error_streak_and_drain_releases_overflow_buffers_into_pending() {
        // Kbd 0 belegt 30 Batch-Slots; Kbd 1 hat 4 Tasten gedrückt und erreicht Fehlerschwelle 3:
        // 2 Releases passen sofort in Batch 1, die restlichen 2 werden in pending gesichert und
        // im nächsten Tick trotz aktivem Backoff zuerst ausgeliefert.
        let mut hcs = [
            MockHc::new(&[]),
            MockHc::new(&[
                Err(UsbError::Babble),
                Ok(None), // NAK setzt consecutive_errors wieder auf 0
                Ok(Some([0x01, 0, 0x04, 0x05, 0x06, 0, 0, 0])), // LCtrl + a,b,c gedrückt
                Err(UsbError::TransactionError),
                Err(UsbError::TransactionError),
                Err(UsbError::Stall), // Fehler 3 -> 4 Releases
            ]),
        ];
        let mut kbds = [test_keyboard(0, false), test_keyboard(1, false)];
        let mut xfer = [0u8; MAX_USB_HID_BATCH * UsbHidTransitionWire::SIZE];
        let mut plat = DummyPlat;

        // Fehler 1 -> danach Ok(None) setzt Fehlerzähler zurück
        assert_eq!(
            poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat),
            0
        );
        assert_eq!(kbds[1].consecutive_errors, 1);
        assert_eq!(
            poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat),
            0
        );
        assert_eq!(kbds[1].consecutive_errors, 0);

        // LCtrl + a,b,c drücken
        assert_eq!(
            poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat),
            4
        );
        // 2 Fehler ohne Reset
        assert_eq!(
            poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat),
            0
        );
        assert_eq!(
            poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat),
            0
        );
        assert_eq!(kbds[1].consecutive_errors, 2);

        // Kbd 0 füllt 30 Slots über pending; Kbd 1 stößt beim 3. Fehler 4 Releases aus -> 2 + 2 pending
        for i in 0..30u8 {
            assert!(kbds[0].pending.push(HidKeyTransition {
                usage: 0x20 + (i % 8),
                pressed: i % 2 == 0,
                modifiers: 0,
                is_apple: false,
                apple_fn: false,
            }));
        }
        let cnt1 = poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat);
        assert_eq!(cnt1, MAX_USB_HID_BATCH);
        assert_eq!(read_wire(&xfer, 30).usage, 0xE0);
        assert_eq!(read_wire(&xfer, 30).pressed, 0);
        assert_eq!(read_wire(&xfer, 31).usage, 0x04);
        assert_eq!(read_wire(&xfer, 31).pressed, 0);
        assert_eq!(kbds[1].pending.len(), 2);
        assert_eq!(kbds[1].backoff_polls, 2);

        // Nächster Poll: restliche 2 Releases werden trotz aktivem Backoff geliefert!
        let cnt2 = poll_hid_batch(&mut hcs, &mut kbds, xfer.as_mut_ptr(), 0, false, &mut plat);
        assert_eq!(cnt2, 2);
        assert_eq!(read_wire(&xfer, 0).usage, 0x05);
        assert_eq!(read_wire(&xfer, 0).pressed, 0);
        assert_eq!(read_wire(&xfer, 1).usage, 0x06);
        assert_eq!(read_wire(&xfer, 1).pressed, 0);
        assert!(kbds[1].pending.is_empty());
    }
}
