//! SATA-AHCI-Port-Treiber (`impl BlockDevice`) mit Single-Slot-LBA48-DMA (kein NCQ).

use ferrum_common::HalPlatform;

use crate::ahci::cmd::{
    parse_ata_identify, FisRegH2D, HbaCmdHeader, HbaPrdtEntry, ATA_CMD_FLUSH_CACHE_EXT,
    ATA_CMD_IDENTIFY, ATA_CMD_READ_DMA_EXT, ATA_CMD_WRITE_DMA_EXT,
};
use crate::ahci::regs::{
    build_ghc_port_irq_ack, build_pxis_clear_mask, build_pxserr_clear_all, port_base, HBA_IS,
    PX_CI, PX_CLB, PX_CLBU, PX_CMD, PX_CMD_CR, PX_CMD_FR, PX_CMD_FRE, PX_CMD_ST, PX_FB, PX_FBU,
    PX_IS, PX_IS_TFES, PX_SERR, PX_TFD, PX_TFD_BSY, PX_TFD_DRQ, PX_TFD_ERR, SATA_SIG_ATA,
    SSTS_DET_PRESENT, SSTS_IPM_ACTIVE,
};
use crate::block::{
    validate_io_range, BlockDevice, BlockDeviceInfo, FirstStorageError, StorageError,
    StorageTransport,
};

/// Maximale Transfergröße pro AHCI-DMA-Kommando (`16 × 4 KiB = 64 KiB`).
const BOUNCE_PAGES: usize = 16;
const BOUNCE_BYTES: usize = BOUNCE_PAGES * 4096;

/// Offsets innerhalb der `4-KiB`-Port-Steuerseite (`64-B`-cacheline-isoliert).
const OFF_CMD_LIST: u64 = 0x000; // 1024 B (align 1024)
const OFF_RECV_FIS: u64 = 0x400; //  256 B (align 256)
const OFF_CMD_TABLE: u64 = 0x500; // 1024 B (align 128): 64 B CFIS + 64 B Rsvd + 16×16 B PRDT
const OFF_PRDT: u64 = OFF_CMD_TABLE + 0x80;

#[inline]
unsafe fn mmio_r32(addr: u64) -> u32 {
    unsafe { core::ptr::read_volatile(addr as usize as *const u32) }
}

