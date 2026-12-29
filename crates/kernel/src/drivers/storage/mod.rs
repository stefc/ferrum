//! Modulares Kernel-Massenspeicher-Subsystem (`[TD-09]`, `[TD-06]`, `[TD-07]`).
//!
//! - `registry.rs`: generationssichere `DiskId`, `PartitionRef`, `WriteProtectPolicy`-Schranke
//! - `ahci_bind.rs`: `SATA-AHCI` (`target-a1181`/`a1278`/`a1425`, `0 B` in `a1502`)
//! - `nvme_bind.rs`: `PCIe-NVMe` (`target-a1502`, `0 B` in `a1181`..`a1425`)
//! - `usb_bot_bind.rs`: `USB-BOT`/`SCSI` über `xHCI`, `EHCI` & `OHCI` (`A1181`)

#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425"
))]
mod ahci_bind;
#[cfg(feature = "target-a1502")]
mod nvme_bind;
pub mod registry;
pub mod usb_bot_bind;

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;

use ferrum_common::kimg::crc32_ieee;
use ferrum_common::HalPlatform;
use ferrum_hal::bus::pci::HybridPciBus;
use ferrum_hal::bus::pci_scan::{PciBdf, PciDeviceInfo};
use ferrum_hal::storage::gpt::format_guid;
use ferrum_hal::storage::{GptPartitionKind, WriteGuardMode, WriteProtectPolicy};

use crate::drivers::usb::UsbSubsystem;
use crate::mm::sync::IrqSpinLock;

pub use registry::{
    collect_device_names, flush_disk, read_partition_blocks, with_disk_io, write_partition_blocks,
    DiskBackend, DiskId, PartitionRef, RegisteredBlockDisk,
};

/// Eingefrorener Storage-Bring-up-Fehler für den 120-Zeichen-`[BLK-ERR]`-Flight-Recorder.
#[derive(Clone, Debug)]
pub struct StorageDiagLine {
    pub text: String,
}

/// Gesamtzustand aller erkannten Block-Laufwerke (liegt im Heap).
pub struct BlockSubsystem {
    pub disks: Vec<RegisteredBlockDisk>,
    pub diag_errors: Vec<StorageDiagLine>,
    pub notes: Vec<String>,
    pub next_slot: u16,
    pub next_generation: u16,
    #[cfg_attr(feature = "target-a1502", allow(dead_code))]
    pub atapi_skipped: u8,
}

impl BlockSubsystem {
    pub const fn empty() -> Self {
        Self {
            disks: Vec::new(),
            diag_errors: Vec::new(),
            notes: Vec::new(),
            next_slot: 0,
            next_generation: 1,
            atapi_skipped: 0,
        }
    }

    pub(super) fn alloc_disk_id(&mut self) -> DiskId {
        let slot = self.next_slot;
        let generation = self.next_generation.max(1);
        self.next_slot = self.next_slot.wrapping_add(1);
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        DiskId { slot, generation }
    }

    /// Prüft, ob ein USB-Gerät `(hc_idx, dev_addr)` als Massenspeicher (`[MSC]`) gebunden ist.
    #[allow(dead_code)]
    pub fn is_bound_usb_msc(&self, hc_idx: usize, dev_addr: u8) -> bool {
        self.disks.iter().any(|d| {
            matches!(
                d.backend,
                DiskBackend::UsbBot(ref u)
                    if u.controller_idx == hc_idx && u.dev_addr == dev_addr
            )
        })
    }

    /// Prüft, ob ein PCI-Controller `(bdf)` aktiv als Storage-Treiber gebunden ist.
    pub fn is_bound_pci_storage(&self, bdf: PciBdf) -> bool {
        self.disks.iter().any(|d| {
            d.bdf
                .is_some_and(|b| b.matches_bdf(bdf.bus, bdf.dev, bdf.func))
        })
    }
}

