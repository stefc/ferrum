//! SATA-AHCI-Anbindung (`target-a1181`, `target-a1278`, `target-a1425`; `0 B` in `target-a1502`).

use alloc::boxed::Box;
use alloc::string::String;
use core::fmt::Write;

use ferrum_common::HalPlatform;
use ferrum_hal::bus::pci::{ensure_pci_power_d0, pci_read_u16, pci_write_u16, HybridPciBus};
use ferrum_hal::bus::pci_scan::{PciBdf, PciDeviceInfo};
use ferrum_hal::storage::gpt::read_partitions_into;
use ferrum_hal::storage::{BlockDevice, PartitionScheme, WriteProtectPolicy};

use crate::mm::sync::IrqSpinLock;

use super::registry::{alloc_gpt_layout_boxed, DiskBackend, RegisteredBlockDisk};
use super::{BlockSubsystem, StorageDiagLine};

fn enable_pci_mmio_and_bme(pci: &mut HybridPciBus, bdf: PciBdf) {
    let cmd = pci_read_u16(pci, bdf.bus, bdf.dev, bdf.func, 0x04);
    let want = cmd | 0x0006;
    if want != cmd {
        pci_write_u16(pci, bdf.bus, bdf.dev, bdf.func, 0x04, want);
    }
}

#[inline(never)]
pub(super) fn init_ahci_disks(
    sub: &mut BlockSubsystem,
    pci_devs: &[PciDeviceInfo],
    pci_bus: &IrqSpinLock<HybridPciBus>,
    plat: &mut dyn HalPlatform,
    scratch: &mut [u8],
    pump_audio: &mut dyn FnMut(),
) {
    let mut sata_idx = 0usize;
    for dev in pci_devs {
        if dev.class != 0x01 || dev.subclass != 0x06 || dev.prog_if != 0x01 {
            continue;
        }
        let abar = dev.bars[5].base_u64();
        if abar == 0 {
            continue;
        }
        let abar_len = dev.bars[5].size_u64().clamp(0x2000, 0x10_000);
        pump_audio();
        {
            let mut pci = pci_bus.lock();
            let _ = ensure_pci_power_d0(plat, &mut *pci, dev.bdf.bus, dev.bdf.dev, dev.bdf.func);
            enable_pci_mmio_and_bme(&mut pci, dev.bdf);
        }
        if !crate::mm::map_mmio_uc(abar, abar_len) {
            continue;
        }
        let abar_virt = plat.mmio_virt(abar) as u64;
        match unsafe {
            ferrum_hal::storage::ahci::probe_and_init_ports(abar_virt, plat, pump_audio)
        } {
            Ok(mut res) => {
                sub.atapi_skipped = sub.atapi_skipped.saturating_add(res.atapi_skipped);
                for slot in res.disks.iter_mut().take(res.disk_count) {
                    if let Some(mut disk) = slot.take() {
                        let info = *disk.info();
                        let mut layout = alloc_gpt_layout_boxed();
                        if read_partitions_into(&mut disk, plat, scratch, &mut layout).is_err() {
                            layout.scheme = PartitionScheme::None;
                            layout.count = 0;
                        }
                        let mut nbuf = String::new();
                        let _ = write!(nbuf, "sata{}", sata_idx);
                        sata_idx += 1;
                        let (name, name_len) = RegisteredBlockDisk::set_name(&nbuf);
                        let id = sub.alloc_disk_id();
                        sub.disks.push(RegisteredBlockDisk {
                            id,
                            name,
                            name_len,
                            bdf: Some(dev.bdf),
                            info,
                            layout,
                            write_mode: WriteProtectPolicy::initial_mode(&info),
                            last_err: disk.first_error(),
                            backend: DiskBackend::Ahci(Box::new(disk)),
                        });
                    }
                }
            }
            Err(e) => {
                let mut msg = String::new();
                let _ = write!(
                    msg,
                    "[BLK-ERR] AHCI {:02X}:{:02X}.{} {:04X}:{:04X} ABAR=0x{:X} err={}",
                    dev.bdf.bus,
                    dev.bdf.dev,
                    dev.bdf.func,
                    dev.vendor_id,
                    dev.device_id,
                    abar,
                    e.as_str()
                );
                sub.diag_errors.push(StorageDiagLine { text: msg });
            }
        }
    }
}