#[inline]
unsafe fn mmio_w32(addr: u64, val: u32) {
    unsafe { core::ptr::write_volatile(addr as usize as *mut u32, val) }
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

/// Prüft, ob eine `PxSIG`-Signatur eine echte ATA-Festplatte/SSD ist (filtert ATAPI-SuperDrive).
#[inline]
pub const fn is_ata_disk_signature(sig: u32) -> bool {
    sig == SATA_SIG_ATA
}

/// Prüft, ob `PxSSTS` einen aktiven SATA-PHY-Link meldet (`DET == 3 && IPM == 1`).
#[inline]
pub const fn is_port_link_active(ssts: u32) -> bool {
    (ssts & 0x0F) == SSTS_DET_PRESENT && ((ssts >> 8) & 0x0F) == SSTS_IPM_ACTIVE
}

/// Aktiver, initialisierter SATA-AHCI-Disk-Port (`impl BlockDevice`).
pub struct AhciDiskPort {
    abar: u64,
    port: u8,
    ctrl_cpu: usize,
    ctrl_dma: u64,
    bounce_cpu: usize,
    bounce_dma: u64,
    info: BlockDeviceInfo,
    first_err: Option<FirstStorageError>,
}

impl AhciDiskPort {
    /// Port-Nummer (`0..31`) am zugehörigen AHCI-Controller.
    pub const fn port_index(&self) -> u8 {
        self.port
    }

    fn record_first_error(&mut self, step: &'static str, err: StorageError, p_base: u64) {
        if self.first_err.is_none() {
            let pxis = unsafe { mmio_r32(p_base + PX_IS) };
            let pxserr = unsafe { mmio_r32(p_base + PX_SERR) };
            let pxtfd = unsafe { mmio_r32(p_base + PX_TFD) };
            self.first_err = Some(FirstStorageError {
                step,
                attempt: 1,
                err,
                raw_status: pxis,
                raw_detail: (pxtfd & 0xFFFF) | (pxserr << 16),
            });
        }
    }

    /// Initialisiert einen einzelnen SATA-ATA-Disk-Port und führt `IDENTIFY DEVICE` aus.
    ///
    /// # Safety
    /// `abar` muss ein gültiges, `UC`-gemapptes AHCI-MMIO-Fenster (`BAR5`) sein.
    #[inline(never)]
    pub unsafe fn init(
        abar: u64,
        port: u8,
        plat: &mut dyn HalPlatform,
        on_wait: &mut dyn FnMut(),
    ) -> Result<Self, StorageError> {
        let p_base = port_base(abar, port);
        // 1. AHCI-1.3.1 §10.1.2: ST=0 -> warten bis CR=0; FRE=0 -> warten bis FR=0.
        let cmd = unsafe { mmio_r32(p_base + PX_CMD) };
        if (cmd & PX_CMD_ST) != 0 {
            unsafe { mmio_w32(p_base + PX_CMD, cmd & !PX_CMD_ST) };
            let mut waited = 0u32;
            while (unsafe { mmio_r32(p_base + PX_CMD) } & PX_CMD_CR) != 0 {
                if waited >= 500 {
                    return Err(StorageError::Timeout);
                }
                plat.stall_us(1_000);
                on_wait();
                waited += 1;
            }
        }
        let cmd2 = unsafe { mmio_r32(p_base + PX_CMD) };
        if (cmd2 & PX_CMD_FRE) != 0 {
            unsafe { mmio_w32(p_base + PX_CMD, cmd2 & !PX_CMD_FRE) };
            let mut waited = 0u32;
            while (unsafe { mmio_r32(p_base + PX_CMD) } & PX_CMD_FR) != 0 {
                if waited >= 500 {
                    return Err(StorageError::Timeout);
                }
                plat.stall_us(1_000);
                on_wait();
                waited += 1;
            }
        }

        let Some(ctrl_alloc) = plat.alloc_dma_region(1) else {
            return Err(StorageError::DmaAllocFailed);
        };
        let Some(bounce_alloc) = plat.alloc_dma_region(BOUNCE_PAGES) else {
            plat.free_dma_region(ctrl_alloc);
            return Err(StorageError::DmaAllocFailed);
        };

        unsafe {
            core::ptr::write_bytes(ctrl_alloc.cpu_virt as *mut u8, 0, 4096);
            core::ptr::write_bytes(bounce_alloc.cpu_virt as *mut u8, 0, BOUNCE_BYTES);
        }
        cache_flush_range(ctrl_alloc.cpu_virt as u64, 4096);

        let clb = ctrl_alloc.dma_phys + OFF_CMD_LIST;
        let fb = ctrl_alloc.dma_phys + OFF_RECV_FIS;
        unsafe {
            mmio_w32(p_base + PX_CLB, clb as u32);
            mmio_w32(p_base + PX_CLBU, (clb >> 32) as u32);
            mmio_w32(p_base + PX_FB, fb as u32);
            mmio_w32(p_base + PX_FBU, (fb >> 32) as u32);

            mmio_w32(p_base + PX_SERR, build_pxserr_clear_all());
            let old_is = mmio_r32(p_base + PX_IS);
            mmio_w32(p_base + PX_IS, build_pxis_clear_mask(old_is));
            mmio_w32(abar + HBA_IS, build_ghc_port_irq_ack(port));

            let c = mmio_r32(p_base + PX_CMD);
            mmio_w32(p_base + PX_CMD, c | PX_CMD_FRE);
        }

        // Kurz warten, bis BSY|DRQ == 0, dann ST=1.
        let mut tfd_wait = 0u32;
        while (unsafe { mmio_r32(p_base + PX_TFD) } & (PX_TFD_BSY | PX_TFD_DRQ)) != 0 {
            if tfd_wait >= 1_000 {
                plat.free_dma_region(bounce_alloc);
                plat.free_dma_region(ctrl_alloc);
                return Err(StorageError::Timeout);
            }
            plat.stall_us(1_000);
            on_wait();
            tfd_wait += 1;
        }
        unsafe {
            let c = mmio_r32(p_base + PX_CMD);
            mmio_w32(p_base + PX_CMD, c | PX_CMD_ST);
        }

        let mut dev = Self {
            abar,
            port,
            ctrl_cpu: ctrl_alloc.cpu_virt,
            ctrl_dma: ctrl_alloc.dma_phys,
            bounce_cpu: bounce_alloc.cpu_virt,
            bounce_dma: bounce_alloc.dma_phys,
            info: BlockDeviceInfo {
                transport: StorageTransport::SataAhci,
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

        // IDENTIFY DEVICE (0xEC) ausführen
        let fis = FisRegH2D::simple(ATA_CMD_IDENTIFY);
        if let Err(e) = dev.issue_slot0(&fis, 512, false, plat, Some(on_wait)) {
            plat.free_dma_region(bounce_alloc);
            plat.free_dma_region(ctrl_alloc);
            return Err(e);
        }
        cache_flush_range(dev.bounce_cpu as u64, 512);
        let mut words = [0u16; 256];
        for (i, w) in words.iter_mut().enumerate() {
            let ptr = (dev.bounce_cpu + i * 2) as *const u16;
            *w = unsafe { ptr.read_unaligned().to_le() };
        }
        let id = parse_ata_identify(&words);
        dev.info.total_blocks = id.total_blocks;
        dev.info.logical_block_size = id.logical_block_size;
        dev.info.physical_block_size = id.physical_block_size;
        dev.info.max_transfer_blocks = (BOUNCE_BYTES as u32) / id.logical_block_size.max(512);
        dev.info.model = id.model;
        dev.info.model_len = id.model_len;
        dev.info.serial = id.serial;
        dev.info.serial_len = id.serial_len;

        Ok(dev)
    }

    #[inline(never)]
    fn issue_slot0(
        &mut self,
        fis: &FisRegH2D,
        data_bytes: usize,
        is_write: bool,
        plat: &mut dyn HalPlatform,
        mut on_wait: Option<&mut dyn FnMut()>,
    ) -> Result<(), StorageError> {
        if data_bytes > BOUNCE_BYTES {
            return Err(StorageError::OutOfRange);
        }
        let p_base = port_base(self.abar, self.port);

        // Auf freien Port warten.
        let mut ready_wait = 0u32;
        while (unsafe { mmio_r32(p_base + PX_TFD) } & (PX_TFD_BSY | PX_TFD_DRQ)) != 0 {
            if ready_wait >= 5_000 {
                self.record_first_error("tfd_busy", StorageError::Timeout, p_base);
                return Err(StorageError::Timeout);
            }
            plat.stall_us(100);
            ready_wait += 1;
        }

        // PRDTs befüllen (je 4-KiB-Chunk): CPU-Adressen zum Schreiben, DMA-Adressen im Deskriptor.
        let prdt_count = if data_bytes == 0 {
            0usize
        } else {
            data_bytes.div_ceil(4096)
        };
        let ctba_cpu = self.ctrl_cpu + OFF_CMD_TABLE as usize;
        let ctba_dma = self.ctrl_dma + OFF_CMD_TABLE;
        unsafe {
            core::ptr::write_bytes(ctba_cpu as *mut u8, 0, 1024);
            core::ptr::write_volatile(ctba_cpu as *mut FisRegH2D, *fis);
            let mut rem = data_bytes;
            for i in 0..prdt_count {
                let take = rem.min(4096) as u32;
                let entry = HbaPrdtEntry::new(
                    self.bounce_dma + (i as u64) * 4096,
                    take,
                    i + 1 == prdt_count,
                );
                core::ptr::write_volatile(
                    (self.ctrl_cpu + OFF_PRDT as usize + i * 16) as *mut HbaPrdtEntry,
                    entry,
                );
                rem -= take as usize;
            }

            let cfl_dwords = 5u32; // sizeof(FisRegH2D) / 4
            let write_flag = if is_write { 1u32 << 6 } else { 0 };
            let hdr = HbaCmdHeader {
                flags_cfl_prdtl: cfl_dwords | write_flag | ((prdt_count as u32) << 16),
                prdbc: 0,
                ctba: ctba_dma as u32,
                ctbau: (ctba_dma >> 32) as u32,
                rsvd: [0; 4],
            };
            core::ptr::write_volatile(
                (self.ctrl_cpu + OFF_CMD_LIST as usize) as *mut HbaCmdHeader,
                hdr,
            );
        }

        cache_flush_range(self.ctrl_cpu as u64, 4096);
        if is_write && data_bytes > 0 {
            cache_flush_range(self.bounce_cpu as u64, data_bytes);
        }

        unsafe {
            let old_is = mmio_r32(p_base + PX_IS);
            mmio_w32(p_base + PX_IS, build_pxis_clear_mask(old_is));
            mmio_w32(self.abar + HBA_IS, build_ghc_port_irq_ack(self.port));
            mmio_w32(p_base + PX_CI, 1u32);
        }

        let mut waited_us = 0u64;
        loop {
            let ci = unsafe { mmio_r32(p_base + PX_CI) };
            let pxis = unsafe { mmio_r32(p_base + PX_IS) };
            if (pxis & PX_IS_TFES) != 0 {
                self.record_first_error("tfes", StorageError::DeviceError, p_base);
                unsafe {
                    mmio_w32(p_base + PX_IS, build_pxis_clear_mask(pxis));
                    mmio_w32(p_base + PX_SERR, build_pxserr_clear_all());
                    mmio_w32(self.abar + HBA_IS, build_ghc_port_irq_ack(self.port));
                }
                return Err(StorageError::DeviceError);
            }
            if (ci & 1) == 0 {
                break;
            }
            if waited_us >= 5_000_000 {
                self.record_first_error("ci_timeout", StorageError::Timeout, p_base);
                return Err(StorageError::Timeout);
            }
            plat.stall_us(100);
            waited_us += 100;
            if let Some(cb) = on_wait.as_deref_mut() {
                if waited_us.is_multiple_of(12_000) {
                    cb();
                }
            }
        }

        let tfd = unsafe { mmio_r32(p_base + PX_TFD) };
        if (tfd & PX_TFD_ERR) != 0 {
            self.record_first_error("tfd_err", StorageError::DeviceError, p_base);
            return Err(StorageError::DeviceError);
        }
        unsafe {
            let pxis = mmio_r32(p_base + PX_IS);
            mmio_w32(p_base + PX_IS, build_pxis_clear_mask(pxis));
            mmio_w32(self.abar + HBA_IS, build_ghc_port_irq_ack(self.port));
        }
        Ok(())
    }
}

impl BlockDevice for AhciDiskPort {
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
            let chunk = (total_blocks - done).min(max_blk) as u16;
            let bytes = (chunk as usize) * bs;
            let fis = FisRegH2D::lba48(ATA_CMD_READ_DMA_EXT, start_lba + done, chunk);
            self.issue_slot0(&fis, bytes, false, plat, None)?;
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
            let chunk = (total_blocks - done).min(max_blk) as u16;
            let bytes = (chunk as usize) * bs;
            let src_off = (done as usize) * bs;
            unsafe {
                core::ptr::copy_nonoverlapping(
                    buf[src_off..src_off + bytes].as_ptr(),
                    self.bounce_cpu as *mut u8,
                    bytes,
                );
            }
            let fis = FisRegH2D::lba48(ATA_CMD_WRITE_DMA_EXT, start_lba + done, chunk);
            self.issue_slot0(&fis, bytes, true, plat, None)?;
            done += chunk as u64;
        }
        Ok(())
    }

    fn flush(&mut self, plat: &mut dyn HalPlatform) -> Result<(), StorageError> {
        let fis = FisRegH2D::simple(ATA_CMD_FLUSH_CACHE_EXT);
        self.issue_slot0(&fis, 0, false, plat, None)
    }

    fn first_error(&self) -> Option<FirstStorageError> {
        self.first_err
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ahci::regs::{SATA_SIG_ATAPI, SATA_SIG_PM};

    #[test]
    fn filters_atapi_superdrive_signature_0xeb140101() {
        assert!(is_ata_disk_signature(SATA_SIG_ATA));
        assert!(!is_ata_disk_signature(SATA_SIG_ATAPI));
        assert!(!is_ata_disk_signature(SATA_SIG_PM));
        assert!(is_port_link_active(0x0000_0113));
        assert!(!is_port_link_active(0x0000_0000));
    }

    #[test]
    fn ahci_prdt_uses_dma_phys_while_cpu_writes_use_cpu_virt() {
        #[repr(C, align(4096))]
        struct AlignedPage([u8; 4096]);
        let mut ctrl = AlignedPage([0u8; 4096]);
        let mut bounce = AlignedPage([0u8; 4096]);
        let fake_ctrl_dma = 0x1000_0000u64;
        let fake_bounce_dma = 0x2000_0000u64;
        let mut mmio = [0u32; 256];

        let mut dev = AhciDiskPort {
            abar: mmio.as_mut_ptr() as u64,
            port: 0,
            ctrl_cpu: ctrl.0.as_mut_ptr() as usize,
            ctrl_dma: fake_ctrl_dma,
            bounce_cpu: bounce.0.as_mut_ptr() as usize,
            bounce_dma: fake_bounce_dma,
            info: BlockDeviceInfo {
                transport: StorageTransport::SataAhci,
                logical_block_size: 512,
                physical_block_size: 512,
                total_blocks: 8,
                max_transfer_blocks: 8,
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
        // Im RAM-Mock bleibt PX_CI auf 1 (keine Hardware zum Löschen) -> erwarteter Timeout,
        // aber Command Header & PRDT müssen vor dem Doorbell mit dma_phys beschrieben sein.
        let fis = FisRegH2D::lba48(ATA_CMD_READ_DMA_EXT, 0, 1);
        let _ = dev.issue_slot0(&fis, 512, false, &mut NoopPlat, None);
        let hdr = unsafe { *(ctrl.0.as_ptr() as *const HbaCmdHeader) };
        let prdt = unsafe { *(ctrl.0.as_ptr().add(OFF_PRDT as usize) as *const HbaPrdtEntry) };
        assert_eq!(hdr.ctba, (fake_ctrl_dma + OFF_CMD_TABLE) as u32);
        assert_eq!(prdt.dba, fake_bounce_dma as u32);
    }
}