/// Bindet alle erkannten Storage-Controller gemäß der aktiven Target-Feature-Flags
/// und liest strikt **Read-Only** die GPT-/MBR-Partitionstabellen ein.
#[inline(never)]
pub fn init_all<F: FnMut()>(
    pci_devs: &[PciDeviceInfo],
    pci_bus: &IrqSpinLock<HybridPciBus>,
    usb: &mut UsbSubsystem,
    plat: &mut dyn HalPlatform,
    mut pump_audio: F,
) -> BlockSubsystem {
    let mut sub = BlockSubsystem::empty();
    let mut scratch = vec![0u8; 4096];

    #[cfg(any(
        feature = "target-a1181",
        feature = "target-a1278",
        feature = "target-a1425"
    ))]
    ahci_bind::init_ahci_disks(
        &mut sub,
        pci_devs,
        pci_bus,
        plat,
        &mut scratch,
        &mut pump_audio,
    );

    #[cfg(feature = "target-a1502")]
    nvme_bind::init_nvme_disks(
        &mut sub,
        pci_devs,
        pci_bus,
        plat,
        &mut scratch,
        &mut pump_audio,
    );

    usb_bot_bind::init_usb_bot_disks(&mut sub, usb, plat, &mut scratch, &mut pump_audio);

    sub
}

/// Löst alle registrierten USB-BOT-Laufwerke sauber ab (`close_bulk_pair` + DMA-Freigabe)
/// und liefert deren `DiskId`s zurück, damit das `Vfs` offene Mounts invalidiert (`[TD-06]`).
#[inline(never)]
pub fn detach_usb_bot_disks(
    sub: &mut BlockSubsystem,
    usb: &mut UsbSubsystem,
    plat: &mut dyn HalPlatform,
) -> Vec<DiskId> {
    let mut detached = Vec::new();
    let mut kept = Vec::with_capacity(sub.disks.len());
    for d in sub.disks.drain(..) {
        match d.backend {
            DiskBackend::UsbBot(handle) => {
                detached.push(d.id);
                usb_bot_bind::release_usb_bot_handle(*handle, usb, plat);
            }
            other => kept.push(RegisteredBlockDisk {
                backend: other,
                ..d
            }),
        }
    }
    sub.disks = kept;
    detached
}

/// Bindet nach einem `usb --rescan` alle USB-Massenspeicher-Geräte frisch ein.
#[inline(never)]
pub fn rebind_usb_bot_disks(
    sub: &mut BlockSubsystem,
    usb: &mut UsbSubsystem,
    plat: &mut dyn HalPlatform,
) {
    let mut scratch = vec![0u8; 4096];
    let mut noop = || {};
    usb_bot_bind::init_usb_bot_disks(sub, usb, plat, &mut scratch, &mut noop);
}

/// Flusht sämtliche aktiven Blockgeräte (z. B. vor `reboot` / `poweroff`).
#[cfg_attr(not(test), allow(dead_code))]
#[inline(never)]
pub fn flush_all(sub: &mut BlockSubsystem, usb: &mut UsbSubsystem, plat: &mut dyn HalPlatform) {
    for d in &mut sub.disks {
        let _ = with_disk_io(d, usb, |dev| dev.flush(plat));
    }
}

/// Flusht alle Geräte und sendet auf `NVMe`-Controllern (`A1502`) zusätzlich `CC.SHN = Normal`
/// vor `ACPI S5` / `reboot` (`[TD-07]`).
#[inline(never)]
pub fn shutdown_notify_all(
    sub: &mut BlockSubsystem,
    usb: &mut UsbSubsystem,
    plat: &mut dyn HalPlatform,
) {
    for d in &mut sub.disks {
        match d.backend {
            #[cfg(feature = "target-a1502")]
            DiskBackend::Nvme(ref mut n) => n.shutdown_notify(plat),
            _ => {
                let _ = with_disk_io(d, usb, |dev| dev.flush(plat));
            }
        }
    }
}

fn fmt_size_human(bytes: u64, buf: &mut [u8; 16]) -> &str {
    struct W<'a> {
        b: &'a mut [u8],
        n: usize,
    }
    impl Write for W<'_> {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let src = s.as_bytes();
            let k = src.len().min(self.b.len().saturating_sub(self.n));
            self.b[self.n..self.n + k].copy_from_slice(&src[..k]);
            self.n += k;
            Ok(())
        }
    }
    let mut w = W { b: buf, n: 0 };
    if bytes >= 1024 * 1024 * 1024 {
        let tenths = (bytes as u128 * 10) / (1024 * 1024 * 1024);
        let _ = write!(w, "{}.{}G", tenths / 10, tenths % 10);
    } else if bytes >= 1024 * 1024 {
        let tenths = (bytes as u128 * 10) / (1024 * 1024);
        let _ = write!(w, "{}.{}M", tenths / 10, tenths % 10);
    } else {
        let _ = write!(w, "{}K", bytes / 1024);
    }
    let n = w.n;
    core::str::from_utf8(&buf[..n]).unwrap_or("?")
}

