//! PCIe-NVMe-Anbindung (`target-a1502`, vorbereitet für `target-a1708`; `0 B` in `a1181`..`a1425`).

use alloc::boxed::Box;
use alloc::string::String;
use core::fmt::Write;

use ferrum_common::HalPlatform;
use ferrum_hal::bus::pci::{ensure_pci_power_d0, pci_read_u16, pci_write_u16, HybridPciBus};
use ferrum_hal::bus::pci_scan::{PciBdf, PciDeviceInfo};
use ferrum_hal::storage::gpt::read_partitions_into;
use ferrum_hal::storage::nvme::NvmeNamespaceDrive;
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
pub(super) fn init_nvme_disks(
    sub: &mut BlockSubsystem,
    pci_devs: &[PciDeviceInfo],
    pci_bus: &IrqSpinLock<HybridPciBus>,
    plat: &mut dyn HalPlatform,
    scratch: &mut [u8],
    pump_audio: &mut dyn FnMut(),
) {
    let mut nvme_idx = 0usize;
    for dev in pci_devs {
        if dev.class == 0x01 && dev.subclass == 0x06 && dev.prog_if == 0x01 {
            let mut note = String::new();
            let _ = write!(
                note,
                "[BLK] note: PCIe-AHCI {:04X}:{:04X} at {:02X}:{:02X}.{} detected (kernel.a1502 built with storage-nvme only)",
                dev.vendor_id, dev.device_id, dev.bdf.bus, dev.bdf.dev, dev.bdf.func
            );
            sub.notes.push(note);
            continue;
        }
        if !ferrum_hal::storage::nvme::is_nvme_pci_device(
            dev.vendor_id,
            dev.device_id,
            dev.class,
            dev.subclass,
            dev.prog_if,
        ) {
            continue;
        }
        let bar0 = dev.bars[0].base_u64();
        if bar0 == 0 {
            continue;
        }
        let bar0_len = dev.bars[0].size_u64().clamp(0x4000, 0x10_0000);
        pump_audio();
        {
            let mut pci = pci_bus.lock();
            let _ = ensure_pci_power_d0(plat, &mut *pci, dev.bdf.bus, dev.bdf.dev, dev.bdf.func);
            enable_pci_mmio_and_bme(&mut pci, dev.bdf);
        }
        if !crate::mm::map_mmio_uc(bar0, bar0_len) {
            continue;
        }
        let bar0_virt = plat.mmio_virt(bar0) as u64;
        match unsafe { NvmeNamespaceDrive::init(bar0_virt, plat, pump_audio) } {
            Ok(mut drv) => {
                let info = *drv.info();
                let mut layout = alloc_gpt_layout_boxed();
                if read_partitions_into(&mut drv, plat, scratch, &mut layout).is_err() {
                    layout.scheme = PartitionScheme::None;
                    layout.count = 0;
                }
                let mut nbuf = String::new();
                let _ = write!(nbuf, "nvme{}n1", nvme_idx);
                nvme_idx += 1;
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
                    last_err: drv.first_error(),
                    backend: DiskBackend::Nvme(Box::new(drv)),
                });
            }
            Err(e) => {
                let mut msg = String::new();
                let _ = write!(
                    msg,
                    "[BLK-ERR] NVMe {:02X}:{:02X}.{} {:04X}:{:04X} BAR0=0x{:X} err={}",
                    dev.bdf.bus,
                    dev.bdf.dev,
                    dev.bdf.func,
                    dev.vendor_id,
                    dev.device_id,
                    bar0,
                    e.as_str()
                );
                sub.diag_errors.push(StorageDiagLine { text: msg });
            }
        }
    }
}
