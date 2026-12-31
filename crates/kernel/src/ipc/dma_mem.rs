//! `DmaPool`- & `DmaMem`-Capabilities (`Phase B`, `[TD-31]` & `[TD-07]`).
//!
//! Alloziert genullte, physisch zusammenhängende `ZoneDma32`-Seiten (`< 4 GiB`, `Order 0..=10`),
//! trägt `iova == dma_phys` in die zugeordnete Ring-0-`VT-d`-Domäne ein und garantiert beim
//! Prozess-Exit, `Faulted` oder `OP_DMA_FREE` die strikt Use-After-Free-freie Teardown-Kette:
//!
//! 1. **`PCI COMMAND.BME = 0`** (stoppt aktive Bus-Master-DMA-Transaktionen des Controllers),
//! 2. **`vtd::unmap_domain_range` + synchroner `IOTLB`-Flush** (sperrt DMA-Übersetzung in Hardware),
//! 3. **User-PTE-Unmap** (via `unmap_all_dynamic` / `MEM_MAP_FLAG_UNMAP`),
//! 4. **`buddy::free_pages`** (erst jetzt sichere Rückgabe der Frames an `ZoneDma32`!).

use ferrum_common::uabi::{
    OP_DMA_ALLOC, OP_DMA_ALLOC_MAPPED, OP_DMA_FREE, OP_DMA_FREE_BY_ID, OP_DMA_QUERY,
};

use crate::mm::buddy::DMA32_LIMIT;
use crate::mm::sync::IrqSpinLock;
use crate::proc::handle::{Errno, HandleEntry, ProcessId, RIGHT_READ, RIGHT_WRITE};

/// Maximale Anzahl gleichzeitig aktiver `DmaMem`-Objekte im System (`xHCI+EHCI+OHCI+AHCI+NVMe`).
pub const MAX_DMA_MEM_OBJECTS: usize = 192;

/// Maximale Seitenanzahl pro einzelner `DmaMem`-Allokation (`Order 10` = `1024` Seiten = `4 MiB`).
pub const MAX_DMA_MEM_PAGES: usize = 1024;

/// Ein physisch zusammenhängender `ZoneDma32`-DMA-Puffer mit Besitz- & `VT-d`-Domänen-Bindung.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DmaMemObject {
    pub id: u32,
    pub owner: ProcessId,
    pub domain_id: u16,
    pub bdf: u16,
    pub phys_base: u64,
    pub user_vaddr: u64,
    pub page_count: usize,
    /// `true` für vorab vom Bootloader allozierte Handoff-Puffer (z. B. Audio-Ring/Song):
    /// dürfen beim Prozess-Teardown NICHT an Buddy freigegeben werden (Stufe-B-UEFI-Reclaim!).
    pub external_handoff: bool,
    pub active: bool,
}

/// Zentrale Verwaltung aller aktiven `DmaMem`-Capabilities.
pub struct DmaMemTable {
    slots: [DmaMemObject; MAX_DMA_MEM_OBJECTS],
    next_id: u32,
}

impl Default for DmaMemTable {
    fn default() -> Self {
        Self::new()
    }
}

impl DmaMemTable {
    pub const fn new() -> Self {
        Self {
            slots: [DmaMemObject {
                id: 0,
                owner: ProcessId::INVALID,
                domain_id: 0,
                bdf: 0,
                phys_base: 0,
                user_vaddr: 0,
                page_count: 0,
                external_handoff: false,
                active: false,
            }; MAX_DMA_MEM_OBJECTS],
            next_id: 1,
        }
    }

    /// Zählt alle aktuell von `owner` belegten `DmaMem`-Seiten.
    pub fn owner_pages(&self, owner: ProcessId) -> usize {
        self.slots
            .iter()
            .filter(|s| s.active && s.owner == owner)
            .map(|s| s.page_count)
            .sum()
    }