/// Schreibt eine kompakte Zusammenfassung aller erkannten Laufwerke & GPT-Partitionen.
#[inline(never)]
pub fn emit_boot_summary<F: FnMut(&str)>(sub: &BlockSubsystem, mut emit: F) {
    for note in &sub.notes {
        let mut s = String::from(note.as_str());
        s.push('\n');
        emit(&s);
    }
    if sub.disks.is_empty() && sub.diag_errors.is_empty() {
        emit("[BLK] 0 block device(s) detected\n");
        return;
    }
    for d in &sub.disks {
        let mut sbuf = [0u8; 16];
        let sz = fmt_size_human(d.info.capacity_bytes(), &mut sbuf);
        let mut line = String::new();
        let _ = write!(
            line,
            "[BLK] {} {} {} ({}B, {}, {}):",
            d.name_str(),
            d.info.transport.as_str(),
            sz,
            d.info.logical_block_size,
            d.write_mode.as_str(),
            d.layout.scheme.as_str()
        );
        if d.layout.count == 0 {
            let _ = write!(line, " (no partitions)");
        } else {
            for (i, p) in d.layout.as_slice().iter().enumerate() {
                let mut pbuf = [0u8; 16];
                let psz = fmt_size_human(
                    p.block_count()
                        .saturating_mul(d.info.logical_block_size as u64),
                    &mut pbuf,
                );
                if i > 0 {
                    let _ = write!(line, " |");
                }
                if !p.name_str().is_empty() {
                    let _ = write!(
                        line,
                        " p{} {} '{}' {}",
                        i + 1,
                        p.kind.as_str(),
                        p.name_str(),
                        psz
                    );
                } else {
                    let _ = write!(line, " p{} {} {}", i + 1, p.kind.as_str(), psz);
                }
            }
        }
        line.push('\n');
        emit(&line);
    }
    for err in &sub.diag_errors {
        let mut s = err.text.clone();
        s.push('\n');
        emit(&s);
    }
}

/// Parst `<disk>` oder `<disk>p<num>` (z. B. `nvme0n1p2`, `sata0p3`, `usb0p1`).
pub fn resolve_target(sub: &BlockSubsystem, spec: &str) -> Option<(usize, Option<usize>)> {
    if let Some(idx) = sub.disks.iter().position(|d| d.name_str() == spec) {
        return Some((idx, None));
    }
    if let Some(p_pos) = spec.rfind('p') {
        let base = &spec[..p_pos];
        let num_str = &spec[p_pos + 1..];
        if let Ok(pnum) = num_str.parse::<usize>() {
            if pnum >= 1 {
                if let Some(didx) = sub.disks.iter().position(|d| d.name_str() == base) {
                    if pnum <= sub.disks[didx].layout.count {
                        return Some((didx, Some(pnum - 1)));
                    }
                }
            }
        }
    }
    None
}

/// Führt `lsblk` (Baumansicht aller Laufwerke & Partitionen) aus.
#[inline(never)]
pub fn format_lsblk(sub: &BlockSubsystem, out: &mut String) {
    if sub.disks.is_empty() {
        let _ = writeln!(out, "[BLK] no block devices detected");
        return;
    }
    let _ = writeln!(
        out,
        "NAME     TRAN       SECT    SIZE MODE     MODEL / PARTITIONS"
    );
    for d in &sub.disks {
        let mut sbuf = [0u8; 16];
        let sz = fmt_size_human(d.info.capacity_bytes(), &mut sbuf);
        let _ = writeln!(
            out,
            "{:<8} {:<10} {:>4} {:>7} {:<8} {}",
            d.name_str(),
            d.info.transport.as_str(),
            d.info.logical_block_size,
            sz,
            d.write_mode.as_str(),
            d.info.model_str()
        );
        let part_count = d.layout.as_slice().len();
        for (i, p) in d.layout.as_slice().iter().enumerate() {
            let mut pbuf = [0u8; 16];
            let psz = fmt_size_human(
                p.block_count()
                    .saturating_mul(d.info.logical_block_size as u64),
                &mut pbuf,
            );
            let pmode = if WriteProtectPolicy::is_protected_partition_kind(p.kind) {
                "RO-PROT"
            } else if matches!(
                d.write_mode,
                WriteGuardMode::TestRangeUnlocked { start_lba, end_lba_inclusive }
                if p.first_lba >= start_lba && p.last_lba <= end_lba_inclusive
            ) {
                "RW-TEST"
            } else {
                "RO"
            };
            let branch = if i + 1 == part_count {
                " └─"
            } else {
                " ├─"
            };
            let _ = writeln!(
                out,
                "{}p{:<4} {:<10} {:>4} {:>7} {:<8} LBA {}..{} '{}'",
                branch,
                i + 1,
                p.kind.as_str(),
                d.info.logical_block_size,
                psz,
                pmode,
                p.first_lba,
                p.last_lba,
                p.name_str()
            );
        }
    }
}

