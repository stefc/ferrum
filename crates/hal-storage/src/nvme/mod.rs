//! PCIe-NVMe-1.0..1.4-Treiber (`impl BlockDevice`) für `A1502`, vorbereitet für `A1708` & QEMU.
//!
//! Bewusst Single-Vector + `QDepth = 1` (erfüllt `NVME_QUIRK_SINGLE_VECTOR | NVME_QUIRK_QDEPTH_ONE`
//! für Apple `106B:2001`/`2003` automatisch) mit `64-B`-cacheline-isolierten `SQ`/`CQ`-Seiten.

pub mod prp;
pub mod queue;
pub mod regs;

use ferrum_common::HalPlatform;

use crate::block::{
    validate_io_range, BlockDevice, BlockDeviceInfo, FirstStorageError, StorageError,
    StorageTransport,
};
use crate::nvme::prp::build_prp_for_pages;
use crate::nvme::queue::{NvmeCqEntry, NvmeQueueState, NvmeSqEntry, NVME_QUEUE_DEPTH};
use crate::nvme::regs::{
    build_cc_shn_normal, decode_cap_dstrd, decode_cap_mpsmin, decode_cap_timeout_ms,
    decode_mdts_max_bytes, doorbell_cq_head_offset, doorbell_sq_tail_offset,
    is_csts_shutdown_complete, CC_EN, CC_IOCQES_16B, CC_IOSQES_64B, CSTS_CFS, CSTS_RDY,
    MAX_NVME_BOUNCE_BYTES, NVME_ACQ, NVME_AQA, NVME_ASQ, NVME_CAP, NVME_CC, NVME_CSTS,
};

/// Admin-Opcodes.
const ADMIN_CREATE_IO_SQ: u8 = 0x01;
const ADMIN_CREATE_IO_CQ: u8 = 0x05;
const ADMIN_IDENTIFY: u8 = 0x06;

/// NVM-I/O-Opcodes.
const NVM_CMD_FLUSH: u8 = 0x00;
const NVM_CMD_WRITE: u8 = 0x01;
const NVM_CMD_READ: u8 = 0x02;

const BOUNCE_PAGES: usize = MAX_NVME_BOUNCE_BYTES / 4096;

#[inline]
unsafe fn mmio_r32(addr: u64) -> u32 {
    unsafe { core::ptr::read_volatile(addr as usize as *const u32) }
}

#[inline]
unsafe fn mmio_w32(addr: u64, val: u32) {
    unsafe { core::ptr::write_volatile(addr as usize as *mut u32, val) }
}

#[inline]
unsafe fn mmio_r64(addr: u64) -> u64 {
    let lo = unsafe { mmio_r32(addr) } as u64;
    let hi = unsafe { mmio_r32(addr + 4) } as u64;
    lo | (hi << 32)
}

#[inline]
unsafe fn mmio_w64(addr: u64, val: u64) {
    unsafe {
        mmio_w32(addr, val as u32);
        mmio_w32(addr + 4, (val >> 32) as u32);
    }
}

#[inline]
fn cache_flush_range(addr: u64, len: usize) {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        core::arch::x86_64::_mm_mfence();
        let start = (addr as usize) & !63usize;
        let end = (addr as usize).saturating_add(len);
        let mut p = start;
        while p < end {
            core::arch::x86_64::_mm_clflush(p as *const u8);
            p += 64;
        }
        core::arch::x86_64::_mm_mfence();
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = (addr, len);
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    }
}

/// Prüft, ob ein PCI-Gerät ein NVMe-Controller ist (inkl. bekannter Apple-S1X/S2X/S3X-IDs).
pub const fn is_nvme_pci_device(
    vendor_id: u16,
    device_id: u16,
    class: u8,
    subclass: u8,
    prog_if: u8,
) -> bool {
    (class == 0x01 && subclass == 0x08 && prog_if == 0x02)
        || (vendor_id == 0x106B && matches!(device_id, 0x2001..=0x2003))
}

/// Extrahiert `(model, serial, mdts, nn)` aus einem `4-KiB`-`IDENTIFY CONTROLLER`-Block.
pub fn parse_identify_controller(buf: &[u8]) -> ([u8; 40], u8, [u8; 20], u8, u8, u32) {
    let mut serial = [0u8; 20];
    let mut model = [0u8; 40];
    if buf.len() < 520 {
        return (model, 0, serial, 0, 0, 0);
    }
    let serial_len = BlockDeviceInfo::copy_trimmed_ascii(&buf[4..24], &mut serial);
    let model_len = BlockDeviceInfo::copy_trimmed_ascii(&buf[24..64], &mut model);
    let mdts = buf[77];
    let nn = u32::from_le_bytes([buf[516], buf[517], buf[518], buf[519]]);
    (model, model_len, serial, serial_len, mdts, nn)
}

