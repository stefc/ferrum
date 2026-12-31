//! Schlanker, `0`-HAL-Ring-0-Client-Proxy für den Ring-3-Block-Treiber-Server `storage-drv.elf`.
//!
//! Sämtliche Massenspeicher-Treiber (`AHCI`, `NVMe`, `USB-BOT` via `usb-drv.elf`), GPT-/MBR-Parser
//! und die doppelte `WriteProtectPolicy` (`WPROT`) laufen vollständig isoliert in `storage-drv.elf`
//! (`VT-d` `Domain 3`). Diese Datei besitzt **`0` Imports aus `ferrum_hal::storage`**!

use alloc::string::String;
use alloc::vec::Vec;

use ferrum_common::drv_ipc::{
    StorageCtrlSpecWire, MAX_STORAGE_DRV_CONTROLLERS, OP_BLK_BOOT_SUMMARY, OP_BLK_FORMAT_GPT,
    OP_BLK_FORMAT_LSBLK, OP_BLK_GPT_EDIT, OP_BLK_GPT_VERIFY, OP_BLK_INIT_CONTROLLERS,
    OP_BLK_INSTALL_RAW_IO, OP_BLK_LIST_NAMES, OP_BLK_READ_HEX, OP_BLK_REBIND_USB,
    OP_BLK_SHUTDOWN_ALL, OP_BLK_TEST_WRITE, OP_BLK_UNLOCK_TEST, STORAGE_CTRL_KIND_AHCI,
    STORAGE_CTRL_KIND_NOTE_PCIE_AHCI, STORAGE_CTRL_KIND_NVME,
};
use ferrum_common::HalPlatform;
use ferrum_hal::bus::pci::{ensure_pci_power_d0, pci_read_u16, pci_write_u16, HybridPciBus};
use ferrum_hal::bus::pci_scan::{PciBdf, PciDeviceInfo};

use crate::drivers::usb::UsbSubsystem;
use crate::ipc::driver_rpc::{call_service_rpc, call_service_words};
use crate::ipc::pci_cap::encode_bdf;
use crate::mm::sync::IrqSpinLock;
use crate::proc::handle::{HandleEntry, RIGHT_READ, RIGHT_WRITE};
use crate::proc::supervisor::{spawn_and_start_service, ServiceId, SUPERVISOR};

/// Gespeicherte Storage-Controller-Spezifikationen für automatisches Re-Init nach `drvkill storage`.
static SAVED_STORAGE_SPECS: IrqSpinLock<Vec<StorageCtrlSpecWire>> = IrqSpinLock::new(Vec::new());

/// Schlanker Ring-0-Proxy-Zustand des Block-Storage-Subsystems (`0` HAL-Typen!).
pub struct BlockSubsystem {
    pub disk_count: usize,
    pub part_count: usize,
    pub bound_bdfs: Vec<PciBdf>,
    pub boot_summary: String,
}

impl BlockSubsystem {
    pub const fn empty() -> Self {
        Self {
            disk_count: 0,
            part_count: 0,
            bound_bdfs: Vec::new(),
            boot_summary: String::new(),
        }
    }

    pub fn is_bound_pci_storage(&self, bdf: PciBdf) -> bool {
        self.bound_bdfs.contains(&bdf)
    }
}

fn enable_pci_mmio_and_bme(pci: &mut HybridPciBus, bdf: PciBdf) {
    let cmd = pci_read_u16(pci, bdf.bus, bdf.dev, bdf.func, 0x04);
    let want = cmd | 0x0006;
    if want != cmd {
        pci_write_u16(pci, bdf.bus, bdf.dev, bdf.func, 0x04, want);
    }
}

const fn is_nvme_pci(vendor_id: u16, device_id: u16, class: u8, subclass: u8, prog_if: u8) -> bool {
    (class == 0x01 && subclass == 0x08 && prog_if == 0x02)
        || (vendor_id == 0x106B && matches!(device_id, 0x2001..=0x2003))
}

fn send_init_storage_rpc(specs: &[StorageCtrlSpecWire]) -> Option<(usize, usize)> {
    let count = specs.len().min(MAX_STORAGE_DRV_CONTROLLERS);
    let mut payload = Vec::with_capacity(count * StorageCtrlSpecWire::SIZE);
    for sp in specs.iter().take(count) {
        payload.extend_from_slice(&sp.to_le_bytes());
    }
    let rep = call_service_rpc(
        ServiceId::Storage,
        OP_BLK_INIT_CONTROLLERS,
        [count as u64, 0, 0, 0, 0],
        &payload,
        None,
    )
    .ok()?;
    if rep.status != 0 {
        return None;
    }
    Some((rep.words[0] as usize, rep.words[1] as usize))
}