    /// Liefert schreibgeschützte Referenz auf ein aktives `DmaMemObject`.
    pub fn get(&self, dma_id: u32) -> Option<&DmaMemObject> {
        self.slots.iter().find(|s| s.active && s.id == dma_id)
    }

    /// Alloziert `page_count` physisch zusammenhängende `ZoneDma32`-Seiten (`< 4 GiB`)
    /// und trägt sie in die `VT-d`-Domäne ein (host-testbar über injizierte Callbacks!).
    #[allow(clippy::too_many_arguments)]
    pub fn alloc_with<FAlloc, FFree, FMapVtd>(
        &mut self,
        owner: ProcessId,
        domain_id: u16,
        bdf: u16,
        page_count: usize,
        max_pool_pages: usize,
        mut alloc_dma32: FAlloc,
        mut free_dma32: FFree,
        mut map_vtd: FMapVtd,
    ) -> Result<DmaMemObject, Errno>
    where
        FAlloc: FnMut(usize) -> Option<u64>,
        FFree: FnMut(u64, usize),
        FMapVtd: FnMut(u16, u64, usize) -> bool,
    {
        if page_count == 0
            || page_count > MAX_DMA_MEM_PAGES
            || self.owner_pages(owner).saturating_add(page_count) > max_pool_pages
        {
            return Err(Errno::InvalidArgs);
        }
        let slot_idx = self
            .slots
            .iter()
            .position(|s| !s.active)
            .ok_or(Errno::OutOfMemory)?;

        let phys_base = alloc_dma32(page_count).ok_or(Errno::OutOfMemory)?;
        // Harte 32-Bit-Trunkierungsgrenze: DMA-Puffer müssen strikt `< 4 GiB` liegen!
        let end = phys_base
            .checked_add((page_count as u64) * 4096)
            .ok_or(Errno::OutOfMemory)?;
        if phys_base == 0 || (phys_base & 0xFFF) != 0 || end > DMA32_LIMIT {
            free_dma32(phys_base, page_count);
            return Err(Errno::OutOfMemory);
        }

        if !map_vtd(domain_id, phys_base, page_count) {
            free_dma32(phys_base, page_count);
            return Err(Errno::OutOfMemory);
        }

        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let obj = DmaMemObject {
            id,
            owner,
            domain_id,
            bdf,
            phys_base,
            user_vaddr: 0,
            page_count,
            external_handoff: false,
            active: true,
        };
        self.slots[slot_idx] = obj;
        Ok(obj)
    }

    /// Registriert einen vorab vom Bootloader angelegten physischen Handoff-Puffer
    /// (z. B. HDA-PCM-Ring oder `Song` für `audio-drv.elf`) als `DmaMem`-Objekt.
    pub fn register_external_handoff(
        &mut self,
        owner: ProcessId,
        domain_id: u16,
        bdf: u16,
        phys_base: u64,
        page_count: usize,
    ) -> Result<u32, Errno> {
        if phys_base == 0 || (phys_base & 0xFFF) != 0 || page_count == 0 {
            return Err(Errno::InvalidArgs);
        }
        let slot_idx = self
            .slots
            .iter()
            .position(|s| !s.active)
            .ok_or(Errno::OutOfMemory)?;
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        self.slots[slot_idx] = DmaMemObject {
            id,
            owner,
            domain_id,
            bdf,
            phys_base,
            user_vaddr: 0,
            page_count,
            external_handoff: true,
            active: true,
        };
        Ok(id)
    }

    /// Speichert die zu einem `DmaMemObject` gemappte User-VA (für `OP_DMA_ALLOC_MAPPED`/`OP_DMA_FREE_BY_ID`).
    pub fn set_user_vaddr(&mut self, dma_id: u32, owner: ProcessId, va: u64) {
        if let Some(slot) = self
            .slots
            .iter_mut()
            .find(|s| s.active && s.id == dma_id && s.owner == owner)
        {
            slot.user_vaddr = va;
        }
    }