/// Führt `gpt <dev>` aus.
#[inline(never)]
pub fn format_gpt(sub: &BlockSubsystem, dev_name: &str, out: &mut String) {
    let Some((idx, _)) = resolve_target(sub, dev_name) else {
        let _ = writeln!(out, "[BLK] unknown device '{}'", dev_name);
        return;
    };
    let d = &sub.disks[idx];
    let l = &d.layout;
    let mut gbuf = [0u8; 36];
    let _ = writeln!(
        out,
        "[GPT] {} scheme={} pmbr={} backup={} hdr_crc={} ent_crc={} usable={}..{}",
        d.name_str(),
        l.scheme.as_str(),
        l.has_protective_mbr,
        l.used_backup_header,
        l.header_crc_ok,
        l.entries_crc_ok,
        l.first_usable_lba,
        l.last_usable_lba
    );
    let _ = writeln!(
        out,
        "      disk_guid={}",
        format_guid(&l.disk_guid, &mut gbuf)
    );
    for (i, p) in l.as_slice().iter().enumerate() {
        let mut tbuf = [0u8; 36];
        let _ = writeln!(
            out,
            "  p{}: {} {}..{} ({} blk) '{}' {}",
            i + 1,
            p.kind.as_str(),
            p.first_lba,
            p.last_lba,
            p.block_count(),
            p.name_str(),
            format_guid(&p.type_guid, &mut tbuf)
        );
    }
}

/// Liest `1..=4` Sektoren per DMA und formatiert die ersten `64 B` als Hex+ASCII + CRC32.
#[inline(never)]
pub fn cmd_read_hex(
    sub: &mut BlockSubsystem,
    usb: &mut UsbSubsystem,
    spec: &str,
    rel_lba: u64,
    count: u64,
    plat: &mut dyn HalPlatform,
    out: &mut String,
) {
    let Some((didx, pidx)) = resolve_target(sub, spec) else {
        let _ = writeln!(out, "[BLK] unknown target '{}'", spec);
        return;
    };
    let disk = &mut sub.disks[didx];
    let bs = disk.info.logical_block_size as usize;
    let abs_lba = if let Some(pi) = pidx {
        disk.layout.partitions[pi].first_lba.saturating_add(rel_lba)
    } else {
        rel_lba
    };
    let cnt = count.clamp(1, 4) as usize;
    let mut buf = vec![0u8; cnt * bs];
    let res = with_disk_io(disk, usb, |dev| dev.read_blocks(abs_lba, &mut buf, plat));
    if let Err(e) = res {
        let _ = writeln!(
            out,
            "[BLK-ERR] read {} lba={} err={}",
            spec,
            abs_lba,
            e.as_str()
        );
        return;
    }
    let crc = crc32_ieee(&buf);
    let _ = writeln!(
        out,
        "[BLK] READ {} lba={} ({} blk, {} B) crc32=0x{:08X}",
        spec,
        abs_lba,
        cnt,
        buf.len(),
        crc
    );
    let preview = buf.len().min(64);
    for row in (0..preview).step_by(16) {
        let _ = write!(out, "  {:04X}:", row);
        for &b in &buf[row..row + 16] {
            let _ = write!(out, " {:02X}", b);
        }
        let _ = write!(out, "  ");
        for &b in &buf[row..row + 16] {
            let ch = if matches!(b, 0x20..=0x7E) {
                b as char
            } else {
                '.'
            };
            out.push(ch);
        }
        out.push('\n');
    }
}