/// Extrahiert `(total_blocks, logical_block_size)` aus einem `4-KiB`-`IDENTIFY NAMESPACE`-Block.
pub fn parse_identify_namespace(buf: &[u8]) -> Option<(u64, u32)> {
    if buf.len() < 136 {
        return None;
    }
    let nsze = u64::from_le_bytes([
        buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
    ]);
    if nsze == 0 {
        return None;
    }
    let flbas_idx = (buf[26] & 0x0F) as usize;
    let lbaf_off = 128 + flbas_idx * 4;
    if lbaf_off + 4 > buf.len() {
        return None;
    }
    let lbads = buf[lbaf_off + 2];
    if lbads != 9 && lbads != 12 {
        return None;
    }
    Some((nsze, 1u32 << lbads))
}

/// Aktiver NVMe-Namespace (`impl BlockDevice`).
pub struct NvmeNamespaceDrive {
    bar0: u64,
    dstrd: u8,
    nsid: u32,
    admin_q: NvmeQueueState,
    io_q: NvmeQueueState,
    prp_list_cpu: usize,
    prp_list_dma: u64,
    bounce_cpu: usize,
    bounce_dma: u64,
    info: BlockDeviceInfo,
    first_err: Option<FirstStorageError>,
}

/// Sub-Phasen-Profiling des NVMe-Controller-Inits (`[PERF-08]` `#60`, Mikrosekunden).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NvmeInitTimings {
    pub disable_us: u64,
    pub dma_alloc_us: u64,
    pub enable_rdy_us: u64,
    pub admin_identify_us: u64,
    pub io_queue_us: u64,
}

/// Drosselungsintervall für `on_wait()`-Callbacks in Storage-Poll-Schleifen (`16 ms` ≈ `60 Hz`),
/// verhindert Retina-Splash-Stalls auf `A1425`/`A1502` (`[PERF-08]`).
pub const ON_WAIT_THROTTLE_US: u64 = 16_000;

/// Adaptives Micro-Polling-Intervall gemäß `[PERF-08]`:
/// - `< 2 ms`: `50 µs`
/// - `2..10 ms`: `250 µs`
/// - `>= 10 ms`: `1.000 µs`
#[inline]
pub const fn adaptive_poll_step_us(elapsed_us: u64) -> u64 {
    if elapsed_us < 2_000 {
        50
    } else if elapsed_us < 10_000 {
        250
    } else {
        1_000
    }
}

/// Gehärteter Controller-Disable-Pfad mit adaptivem Micro-Polling (`[PERF-08]` `#60`):
/// schreibt `CC.EN = 0` und pollt im `CAP.TO`-Budget auf `CSTS.RDY == 0` (sofortiger Abbruch
/// bei `CSTS.CFS`, `on_wait()` maximal alle `16 ms`). Gibt die verstrichenen Mikrosekunden zurück.
pub fn disable_controller_adaptive<FReadCc, FWriteCc, FReadCsts, FStall, FWait>(
    cap: u64,
    mut read_cc: FReadCc,
    mut write_cc: FWriteCc,
    mut read_csts: FReadCsts,
    mut stall_us: FStall,
    mut on_wait: FWait,
) -> Result<u64, StorageError>
where
    FReadCc: FnMut() -> u32,
    FWriteCc: FnMut(u32),
    FReadCsts: FnMut() -> u32,
    FStall: FnMut(u64),
    FWait: FnMut(),
{
    let timeout_us = decode_cap_timeout_ms(cap).max(1).saturating_mul(1_000);
    let cc_cur = read_cc();
    let csts_cur = read_csts();
    if (cc_cur & CC_EN) == 0 && (csts_cur & CSTS_RDY) == 0 {
        return Ok(0);
    }
    write_cc(cc_cur & !CC_EN);
    let mut elapsed_us = 0u64;
    let mut last_wait_us = 0u64;
    loop {
        let csts = read_csts();
        if (csts & CSTS_CFS) != 0 {
            return Err(StorageError::DeviceError);
        }
        if (csts & CSTS_RDY) == 0 {
            return Ok(elapsed_us);
        }
        if elapsed_us >= timeout_us {
            return Err(StorageError::Timeout);
        }
        let step = adaptive_poll_step_us(elapsed_us);
        stall_us(step);
        elapsed_us = elapsed_us.saturating_add(step);
        if elapsed_us.saturating_sub(last_wait_us) >= ON_WAIT_THROTTLE_US {
            on_wait();
            last_wait_us = elapsed_us;
        }
    }
}

