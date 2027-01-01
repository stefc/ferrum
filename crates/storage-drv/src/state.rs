//! Zustandsautomat `StorageServerState` für AHCI, NVMe, USB-BOT, GPT-Diagnose und WPROT-Testpfade.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write;

use ferrum_common::drv_ipc::{
    StorageCtrlSpecWire, StoragePartWire, UsbBotDevWire, MAX_STORAGE_PART_ENTRIES,
    MAX_USB_BOT_DEVICES, OP_USB_BOT_LIST, PART_FLAG_IS_ESP, PART_FLAG_IS_FERRUM_TEST,
    PART_FLAG_IS_PROTECTED, PART_FLAG_REMOVABLE, PART_FLAG_RW_ALLOWED, STORAGE_CTRL_KIND_AHCI,
    STORAGE_CTRL_KIND_NOTE_PCIE_AHCI, STORAGE_CTRL_KIND_NVME,
};
use ferrum_common::kimg::crc32_ieee;
use ferrum_common::uabi::{copy_fixed_str, CAP_DRV_PEER_EP};
use ferrum_common::HalPlatform;
use ferrum_hal_storage::gpt::{format_guid, read_partitions_into};
use ferrum_hal_storage::nvme::NvmeNamespaceDrive;
use ferrum_hal_storage::scsi::{
    cdb_inquiry, cdb_read_capacity10, cdb_read_capacity16, cdb_test_unit_ready, parse_inquiry,
    parse_read_capacity10, parse_read_capacity16,
};
use ferrum_hal_storage::{
    BlockDevice, BlockDeviceInfo, GptPartitionKind, PartitionScheme, StorageTransport,
    WriteGuardMode, WriteProtectPolicy,
};
use ferrum_storage_drv::wprot::{
    authorize_write, is_immutable_protected_guid, PartitionAccessToken, PartitionPolicyEntry,
};
use ferrum_user_rt::hal_plat::UserHalPlatform;
use ferrum_user_rt::pci_proxy::UserPciBus;
use ferrum_user_rt::syscall::sys_call_words;

use crate::disk::{
    alloc_gpt_layout_boxed, fmt_size_human, with_disk_io, DiskBackend, DiskId, RegisteredDisk,
};
use ferrum_storage_drv::usb_bot::{usb_bot_ipc_scsi, UsbBotHandle, UsbBotIpcBorrow};

pub struct StorageServerState {
    pub disks: Vec<RegisteredDisk>,
    next_slot: u16,
    next_gen: u16,
    atapi_skipped: u8,
    notes: Vec<String>,
    diag_errors: Vec<String>,
}

impl StorageServerState {
    pub fn new() -> Self {
        Self {
            disks: Vec::new(),
            next_slot: 0,
            next_gen: 1,
            atapi_skipped: 0,
            notes: Vec::new(),
            diag_errors: Vec::new(),
        }
    }

    fn alloc_disk_id(&mut self) -> DiskId {
        let slot = self.next_slot;
        self.next_slot = self.next_slot.wrapping_add(1);
        let gen = self.next_gen;
        self.next_gen = self.next_gen.wrapping_add(1).max(1);
        DiskId {
            slot,
            generation: gen,
        }
    }

    pub fn resolve_target(&self, spec: &str) -> Option<(usize, Option<usize>)> {
        if let Some(idx) = self.disks.iter().position(|d| d.name_str() == spec) {
            return Some((idx, None));
        }
        if let Some((base, pidx)) = ferrum_storage_drv::parse_part_spec(spec) {
            if let Some(didx) = self.disks.iter().position(|d| d.name_str() == base) {
                if pidx < self.disks[didx].layout.count {
                    return Some((didx, Some(pidx)));
                }
            }
        }
        None
    }

