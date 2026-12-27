//! SATA-AHCI-1.3.1-Host-Controller-Initialisierung (`A1181`, `A1278`, `A1425`, QEMU `ICH9`).

pub mod cmd;
pub mod port;
pub mod regs;

use ferrum_common::HalPlatform;

use crate::ahci::port::{is_ata_disk_signature, is_port_link_active, AhciDiskPort};
use crate::ahci::regs::{
    build_ghc_enable_ahci, port_base, BOHC_BB, BOHC_BOS, BOHC_OOS, CAP2_BOH, HBA_BOHC, HBA_CAP,
    HBA_CAP2, HBA_GHC, HBA_PI, PX_SIG, PX_SSTS,
};
use crate::block::StorageError;

/// Maximale Anzahl gleichzeitig angebundener SATA-Disk-Ports pro AHCI-HBA.
pub const MAX_AHCI_DISKS: usize = 4;

/// Ergebnis der AHCI-Port-Enumeration.
pub struct AhciProbeResult {
    pub cap: u32,
    pub ports_impl: u32,
    pub atapi_skipped: u8,
    pub disks: [Option<AhciDiskPort>; MAX_AHCI_DISKS],
    pub disk_count: usize,
}

#[inline]
unsafe fn mmio_r32(addr: u64) -> u32 {
    unsafe { core::ptr::read_volatile(addr as usize as *const u32) }
}

#[inline]
unsafe fn mmio_w32(addr: u64, val: u32) {
    unsafe { core::ptr::write_volatile(addr as usize as *mut u32, val) }
}

/// Übernimmt ggf. BIOS/OS-Ownership (`BOHC`), aktiviert `GHC.AE` und initialisiert
/// alle verbundenen SATA-ATA-Disk-Ports (`PxSIG == 0x0000_0101`).
///
/// # Safety
/// `abar_phys` muss auf das gültige, `UC`-gemappte `BAR5`-MMIO-Fenster eines AHCI-HBAs zeigen.
#[inline(never)]
pub unsafe fn probe_and_init_ports(
    abar_phys: u64,
    plat: &mut dyn HalPlatform,
    on_wait: &mut dyn FnMut(),
) -> Result<AhciProbeResult, StorageError> {
    let cap = unsafe { mmio_r32(abar_phys + HBA_CAP) };
    let cap2 = unsafe { mmio_r32(abar_phys + HBA_CAP2) };
    let ports_impl = unsafe { mmio_r32(abar_phys + HBA_PI) };

    // Optionaler BIOS/OS-Handoff (AHCI 1.3.1 §10.6)
    if (cap2 & CAP2_BOH) != 0 {
        let bohc = unsafe { mmio_r32(abar_phys + HBA_BOHC) };
        if (bohc & BOHC_BOS) != 0 {
            unsafe { mmio_w32(abar_phys + HBA_BOHC, bohc | BOHC_OOS) };
            for _ in 0..25 {
                let cur = unsafe { mmio_r32(abar_phys + HBA_BOHC) };
                if (cur & BOHC_BOS) == 0 && (cur & BOHC_BB) == 0 {
                    break;
                }
                plat.stall_us(1_000);
                on_wait();
            }
        }
    }

    // GHC.AE aktivieren (ohne GHC.HR, damit Apple-EFI-SATA-Links stabil bleiben).
    let ghc = unsafe { mmio_r32(abar_phys + HBA_GHC) };
    if (ghc & (1 << 31)) == 0 {
        unsafe { mmio_w32(abar_phys + HBA_GHC, build_ghc_enable_ahci(ghc)) };
    }

    let mut result = AhciProbeResult {
        cap,
        ports_impl,
        atapi_skipped: 0,
        disks: [None, None, None, None],
        disk_count: 0,
    };

    for p in 0u8..32 {
        if (ports_impl & (1u32 << p)) == 0 {
            continue;
        }
        let pb = port_base(abar_phys, p);
        let ssts = unsafe { mmio_r32(pb + PX_SSTS) };
        if !is_port_link_active(ssts) {
            continue;
        }
        let sig = unsafe { mmio_r32(pb + PX_SIG) };
        if !is_ata_disk_signature(sig) {
            if sig == crate::ahci::regs::SATA_SIG_ATAPI {
                result.atapi_skipped = result.atapi_skipped.saturating_add(1);
            }
            continue;
        }
        if result.disk_count >= MAX_AHCI_DISKS {
            break;
        }
        if let Ok(disk) = unsafe { AhciDiskPort::init(abar_phys, p, plat, on_wait) } {
            result.disks[result.disk_count] = Some(disk);
            result.disk_count += 1;
        }
    }

    Ok(result)
}