/// Gehärteter Controller-Disable-Pfad (`[TD-07]`): schreibt `CC.EN = 0` und pollt innerhalb des
/// aus `CAP.TO` abgeleiteten Zeitbudgets auf `CSTS.RDY == 0` (sofortiger Abbruch bei `CSTS.CFS`).
pub fn disable_controller_and_wait_rdy_clear<FReadCc, FWriteCc, FReadCsts, FStall>(
    cap: u64,
    mut read_cc: FReadCc,
    mut write_cc: FWriteCc,
    mut read_csts: FReadCsts,
    mut stall_1ms: FStall,
) -> Result<u64, StorageError>
where
    FReadCc: FnMut() -> u32,
    FWriteCc: FnMut(u32),
    FReadCsts: FnMut() -> u32,
    FStall: FnMut(),
{
    let timeout_ms = decode_cap_timeout_ms(cap).max(1);
    let cc_cur = read_cc();
    let csts_cur = read_csts();
    if (cc_cur & CC_EN) == 0 && (csts_cur & CSTS_RDY) == 0 {
        return Ok(0);
    }
    write_cc(cc_cur & !CC_EN);
    let mut waited = 0u64;
    loop {
        let csts = read_csts();
        if (csts & CSTS_CFS) != 0 {
            return Err(StorageError::DeviceError);
        }
        if (csts & CSTS_RDY) == 0 {
            return Ok(waited);
        }
        if waited >= timeout_ms {
            return Err(StorageError::Timeout);
        }
        stall_1ms();
        waited += 1;
    }
}