    pub fn init_usb_bot_disks(
        &mut self,
        usb_shm_ptr: *mut u8,
        plat: &mut UserHalPlatform,
        scratch: &mut [u8],
    ) -> usize {
        if usb_shm_ptr.is_null() {
            return 0;
        }
        // `words[0] = 1` → `usb-drv.elf` schreibt in das geteilte `usb_storage_mem`!
        let rep = sys_call_words(CAP_DRV_PEER_EP, OP_USB_BOT_LIST, [1, 0, 0, 0, 0]);
        if rep.status != 0 {
            return 0;
        }
        let count = (rep.words[0] as usize).min(MAX_USB_BOT_DEVICES);
        let mut bot_devs = Vec::with_capacity(count);
        for i in 0..count {
            let mut raw = [0u8; UsbBotDevWire::SIZE];
            unsafe {
                core::ptr::copy_nonoverlapping(
                    usb_shm_ptr.add(i * UsbBotDevWire::SIZE),
                    raw.as_mut_ptr(),
                    UsbBotDevWire::SIZE,
                );
            }
            if let Some(d) = UsbBotDevWire::from_le_bytes(&raw) {
                bot_devs.push(d);
            }
        }

        let mut usb_idx = 0usize;
        let mut bound = 0usize;
        for d in bot_devs {
            for lun in 0..=d.max_lun.min(15) {
                let mut handle = Box::new(UsbBotHandle {
                    bot_idx: d.bot_idx,
                    lun,
                    info: BlockDeviceInfo {
                        transport: StorageTransport::UsbBot,
                        logical_block_size: 512,
                        physical_block_size: 512,
                        total_blocks: 0,
                        max_transfer_blocks: 128,
                        removable: true,
                        hw_read_only: false,
                        model: [0; 40],
                        model_len: 0,
                        serial: [0; 20],
                        serial_len: 0,
                    },
                    first_err: None,
                });

                let inq_cdb = cdb_inquiry(36);
                let mut ibuf = [0u8; 36];
                if unsafe { usb_bot_ipc_scsi(usb_shm_ptr, &mut handle, &inq_cdb, &mut ibuf, true) }
                    .is_ok()
                {
                    if lun > 0 && ((ibuf[0] >> 5) & 0x07) == 0b011 {
                        continue;
                    }
                    if let Some(inq) = parse_inquiry(&ibuf) {
                        let mut combined = [0u8; 25];
                        combined[0..8].copy_from_slice(&inq.vendor);
                        combined[8] = b' ';
                        combined[9..25].copy_from_slice(&inq.product);
                        handle.info.model_len =
                            BlockDeviceInfo::copy_trimmed_ascii(&combined, &mut handle.info.model);
                        handle.info.removable = true;
                    }
                }

                let tur_cdb = cdb_test_unit_ready();
                // [PERF-08] TUR-Fastpath: erster Versuch ohne Vorab-Sleep; Backoff nur bei realem NOT READY.
                const TUR_BACKOFF_US: [u64; 5] = [5_000, 10_000, 25_000, 25_000, 25_000];
                let mut ready =
                    unsafe { usb_bot_ipc_scsi(usb_shm_ptr, &mut handle, &tur_cdb, &mut [], true) }
                        .is_ok();
                if !ready {
                    for &delay_us in &TUR_BACKOFF_US {
                        plat.stall_us(delay_us);
                        if unsafe {
                            usb_bot_ipc_scsi(usb_shm_ptr, &mut handle, &tur_cdb, &mut [], true)
                        }
                        .is_ok()
                        {
                            ready = true;
                            break;
                        }
                    }
                }

                let mut cap_ok = false;
                if ready {
                    let c10 = cdb_read_capacity10();
                    let mut cb = [0u8; 8];
                    if unsafe { usb_bot_ipc_scsi(usb_shm_ptr, &mut handle, &c10, &mut cb, true) }
                        .is_ok()
                    {
                        if let Some((tot_opt, bs)) = parse_read_capacity10(&cb) {
                            if let Some(total) = tot_opt {
                                handle.info.total_blocks = total;
                                handle.info.logical_block_size = bs;
                                handle.info.physical_block_size = bs;
                                handle.info.max_transfer_blocks = (64 * 1024 / bs.max(512)).max(1);
                                cap_ok = true;
                            } else {
                                let c16 = cdb_read_capacity16(32);
                                let mut cb16 = [0u8; 32];
                                if unsafe {
                                    usb_bot_ipc_scsi(
                                        usb_shm_ptr,
                                        &mut handle,
                                        &c16,
                                        &mut cb16,
                                        true,
                                    )
                                }
                                .is_ok()
                                {
                                    if let Some((total, bs16)) = parse_read_capacity16(&cb16) {
                                        handle.info.total_blocks = total;
                                        handle.info.logical_block_size = bs16;
                                        handle.info.physical_block_size = bs16;
                                        handle.info.max_transfer_blocks =
                                            (64 * 1024 / bs16.max(512)).max(1);
                                        cap_ok = true;
                                    }
                                }
                            }
                        }
                    }
                }

                if !cap_ok {
                    if lun == 0 {
                        let mut msg = String::new();
                        let _ = write!(
                            msg,
                            "[BLK-ERR] USB-BOT HC{} A{} {:04X}:{:04X} ready={} cap_failed",
                            d.hc_idx, d.dev_addr, d.vendor_id, d.product_id, ready
                        );
                        self.diag_errors.push(msg);
                    }
                    continue;
                }

                let info = handle.info;
                let mut layout = alloc_gpt_layout_boxed();
                {
                    let mut borrow = UsbBotIpcBorrow {
                        handle: &mut handle,
                        usb_shm_ptr,
                    };
                    if read_partitions_into(&mut borrow, plat, scratch, &mut layout).is_err() {
                        layout.scheme = PartitionScheme::None;
                        layout.count = 0;
                    }
                }
                let mut nbuf = String::new();
                let _ = write!(nbuf, "usb{}", usb_idx);
                usb_idx += 1;
                let (name, name_len) = RegisteredDisk::set_name(&nbuf);
                let id = self.alloc_disk_id();
                self.disks.push(RegisteredDisk {
                    id,
                    name,
                    name_len,
                    info,
                    layout,
                    write_mode: WriteProtectPolicy::initial_mode(&info),
                    part_tokens: [PartitionAccessToken::ReadOnly;
                        ferrum_hal_storage::gpt::MAX_GPT_PARTITIONS],
                    hw_loc: 0,
                    backend: DiskBackend::UsbBot(handle),
                });
                bound += 1;
            }
        }
        bound
    }

