//! Ring-0-Client-Proxies für die 4 isolierten Ring-3-Treiber-Server (`Microkernel Phase B`):
//! - `audio-drv.elf` (`audio_client`)
//! - `usb-drv.elf` (`usb`)
//! - `storage-drv.elf` (`storage`)
//! - `vfs-server.elf` (über `crate::fs`)
//!
//! Zusätzlich enthält das Modul den minimalistischen Port-I/O-Apple-SMC-Sensorleser (`smc`).

pub mod audio_client;
pub mod smc;

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub mod storage;

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub mod usb;

/// Zentraler kaskadierender Post-Respawn-Hook für alle 4 Ring-3-Treiber-Server (`drvkill`):
/// - `Usb`: USB-Controller re-initialisieren -> `storage-drv` USB-BOT neu binden -> `vfs-server` neu mounten
/// - `Storage`: AHCI/NVMe/USB-BOT re-initialisieren -> `vfs-server` neu mounten
/// - `Vfs`: `/boot/efi` & `/mnt/data` sofort wieder einhängen
/// - `Audio`: wartet sauber `IDLE`
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub fn on_driver_service_respawned(svc: crate::proc::supervisor::ServiceId) {
    use crate::proc::supervisor::ServiceId;
    match svc {
        ServiceId::Usb => {
            usb::reinit_after_respawn();
            let _ = storage::rebind_usb_after_respawn();
            crate::fs::reinit_after_respawn();
        }
        ServiceId::Storage => {
            storage::reinit_after_respawn();
            crate::fs::reinit_after_respawn();
        }
        ServiceId::Vfs => {
            crate::fs::reinit_after_respawn();
        }
        ServiceId::Audio => {}
    }
}

/// Registriert den zentralen Post-Respawn-Hook einmalig im Ring-0-Supervisor.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub fn register_driver_respawn_hooks() {
    crate::proc::supervisor::register_post_respawn_hook(on_driver_service_respawned);
}