/// Schaltet ausschließlich eine `FerrumTest`-Partition für `blk test-write` frei.
#[inline(never)]
pub fn cmd_unlock_test(sub: &mut BlockSubsystem, spec: &str, out: &mut String) {
    let Some((didx, Some(pidx))) = resolve_target(sub, spec) else {
        let _ = writeln!(
            out,
            "[BLK] REFUSED: specify a dedicated FERRUM-TEST partition (e.g. usb0p2)"
        );
        return;
    };
    let disk = &mut sub.disks[didx];
    let part = disk.layout.partitions[pidx];
    if part.kind != GptPartitionKind::FerrumTest && part.name_str() != "FERRUM-TEST" {
        let _ = writeln!(
            out,
            "[BLK] REFUSED: '{}' is {} (only FerrumTest / 'FERRUM-TEST' allowed)",
            spec,
            part.kind.as_str()
        );
        return;
    }
    disk.write_mode = WriteGuardMode::TestRangeUnlocked {
        start_lba: part.first_lba,
        end_lba_inclusive: part.last_lba,
    };
    let _ = writeln!(
        out,
        "[BLK] UNLOCKED {} (LBA {}..{}) for safe test-write",
        spec, part.first_lba, part.last_lba
    );
}

/// Führt den zerstörungsfreien Write->Flush->Readback-CRC32->Restore-Zyklus durch.
#[inline(never)]
pub fn cmd_test_write(
    sub: &mut BlockSubsystem,
    usb: &mut UsbSubsystem,
    spec: &str,
    rel_lba: u64,
    plat: &mut dyn HalPlatform,
    out: &mut String,
) {
    let Some((didx, pidx)) = resolve_target(sub, spec) else {
        let _ = writeln!(out, "[BLK] unknown target '{}'", spec);
        return;
    };
    let disk = &mut sub.disks[didx];
    let abs_lba = if let Some(pi) = pidx {
        disk.layout.partitions[pi].first_lba.saturating_add(rel_lba)
    } else {
        rel_lba
    };

    if let Err(e) = WriteProtectPolicy::check_write_allowed(
        &disk.info,
        &disk.layout,
        disk.write_mode,
        abs_lba,
        1,
    ) {
        let _ = writeln!(
            out,
            "[BLK] REFUSED: target '{}' lba={} is write-protected ({})",
            spec,
            abs_lba,
            e.as_str()
        );
        return;
    }

    let bs = disk.info.logical_block_size as usize;
    let mut orig = vec![0u8; bs];
    let mut pat = vec![0u8; bs];
    let mut back = vec![0u8; bs];
    for (i, b) in pat.iter_mut().enumerate() {
        *b = ((i.wrapping_mul(37)) ^ 0xA5) as u8;
    }
    let pat_crc = crc32_ieee(&pat);

    let r1 = with_disk_io(disk, usb, |dev| dev.read_blocks(abs_lba, &mut orig, plat));
    if let Err(e) = r1 {
        let _ = writeln!(out, "[BLK-ERR] test-write read-save failed: {}", e.as_str());
        return;
    }
    let orig_crc = crc32_ieee(&orig);

    let w1 = with_disk_io(disk, usb, |dev| {
        dev.write_blocks(abs_lba, &pat, plat)?;
        dev.flush(plat)?;
        dev.read_blocks(abs_lba, &mut back, plat)
    });
    with_disk_io(disk, usb, |dev| {
        let _ = dev.write_blocks(abs_lba, &orig, plat);
        let _ = dev.flush(plat);
    });

    match w1 {
        Ok(()) => {
            let back_crc = crc32_ieee(&back);
            if back_crc == pat_crc {
                let _ = writeln!(
                    out,
                    "[BLK] TEST-WRITE PASS {} lba={} (pat_crc=0x{:08X} orig_restored=0x{:08X})",
                    spec, abs_lba, back_crc, orig_crc
                );
            } else {
                let _ = writeln!(
                    out,
                    "[BLK-ERR] TEST-WRITE CRC MISMATCH {} want=0x{:08X} got=0x{:08X}",
                    spec, pat_crc, back_crc
                );
            }
        }
        Err(e) => {
            let _ = writeln!(out, "[BLK-ERR] test-write failed: {}", e.as_str());
        }
    }
}