    pub fn init_controllers(
        &mut self,
        specs: &[StorageCtrlSpecWire],
        usb_shm_ptr: *mut u8,
        plat: &mut UserHalPlatform,
    ) {
        self.disks.clear();
        self.notes.clear();
        self.diag_errors.clear();
        self.atapi_skipped = 0;

        let mut scratch = vec![0u8; 4096];
        let mut sata_idx = 0usize;
        let mut nvme_idx = 0usize;
        let mut noop = || {};

        for sp in specs {
            let bus = (sp.bdf >> 8) as u8;
            let dev = ((sp.bdf >> 3) & 0x1F) as u8;
            let func = (sp.bdf & 0x07) as u8;

            if sp.kind == STORAGE_CTRL_KIND_NOTE_PCIE_AHCI {
                let mut note = String::new();
                let _ = write!(
                    note,
                    "[BLK] note: PCIe-AHCI {:04X}:{:04X} at {:02X}:{:02X}.{} detected (kernel.a1502 built with storage-nvme only)",
                    sp.vendor_id, sp.device_id, bus, dev, func
                );
                self.notes.push(note);
                continue;
            }

            // MSE + BME (auch nach einem `drvkill storage`-Respawn!) sicher aktivieren.
            let mut pci_bus = UserPciBus::new(sp.pci_cap_slot as u32, sp.bdf);
            let _ = pci_bus.write_command_safe(0x0006, 0);
            let bar_off = sp.bar_phys & 0xFFF;
            let Some(bar_virt_base) = plat.map_and_register_mmio_bar(
                sp.mmio_cap_slot as u32,
                sp.bar_phys & !0xFFF,
                sp.bar_len.saturating_add(bar_off),
            ) else {
                let mut msg = String::new();
                let _ = write!(
                    msg,
                    "[BLK-ERR] MMIO-Map failed {:02X}:{:02X}.{} BAR=0x{:X}",
                    bus, dev, func, sp.bar_phys
                );
                self.diag_errors.push(msg);
                continue;
            };
            let bar_virt = (bar_virt_base as u64) + bar_off;

            if sp.kind == STORAGE_CTRL_KIND_AHCI {
                match unsafe {
                    ferrum_hal_storage::ahci::probe_and_init_ports(bar_virt, plat, &mut noop)
                } {
                    Ok(mut res) => {
                        self.atapi_skipped = self.atapi_skipped.saturating_add(res.atapi_skipped);
                        for slot in res.disks.iter_mut().take(res.disk_count) {
                            if let Some(mut disk) = slot.take() {
                                let info = *disk.info();
                                let mut layout = alloc_gpt_layout_boxed();
                                if read_partitions_into(&mut disk, plat, &mut scratch, &mut layout)
                                    .is_err()
                                {
                                    layout.scheme = PartitionScheme::None;
                                    layout.count = 0;
                                }
                                let mut nbuf = String::new();
                                let _ = write!(nbuf, "sata{}", sata_idx);
                                sata_idx += 1;
                                let (name, name_len) = RegisteredDisk::set_name(&nbuf);
                                let id = self.alloc_disk_id();
                                self.disks.push(RegisteredDisk {
                                    id,
                                    name,
                                    name_len,
                                    info,
                                    layout,
                                    write_mode: WriteProtectPolicy::initial_mode(&info),
                                    part_tokens: [PartitionAccessToken::ReadOnly;
                                        ferrum_hal_storage::gpt::MAX_GPT_PARTITIONS],
                                    hw_loc: 1u64
                                        | ((sp.bdf as u64) << 8)
                                        | ((disk.port_index() as u64) << 24),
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
                            bus,
                            dev,
                            func,
                            sp.vendor_id,
                            sp.device_id,
                            sp.bar_phys,
                            e.as_str()
                        );
                        self.diag_errors.push(msg);
                    }
                }
            } else if sp.kind == STORAGE_CTRL_KIND_NVME {
                match unsafe { NvmeNamespaceDrive::init(bar_virt, plat, &mut noop) } {
                    Ok(mut drv) => {
                        let info = *drv.info();
                        let mut layout = alloc_gpt_layout_boxed();
                        if read_partitions_into(&mut drv, plat, &mut scratch, &mut layout).is_err()
                        {
                            layout.scheme = PartitionScheme::None;
                            layout.count = 0;
                        }
                        let mut nbuf = String::new();
                        let _ = write!(nbuf, "nvme{}n1", nvme_idx);
                        nvme_idx += 1;
                        let (name, name_len) = RegisteredDisk::set_name(&nbuf);
                        let id = self.alloc_disk_id();
                        self.disks.push(RegisteredDisk {
                            id,
                            name,
                            name_len,
                            info,
                            layout,
                            write_mode: WriteProtectPolicy::initial_mode(&info),
                            part_tokens: [PartitionAccessToken::ReadOnly;
                                ferrum_hal_storage::gpt::MAX_GPT_PARTITIONS],
                            hw_loc: 2u64 | ((sp.bdf as u64) << 8) | (1u64 << 24),
                            backend: DiskBackend::Nvme(Box::new(drv)),
                        });
                    }
                    Err(e) => {
                        let mut msg = String::new();
                        let _ = write!(
                            msg,
                            "[BLK-ERR] NVMe {:02X}:{:02X}.{} {:04X}:{:04X} BAR0=0x{:X} err={}",
                            bus,
                            dev,
                            func,
                            sp.vendor_id,
                            sp.device_id,
                            sp.bar_phys,
                            e.as_str()
                        );
                        self.diag_errors.push(msg);
                    }
                }
            }
        }

        // Danach USB-BOT-Geräte über Ring-3-IPC an `usb-drv.elf` einbinden!
        let _ = self.init_usb_bot_disks(usb_shm_ptr, plat, &mut scratch);
    }

    pub fn format_boot_summary(&self) -> String {
        let mut out = String::new();
        for note in &self.notes {
            out.push_str(note);
            out.push('\n');
        }
        if self.disks.is_empty() && self.diag_errors.is_empty() {
            out.push_str("[BLK] 0 block device(s) detected\n");
            return out;
        }
        for d in &self.disks {
            let mut sbuf = [0u8; 16];
            let sz = fmt_size_human(d.info.capacity_bytes(), &mut sbuf);
            let _ = write!(
                out,
                "[BLK] {} {} {} ({}B, {}, {}):",
                d.name_str(),
                d.info.transport.as_str(),
                sz,
                d.info.logical_block_size,
                d.write_mode.as_str(),
                d.layout.scheme.as_str()
            );
            if d.layout.count == 0 {
                let _ = write!(out, " (no partitions)");
            } else {
                for (i, p) in d.layout.as_slice().iter().enumerate() {
                    let mut pbuf = [0u8; 16];
                    let psz = fmt_size_human(
                        p.block_count()
                            .saturating_mul(d.info.logical_block_size as u64),
                        &mut pbuf,
                    );
                    if i > 0 {
                        let _ = write!(out, " |");
                    }
                    if !p.name_str().is_empty() {
                        let _ = write!(
                            out,
                            " p{} {} '{}' {}",
                            i + 1,
                            p.kind.as_str(),
                            p.name_str(),
                            psz
                        );
                    } else {
                        let _ = write!(out, " p{} {} {}", i + 1, p.kind.as_str(), psz);
                    }
                }
            }
            out.push('\n');
        }
        for err in &self.diag_errors {
            out.push_str(err);
            out.push('\n');
        }
        out
    }

    pub fn format_lsblk(&self) -> String {
        let mut out = String::new();
        if self.disks.is_empty() {
            let _ = writeln!(out, "[BLK] no block devices detected");
            return out;
        }
        let _ = writeln!(
            out,
            "NAME     TRAN       SECT    SIZE MODE     MODEL / PARTITIONS"
        );
        for d in &self.disks {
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
        out
    }

    pub fn format_gpt(&self, dev_name: &str) -> String {
        let mut out = String::new();
        let Some((idx, _)) = self.resolve_target(dev_name) else {
            let _ = writeln!(out, "[BLK] unknown device '{}'", dev_name);
            return out;
        };
        let d = &self.disks[idx];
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
        let align = ferrum_hal_storage::gpt_write::align_1mib_sectors(d.info.logical_block_size);
        let mut gaps = [ferrum_hal_storage::gpt_write::FreeExtent::default(); 16];
        let gcnt = ferrum_hal_storage::gpt_write::compute_free_extents(l, align, &mut gaps);
        if gcnt > 0 {
            let _ = writeln!(out, "  Free extents (>= 1 MiB):");
            for g in &gaps[..gcnt] {
                let mib = (g.sector_count() * d.info.logical_block_size as u64) / (1024 * 1024);
                let _ = writeln!(
                    out,
                    "    free: {}..{} ({} blk, ~{} MiB)",
                    g.start_lba,
                    g.end_lba,
                    g.sector_count(),
                    mib
                );
            }
        }
        out
    }

    pub fn cmd_gpt_verify(
        &mut self,
        spec: &str,
        usb_shm_ptr: *mut u8,
        plat: &mut UserHalPlatform,
    ) -> (String, i64) {
        let mut out = String::new();
        let Some((didx, None)) = self.resolve_target(spec) else {
            let _ = writeln!(out, "[GPT] verify requires whole disk (got '{}')", spec);
            return (out, -2);
        };
        let disk = &mut self.disks[didx];
        let bs = disk.info.logical_block_size as usize;
        let mut entry_buf = vec![0u8; ferrum_hal_storage::gpt_write::GPT_MAX_ENTRY_ARRAY_BYTES];
        let mut sec_buf = vec![0u8; bs.max(512)];
        let res = with_disk_io(disk, usb_shm_ptr, |dev| {
            ferrum_hal_storage::gpt_write::verify_gpt_disk(dev, plat, &mut entry_buf, &mut sec_buf)
        });
        match res {
            Ok(rep) => {
                let status = if rep.is_clean() { "OK" } else { "ERRORS" };
                let _ = writeln!(
                    out,
                    "[GPT-VERIFY] {} status={} pmbr={} pri_hdr={} bak_hdr={} pri_ent={} bak_ent={} sync={} parts={} overlaps={} oor={} unaligned={}",
                    spec,
                    status,
                    u8::from(rep.has_protective_mbr),
                    u8::from(rep.primary_header_ok),
                    u8::from(rep.backup_header_ok),
                    u8::from(rep.primary_entries_ok),
                    u8::from(rep.backup_entries_ok),
                    u8::from(rep.headers_consistent),
                    rep.total_partitions,
                    rep.overlap_count,
                    rep.out_of_range_count,
                    rep.unaligned_count,
                );
                (out, if rep.is_clean() { 0 } else { -1 })
            }
            Err(e) => {
                let _ = writeln!(out, "[GPT-VERIFY] {} failed: {}", spec, e.as_str());
                (out, -1)
            }
        }
    }

    pub fn cmd_gpt_edit(
        &mut self,
        req_line: &str,
        mounted_on_disk: bool,
        usb_shm_ptr: *mut u8,
        plat: &mut UserHalPlatform,
    ) -> (String, i64) {
        use ferrum_hal_storage::gpt::GUID_MICROSOFT_BASIC_DATA;
        use ferrum_hal_storage::gpt_write::{
            apply_gpt_edit_on_disk, guid_kind_label, parse_lba_or_size, parse_type_code_or_guid,
            GptEditOp, GptWriteError, GPT_MAX_ENTRY_ARRAY_BYTES,
        };

        let mut out = String::new();
        let toks: Vec<&str> = req_line.split_whitespace().collect();
        if toks.is_empty() {
            let _ = writeln!(out, "[GPT] missing disk argument");
            return (out, -2);
        }
        let disk_name = toks[0];
        let Some((didx, None)) = self.resolve_target(disk_name) else {
            let _ = writeln!(out, "[GPT] edit requires whole disk (got '{}')", disk_name);
            return (out, -2);
        };

        let mut dry_run = false;
        let mut confirm_disk: Option<&str> = None;
        let mut create_spec: Option<&str> = None;
        let mut delete_slot: Option<u32> = None;
        let mut rename_spec: Option<(Option<u32>, &str)> = None;
        let mut type_spec: Option<(Option<u32>, [u8; 16])> = None;

        let mut i = 1usize;
        while i < toks.len() {
            match toks[i] {
                "--dry-run" => {
                    dry_run = true;
                    i += 1;
                }
                t if t.starts_with("--yes-confirm-disk=") => {
                    confirm_disk = t.strip_prefix("--yes-confirm-disk=");
                    i += 1;
                }
                "-n" => {
                    let Some(val) = toks.get(i + 1) else {
                        let _ = writeln!(out, "[GPT] -n requires <nr>:<start>:<end>");
                        return (out, -2);
                    };
                    create_spec = Some(val);
                    i += 2;
                }
                "-d" => {
                    let Some(val) = toks.get(i + 1).and_then(|s| s.parse::<u32>().ok()) else {
                        let _ = writeln!(out, "[GPT] -d requires numeric partition number");
                        return (out, -2);
                    };
                    delete_slot = Some(val);
                    i += 2;
                }
                "-c" => {
                    let Some(val) = toks.get(i + 1) else {
                        let _ = writeln!(out, "[GPT] -c requires <nr>:<name> or <name>");
                        return (out, -2);
                    };
                    if let Some((a, b)) = val.split_once(':') {
                        let Ok(nr) = a.parse::<u32>() else {
                            let _ = writeln!(out, "[GPT] invalid slot in -c {}", val);
                            return (out, -2);
                        };
                        rename_spec = Some((Some(nr), b));
                    } else {
                        rename_spec = Some((None, val));
                    }
                    i += 2;
                }
                "-t" => {
                    let Some(val) = toks.get(i + 1) else {
                        let _ = writeln!(out, "[GPT] -t requires <nr>:<code|guid> or <code|guid>");
                        return (out, -2);
                    };
                    let (slot_opt, code_str) = if let Some((a, b)) = val.split_once(':') {
                        let Ok(nr) = a.parse::<u32>() else {
                            let _ = writeln!(out, "[GPT] invalid slot in -t {}", val);
                            return (out, -2);
                        };
                        (Some(nr), b)
                    } else {
                        (None, *val)
                    };
                    let Some(guid) = parse_type_code_or_guid(code_str) else {
                        let _ = writeln!(out, "[GPT] unknown type code/GUID '{}'", code_str);
                        return (out, -2);
                    };
                    type_spec = Some((slot_opt, guid));
                    i += 2;
                }
                other => {
                    let _ = writeln!(out, "[GPT] unsupported option '{}'", other);
                    return (out, -2);
                }
            }
        }

        // Stufe 3: Aktives Boot-Medium / gemountete Partitionen sperren (außer bei --dry-run)
        if !dry_run && mounted_on_disk {
            let _ = writeln!(
                out,
                "[GPT-BUSY] {} has mounted partition(s) (boot/active media locked; unmount first or use --dry-run)",
                disk_name
            );
            return (out, -16);
        }
        if !dry_run && confirm_disk != Some(disk_name) {
            let _ = writeln!(
                out,
                "[GPT] confirmation required: pass --yes-confirm-disk={} (or --dry-run)",
                disk_name
            );
            return (out, -2);
        }

        let ss = self.disks[didx].info.logical_block_size;
        let op = if let Some(spec) = create_spec {
            let mut parts = spec.split(':');
            let (Some(nr_s), Some(st_s), Some(en_s)) = (parts.next(), parts.next(), parts.next())
            else {
                let _ = writeln!(out, "[GPT] -n expects <nr>:<start>:<end> (got '{}')", spec);
                return (out, -2);
            };
            let Ok(slot) = nr_s.parse::<u32>() else {
                let _ = writeln!(out, "[GPT] invalid slot '{}'", nr_s);
                return (out, -2);
            };
            let Some((st_rel, start_lba)) = parse_lba_or_size(st_s, ss) else {
                let _ = writeln!(out, "[GPT] invalid start '{}'", st_s);
                return (out, -2);
            };
            if st_rel {
                let _ = writeln!(out, "[GPT] start LBA must be 0 or absolute LBA");
                return (out, -2);
            }
            let Some((en_rel, en_val)) = parse_lba_or_size(en_s, ss) else {
                let _ = writeln!(out, "[GPT] invalid end/size '{}'", en_s);
                return (out, -2);
            };
            let (end_lba, size_sectors) = if en_rel { (0, en_val) } else { (en_val, 0) };
            let type_guid = type_spec
                .map(|(_, g)| g)
                .unwrap_or(GUID_MICROSOFT_BASIC_DATA);
            let mut name_buf = [0u8; 36];
            let name_str = rename_spec.map(|(_, s)| s).unwrap_or("FerrumOS");
            let nlen = name_str.len().min(35);
            name_buf[..nlen].copy_from_slice(&name_str.as_bytes()[..nlen]);
            GptEditOp::Create {
                slot,
                start_lba,
                end_lba,
                size_sectors,
                type_guid,
                name: name_buf,
                name_len: nlen as u8,
            }
        } else if let Some(slot) = delete_slot {
            GptEditOp::Delete { slot }
        } else if let Some((Some(slot), name_str)) = rename_spec {
            let mut name_buf = [0u8; 36];
            let nlen = name_str.len().min(35);
            name_buf[..nlen].copy_from_slice(&name_str.as_bytes()[..nlen]);
            GptEditOp::Rename {
                slot,
                name: name_buf,
                name_len: nlen as u8,
            }
        } else if let Some((Some(slot), type_guid)) = type_spec {
            GptEditOp::SetType { slot, type_guid }
        } else {
            let _ = writeln!(out, "[GPT] no edit operation specified (-n/-d/-c/-t)");
            return (out, -2);
        };

        let disk = &mut self.disks[didx];
        let mut before = vec![0u8; GPT_MAX_ENTRY_ARRAY_BYTES];
        let mut after = vec![0u8; GPT_MAX_ENTRY_ARRAY_BYTES];
        let mut sec = vec![0u8; (ss as usize).max(512)];
        let entropy = plat.read_tsc() ^ 0x4750_5457_5249_5445;

        let res = with_disk_io(disk, usb_shm_ptr, |dev| {
            apply_gpt_edit_on_disk(
                dev,
                plat,
                &op,
                dry_run,
                entropy,
                &mut before,
                &mut after,
                &mut sec,
            )
        });

        match res {
            Ok(sum) => {
                if !dry_run {
                    // Live-Re-Probe und alle Partition-Tokens sicher auf ReadOnly zurücksetzen!
                    let mut new_layout = alloc_gpt_layout_boxed();
                    let reprobe = with_disk_io(disk, usb_shm_ptr, |dev| {
                        read_partitions_into(dev, plat, &mut sec, &mut new_layout)
                    });
                    if reprobe.is_ok() {
                        disk.layout = new_layout;
                        disk.part_tokens = [PartitionAccessToken::ReadOnly;
                            ferrum_hal_storage::gpt::MAX_GPT_PARTITIONS];
                    }
                }
                let mode = if sum.dry_run { "DRY-RUN" } else { "OK" };
                let _ = writeln!(
                    out,
                    "[GPT-EDIT] {} {} p{}: {} {}..{} ({} blk) crc=0x{:08X}",
                    mode,
                    disk_name,
                    sum.slot,
                    guid_kind_label(&sum.type_guid),
                    sum.first_lba,
                    sum.last_lba,
                    sum.last_lba.saturating_sub(sum.first_lba) + 1,
                    sum.primary_entries_crc
                );
                (out, 0)
            }
            Err(GptWriteError::WriteProtected) | Err(GptWriteError::ProtectedMutation) => {
                let _ = writeln!(
                    out,
                    "[GPT-WPROT] {} refused: write-protected partition (EFI-SYS immutable)",
                    disk_name
                );
                (out, ferrum_storage_drv::wprot::ERRNO_WRITE_PROTECTED)
            }
            Err(e) => {
                let _ = writeln!(out, "[GPT-ERR] {} failed: {}", disk_name, e.as_str());
                (out, -1)
            }
        }
    }

    pub fn cmd_read_hex(
        &mut self,
        spec: &str,
        rel_lba: u64,
        count: u64,
        usb_shm_ptr: *mut u8,
        plat: &mut UserHalPlatform,
    ) -> String {
        let mut out = String::new();
        let Some((didx, pidx)) = self.resolve_target(spec) else {
            let _ = writeln!(out, "[BLK] unknown target '{}'", spec);
            return out;
        };
        let disk = &mut self.disks[didx];
        let bs = disk.info.logical_block_size as usize;
        let abs_lba = if let Some(pi) = pidx {
            disk.layout.partitions[pi].first_lba.saturating_add(rel_lba)
        } else {
            rel_lba
        };
        let cnt = count.clamp(1, 4) as usize;
        let mut buf = vec![0u8; cnt * bs];
        let res = with_disk_io(disk, usb_shm_ptr, |dev| {
            dev.read_blocks(abs_lba, &mut buf, plat)
        });
        if let Err(e) = res {
            let _ = writeln!(
                out,
                "[BLK-ERR] read {} lba={} err={}",
                spec,
                abs_lba,
                e.as_str()
            );
            return out;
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
        out
    }

    pub fn cmd_unlock_test(&mut self, spec: &str) -> String {
        let mut out = String::new();
        let Some((didx, Some(pidx))) = self.resolve_target(spec) else {
            let _ = writeln!(
                out,
                "[BLK] REFUSED: specify a dedicated FERRUM-TEST partition (e.g. usb0p2)"
            );
            return out;
        };
        let disk = &mut self.disks[didx];
        let part = disk.layout.partitions[pidx];
        if is_immutable_protected_guid(&part.type_guid)
            || (part.kind != GptPartitionKind::FerrumTest && part.name_str() != "FERRUM-TEST")
        {
            let _ = writeln!(
                out,
                "[BLK] REFUSED: '{}' is {} (only FerrumTest / 'FERRUM-TEST' allowed)",
                spec,
                part.kind.as_str()
            );
            return out;
        }
        disk.write_mode = WriteGuardMode::TestRangeUnlocked {
            start_lba: part.first_lba,
            end_lba_inclusive: part.last_lba,
        };
        disk.part_tokens[pidx] = PartitionAccessToken::ReadWrite;
        let _ = writeln!(
            out,
            "[BLK] UNLOCKED {} (LBA {}..{}) for safe test-write",
            spec, part.first_lba, part.last_lba
        );
        out
    }

    pub fn cmd_test_write(
        &mut self,
        spec: &str,
        rel_lba: u64,
        usb_shm_ptr: *mut u8,
        plat: &mut UserHalPlatform,
    ) -> String {
        let mut out = String::new();
        let Some((didx, pidx)) = self.resolve_target(spec) else {
            let _ = writeln!(out, "[BLK] unknown target '{}'", spec);
            return out;
        };
        let disk = &mut self.disks[didx];
        let abs_lba = if let Some(pi) = pidx {
            disk.layout.partitions[pi].first_lba.saturating_add(rel_lba)
        } else {
            rel_lba
        };

        if let Some(pi) = pidx {
            let part = &disk.layout.partitions[pi];
            let entry = PartitionPolicyEntry {
                type_guid: part.type_guid,
                start_lba: part.first_lba,
                sector_count: part.block_count(),
                token: disk.part_tokens[pi],
            };
            if authorize_write(&entry, rel_lba, 1).is_err() {
                let _ = writeln!(
                    out,
                    "[BLK] REFUSED: target '{}' lba={} is write-protected (WPROT)",
                    spec, abs_lba
                );
                return out;
            }
        }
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
            return out;
        }

        let bs = disk.info.logical_block_size as usize;
        let mut orig = vec![0u8; bs];
        let mut pat = vec![0u8; bs];
        let mut back = vec![0u8; bs];
        for (i, b) in pat.iter_mut().enumerate() {
            *b = ((i.wrapping_mul(37)) ^ 0xA5) as u8;
        }
        let pat_crc = crc32_ieee(&pat);

        let r1 = with_disk_io(disk, usb_shm_ptr, |dev| {
            dev.read_blocks(abs_lba, &mut orig, plat)
        });
        if let Err(e) = r1 {
            let _ = writeln!(out, "[BLK-ERR] test-write read-save failed: {}", e.as_str());
            return out;
        }
        let orig_crc = crc32_ieee(&orig);

        let w1 = with_disk_io(disk, usb_shm_ptr, |dev| {
            dev.write_blocks(abs_lba, &pat, plat)?;
            dev.flush(plat)?;
            dev.read_blocks(abs_lba, &mut back, plat)
        });
        with_disk_io(disk, usb_shm_ptr, |dev| {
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
        out
    }

    pub fn format_device_names(&self) -> String {
        let mut out = String::new();
        for d in &self.disks {
            out.push_str(d.name_str());
            out.push('\n');
            for i in 0..d.layout.count {
                let _ = writeln!(out, "{}p{}", d.name_str(), i + 1);
            }
        }
        out
    }

    pub fn build_part_list(&self) -> Vec<StoragePartWire> {
        let mut out = Vec::new();
        for d in &self.disks {
            for (i, p) in d.layout.as_slice().iter().enumerate() {
                if out.len() >= MAX_STORAGE_PART_ENTRIES {
                    break;
                }
                let is_protected = WriteProtectPolicy::is_protected_partition_kind(p.kind)
                    || is_immutable_protected_guid(&p.type_guid);
                let is_ferrum_test =
                    p.kind == GptPartitionKind::FerrumTest || p.name_str() == "FERRUM-TEST";
                let is_ferrum_root = p.name_str().eq_ignore_ascii_case("FerrumOS");
                let rw_allowed =
                    !is_protected && (d.info.removable || is_ferrum_test || is_ferrum_root);
                let mut flags = 0u16;
                if d.info.removable {
                    flags |= PART_FLAG_REMOVABLE;
                }
                if rw_allowed {
                    flags |= PART_FLAG_RW_ALLOWED;
                }
                if p.kind == GptPartitionKind::EfiSystem {
                    flags |= PART_FLAG_IS_ESP;
                }
                if is_ferrum_test {
                    flags |= PART_FLAG_IS_FERRUM_TEST;
                }
                if is_protected {
                    flags |= PART_FLAG_IS_PROTECTED;
                }
                let dev_name = d.format_part_name(i);
                out.push(StoragePartWire {
                    disk_slot: d.id.slot,
                    disk_gen: d.id.generation,
                    part_idx: i as u16,
                    flags,
                    logical_block_size: d.info.logical_block_size,
                    _pad: 0,
                    first_lba: p.first_lba,
                    last_lba: p.last_lba,
                    dev_name: copy_fixed_str::<16>(&dev_name),
                    part_name: copy_fixed_str::<16>(p.name_str()),
                });
            }
        }
        out
    }
}