/// Re-initialisiert AHCI/NVMe/USB-BOT nach einem Live-Supervisor-Respawn (`drvkill storage`).
pub fn reinit_after_respawn() {
    let specs = SAVED_STORAGE_SPECS.lock().clone();
    let _ = send_init_storage_rpc(&specs);
}

/// Bindet USB-BOT-Laufwerke nach `drvkill usb` neu und liefert abgezogene gepackte `DiskId`s.
pub fn rebind_usb_after_respawn() -> Vec<u32> {
    let mut raw = [0u8; 32 * 4];
    let mut detached = Vec::new();
    if let Ok(rep) = call_service_rpc(
        ServiceId::Storage,
        OP_BLK_REBIND_USB,
        [0; 5],
        &[],
        Some(&mut raw),
    ) {
        if rep.status == 0 {
            let cnt = (rep.words[0] as usize).min(32);
            for i in 0..cnt {
                let off = i * 4;
                detached.push(u32::from_le_bytes([
                    raw[off],
                    raw[off + 1],
                    raw[off + 2],
                    raw[off + 3],
                ]));
            }
        }
    }
    detached
}

/// Delegiert alle erkannten AHCI- (`a1181`..`a1425`) bzw. NVMe- (`a1502`) Controller an
/// `storage-drv.elf`, startet den Ring-3-Server und lässt die gesamte Block- & GPT-Discovery
/// in Ring 3 laufen.
#[inline(never)]
pub fn init_all<P: HalPlatform, F: FnMut()>(
    pci_devs: &[PciDeviceInfo],
    pci_bus: &IrqSpinLock<HybridPciBus>,
    _usb: &mut UsbSubsystem,
    plat: &mut P,
    mut pump_audio: F,
) -> BlockSubsystem {
    crate::drivers::register_driver_respawn_hooks();

    let mut sub = BlockSubsystem::empty();
    let mut specs = Vec::new();

    struct PreparedCtrl {
        bdf_raw: PciBdf,
        bdf: u16,
        vendor_id: u16,
        device_id: u16,
        class_code: u32,
        kind: u8,
        bar_idx: usize,
        bar_phys: u64,
        bar_len: u64,
        bar_pages: u32,
    }

    let mut prepared = Vec::new();
    for dev in pci_devs {
        if specs.len() + prepared.len() >= MAX_STORAGE_DRV_CONTROLLERS {
            break;
        }
        let is_ahci = dev.class == 0x01 && dev.subclass == 0x06 && dev.prog_if == 0x01;
        let is_nvme = is_nvme_pci(
            dev.vendor_id,
            dev.device_id,
            dev.class,
            dev.subclass,
            dev.prog_if,
        );

        if cfg!(feature = "target-a1502") && is_ahci {
            specs.push(StorageCtrlSpecWire {
                bdf: encode_bdf(dev.bdf.bus, dev.bdf.dev, dev.bdf.func),
                vendor_id: dev.vendor_id,
                device_id: dev.device_id,
                kind: STORAGE_CTRL_KIND_NOTE_PCIE_AHCI,
                bar_idx: 5,
                pci_cap_slot: u8::MAX,
                mmio_cap_slot: u8::MAX,
                _pad: [0; 6],
                bar_phys: 0,
                bar_len: 0,
            });
            continue;
        }

        let (kind, bar_idx, min_len, max_len) = if !cfg!(feature = "target-a1502") && is_ahci {
            (STORAGE_CTRL_KIND_AHCI, 5usize, 0x2000u64, 0x10_000u64)
        } else if cfg!(feature = "target-a1502") && is_nvme {
            (STORAGE_CTRL_KIND_NVME, 0usize, 0x4000u64, 0x10_0000u64)
        } else {
            continue;
        };

        let bar_phys = dev.bars[bar_idx].base_u64();
        if bar_phys == 0 {
            continue;
        }
        let bar_off = bar_phys & 0xFFF;
        let bar_len = dev.bars[bar_idx].size_u64().clamp(min_len, max_len);
        let bar_pages = ((bar_len.saturating_add(bar_off)) as usize).div_ceil(4096) as u32;
        let bdf = encode_bdf(dev.bdf.bus, dev.bdf.dev, dev.bdf.func);
        let class_code =
            ((dev.class as u32) << 16) | ((dev.subclass as u32) << 8) | (dev.prog_if as u32);

        // WICHTIG: `pump_audio()` (ruft `AudioDriverClient::pump()` → `call_service_rpc()` →
        // `SUPERVISOR.lock()` auf!) und `pci_bus.lock()` strikt AUSSERHALB von `SUPERVISOR.lock()`
        // ausführen, sonst entsteht auf echter MacBook-Hardware mit aktivem HDA-Boot-Chime ein
        // re-entranter Spinlock-Deadlock auf `SUPERVISOR`!
        pump_audio();
        {
            let mut pci = pci_bus.lock();
            let _ = ensure_pci_power_d0(plat, &mut *pci, dev.bdf.bus, dev.bdf.dev, dev.bdf.func);
            enable_pci_mmio_and_bme(&mut pci, dev.bdf);
        }

        prepared.push(PreparedCtrl {
            bdf_raw: dev.bdf,
            bdf,
            vendor_id: dev.vendor_id,
            device_id: dev.device_id,
            class_code,
            kind,
            bar_idx,
            bar_phys,
            bar_len,
            bar_pages,
        });
    }

    {
        let mut supv = SUPERVISOR.lock();
        supv.clear_hw_caps(ServiceId::Storage);

        for c in prepared {
            let Some(pci_slot) = supv.push_hw_cap(
                ServiceId::Storage,
                HandleEntry::PciDevice {
                    bdf: c.bdf,
                    class_code: c.class_code,
                    allowed_bars_mask: 1u8 << c.bar_idx,
                    rights: RIGHT_READ | RIGHT_WRITE,
                },
            ) else {
                break;
            };
            let Some(mmio_slot) = supv.push_hw_cap(
                ServiceId::Storage,
                HandleEntry::DeviceMmio {
                    bdf: c.bdf,
                    bar_idx: c.bar_idx as u8,
                    cache_wc: false,
                    base_phys: c.bar_phys & !0xFFF,
                    page_count: c.bar_pages,
                    rights: RIGHT_READ | RIGHT_WRITE,
                },
            ) else {
                break;
            };

            sub.bound_bdfs.push(c.bdf_raw);
            specs.push(StorageCtrlSpecWire {
                bdf: c.bdf,
                vendor_id: c.vendor_id,
                device_id: c.device_id,
                kind: c.kind,
                bar_idx: c.bar_idx as u8,
                pci_cap_slot: pci_slot as u8,
                mmio_cap_slot: mmio_slot as u8,
                _pad: [0; 6],
                bar_phys: c.bar_phys,
                bar_len: c.bar_len,
            });
        }
    }

    *SAVED_STORAGE_SPECS.lock() = specs.clone();
    pump_audio();

    if spawn_and_start_service(ServiceId::Storage).is_none() {
        return sub;
    }
    pump_audio();

    if let Some((disks, parts)) = send_init_storage_rpc(&specs) {
        sub.disk_count = disks;
        sub.part_count = parts;
    }
    pump_audio();

    let mut summary_buf = alloc::vec![0u8; 8192];
    if let Ok(rep) = call_service_rpc(
        ServiceId::Storage,
        OP_BLK_BOOT_SUMMARY,
        [0; 5],
        &[],
        Some(&mut summary_buf),
    ) {
        if rep.status == 0 {
            let len = (rep.words[0] as usize).min(summary_buf.len());
            if let Ok(s) = core::str::from_utf8(&summary_buf[..len]) {
                sub.boot_summary = String::from(s);
            }
        }
    }
    sub
}