    /// Gibt eine einzelne `DmaMem`-Allokation in strikter Reihenfolge frei:
    /// `disable_bme` (optional) -> `unmap_vtd` (+ `IOTLB`-Flush) -> `free_dma32`.
    pub fn free_one_with<FUnmapVtd, FFree>(
        &mut self,
        owner: ProcessId,
        dma_id: u32,
        mut unmap_vtd: FUnmapVtd,
        mut free_dma32: FFree,
    ) -> Result<(), Errno>
    where
        FUnmapVtd: FnMut(u16, u64, usize),
        FFree: FnMut(u64, usize),
    {
        let slot = self
            .slots
            .iter_mut()
            .find(|s| s.active && s.id == dma_id && s.owner == owner)
            .ok_or(Errno::InvalidHandle)?;
        let obj = *slot;
        slot.active = false;
        unmap_vtd(obj.domain_id, obj.phys_base, obj.page_count);
        free_dma32(obj.phys_base, obj.page_count);
        Ok(())
    }

    /// Reißt sämtliche `DmaMem`-Allokationen eines beendeten oder gefaulteten Prozesses
    /// in der harten Sicherheitsreihenfolge ab:
    /// 1. `disable_bme(bdf)` für alle zugeordneten BDFs,
    /// 2. `unmap_vtd(domain_id, phys_base, page_count)` (inkl. `IOTLB`-Flush),
    /// 3. `free_dma32(phys_base, page_count)`.
    pub fn teardown_all_for_pid_with<FDisableBme, FUnmapVtd, FFree>(
        &mut self,
        dead_pid: ProcessId,
        mut disable_bme: FDisableBme,
        mut unmap_vtd: FUnmapVtd,
        mut free_dma32: FFree,
    ) -> usize
    where
        FDisableBme: FnMut(u16),
        FUnmapVtd: FnMut(u16, u64, usize),
        FFree: FnMut(u64, usize),
    {
        // Nur Slot-Indizes (`64 B` auf dem Stack statt `64 * 32 B = 2048 B`!).
        let mut indices = [0u8; MAX_DMA_MEM_OBJECTS];
        let mut count = 0usize;
        for (i, s) in self.slots.iter_mut().enumerate() {
            if s.active && s.owner == dead_pid {
                indices[count] = i as u8;
                count += 1;
                s.active = false;
            }
        }
        if count == 0 {
            return 0;
        }
        // Schritt 1: Bus-Master-Enable (`PCI COMMAND.BME = 0`) auf allen betroffenen BDFs abschalten!
        for &idx in &indices[..count] {
            let bdf = self.slots[idx as usize].bdf;
            if bdf != 0 {
                disable_bme(bdf);
            }
        }
        // Schritt 2: VT-d-Second-Level-PTEs entfernen + synchronen IOTLB-Flush erzwingen!
        for &idx in &indices[..count] {
            let s = self.slots[idx as usize];
            unmap_vtd(s.domain_id, s.phys_base, s.page_count);
        }
        // Schritt 3: Erst jetzt die physischen Frames an den `ZoneDma32`-Buddy zurückgeben
        // (externe Bootloader-Handoff-Puffer gehören Stufe-B-UEFI-Reclaim, nicht Buddy!).
        for &idx in &indices[..count] {
            let s = self.slots[idx as usize];
            if !s.external_handoff {
                free_dma32(s.phys_base, s.page_count);
            }
        }
        count
    }
}

/// Globale `DmaMem`-Tabelle des Kernels.
pub static DMA_MEM_TABLE: IrqSpinLock<DmaMemTable> = IrqSpinLock::new(DmaMemTable::new());

