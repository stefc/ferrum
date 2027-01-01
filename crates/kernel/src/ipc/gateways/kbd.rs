//! Ring-0-Tastatur-Gateway („Pseudo-Inbox“, `KbdGateway`, Slot `6`) für `kbdutils.elf`:
//! - `RIGHT_READ` (`CAP_BIT_KBD_RO`): `OP_KBD_STATUS`, `OP_KBD_EVENTS`
//! - `RIGHT_WRITE` (`CAP_BIT_KBD_CTRL`): `OP_KBD_SET_LAYOUT`, `OP_KBD_SET_RATE` (clamped `150..=1000` / `15..=250`)

use ferrum_common::uabi::{OP_KBD_EVENTS, OP_KBD_SET_LAYOUT, OP_KBD_SET_RATE, OP_KBD_STATUS};

use crate::proc::handle::{Errno, KernelServiceKind, RIGHT_READ, RIGHT_WRITE};
use crate::proc::table::LeaseDesc;

/// Bedient `KbdGateway` (`Slot 6`).
#[inline(never)]
pub fn dispatch(
    kind: KernelServiceKind,
    rights: u16,
    op_code: u16,
    words: [u64; 5],
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    if kind != KernelServiceKind::KbdGateway {
        return Err(Errno::InvalidArgs);
    }
    match op_code {
        OP_KBD_STATUS | OP_KBD_EVENTS => {
            if (rights & RIGHT_READ) == 0 {
                return Err(Errno::InvalidHandle);
            }
            dispatch_kbd_ro(op_code, client_pml4, leases)
        }
        OP_KBD_SET_LAYOUT | OP_KBD_SET_RATE => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            dispatch_kbd_ctrl(op_code, words)
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
fn dispatch_kbd_ro(
    op_code: u16,
    client_pml4: u64,
    leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    use alloc::vec::Vec;
    use ferrum_common::uabi::copy_fixed_str;
    use ferrum_common::uabi_wire::{KbdDeviceWire, KbdRawEventWire, KbdStatusHeaderWire};

    use crate::ipc::gateways::{with_active_shell_ctx, write_bytes_to_lease};

    match op_code {
        OP_KBD_STATUS => {
            let payload: Vec<u8> = with_active_shell_ctx(|ctx| {
                #[cfg(any(
                    feature = "target-a1181",
                    feature = "target-a1278",
                    feature = "target-a1425",
                    feature = "target-a1502"
                ))]
                crate::drivers::usb::apply_pending_respawn_cache(ctx.usb_sub);
                let pol_code = match ctx.input_sys.layout_policy {
                    crate::input::LayoutPolicy::AutoDe => 0u8,
                    crate::input::LayoutPolicy::AutoUs => 4u8,
                    crate::input::LayoutPolicy::Fixed(crate::input::KeyboardLayoutKind::DeIso) => {
                        1u8
                    }
                    crate::input::LayoutPolicy::Fixed(
                        crate::input::KeyboardLayoutKind::MacDeIso,
                    ) => 2u8,
                    crate::input::LayoutPolicy::Fixed(crate::input::KeyboardLayoutKind::UsAnsi) => {
                        3u8
                    }
                    crate::input::LayoutPolicy::Fixed(
                        crate::input::KeyboardLayoutKind::MacUsAnsi,
                    ) => 5u8,
                };
                let max_devs = ctx.usb_sub.keyboard_count().min(16);
                let diag = ctx.usb_sub.diag_snapshot();
                let hdr = KbdStatusHeaderWire {
                    active_count: max_devs as u32,
                    policy_code: pol_code,
                    led_mask: ctx.input_sys.led_mask,
                    initial_delay_ms: ctx.input_sys.repeat.initial_delay_ms,
                    repeat_interval_ms: ctx.input_sys.repeat.repeat_interval_ms,
                    queue_pushed: ctx.input_sys.queue.total_pushed,
                    queue_dropped: ctx.input_sys.queue.dropped_overflow,
                };
                let mut raw =
                    Vec::with_capacity(KbdStatusHeaderWire::SIZE + max_devs * KbdDeviceWire::SIZE);
                raw.extend_from_slice(&hdr.to_bytes());
                let lay_code = match ctx.input_sys.layout_policy.resolve(false) {
                    crate::input::KeyboardLayoutKind::DeIso => 0u8,
                    crate::input::KeyboardLayoutKind::MacDeIso => 1u8,
                    crate::input::KeyboardLayoutKind::UsAnsi => 2u8,
                    crate::input::KeyboardLayoutKind::MacUsAnsi => 3u8,
                };
                for idx in 0..max_devs {
                    let dev = KbdDeviceWire {
                        controller_idx: 0,
                        dev_addr: (idx + 1) as u8,
                        ep_addr: 0x81,
                        interval_ms: 8,
                        vendor_id: 0,
                        product_id: 0,
                        max_packet: 8,
                        led_mask: ctx.input_sys.led_mask,
                        layout_kind: lay_code,
                        tt_hub_addr: 0,
                        tt_port: 0,
                        report_count: diag.kbd_report_count,
                        route_path: copy_fixed_str::<24>("usb-drv(R3)"),
                    };
                    raw.extend_from_slice(&dev.to_bytes());
                }
                Ok(raw)
            })?;
            let _ = write_bytes_to_lease(&payload, client_pml4, leases)?;
            Ok([payload.len() as u64, 0, 0, 0, 0])
        }
        OP_KBD_EVENTS => {
            let (raw, shown, total) = with_active_shell_ctx(|ctx| {
                let mut entries = [crate::input::RawEventLogEntry {
                    usage: 0,
                    pressed: false,
                    raw_mods: 0,
                    is_apple: false,
                    timestamp_ms: 0,
                }; crate::input::RECENT_RAW_EVENT_CAP];
                let n = ctx.input_sys.recent_raw.copy_chronological(&mut entries);
                let total = ctx.input_sys.recent_raw.total_recorded();
                let mut buf = Vec::with_capacity(n * KbdRawEventWire::SIZE);
                for e in &entries[..n] {
                    let wire = KbdRawEventWire {
                        timestamp_ms: e.timestamp_ms,
                        usage: e.usage,
                        pressed: u8::from(e.pressed),
                        raw_mods: e.raw_mods,
                        is_apple: u8::from(e.is_apple),
                    };
                    buf.extend_from_slice(&wire.to_bytes());
                }
                Ok((buf, n, total))
            })?;
            if !raw.is_empty() {
                let _ = write_bytes_to_lease(&raw, client_pml4, leases)?;
            }
            Ok([shown as u64, total, 0, 0, 0])
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn dispatch_kbd_ro(
    _op_code: u16,
    _client_pml4: u64,
    _leases: &[LeaseDesc],
) -> Result<[u64; 5], Errno> {
    Err(Errno::InvalidHandle)
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
#[inline(never)]
fn dispatch_kbd_ctrl(op_code: u16, words: [u64; 5]) -> Result<[u64; 5], Errno> {
    use crate::ipc::gateways::with_active_shell_ctx;

    match op_code {
        OP_KBD_SET_LAYOUT => {
            let pol = match words[0] {
                0 => crate::input::LayoutPolicy::AutoDe,
                1 => crate::input::LayoutPolicy::Fixed(crate::input::KeyboardLayoutKind::DeIso),
                2 => crate::input::LayoutPolicy::Fixed(crate::input::KeyboardLayoutKind::MacDeIso),
                3 => crate::input::LayoutPolicy::Fixed(crate::input::KeyboardLayoutKind::UsAnsi),
                4 => crate::input::LayoutPolicy::AutoUs,
                5 => crate::input::LayoutPolicy::Fixed(crate::input::KeyboardLayoutKind::MacUsAnsi),
                _ => return Err(Errno::InvalidArgs),
            };
            with_active_shell_ctx(|ctx| {
                ctx.input_sys.layout_policy = pol;
                Ok(())
            })?;
            Ok([0; 5])
        }
        OP_KBD_SET_RATE => {
            let d = (words[0] as u32).clamp(150, 1_000);
            let iv = (words[1] as u32).clamp(15, 250);
            with_active_shell_ctx(|ctx| {
                ctx.input_sys.repeat.set_rates(d, iv);
                Ok(())
            })?;
            Ok([d as u64, iv as u64, 0, 0, 0])
        }
        _ => Err(Errno::InvalidArgs),
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn dispatch_kbd_ctrl(_op_code: u16, _words: [u64; 5]) -> Result<[u64; 5], Errno> {
    Err(Errno::InvalidHandle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proc::handle::RIGHT_CALL;

    #[test]
    fn kbd_gateway_separates_ro_and_ctrl_rights() {
        for ctrl_op in [OP_KBD_SET_LAYOUT, OP_KBD_SET_RATE] {
            assert_eq!(
                dispatch(
                    KernelServiceKind::KbdGateway,
                    RIGHT_CALL | RIGHT_READ,
                    ctrl_op,
                    [0; 5],
                    0,
                    &[],
                ),
                Err(Errno::InvalidHandle),
                "KBD ctrl op 0x{:X} muss ohne RIGHT_WRITE scheitern",
                ctrl_op
            );
        }
        assert_eq!(
            dispatch(
                KernelServiceKind::KbdGateway,
                RIGHT_CALL | RIGHT_WRITE,
                OP_KBD_STATUS,
                [0; 5],
                0,
                &[],
            ),
            Err(Errno::InvalidHandle)
        );
    }
}