impl NvmeNamespaceDrive {
    /// Initialisiert den NVMe-Controller an `bar0` und bindet den ersten aktiven Namespace.
    ///
    /// # Safety
    /// `bar0` muss auf das gültige, `UC`-gemappte `BAR0`-MMIO-Fenster (`>= 16 KiB`) zeigen.
    pub unsafe fn init(
        bar0: u64,
        plat: &mut dyn HalPlatform,
        on_wait: &mut dyn FnMut(),
    ) -> Result<Self, StorageError> {
        let cap = unsafe { mmio_r64(bar0 + NVME_CAP) };
        let dstrd = decode_cap_dstrd(cap);
        let mpsmin = decode_cap_mpsmin(cap);
        if mpsmin > 0 {
            return Err(StorageError::UnsupportedBlockSize);
        }
        let timeout_ms = decode_cap_timeout_ms(cap);

        // 1. Gehärteter Reset (`[TD-07]`/`[PERF-08]`): CC.EN = 0 -> adaptives Micro-Polling.
        let disable_us = disable_controller_adaptive(
            cap,
            || unsafe { mmio_r32(bar0 + NVME_CC) },
            |v| unsafe { mmio_w32(bar0 + NVME_CC, v) },
            || unsafe { mmio_r32(bar0 + NVME_CSTS) },
            |us| plat.stall_us(us),
            &mut *on_wait,
        )?;

        // 2. Getrennte 4-KiB-DMA-Seiten für ASQ, ACQ, IOSQ1, IOCQ1, PRP-List & Bounce-Puffer.
        let t_dma0 = plat.read_tsc();
        let alloc_or_fail =
            |p: &mut dyn HalPlatform, n: usize| -> Result<(usize, u64), StorageError> {
                let alloc = p.alloc_dma_region(n).ok_or(StorageError::DmaAllocFailed)?;
                unsafe { core::ptr::write_bytes(alloc.cpu_virt as *mut u8, 0, n * 4096) };
                cache_flush_range(alloc.cpu_virt as u64, n * 4096);
                Ok((alloc.cpu_virt, alloc.dma_phys))
            };
        let (asq_cpu, asq_dma) = alloc_or_fail(plat, 1)?;
        let (acq_cpu, acq_dma) = alloc_or_fail(plat, 1)?;
        let (iosq_cpu, iosq_dma) = alloc_or_fail(plat, 1)?;
        let (iocq_cpu, iocq_dma) = alloc_or_fail(plat, 1)?;
        let (prp_list_cpu, prp_list_dma) = alloc_or_fail(plat, 1)?;
        let (bounce_cpu, bounce_dma) = alloc_or_fail(plat, BOUNCE_PAGES)?;
        let dma_alloc_us = plat.read_tsc().saturating_sub(t_dma0) / 2_500;

        // 3. Admin-Queue programmieren & Controller aktivieren (adaptives Micro-Polling `[PERF-08]`).
        let aqa = (((NVME_QUEUE_DEPTH - 1) as u32) << 16) | ((NVME_QUEUE_DEPTH - 1) as u32);
        unsafe {
            mmio_w32(bar0 + NVME_AQA, aqa);
            mmio_w64(bar0 + NVME_ASQ, asq_dma);
            mmio_w64(bar0 + NVME_ACQ, acq_dma);
            mmio_w32(bar0 + NVME_CC, CC_EN | CC_IOSQES_64B | CC_IOCQES_16B);
        }

        let timeout_us = timeout_ms.max(1).saturating_mul(1_000);
        let mut enable_rdy_us = 0u64;
        let mut last_wait_us = 0u64;
        loop {
            let csts = unsafe { mmio_r32(bar0 + NVME_CSTS) };
            if (csts & CSTS_CFS) != 0 {
                return Err(StorageError::DeviceError);
            }
            if (csts & CSTS_RDY) != 0 {
                break;
            }
            if enable_rdy_us >= timeout_us {
                return Err(StorageError::Timeout);
            }
            let step = adaptive_poll_step_us(enable_rdy_us);
            plat.stall_us(step);
            enable_rdy_us = enable_rdy_us.saturating_add(step);
            if enable_rdy_us.saturating_sub(last_wait_us) >= ON_WAIT_THROTTLE_US {
                on_wait();
                last_wait_us = enable_rdy_us;
            }
        }
        let _ = (disable_us, dma_alloc_us, enable_rdy_us);

        let mut drv = Self {
            bar0,
            dstrd,
            nsid: 1,
            admin_q: NvmeQueueState::new(0, asq_cpu, asq_dma, acq_cpu, acq_dma, NVME_QUEUE_DEPTH),
            io_q: NvmeQueueState::new(1, iosq_cpu, iosq_dma, iocq_cpu, iocq_dma, NVME_QUEUE_DEPTH),
            prp_list_cpu,
            prp_list_dma,
            bounce_cpu,
            bounce_dma,
            info: BlockDeviceInfo {
                transport: StorageTransport::NvmePcie,
                logical_block_size: 512,
                physical_block_size: 512,
                total_blocks: 0,
                max_transfer_blocks: 128,
                removable: false,
                hw_read_only: false,
                model: [0; 40],
                model_len: 0,
                serial: [0; 20],
                serial_len: 0,
            },
            first_err: None,
        };

        // 4. IDENTIFY CONTROLLER (CNS = 0x01)
        let cid = drv.admin_q.alloc_cid();
        let mut cmd = NvmeSqEntry::new(ADMIN_IDENTIFY, cid, 0);
        cmd.prp1 = drv.bounce_dma;
        cmd.cdw10 = 1; // CNS = Identify Controller
        drv.submit_and_wait(true, cmd, "ident_ctrl", plat, Some(on_wait))?;
        cache_flush_range(drv.bounce_cpu as u64, 4096);
        let id_ctrl_slice =
            unsafe { core::slice::from_raw_parts(drv.bounce_cpu as *const u8, 4096) };
        let (model, model_len, serial, serial_len, mdts, nn) =
            parse_identify_controller(id_ctrl_slice);
        drv.info.model = model;
        drv.info.model_len = model_len;
        drv.info.serial = serial;
        drv.info.serial_len = serial_len;

        // 5. Ersten aktiven Namespace suchen (NSID = 1..=NN.min(16))
        let max_ns = nn.clamp(1, 16);
        let mut found_ns = None;
        for ns in 1..=max_ns {
            unsafe { core::ptr::write_bytes(drv.bounce_cpu as *mut u8, 0, 4096) };
            cache_flush_range(drv.bounce_cpu as u64, 4096);
            let ncid = drv.admin_q.alloc_cid();
            let mut ncmd = NvmeSqEntry::new(ADMIN_IDENTIFY, ncid, ns);
            ncmd.prp1 = drv.bounce_dma;
            ncmd.cdw10 = 0; // CNS = Identify Namespace
            if drv
                .submit_and_wait(true, ncmd, "ident_ns", plat, Some(on_wait))
                .is_err()
            {
                continue;
            }
            cache_flush_range(drv.bounce_cpu as u64, 4096);
            let ns_slice =
                unsafe { core::slice::from_raw_parts(drv.bounce_cpu as *const u8, 4096) };
            if let Some((blocks, bs)) = parse_identify_namespace(ns_slice) {
                found_ns = Some((ns, blocks, bs));
                break;
            }
        }
        let Some((nsid, total_blocks, logical_bs)) = found_ns else {
            return Err(StorageError::MediaNotPresent);
        };
        drv.nsid = nsid;
        drv.info.total_blocks = total_blocks;
        drv.info.logical_block_size = logical_bs;
        drv.info.physical_block_size = logical_bs;
        let max_bytes = decode_mdts_max_bytes(mdts, 12);
        drv.info.max_transfer_blocks = (max_bytes / logical_bs as usize).max(1) as u32;

        // 6. I/O Completion Queue (QID = 1, PC = 1, polling)
        let cq_cid = drv.admin_q.alloc_cid();
        let mut mk_cq = NvmeSqEntry::new(ADMIN_CREATE_IO_CQ, cq_cid, 0);
        mk_cq.prp1 = drv.io_q.cq_phys;
        mk_cq.cdw10 = 1u32 | (((NVME_QUEUE_DEPTH - 1) as u32) << 16);
        mk_cq.cdw11 = 1; // PC=1, IEN=0 (polling + optional MSI-X später)
        drv.submit_and_wait(true, mk_cq, "create_iocq", plat, Some(on_wait))?;

        // 7. I/O Submission Queue (QID = 1, CQID = 1, PC = 1)
        let sq_cid = drv.admin_q.alloc_cid();
        let mut mk_sq = NvmeSqEntry::new(ADMIN_CREATE_IO_SQ, sq_cid, 0);
        mk_sq.prp1 = drv.io_q.sq_phys;
        mk_sq.cdw10 = 1u32 | (((NVME_QUEUE_DEPTH - 1) as u32) << 16);
        mk_sq.cdw11 = 1u32 | (1u32 << 16); // PC=1, CQID=1
        drv.submit_and_wait(true, mk_sq, "create_iosq", plat, Some(on_wait))?;

        Ok(drv)
    }