/// Schaltet `PCI COMMAND.BME` (Bit 2) für `bdf` im Bare-Metal-Kernel hart ab.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub(crate) fn hw_disable_pci_bme(bdf: u16) {
    use ferrum_common::PciConfigBus;
    let (bus, dev, func) = crate::ipc::pci_cap::decode_bdf(bdf);
    let mut pci = ferrum_hal::bus::pci::X86PortPciBus;
    let dword = pci.read_u32(bus, dev, func, 0x04);
    if dword != 0xFFFF_FFFF && (dword & (1 << 2)) != 0 {
        pci.write_u32(bus, dev, func, 0x04, dword & !(1 << 2));
    }
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
pub(crate) fn hw_disable_pci_bme(_bdf: u16) {}

/// Alloziert genullte `ZoneDma32`-Seiten im Bare-Metal-Kernel.
#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn hw_alloc_dma32_zeroed(pages: usize) -> Option<u64> {
    let phys = crate::mm::alloc_dma_pages(pages)?;
    let virt = crate::mm::phys_to_virt(phys) as *mut u8;
    unsafe { core::ptr::write_bytes(virt, 0, pages * 4096) };
    Some(phys)
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn hw_alloc_dma32_zeroed(_pages: usize) -> Option<u64> {
    None
}

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
fn hw_free_dma32(phys: u64, pages: usize) {
    crate::mm::free_pages(phys, pages);
}

#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
fn hw_free_dma32(_phys: u64, _pages: usize) {}

