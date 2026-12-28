//! Standardisiertes `__discover`-Client-Helper-Modul für alle Ring-3-Utilities.
//!
//! Überträgt eine statische `CommandDescriptor`-Liste in `<= 32`er-Batches (`4 KiB`)
//! per `LEASE_READ` an `CAP_DISCOVERY` (Slot `9`, `OP_DISCOVER_BATCH`) und beendet
//! das Discovery-Applet sauber mit `sys_exit(0)`.

use ferrum_common::uabi::{CommandDescriptor, MAX_DISCOVER_BATCH};

use crate::syscall::{
    sys_call_leases, sys_exit, LeaseDesc, CAP_DISCOVERY, LEASE_READ, OP_DISCOVER_BATCH,
};

/// Sendet alle `CommandDescriptor`s chunkweise (`<= 32` Einträge pro `4-KiB`-Lease)
/// an das Kernel-`DiscoveryRegister`-Gateway und liefert die Anzahl registrierter Befehle.
pub fn publish_commands(descs: &[CommandDescriptor]) -> Result<usize, i64> {
    let mut total_ok = 0usize;
    let mut idx = 0usize;
    while idx < descs.len() {
        let take = (descs.len() - idx).min(MAX_DISCOVER_BATCH);
        let chunk = &descs[idx..idx + take];
        let byte_len = take * core::mem::size_of::<CommandDescriptor>();
        let lease = [LeaseDesc {
            user_vaddr: chunk.as_ptr() as u64,
            len: byte_len as u32,
            flags: LEASE_READ,
        }];
        let rep = sys_call_leases(CAP_DISCOVERY, OP_DISCOVER_BATCH, &lease, [0; 4]);
        if rep.status < 0 {
            return Err(rep.status);
        }
        total_ok = total_ok.saturating_add(rep.words[0] as usize);
        idx += take;
    }
    Ok(total_ok)
}

/// Standard-Implementierung eines `__discover`-Applets (`publish_commands` + `sys_exit`).
pub fn publish_and_exit(descs: &[CommandDescriptor]) -> ! {
    match publish_commands(descs) {
        Ok(_) => sys_exit(0),
        Err(code) => sys_exit(if code == 0 { 1 } else { code }),
    }
}