    fn record_first_error(&mut self, step: &'static str, err: StorageError, cq_status: u32) {
        if self.first_err.is_none() {
            let csts = unsafe { mmio_r32(self.bar0 + NVME_CSTS) };
            self.first_err = Some(FirstStorageError {
                step,
                attempt: 1,
                err,
                raw_status: csts,
                raw_detail: cq_status,
            });
        }
    }

    fn submit_and_wait(
        &mut self,
        is_admin: bool,
        entry: NvmeSqEntry,
        step: &'static str,
        plat: &mut dyn HalPlatform,
        mut on_wait: Option<&mut dyn FnMut()>,
    ) -> Result<NvmeCqEntry, StorageError> {
        let (sq_cpu, cq_cpu, sq_slot, qid, expected_phase) = {
            let q = if is_admin {
                &mut self.admin_q
            } else {
                &mut self.io_q
            };
            (q.sq_cpu, q.cq_cpu, q.sq_tail, q.qid, q.cq_expected_phase)
        };

        let sq_addr = sq_cpu + sq_slot * 64;
        unsafe { core::ptr::write_volatile(sq_addr as *mut NvmeSqEntry, entry) };
        cache_flush_range(sq_addr as u64, 64);

        let new_tail = {
            let q = if is_admin {
                &mut self.admin_q
            } else {
                &mut self.io_q
            };
            q.advance_sq_tail()
        };
        unsafe {
            mmio_w32(
                self.bar0 + doorbell_sq_tail_offset(qid, self.dstrd) as u64,
                new_tail as u32,
            );
        }

        let cq_head = if is_admin {
            self.admin_q.cq_head
        } else {
            self.io_q.cq_head
        };
        let cq_addr = cq_cpu + cq_head * 16;

        let mut waited_us = 0u64;
        let cqe = loop {
            cache_flush_range(cq_addr as u64, 16);
            let cqe = unsafe { core::ptr::read_volatile(cq_addr as *const NvmeCqEntry) };
            if cqe.phase() == expected_phase {
                break cqe;
            }
            if waited_us >= 5_000_000 {
                self.record_first_error(step, StorageError::Timeout, 0);
                return Err(StorageError::Timeout);
            }
            plat.stall_us(50);
            waited_us += 50;
            if let Some(cb) = on_wait.as_deref_mut() {
                if waited_us.is_multiple_of(12_000) {
                    cb();
                }
            }
        };

        let new_head = {
            let q = if is_admin {
                &mut self.admin_q
            } else {
                &mut self.io_q
            };
            q.advance_cq_head()
        };
        unsafe {
            mmio_w32(
                self.bar0 + doorbell_cq_head_offset(qid, self.dstrd) as u64,
                new_head as u32,
            );
        }

        let sc = cqe.status_code();
        if sc != 0 {
            self.record_first_error(step, StorageError::DeviceError, sc as u32);
            return Err(StorageError::DeviceError);
        }
        Ok(cqe)
    }

    fn build_io_prps(&mut self, byte_len: usize) -> Result<(u64, u64), StorageError> {
        let num_pages = byte_len.div_ceil(4096);
        let mut pages = [0u64; BOUNCE_PAGES];
        for (i, slot) in pages.iter_mut().enumerate().take(num_pages) {
            *slot = self.bounce_dma + (i as u64) * 4096;
        }
        let list_slice =
            unsafe { core::slice::from_raw_parts_mut(self.prp_list_cpu as *mut u64, 512) };
        let res = build_prp_for_pages(&pages, num_pages, self.prp_list_dma, list_slice)?;
        if num_pages >= 3 {
            cache_flush_range(self.prp_list_cpu as u64, (num_pages - 1) * 8);
        }
        Ok(res)
    }
}