/// Schreibt die vom Ring-3-`storage-drv.elf` erzeugte Boot-Zusammenfassung.
#[inline(never)]
pub fn emit_boot_summary<F: FnMut(&str)>(sub: &BlockSubsystem, mut emit: F) {
    if !sub.boot_summary.is_empty() {
        emit(&sub.boot_summary);
    } else {
        emit("[BLK] 0 block device(s) detected\n");
    }
}

/// Entfernt/bindet USB-BOT-Geräte im `storage-drv.elf` nach einem USB-Hotplug/Rescan neu
/// und liefert die gepackten `DiskId`s aller abgezogenen USB-Laufwerke zurück.
#[inline(never)]
pub fn rebind_usb_bot_disks(
    sub: &mut BlockSubsystem,
    _usb: &mut UsbSubsystem,
    _plat: &mut dyn HalPlatform,
) -> Vec<u32> {
    let mut raw = [0u8; 32 * 4];
    let mut detached = Vec::new();
    if let Ok(rep) = call_service_rpc(
        ServiceId::Storage,
        OP_BLK_REBIND_USB,
        [0; 5],
        &[],
        Some(&mut raw),
    ) {
        if rep.status == 0 {
            let cnt = (rep.words[0] as usize).min(32);
            sub.disk_count = rep.words[2] as usize;
            for i in 0..cnt {
                let off = i * 4;
                detached.push(u32::from_le_bytes([
                    raw[off],
                    raw[off + 1],
                    raw[off + 2],
                    raw[off + 3],
                ]));
            }
        }
    }
    detached
}