/// Behandelt `sys_call` auf ein `HandleEntry::DmaPool`-Handle (`OP_DMA_ALLOC`, `OP_DMA_FREE`).
pub fn dispatch_dma_pool(
    caller: ProcessId,
    domain_id: u16,
    bdf: u16,
    max_pages: u16,
    rights: u16,
    op_code: u16,
    words: [u64; 5],
) -> Result<[u64; 5], Errno> {
    match op_code {
        OP_DMA_ALLOC => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let pages = words[0] as usize;
            let obj = DMA_MEM_TABLE.lock().alloc_with(
                caller,
                domain_id,
                bdf,
                pages,
                max_pages as usize,
                hw_alloc_dma32_zeroed,
                hw_free_dma32,
                crate::mm::vtd::map_domain_range,
            )?;
            let handle = {
                let mut tbl = crate::proc::sched_proc::PROCESS_TABLE.lock();
                let p = tbl.get_mut(caller).ok_or(Errno::InvalidHandle)?;
                match p.handles.insert(HandleEntry::DmaMem {
                    dma_id: obj.id,
                    rights: RIGHT_READ | RIGHT_WRITE,
                }) {
                    Some(h) => h,
                    None => {
                        let _ = DMA_MEM_TABLE.lock().free_one_with(
                            caller,
                            obj.id,
                            crate::mm::vtd::unmap_domain_range,
                            hw_free_dma32,
                        );
                        return Err(Errno::OutOfMemory);
                    }
                }
            };
            Ok([
                handle as u64,
                obj.phys_base,
                obj.page_count as u64,
                obj.domain_id as u64,
                obj.id as u64,
            ])
        }
        OP_DMA_FREE => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let dma_handle = words[0] as u32;
            let dma_id = {
                let mut tbl = crate::proc::sched_proc::PROCESS_TABLE.lock();
                let p = tbl.get_mut(caller).ok_or(Errno::InvalidHandle)?;
                match p.handles.take(dma_handle) {
                    Some(HandleEntry::DmaMem { dma_id, .. }) => dma_id,
                    Some(other) => {
                        let _ = p.handles.insert_at(dma_handle, other);
                        return Err(Errno::InvalidHandle);
                    }
                    None => return Err(Errno::InvalidHandle),
                }
            };
            DMA_MEM_TABLE.lock().free_one_with(
                caller,
                dma_id,
                crate::mm::vtd::unmap_domain_range,
                hw_free_dma32,
            )?;
            Ok([1, 0, 0, 0, 0])
        }
        OP_DMA_ALLOC_MAPPED => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let pages = words[0] as usize;
            let obj = DMA_MEM_TABLE.lock().alloc_with(
                caller,
                domain_id,
                bdf,
                pages,
                max_pages as usize,
                hw_alloc_dma32_zeroed,
                hw_free_dma32,
                crate::mm::vtd::map_domain_range,
            )?;
            // Direkt in die User-`PML4` mappen ohne einen `HandleTable`-Slot zu verbrauchen!
            let max_pa = crate::mm::paging::detect_max_phys_bits();
            let mut backend = crate::proc::elf_cache::KernelFrameBackend;
            let map_res: Result<u64, Errno> = {
                let mut tbl = crate::proc::sched_proc::PROCESS_TABLE.lock();
                let p = tbl.get_mut(caller).ok_or(Errno::InvalidHandle)?;
                let vaddr = crate::ipc::shmem::choose_dyn_vaddr(&p.dyn_mappings, 0, pages)?;
                let pte_flags = crate::mm::paging::PTE_PRESENT
                    | crate::mm::paging::PTE_USER
                    | crate::mm::paging::PTE_WRITABLE
                    | crate::mm::paging::PTE_NX;
                for i in 0..pages {
                    let va = vaddr + (i as u64) * 4096;
                    let pa = obj.phys_base + (i as u64) * 4096;
                    if !crate::proc::table::map_user_4k(
                        p.pml4_phys,
                        va,
                        pa,
                        pte_flags,
                        max_pa,
                        &mut backend,
                    ) {
                        for j in 0..i {
                            let _ = crate::proc::table::unmap_user_4k(
                                p.pml4_phys,
                                vaddr + (j as u64) * 4096,
                                max_pa,
                                &backend,
                            );
                        }
                        return Err(Errno::OutOfMemory);
                    }
                    crate::arch::cpu_caps::tlb_flush_vaddr(p.pcid, va);
                }
                p.dyn_mappings.push(crate::proc::table::DynamicMapping {
                    vaddr,
                    page_count: pages,
                    writable: true,
                    kind: crate::proc::table::DynamicMappingKind::DmaBuffer,
                });
                Ok(vaddr)
            };
            let user_va = match map_res {
                Ok(va) => va,
                Err(e) => {
                    let _ = DMA_MEM_TABLE.lock().free_one_with(
                        caller,
                        obj.id,
                        crate::mm::vtd::unmap_domain_range,
                        hw_free_dma32,
                    );
                    return Err(e);
                }
            };
            DMA_MEM_TABLE.lock().set_user_vaddr(obj.id, caller, user_va);
            Ok([
                obj.id as u64,
                obj.phys_base,
                user_va,
                obj.page_count as u64,
                0,
            ])
        }
        OP_DMA_FREE_BY_ID => {
            if (rights & RIGHT_WRITE) == 0 {
                return Err(Errno::InvalidHandle);
            }
            let dma_id = words[0] as u32;
            let user_va = {
                let d = DMA_MEM_TABLE.lock();
                let obj = d.get(dma_id).ok_or(Errno::InvalidHandle)?;
                if obj.owner != caller {
                    return Err(Errno::InvalidHandle);
                }
                obj.user_vaddr
            };
            if user_va != 0 {
                let max_pa = crate::mm::paging::detect_max_phys_bits();
                let backend = crate::proc::elf_cache::KernelFrameBackend;
                let mut tbl = crate::proc::sched_proc::PROCESS_TABLE.lock();
                if let Some(p) = tbl.get_mut(caller) {
                    if let Some(pos) = p.dyn_mappings.iter().position(|dm| dm.vaddr == user_va) {
                        let dm = p.dyn_mappings.remove(pos);
                        for pg in 0..dm.page_count {
                            let va = dm.vaddr + (pg as u64) * 4096;
                            let _ = crate::proc::table::unmap_user_4k(
                                p.pml4_phys,
                                va,
                                max_pa,
                                &backend,
                            );
                            crate::arch::cpu_caps::tlb_flush_vaddr(p.pcid, va);
                        }
                    }
                }
            }
            DMA_MEM_TABLE.lock().free_one_with(
                caller,
                dma_id,
                crate::mm::vtd::unmap_domain_range,
                hw_free_dma32,
            )?;
            Ok([1, 0, 0, 0, 0])
        }
        _ => Err(Errno::InvalidArgs),
    }
}