impl BlockDevice for NvmeNamespaceDrive {
    fn info(&self) -> &BlockDeviceInfo {
        &self.info
    }

    fn read_blocks(
        &mut self,
        start_lba: u64,
        buf: &mut [u8],
        plat: &mut dyn HalPlatform,
    ) -> Result<(), StorageError> {
        let total_blocks = validate_io_range(&self.info, start_lba, buf.len())?;
        let bs = self.info.logical_block_size as usize;
        let max_blk = self.info.max_transfer_blocks.max(1) as u64;
        let mut done = 0u64;
        while done < total_blocks {
            let chunk = (total_blocks - done).min(max_blk) as u32;
            let bytes = (chunk as usize) * bs;
            let (prp1, prp2) = self.build_io_prps(bytes)?;
            let lba = start_lba + done;
            let cid = self.io_q.alloc_cid();
            let mut cmd = NvmeSqEntry::new(NVM_CMD_READ, cid, self.nsid);
            cmd.prp1 = prp1;
            cmd.prp2 = prp2;
            cmd.cdw10 = lba as u32;
            cmd.cdw11 = (lba >> 32) as u32;
            cmd.cdw12 = chunk - 1;
            self.submit_and_wait(false, cmd, "io_read", plat, None)?;
            cache_flush_range(self.bounce_cpu as u64, bytes);
            let dst_off = (done as usize) * bs;
            unsafe {
                core::ptr::copy_nonoverlapping(
                    self.bounce_cpu as *const u8,
                    buf[dst_off..dst_off + bytes].as_mut_ptr(),
                    bytes,
                );
            }
            done += chunk as u64;
        }
        Ok(())
    }

    fn write_blocks(
        &mut self,
        start_lba: u64,
        buf: &[u8],
        plat: &mut dyn HalPlatform,
    ) -> Result<(), StorageError> {
        let total_blocks = validate_io_range(&self.info, start_lba, buf.len())?;
        let bs = self.info.logical_block_size as usize;
        let max_blk = self.info.max_transfer_blocks.max(1) as u64;
        let mut done = 0u64;
        while done < total_blocks {
            let chunk = (total_blocks - done).min(max_blk) as u32;
            let bytes = (chunk as usize) * bs;
            let src_off = (done as usize) * bs;
            unsafe {
                core::ptr::copy_nonoverlapping(
                    buf[src_off..src_off + bytes].as_ptr(),
                    self.bounce_cpu as *mut u8,
                    bytes,
                );
            }
            cache_flush_range(self.bounce_cpu as u64, bytes);
            let (prp1, prp2) = self.build_io_prps(bytes)?;
            let lba = start_lba + done;
            let cid = self.io_q.alloc_cid();
            let mut cmd = NvmeSqEntry::new(NVM_CMD_WRITE, cid, self.nsid);
            cmd.prp1 = prp1;
            cmd.prp2 = prp2;
            cmd.cdw10 = lba as u32;
            cmd.cdw11 = (lba >> 32) as u32;
            cmd.cdw12 = chunk - 1;
            self.submit_and_wait(false, cmd, "io_write", plat, None)?;
            done += chunk as u64;
        }
        Ok(())
    }

    fn flush(&mut self, plat: &mut dyn HalPlatform) -> Result<(), StorageError> {
        let cid = self.io_q.alloc_cid();
        let cmd = NvmeSqEntry::new(NVM_CMD_FLUSH, cid, self.nsid);
        self.submit_and_wait(false, cmd, "io_flush", plat, None)?;
        Ok(())
    }

    fn first_error(&self) -> Option<FirstStorageError> {
        self.first_err
    }
}