/// Flusht alle Geräte und sendet auf `NVMe`-Controllern (`A1502`) `CC.SHN = Normal` (`[TD-07]`).
#[inline(never)]
pub fn shutdown_notify_all(
    _sub: &mut BlockSubsystem,
    _usb: &mut UsbSubsystem,
    _plat: &mut dyn HalPlatform,
) {
    let _ = call_service_words(ServiceId::Storage, OP_BLK_SHUTDOWN_ALL, [0; 5]);
}

/// Fragt `lsblk`-Baumansicht live bei `storage-drv.elf` ab.
#[inline(never)]
pub fn format_lsblk(_sub: &BlockSubsystem, out: &mut String) {
    let mut buf = alloc::vec![0u8; 8192];
    match call_service_rpc(
        ServiceId::Storage,
        OP_BLK_FORMAT_LSBLK,
        [0; 5],
        &[],
        Some(&mut buf),
    ) {
        Ok(rep) if rep.status == 0 => {
            let len = (rep.words[0] as usize).min(buf.len());
            out.push_str(core::str::from_utf8(&buf[..len]).unwrap_or("[BLK] invalid utf8\n"));
        }
        _ => out.push_str("[BLK] storage-drv.elf nicht erreichbar\n"),
    }
}

/// Fragt `gpt <dev>` live bei `storage-drv.elf` ab.
#[inline(never)]
pub fn format_gpt(_sub: &BlockSubsystem, dev_name: &str, out: &mut String) {
    let mut buf = alloc::vec![0u8; 8192];
    let sb = dev_name.as_bytes();
    match call_service_rpc(
        ServiceId::Storage,
        OP_BLK_FORMAT_GPT,
        [sb.len() as u64, 0, 0, 0, 0],
        sb,
        Some(&mut buf),
    ) {
        Ok(rep) if rep.status == 0 => {
            let len = (rep.words[0] as usize).min(buf.len());
            out.push_str(core::str::from_utf8(&buf[..len]).unwrap_or("[BLK] invalid utf8\n"));
        }
        _ => out.push_str("[BLK] storage-drv.elf nicht erreichbar\n"),
    }
}

/// Fragt `gpt -v <dev>` live bei `storage-drv.elf` ab.
#[inline(never)]
pub fn cmd_gpt_verify(_sub: &BlockSubsystem, dev_name: &str, out: &mut String) -> i64 {
    let mut buf = alloc::vec![0u8; 4096];
    let sb = dev_name.as_bytes();
    match call_service_rpc(
        ServiceId::Storage,
        OP_BLK_GPT_VERIFY,
        [sb.len() as u64, 0, 0, 0, 0],
        sb,
        Some(&mut buf),
    ) {
        Ok(rep) => {
            let len = (rep.words[0] as usize).min(buf.len());
            out.push_str(core::str::from_utf8(&buf[..len]).unwrap_or("[GPT] invalid utf8\n"));
            rep.status
        }
        Err(_) => {
            out.push_str("[GPT] storage-drv.elf nicht erreichbar\n");
            -1
        }
    }
}