/// Behandelt `sys_call` auf ein `HandleEntry::DmaMem`-Handle (`OP_DMA_QUERY`).
pub fn dispatch_dma_mem(dma_id: u32, rights: u16, op_code: u16) -> Result<[u64; 5], Errno> {
    if op_code != OP_DMA_QUERY {
        return Err(Errno::InvalidArgs);
    }
    if (rights & RIGHT_READ) == 0 {
        return Err(Errno::InvalidHandle);
    }
    let tbl = DMA_MEM_TABLE.lock();
    let obj = tbl.get(dma_id).ok_or(Errno::InvalidHandle)?;
    Ok([
        obj.phys_base,
        obj.page_count as u64,
        obj.domain_id as u64,
        obj.bdf as u64,
        0,
    ])
}

/// Räumt alle `DmaMem`-Allokationen eines beendeten oder gefaulteten Prozesses sicher ab.
pub fn teardown_all_for_pid(dead_pid: ProcessId) -> usize {
    DMA_MEM_TABLE.lock().teardown_all_for_pid_with(
        dead_pid,
        hw_disable_pci_bme,
        crate::mm::vtd::unmap_domain_range,
        hw_free_dma32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn dma_teardown_unmaps_iommu_before_returning_frames_to_zone_dma32() {
        let mut tbl = DmaMemTable::new();
        let drv = ProcessId::new(5, 3);
        let bdf = 0x00A0u16;
        let dom = crate::mm::vtd::VTD_DOMAIN_USB;

        // 1. Adresse >= 4 GiB (`ZoneNormal`) muss strikt abgelehnt werden!
        let mut freed_reject = Vec::new();
        let err = tbl.alloc_with(
            drv,
            dom,
            bdf,
            2,
            16,
            |_| Some(0x0000_0001_0000_0000), // 4 GiB -> verboten für DMA32!
            |p, n| freed_reject.push((p, n)),
            |_, _, _| true,
        );
        assert_eq!(err, Err(Errno::OutOfMemory));
        assert_eq!(freed_reject, alloc::vec![(0x0000_0001_0000_0000, 2)]);

        // 2. Gültige `ZoneDma32`-Allokation (`< 4 GiB`) wird in `VT-d`-Domäne eingetragen.
        let events = core::cell::RefCell::new(Vec::<&'static str>::new());
        let obj = tbl
            .alloc_with(
                drv,
                dom,
                bdf,
                4,
                16,
                |_| Some(0x0080_0000),
                |_, _| {},
                |d, p, n| {
                    assert_eq!(d, dom);
                    assert_eq!(p, 0x0080_0000);
                    assert_eq!(n, 4);
                    true
                },
            )
            .expect("dma32 alloc ok");
        assert!(obj.phys_base < DMA32_LIMIT);
        assert_eq!(tbl.owner_pages(drv), 4);

        // 3. Teardown-Reihenfolge strikt prüfen: `BME=0` -> `VT-d unmap` -> `buddy free`!
        let freed_count = tbl.teardown_all_for_pid_with(
            drv,
            |b| {
                assert_eq!(b, bdf);
                events.borrow_mut().push("bme_off");
            },
            |d, p, n| {
                assert_eq!((d, p, n), (dom, 0x0080_0000, 4));
                events.borrow_mut().push("vtd_unmap_iotlb");
            },
            |p, n| {
                assert_eq!((p, n), (0x0080_0000, 4));
                events.borrow_mut().push("buddy_free_dma32");
            },
        );
        assert_eq!(freed_count, 1);
        assert_eq!(
            *events.borrow(),
            alloc::vec!["bme_off", "vtd_unmap_iotlb", "buddy_free_dma32"]
        );
        assert_eq!(tbl.owner_pages(drv), 0);
    }
}