impl NvmeNamespaceDrive {
    /// Führt vor `ACPI S5`/`reboot` einen `NVM FLUSH` sowie die reguläre NVMe-`CC.SHN`-Benachrichtigung
    /// (`Normal Shutdown`) mit gebundenem Timeout (`<= 500 ms`, non-fatal) aus.
    pub fn shutdown_notify(&mut self, plat: &mut dyn HalPlatform) {
        let _ = self.flush(plat);
        let cc = unsafe { mmio_r32(self.bar0 + NVME_CC) };
        unsafe {
            mmio_w32(self.bar0 + NVME_CC, build_cc_shn_normal(cc));
        }
        let mut waited_us = 0u64;
        while waited_us < 500_000 {
            let csts = unsafe { mmio_r32(self.bar0 + NVME_CSTS) };
            if is_csts_shutdown_complete(csts) {
                break;
            }
            plat.stall_us(1_000);
            waited_us += 1_000;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controller_reinit_waits_for_csts_rdy_clear_within_cap_to_budget() {
        // CAP.TO = 2 -> 2 * 500 ms = 1000 ms Budget (Bits 31:24).
        let cap: u64 = 2u64 << 24;
        let cc = core::cell::Cell::new(CC_EN | CC_IOSQES_64B | CC_IOCQES_16B);
        let polls = core::cell::Cell::new(0u64);

        // 1. Controller benötigt 12 ms bis CSTS.RDY == 0 -> sauberer Re-Init!
        let waited = disable_controller_and_wait_rdy_clear(
            cap,
            || cc.get(),
            |v| cc.set(v),
            || {
                let p = polls.get();
                polls.set(p + 1);
                if p < 12 {
                    CSTS_RDY
                } else {
                    0
                }
            },
            || {},
        )
        .expect("reinit muss innerhalb CAP.TO gelingen");
        assert_eq!(cc.get() & CC_EN, 0);
        assert!(waited >= 10 && waited <= 15);

        // 2. Hängender Controller (CSTS.RDY bleibt 1) -> Timeout innerhalb CAP.TO!
        cc.set(CC_EN);
        let err = disable_controller_and_wait_rdy_clear(
            1u64 << 24, // 500 ms Budget
            || cc.get(),
            |v| cc.set(v),
            || CSTS_RDY,
            || {},
        );
        assert_eq!(err, Err(StorageError::Timeout));

        // 3. Controller Fatal Status (CSTS.CFS = 1) -> sofortiger Abbruch mit DeviceError!
        cc.set(CC_EN);
        let err_cfs = disable_controller_and_wait_rdy_clear(
            cap,
            || cc.get(),
            |v| cc.set(v),
            || CSTS_RDY | CSTS_CFS,
            || {},
        );
        assert_eq!(err_cfs, Err(StorageError::DeviceError));
    }

    #[test]
    fn adaptive_disable_polls_microseconds_and_throttles_on_wait() {
        let cap: u64 = 1u64 << 24; // CAP.TO = 1 => 500 ms
        let cc = core::cell::Cell::new(CC_EN);
        let mut polls = 0u64;
        let mut stalled_steps = Vec::new();
        let mut on_wait_calls = 0usize;

        // Wird nach 60 Polls ready (~4 ms -> 0 on_wait Calls!)
        let elapsed = disable_controller_adaptive(
            cap,
            || cc.get(),
            |v| cc.set(v),
            || {
                polls += 1;
                if polls >= 60 {
                    0
                } else {
                    CSTS_RDY
                }
            },
            |us| stalled_steps.push(us),
            || on_wait_calls += 1,
        )
        .unwrap();
        assert_eq!(stalled_steps[0], 50);
        assert!(stalled_steps.contains(&250));
        assert!(elapsed < ON_WAIT_THROTTLE_US);
        assert_eq!(on_wait_calls, 0);

        // Längere Wartezeit (~40 ms): on_wait wird auf <= 1x pro 16 ms gedrosselt!
        let mut polls2 = 0u64;
        let mut on_wait2 = 0usize;
        let elapsed2 = disable_controller_adaptive(
            cap,
            || CC_EN,
            |_| {},
            || {
                polls2 += 1;
                if polls2 >= 105 {
                    0
                } else {
                    CSTS_RDY
                }
            },
            |_| {},
            || on_wait2 += 1,
        )
        .unwrap();
        assert!(elapsed2 >= 32_000);
        assert!(on_wait2 <= (elapsed2 / ON_WAIT_THROTTLE_US) as usize + 1);

        // Sofortiger Abbruch bei CSTS.CFS
        let err = disable_controller_adaptive(
            cap,
            || CC_EN,
            |_| {},
            || CSTS_RDY | CSTS_CFS,
            |_| {},
            || {},
        );
        assert_eq!(err, Err(StorageError::DeviceError));
    }

    #[test]
    fn parses_identify_controller_and_namespace_512b_and_4kn() {
        let mut ctrl = [0u8; 4096];
        ctrl[4..24].copy_from_slice(b"S4EWNX0M123456      ");
        ctrl[24..64].copy_from_slice(b"Samsung SSD 970 EVO 500GB               ");
        ctrl[77] = 5; // 2^5 * 4 KiB = 128 KiB -> capped to 64 KiB
        ctrl[516..520].copy_from_slice(&1u32.to_le_bytes());

        let (m, ml, s, sl, mdts, nn) = parse_identify_controller(&ctrl);
        assert_eq!(
            core::str::from_utf8(&m[..ml as usize]).unwrap(),
            "Samsung SSD 970 EVO 500GB"
        );
        assert_eq!(
            core::str::from_utf8(&s[..sl as usize]).unwrap(),
            "S4EWNX0M123456"
        );
        assert_eq!(mdts, 5);
        assert_eq!(nn, 1);

        let mut ns512 = [0u8; 4096];
        ns512[0..8].copy_from_slice(&65_536u64.to_le_bytes());
        ns512[26] = 0; // LBAF 0
        ns512[128 + 2] = 9; // 512 B
        assert_eq!(parse_identify_namespace(&ns512), Some((65_536, 512)));

        let mut ns4k = [0u8; 4096];
        ns4k[0..8].copy_from_slice(&8_192u64.to_le_bytes());
        ns4k[26] = 1; // LBAF 1
        ns4k[132 + 2] = 12; // 4096 B
        assert_eq!(parse_identify_namespace(&ns4k), Some((8_192, 4096)));

        assert!(is_nvme_pci_device(0x1B36, 0x0010, 0x01, 0x08, 0x02));
        assert!(is_nvme_pci_device(0x106B, 0x2003, 0x01, 0x80, 0x00));
        assert!(!is_nvme_pci_device(0x8086, 0x1E03, 0x01, 0x06, 0x01));
    }

    #[test]
    fn nvme_sq_and_prp_use_dma_phys_while_cpu_writes_use_cpu_virt() {
        #[repr(C, align(4096))]
        struct AlignedPage([u8; 4096]);
        let mut sq = AlignedPage([0u8; 4096]);
        let mut cq = AlignedPage([0u8; 4096]);
        let mut prp_list = AlignedPage([0u8; 4096]);
        let mut bounce = [0u8; 16 * 1024];
        let mut mmio = [0u32; 2048];

        let fake_sq_dma = 0x3000_0000u64;
        let fake_cq_dma = 0x3000_1000u64;
        let fake_prp_dma = 0x3000_2000u64;
        let fake_bounce_dma = 0x3001_0000u64;

        // CQE[0] vorbefüllen, Phase == true (erwartet).
        let cqe0 = NvmeCqEntry {
            dw0: 0,
            dw1: 0,
            sq_head_sq_id: 0,
            cid_phase_status: 1 << 16,
        };
        unsafe { core::ptr::write(cq.0.as_mut_ptr() as *mut NvmeCqEntry, cqe0) };

        let mut drv = NvmeNamespaceDrive {
            bar0: mmio.as_mut_ptr() as u64,
            dstrd: 0,
            nsid: 1,
            admin_q: NvmeQueueState::new(
                0,
                sq.0.as_mut_ptr() as usize,
                fake_sq_dma,
                cq.0.as_mut_ptr() as usize,
                fake_cq_dma,
                NVME_QUEUE_DEPTH,
            ),
            io_q: NvmeQueueState::new(
                1,
                sq.0.as_mut_ptr() as usize,
                fake_sq_dma,
                cq.0.as_mut_ptr() as usize,
                fake_cq_dma,
                NVME_QUEUE_DEPTH,
            ),
            prp_list_cpu: prp_list.0.as_mut_ptr() as usize,
            prp_list_dma: fake_prp_dma,
            bounce_cpu: bounce.as_mut_ptr() as usize,
            bounce_dma: fake_bounce_dma,
            info: BlockDeviceInfo {
                transport: StorageTransport::NvmePcie,
                logical_block_size: 512,
                physical_block_size: 512,
                total_blocks: 64,
                max_transfer_blocks: 32,
                removable: false,
                hw_read_only: false,
                model: [0; 40],
                model_len: 0,
                serial: [0; 20],
                serial_len: 0,
            },
            first_err: None,
        };
        struct NoopPlat;
        impl HalPlatform for NoopPlat {
            fn stall_us(&mut self, _us: u64) {}
            fn alloc_dma_pages(&mut self, _p: usize) -> Option<u64> {
                None
            }
            fn alloc_pages(&mut self, _p: usize) -> Option<u64> {
                None
            }
            fn free_pages(&mut self, _phys: u64, _p: usize) {}
            fn read_tsc(&self) -> u64 {
                0
            }
        }
        let mut out = [0u8; 16 * 1024];
        drv.read_blocks(0, &mut out, &mut NoopPlat)
            .expect("nvme mock read ok");
        let sqe = unsafe { *(sq.0.as_ptr() as *const NvmeSqEntry) };
        let prp_entries =
            unsafe { core::slice::from_raw_parts(prp_list.0.as_ptr() as *const u64, 3) };
        assert_eq!(sqe.prp1, fake_bounce_dma);
        assert_eq!(sqe.prp2, fake_prp_dma);
        assert_eq!(prp_entries[0], fake_bounce_dma + 4096);
        assert_eq!(prp_entries[1], fake_bounce_dma + 8192);
    }
}