/// Führt eine GPT-Mutation (`gpt -n/-d/-c/-t`) über `storage-drv.elf` aus (`0 B` im Kernel).
#[inline(never)]
pub fn cmd_gpt_edit(
    _sub: &mut BlockSubsystem,
    req_line: &str,
    mounted_on_disk: bool,
    out: &mut String,
) -> i64 {
    let mut buf = alloc::vec![0u8; 4096];
    let sb = req_line.as_bytes();
    match call_service_rpc(
        ServiceId::Storage,
        OP_BLK_GPT_EDIT,
        [sb.len() as u64, u64::from(mounted_on_disk), 0, 0, 0],
        sb,
        Some(&mut buf),
    ) {
        Ok(rep) => {
            let len = (rep.words[0] as usize).min(buf.len());
            out.push_str(core::str::from_utf8(&buf[..len]).unwrap_or("[GPT] invalid utf8\n"));
            rep.status
        }
        Err(_) => {
            out.push_str("[GPT] storage-drv.elf nicht erreichbar\n");
            -1
        }
    }
}

/// Roh-Block-I/O-Bridge für das USB-exklusive `install.elf` (`CAP_STORAGE_INSTALL`).
/// Alle Apple-`WPROT`-Checks laufen serverseitig in `storage-drv.elf` (`0 B` im Kernel).
#[inline(never)]
pub fn cmd_install_raw_io(
    subop: u64,
    disk_name: &str,
    start_lba: u64,
    tx_payload: &[u8],
    rx_payload: Option<&mut [u8]>,
) -> Result<[u64; 5], i64> {
    let db = disk_name.as_bytes();
    let dlen = db.len().min(32);
    let mut tx = alloc::vec![0u8; 64 + tx_payload.len()];
    tx[..dlen].copy_from_slice(&db[..dlen]);
    if !tx_payload.is_empty() {
        tx[64..64 + tx_payload.len()].copy_from_slice(tx_payload);
    }
    let rx_len = rx_payload.as_ref().map(|b| 64 + b.len()).unwrap_or(0);
    let mut rx_buf = if rx_len > 0 {
        alloc::vec![0u8; rx_len]
    } else {
        alloc::vec::Vec::new()
    };
    let byte_len = if subop == 1 {
        rx_payload.as_ref().map(|b| b.len()).unwrap_or(0) as u64
    } else {
        tx_payload.len() as u64
    };
    let rep = call_service_rpc(
        ServiceId::Storage,
        OP_BLK_INSTALL_RAW_IO,
        [subop, dlen as u64, start_lba, byte_len, 0],
        &tx,
        if rx_len > 0 { Some(&mut rx_buf) } else { None },
    )
    .map_err(|_| -2i64)?;
    if rep.status != 0 {
        return Err(rep.status);
    }
    if let Some(dst) = rx_payload {
        let take = dst.len().min(rx_buf.len().saturating_sub(64));
        dst[..take].copy_from_slice(&rx_buf[64..64 + take]);
    }
    Ok([
        rep.words[0],
        rep.words[1],
        rep.words[2],
        rep.words[3],
        rep.words[4],
    ])
}

/// Fragt `blk read <dev> <lba> [cnt]` live bei `storage-drv.elf` ab.
#[inline(never)]
pub fn cmd_read_hex(
    _sub: &mut BlockSubsystem,
    _usb: &mut UsbSubsystem,
    spec: &str,
    rel_lba: u64,
    count: u64,
    _plat: &mut dyn HalPlatform,
    out: &mut String,
) {
    let mut buf = alloc::vec![0u8; 4096];
    let sb = spec.as_bytes();
    match call_service_rpc(
        ServiceId::Storage,
        OP_BLK_READ_HEX,
        [sb.len() as u64, rel_lba, count, 0, 0],
        sb,
        Some(&mut buf),
    ) {
        Ok(rep) if rep.status == 0 => {
            let len = (rep.words[0] as usize).min(buf.len());
            out.push_str(core::str::from_utf8(&buf[..len]).unwrap_or("[BLK] invalid utf8\n"));
        }
        _ => out.push_str("[BLK] storage-drv.elf nicht erreichbar\n"),
    }
}

/// Fragt `blk unlock-test <part>` live bei `storage-drv.elf` ab.
#[inline(never)]
pub fn cmd_unlock_test(_sub: &mut BlockSubsystem, spec: &str, out: &mut String) {
    let mut buf = alloc::vec![0u8; 1024];
    let sb = spec.as_bytes();
    match call_service_rpc(
        ServiceId::Storage,
        OP_BLK_UNLOCK_TEST,
        [sb.len() as u64, 0, 0, 0, 0],
        sb,
        Some(&mut buf),
    ) {
        Ok(rep) if rep.status == 0 => {
            let len = (rep.words[0] as usize).min(buf.len());
            out.push_str(core::str::from_utf8(&buf[..len]).unwrap_or("[BLK] invalid utf8\n"));
        }
        _ => out.push_str("[BLK] storage-drv.elf nicht erreichbar\n"),
    }
}

/// Fragt `blk test-write <part> <lba>` live bei `storage-drv.elf` ab.
#[inline(never)]
pub fn cmd_test_write(
    _sub: &mut BlockSubsystem,
    _usb: &mut UsbSubsystem,
    spec: &str,
    rel_lba: u64,
    _plat: &mut dyn HalPlatform,
    out: &mut String,
) {
    let mut buf = alloc::vec![0u8; 1024];
    let sb = spec.as_bytes();
    match call_service_rpc(
        ServiceId::Storage,
        OP_BLK_TEST_WRITE,
        [sb.len() as u64, rel_lba, 0, 0, 0],
        sb,
        Some(&mut buf),
    ) {
        Ok(rep) if rep.status == 0 => {
            let len = (rep.words[0] as usize).min(buf.len());
            out.push_str(core::str::from_utf8(&buf[..len]).unwrap_or("[BLK] invalid utf8\n"));
        }
        _ => out.push_str("[BLK] storage-drv.elf nicht erreichbar\n"),
    }
}

/// Liefert alle registrierten Disk- und Partitionsnamen für `Tab`-Completion live aus `storage-drv.elf`.
pub fn collect_device_names(_sub: &BlockSubsystem, out: &mut Vec<String>) {
    let mut buf = alloc::vec![0u8; 4096];
    if let Ok(rep) = call_service_rpc(
        ServiceId::Storage,
        OP_BLK_LIST_NAMES,
        [0; 5],
        &[],
        Some(&mut buf),
    ) {
        if rep.status == 0 {
            let len = (rep.words[0] as usize).min(buf.len());
            if let Ok(s) = core::str::from_utf8(&buf[..len]) {
                for line in s.lines() {
                    if !line.is_empty() {
                        out.push(String::from(line));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrum_hal::bus::pci_scan::PciBar;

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
        fn phys_to_virt(&self, phys: u64) -> usize {
            phys as usize
        }
        fn mmio_virt(&self, phys: u64) -> usize {
            phys as usize
        }
        fn alloc_dma_buffer(&mut self, _pages: usize) -> Option<(u64, u64)> {
            None
        }
        fn free_dma_buffer(&mut self, _cpu_addr: u64, _dma_addr: u64, _pages: usize) {}
        fn read_tsc(&self) -> u64 {
            0
        }
    }

    #[test]
    fn init_all_never_holds_supervisor_lock_during_pump_audio() {
        let mut ecam_buf = alloc::vec![0xFFu8; 4096];
        let mut bus = HybridPciBus::new();
        assert!(bus.add_window(ferrum_hal::bus::pci::EcamWindow {
            base_addr: ecam_buf.as_mut_ptr() as u64,
            segment: 0,
            start_bus: 0,
            end_bus: 0,
        }));
        let mut dev = if cfg!(feature = "target-a1502") {
            let mut d = PciDeviceInfo {
                bdf: PciBdf::new(0, 0, 0, 0),
                vendor_id: 0x106B,
                device_id: 0x2001,
                class: 0x01,
                subclass: 0x08,
                prog_if: 0x02,
                ..Default::default()
            };
            d.bars[0] = PciBar::Mem32 {
                base: 0xFEA0_0000,
                size: 0x4000,
                prefetchable: false,
            };
            d
        } else {
            let mut d = PciDeviceInfo {
                bdf: PciBdf::new(0, 0, 0, 0),
                vendor_id: 0x8086,
                device_id: 0x1E03,
                class: 0x01,
                subclass: 0x06,
                prog_if: 0x01,
                ..Default::default()
            };
            d.bars[5] = PciBar::Mem32 {
                base: 0xFEA0_0000,
                size: 0x2000,
                prefetchable: false,
            };
            d
        };
        let pci_bus = IrqSpinLock::new(bus);
        let mut usb = UsbSubsystem::empty();
        let mut plat = DummyPlat;
        let mut pump_calls = 0usize;
        let _sub = init_all(&[dev], &pci_bus, &mut usb, &mut plat, || {
            pump_calls += 1;
            assert!(
                SUPERVISOR.try_lock().is_some(),
                "SUPERVISOR-Spinlock darf während pump_audio() niemals gehalten werden (Deadlock mit audio-drv)!"
            );
        });
        assert!(pump_calls >= 2);
    }
}
