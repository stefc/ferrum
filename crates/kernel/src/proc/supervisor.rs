//! Ring-0-Treiber-Supervisor für Microkernel `Phase B` (M12 Phase 4).
//!
//! Verwaltet die 4 logischen System-Treiber-Dienste (`usb-drv`, `storage-drv`, `vfs-server`,
//! `audio-drv`) über generationssichere Endpoint-Indirektion:
//! 1. Lädt beim Boot alle vorab in `BootInfo::boot_modules_addr` (`BootInfo` ABI v8) abgelegten
//!    Ed25519-signierten Treiber-ELFs einmalig in den [`VerifiedElfCache`] und gibt danach die
//!    `EfiLoaderData`-Seiten für Stufe-B-Reclaim frei.
//! 2. Fällt ein überwachter Server in `Faulted` oder unerwartetes `Dead`, schaltet der Supervisor
//!    sofort `PCI COMMAND.BME = 0` ab, maskiert dessen `IrqControl`-Vektoren, räumt alle
//!    `DmaMem`-Mappings + `VT-d`-SL-PTEs (`IOTLB`-Flush) ab, weckt wartende Clients mit
//!    `Err(Errno::PeerDead)` und startet den Treiber aus `VerifiedElfCache` mit frischer
//!    `ProcessId.generation` neu (inkl. Crash-Loop-Rate-Limit).

use ferrum_common::uabi::{
    CAP_CLOCK_PAGE, CAP_DRV_DMA_POOL, CAP_DRV_HEAP_POOL, CAP_DRV_HW_BASE, CAP_DRV_PEER_EP,
    CAP_DRV_PEER_SHMEM, CAP_DRV_SELF_EP, CAP_DRV_XFER_SHMEM, DRV_XFER_SHMEM_PAGES,
    OP_DRV_INJECT_FAULT_COMMON,
};

use crate::ipc::shmem::SHMEM_TABLE;
use crate::mm::sync::IrqSpinLock;
use crate::proc::elf_cache::{ElfObjectId, KernelFrameBackend};
use crate::proc::handle::{
    HandleEntry, HandleTable, KernelPageKind, MemObjectId, ProcessId, RIGHT_CALL, RIGHT_PULSE,
    RIGHT_READ, RIGHT_WRITE,
};
use crate::proc::table::{ProcessState, SpawnRequest, PROCESS_FLAG_DAEMON};

/// Anzahl überwachter System-Treiber-Dienste in Microkernel `Phase B`.
pub const MAX_SUPERVISED_SERVICES: usize = 4;

/// Maximale Anzahl gerätespezifischer Hardware-Capability-Slots (`CAP_DRV_HW_BASE..32`).
pub const MAX_SERVICE_HW_CAPS: usize = 12;

/// Maximale Anzahl automatischer Neustarts pro Dienst innerhalb von [`CRASH_LOOP_WINDOW_MS`].
pub const MAX_RESTARTS_IN_WINDOW: usize = 5;
/// Zeitfenster für die Crash-Loop-Bremse (`5.000 ms`).
pub const CRASH_LOOP_WINDOW_MS: u64 = 5_000;

/// Standard-Heap-Budget (in 4-KiB-Seiten) pro Ring-3-Treiber-Server.
pub const fn default_heap_pages_for(svc: ServiceId) -> u32 {
    match svc {
        ServiceId::Usb => 512,      // 2 MiB
        ServiceId::Storage => 1024, // 4 MiB
        ServiceId::Vfs => 3072,     // 12 MiB (inkl. 8-MiB-`cp`-Puffer + FAT32/exFAT-Caches)
        ServiceId::Audio => 256,    // 1 MiB
    }
}

/// Standard-`ZoneDma32`-Pool-Budget (in 4-KiB-Seiten) pro Ring-3-Treiber-Server (`vfs` = `0`!).
pub const fn default_dma_pages_for(svc: ServiceId) -> u16 {
    match svc {
        ServiceId::Usb => 512,     // 2 MiB ZoneDma32 (xHCI + EHCI + OHCI)
        ServiceId::Storage => 512, // 2 MiB ZoneDma32 (AHCI + NVMe)
        ServiceId::Vfs => 0,       // 0 Hardware-Capabilities!
        ServiceId::Audio => 512,   // 2 MiB ZoneDma32 (HDA BDL + Ring)
    }
}

/// Feste logische Dienst-IDs der 4 Ring-3-Treiber-Server.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceId {
    Usb = 0,
    Storage = 1,
    Vfs = 2,
    Audio = 3,
}

impl ServiceId {
    pub const ALL: [Self; MAX_SUPERVISED_SERVICES] =
        [Self::Usb, Self::Storage, Self::Vfs, Self::Audio];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Usb => "usb-drv",
            Self::Storage => "storage-drv",
            Self::Vfs => "vfs-server",
            Self::Audio => "audio-drv",
        }
    }

    pub const fn elf_filename(self) -> &'static str {
        match self {
            Self::Usb => "usb-drv.elf",
            Self::Storage => "storage-drv.elf",
            Self::Vfs => "vfs-server.elf",
            Self::Audio => "audio-drv.elf",
        }
    }

    pub fn from_filename(name: &str) -> Option<Self> {
        match name {
            "usb-drv.elf" => Some(Self::Usb),
            "storage-drv.elf" => Some(Self::Storage),
            "vfs-server.elf" => Some(Self::Vfs),
            "audio-drv.elf" => Some(Self::Audio),
            _ => None,
        }
    }

    pub fn from_cli_name(name: &str) -> Option<Self> {
        match name {
            "usb" | "usb-drv" => Some(Self::Usb),
            "storage" | "storage-drv" => Some(Self::Storage),
            "vfs" | "vfs-server" => Some(Self::Vfs),
            "audio" | "audio-drv" => Some(Self::Audio),
            _ => None,
        }
    }
}

/// Zustand eines einzelnen überwachten Ring-3-Treiber-Dienstes.
#[derive(Clone, Copy, Debug)]
pub struct SupervisedServiceSlot {
    pub id: ServiceId,
    pub elf_id: ElfObjectId,
    pub current_pid: ProcessId,
    pub vtd_domain: u16,
    pub primary_bdf: u16,
    pub xfer_shmem: MemObjectId,
    pub peer_shmem: MemObjectId,
    pub peer_service: Option<ServiceId>,
    pub hw_caps: [HandleEntry; MAX_SERVICE_HW_CAPS],
    pub hw_cap_count: usize,
    pub live_process: bool,
    pub restart_count: u32,
    pub crash_loop_tripped: bool,
    pub last_fault_vec: u8,
    pub last_fault_cr2: u64,
    crash_times_ms: [u64; MAX_RESTARTS_IN_WINDOW],
    crash_ring_head: usize,
}

impl SupervisedServiceSlot {
    pub const fn new(id: ServiceId, vtd_domain: u16) -> Self {
        Self {
            id,
            elf_id: ElfObjectId(0),
            current_pid: ProcessId::INVALID,
            vtd_domain,
            primary_bdf: 0,
            xfer_shmem: MemObjectId(0),
            peer_shmem: MemObjectId(0),
            peer_service: None,
            hw_caps: [HandleEntry::Empty; MAX_SERVICE_HW_CAPS],
            hw_cap_count: 0,
            live_process: false,
            restart_count: 0,
            crash_loop_tripped: false,
            last_fault_vec: 0,
            last_fault_cr2: 0,
            crash_times_ms: [0; MAX_RESTARTS_IN_WINDOW],
            crash_ring_head: 0,
        }
    }

    /// Iteriert über alle an diesen Dienst delegierten `PciDevice`-BDFs (`bdf != 0`).
    pub fn for_each_pci_bdf<F: FnMut(u16)>(&self, mut f: F) {
        for cap in self.hw_caps.iter().take(self.hw_cap_count) {
            if let HandleEntry::PciDevice { bdf, .. } = *cap {
                if bdf != 0 {
                    f(bdf);
                }
            }
        }
    }
}

/// Ergebnis eines Supervisor-Fault-Recovery-Durchlaufs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryOutcome {
    Respawned {
        service: ServiceId,
        old_pid: ProcessId,
        new_pid: ProcessId,
        restart_count: u32,
    },
    CrashLoopHalted {
        service: ServiceId,
        old_pid: ProcessId,
    },
    NotSupervised,
}

/// Zentrale Ring-0-Supervisor-Tabelle für alle 4 Treiber-Server.
pub struct SupervisorTable {
    slots: [SupervisedServiceSlot; MAX_SUPERVISED_SERVICES],
}

impl Default for SupervisorTable {
    fn default() -> Self {
        Self::new()
    }
}

impl SupervisorTable {
    pub const fn new() -> Self {
        Self {
            slots: [
                SupervisedServiceSlot::new(ServiceId::Usb, crate::mm::vtd::VTD_DOMAIN_USB),
                SupervisedServiceSlot::new(ServiceId::Storage, crate::mm::vtd::VTD_DOMAIN_STORAGE),
                SupervisedServiceSlot::new(ServiceId::Vfs, 0),
                SupervisedServiceSlot::new(ServiceId::Audio, crate::mm::vtd::VTD_DOMAIN_AUDIO),
            ],
        }
    }

    pub fn slot(&self, id: ServiceId) -> SupervisedServiceSlot {
        self.slots[id.index()]
    }

    pub fn register_verified_elf(&mut self, id: ServiceId, elf_id: ElfObjectId) {
        let slot = &mut self.slots[id.index()];
        slot.elf_id = elf_id;
        if !slot.current_pid.is_valid() {
            slot.current_pid = ProcessId::new((100 + id.index()) as u16, 1);
        }
    }

    pub fn bind_pid(&mut self, id: ServiceId, pid: ProcessId) {
        self.slots[id.index()].current_pid = pid;
    }

    pub fn set_live_pid(&mut self, id: ServiceId, pid: ProcessId) {
        let slot = &mut self.slots[id.index()];
        slot.current_pid = pid;
        slot.live_process = pid.is_valid();
    }

    pub fn configure_shmem(
        &mut self,
        id: ServiceId,
        xfer_shmem: MemObjectId,
        peer_shmem: MemObjectId,
        peer_service: Option<ServiceId>,
    ) {
        let slot = &mut self.slots[id.index()];
        slot.xfer_shmem = xfer_shmem;
        slot.peer_shmem = peer_shmem;
        slot.peer_service = peer_service;
    }

    pub fn clear_hw_caps(&mut self, id: ServiceId) {
        let slot = &mut self.slots[id.index()];
        slot.hw_caps = [HandleEntry::Empty; MAX_SERVICE_HW_CAPS];
        slot.hw_cap_count = 0;
        slot.primary_bdf = 0;
    }

    pub fn push_hw_cap(&mut self, id: ServiceId, entry: HandleEntry) -> Option<u32> {
        let slot = &mut self.slots[id.index()];
        if slot.hw_cap_count >= MAX_SERVICE_HW_CAPS {
            return None;
        }
        if slot.primary_bdf == 0 {
            if let HandleEntry::PciDevice { bdf, .. } = entry {
                slot.primary_bdf = bdf;
            }
        }
        let idx = slot.hw_cap_count;
        slot.hw_caps[idx] = entry;
        slot.hw_cap_count += 1;
        Some(CAP_DRV_HW_BASE + idx as u32)
    }

    pub fn find_by_pid(&self, pid: ProcessId) -> Option<ServiceId> {
        if !pid.is_valid() {
            return None;
        }
        self.slots
            .iter()
            .find(|s| s.current_pid == pid)
            .map(|s| s.id)
    }

    /// Führt den vollständigen Fault-Recovery-Zyklus für einen abgestürzten Dienst aus (host-testbar):
    /// 1. `teardown_hw_and_dma(old_pid)` (`BME = 0` → `IrqControl`-Mask → `VT-d`-Unmap + `IOTLB`-Flush),
    /// 2. `wake_clients_peerdead(old_pid)`,
    /// 3. Crash-Loop-Rate-Limit prüfen (`MAX_RESTARTS_IN_WINDOW` in `CRASH_LOOP_WINDOW_MS`),
    /// 4. `respawn_from_cache(service, elf_id)` → neue `ProcessId` mit frischer Generation!
    #[allow(clippy::too_many_arguments)]
    pub fn handle_fault_with<FTeardown, FWake, FRespawn>(
        &mut self,
        faulted_pid: ProcessId,
        fault_vec: u8,
        fault_cr2: u64,
        now_ms: u64,
        mut teardown_hw_and_dma: FTeardown,
        mut wake_clients_peerdead: FWake,
        mut respawn_from_cache: FRespawn,
    ) -> RecoveryOutcome
    where
        FTeardown: FnMut(ProcessId),
        FWake: FnMut(ProcessId),
        FRespawn: FnMut(ServiceId, ElfObjectId) -> Option<ProcessId>,
    {
        let Some(svc) = self.find_by_pid(faulted_pid) else {
            return RecoveryOutcome::NotSupervised;
        };

        // 1. Hardware-DMA/IRQ-Teardown + 2. Wartende Clients mit `PeerDead` wecken.
        teardown_hw_and_dma(faulted_pid);
        wake_clients_peerdead(faulted_pid);

        let slot = &mut self.slots[svc.index()];
        slot.last_fault_vec = fault_vec;
        slot.last_fault_cr2 = fault_cr2;
        slot.current_pid = ProcessId::INVALID;

        // 3. Crash-Loop-Bremse prüfen (zählen, wie viele Abstürze im aktuellen Fenster liegen).
        let oldest = slot.crash_times_ms[slot.crash_ring_head];
        let recent_full = oldest != 0 && now_ms.saturating_sub(oldest) < CRASH_LOOP_WINDOW_MS;
        slot.crash_times_ms[slot.crash_ring_head] = now_ms.max(1);
        slot.crash_ring_head = (slot.crash_ring_head + 1) % MAX_RESTARTS_IN_WINDOW;

        if recent_full || !slot.elf_id.is_valid() {
            slot.crash_loop_tripped = true;
            return RecoveryOutcome::CrashLoopHalted {
                service: svc,
                old_pid: faulted_pid,
            };
        }

        // 4. Sofortiger Neustart aus `VerifiedElfCache` (im RAM gepinnt!).
        if let Some(new_pid) = respawn_from_cache(svc, slot.elf_id) {
            slot.current_pid = new_pid;
            slot.restart_count = slot.restart_count.saturating_add(1);
            RecoveryOutcome::Respawned {
                service: svc,
                old_pid: faulted_pid,
                new_pid,
                restart_count: slot.restart_count,
            }
        } else {
            RecoveryOutcome::CrashLoopHalted {
                service: svc,
                old_pid: faulted_pid,
            }
        }
    }

    pub fn snapshot(&self) -> [SupervisedServiceSlot; MAX_SUPERVISED_SERVICES] {
        self.slots
    }
}

/// Globale Supervisor-Instanz des Kernels.
pub static SUPERVISOR: IrqSpinLock<SupervisorTable> = IrqSpinLock::new(SupervisorTable::new());

/// Liest alle in `BootInfo::boot_modules_addr` vorgeladenen Treiber-ELFs (`BootInfo` ABI v8),
/// verifiziert sie einmalig per Ed25519 + `W^X` in `VerifiedElfCache`, registriert sie im
/// Supervisor und gibt den physischen Boot-Modul-Puffer für Stufe-B-Reclaim frei.
pub fn ingest_boot_modules(boot_info: &ferrum_common::BootInfo) -> usize {
    use ferrum_common::boot_mod::{BootModuleDesc, BootModuleTableHeader, MAX_BOOT_MODULES};

    if boot_info.boot_modules_addr == 0
        || boot_info.boot_modules_bytes < core::mem::size_of::<BootModuleTableHeader>() as u64
    {
        crate::mm::reclaim::release_boot_modules_for_reclaim();
        return 0;
    }

    let hdr_virt = crate::mm::phys_to_virt(boot_info.boot_modules_addr);
    let hdr = unsafe { *(hdr_virt as *const BootModuleTableHeader) };
    if !hdr.is_valid() {
        crate::mm::reclaim::release_boot_modules_for_reclaim();
        return 0;
    }

    crate::fs::record_boot_esp_hint(hdr.boot_part_guid, hdr.boot_part_start_lba);
    if hdr.has_boot_part_guid() || hdr.boot_part_start_lba != 0 {
        let g = hdr.boot_part_guid;
        let msg = alloc::format!(
            "[BOOTMOD] boot_part lba={} guid={:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}\n",
            hdr.boot_part_start_lba,
            g[3], g[2], g[1], g[0], g[5], g[4], g[7], g[6], g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15]
        );
        crate::platform::serial_write_str(&msg);
    }

    let count = (hdr.count as usize).min(MAX_BOOT_MODULES);
    let desc_base =
        (hdr_virt + core::mem::size_of::<BootModuleTableHeader>()) as *const BootModuleDesc;
    let mut verified = 0usize;

    for i in 0..count {
        let desc = unsafe { *desc_base.add(i) };
        if (desc.flags & ferrum_common::boot_mod::BOOT_MOD_FLAG_DRIVER) == 0 {
            continue;
        }
        if desc.data_phys == 0 || desc.data_len < 64 {
            continue;
        }
        let name = desc.name_str();
        let Some(svc) = ServiceId::from_filename(name) else {
            continue;
        };
        let data_virt = crate::mm::phys_to_virt(desc.data_phys) as *const u8;
        let bytes = unsafe { core::slice::from_raw_parts(data_virt, desc.data_len as usize) };
        if let Ok(elf_id) = crate::proc::elf_cache::verify_and_cache_elf(
            bytes,
            &ferrum_common::EMBEDDED_USER_ELF_SIGNING_PUBKEY,
            ferrum_common::uelf::DEFAULT_USER_ELF_KEY_ID,
        ) {
            SUPERVISOR.lock().register_verified_elf(svc, elf_id);
            verified += 1;
            crate::platform::serial_write_str("[BOOTMOD] verified ");
            crate::platform::serial_write_str(name);
            crate::platform::serial_write_str(" -> supervisor slot ready\n");
        }
    }

    // Vorgeladene FGF-v1.0-Fonts (`jetbrains-mono.fgf`, `boot.fgf`) vor dem Reclaim in den
    // Kernel-Heap (`GLOBAL_FONT_SET`) übernehmen (`0` Ring-0-Dateisystemcode!).
    let _ = crate::graphics::fgf_cache::ingest_boot_fonts(boot_info);

    // Alle Treiber-ELFs und FGF-Fonts sind jetzt im RAM gepinnt -> Rohblock freigeben!
    crate::mm::reclaim::release_boot_modules_for_reclaim();
    verified
}

/// Optionale Re-Init-Hooks nach einem Live-Supervisor-Respawn (z. B. USB/Storage/VFS-Rebind).
type PostRespawnHookFn = fn(ServiceId);
static POST_RESPAWN_HOOK: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Registriert einen optionalen Callback nach erfolgreichem Live-Respawn eines Ring-3-Treibers.
pub fn register_post_respawn_hook(hook: PostRespawnHookFn) {
    POST_RESPAWN_HOOK.store(hook as usize, core::sync::atomic::Ordering::Release);
}

/// Legt bei Bedarf die gemeinsamen `64-KiB`-`SharedMem`-Transferfenster für alle 4 Treiber-Server an.
pub fn ensure_service_shmems() {
    let mut supv = SUPERVISOR.lock();
    let mut shmem = SHMEM_TABLE.lock();
    let mut backend = KernelFrameBackend;

    // 1. Pro-Dienst Kernel↔Treiber-Transferfenster (`64 KiB` = 16 Seiten).
    for svc in ServiceId::ALL {
        let cur = supv.slot(svc).xfer_shmem;
        if cur.0 == 0 {
            if let Ok(mid) = shmem.create(DRV_XFER_SHMEM_PAGES, &mut backend) {
                supv.slots[svc.index()].xfer_shmem = mid;
            }
        }
    }

    // 2. Geteiltes `64-KiB`-Peer-Transferfenster:
    //    - `storage-drv` <-> `usb-drv` (USB-BOT-Bulk-Daten)
    //    - `vfs-server` <-> `storage-drv` (Block-Extent-Bursts bis 64 KiB)
    let usb_peer = supv.slot(ServiceId::Usb).peer_shmem;
    let usb_storage_mem = if usb_peer.0 != 0 {
        usb_peer
    } else {
        shmem
            .create(DRV_XFER_SHMEM_PAGES, &mut backend)
            .unwrap_or(MemObjectId(0))
    };
    let vfs_peer = supv.slot(ServiceId::Vfs).peer_shmem;
    let storage_vfs_mem = if vfs_peer.0 != 0 {
        vfs_peer
    } else {
        shmem
            .create(DRV_XFER_SHMEM_PAGES, &mut backend)
            .unwrap_or(MemObjectId(0))
    };

    supv.slots[ServiceId::Usb.index()].peer_shmem = usb_storage_mem;
    supv.slots[ServiceId::Usb.index()].peer_service = None;

    supv.slots[ServiceId::Storage.index()].peer_shmem = storage_vfs_mem;
    supv.slots[ServiceId::Storage.index()].peer_service = Some(ServiceId::Usb);

    supv.slots[ServiceId::Vfs.index()].peer_shmem = storage_vfs_mem;
    supv.slots[ServiceId::Vfs.index()].peer_service = Some(ServiceId::Storage);

    supv.slots[ServiceId::Audio.index()].peer_shmem = MemObjectId(0);
    supv.slots[ServiceId::Audio.index()].peer_service = None;
}

/// Installiert alle Standard- und Hardware-Capabilities eines gespawnten Treiber-Daemons.
fn install_service_handles(
    handles: &mut HandleTable,
    svc: ServiceId,
    self_pid: ProcessId,
    slot: &SupervisedServiceSlot,
    peer_pid: Option<ProcessId>,
    usb_storage_shmem: MemObjectId,
) {
    // 1. Zero-Syscall-ClockPage (Read-Only)
    let _ = handles.insert_at(
        CAP_CLOCK_PAGE,
        HandleEntry::ReadOnlyKernelPage {
            kind: KernelPageKind::ClockPage,
            rights: RIGHT_READ,
        },
    );
    // 1b. Self-Endpoint (`RIGHT_PULSE`) für `O(1)`-IRQ-Pulse-Binding (`OP_IRQ_BIND_PULSE`)
    if svc == ServiceId::Usb {
        let _ = handles.insert_at(
            CAP_DRV_SELF_EP,
            HandleEntry::Endpoint {
                target: self_pid,
                rights: RIGHT_PULSE,
            },
        );
    }
    // 2. Kontingentierter Ring-3-Heap (`HeapPool`)
    let _ = handles.insert_at(
        CAP_DRV_HEAP_POOL,
        HandleEntry::HeapPool {
            max_pages: default_heap_pages_for(svc),
            rights: RIGHT_CALL | RIGHT_READ | RIGHT_WRITE,
        },
    );
    // 3. `DmaPool` in eigener `VT-d`-Domäne (`vfs-server` erhält STRIKT KEIN `DmaPool`!)
    let dma_pages = default_dma_pages_for(svc);
    if dma_pages > 0 && slot.vtd_domain != 0 {
        let _ = handles.insert_at(
            CAP_DRV_DMA_POOL,
            HandleEntry::DmaPool {
                domain_id: slot.vtd_domain,
                bdf: slot.primary_bdf,
                max_pages: dma_pages,
                rights: RIGHT_CALL | RIGHT_READ | RIGHT_WRITE,
            },
        );
    }
    // 4. Kernel↔Treiber-Transferfenster (`64 KiB` `SharedMem`)
    if slot.xfer_shmem.0 != 0 {
        let _ = handles.insert_at(
            CAP_DRV_XFER_SHMEM,
            HandleEntry::SharedMem {
                mem_id: slot.xfer_shmem,
                rights: RIGHT_READ | RIGHT_WRITE,
            },
        );
    }
    // 5. Peer-`SharedMem` (`vfs <-> storage` bzw. `usb <-> storage`)
    if slot.peer_shmem.0 != 0 {
        let _ = handles.insert_at(
            CAP_DRV_PEER_SHMEM,
            HandleEntry::SharedMem {
                mem_id: slot.peer_shmem,
                rights: RIGHT_READ | RIGHT_WRITE,
            },
        );
    }
    // 6. Peer-`Endpoint` (`storage -> usb` oder `vfs -> storage`)
    if let Some(ppid) = peer_pid {
        let _ = handles.insert_at(
            CAP_DRV_PEER_EP,
            HandleEntry::Endpoint {
                target: ppid,
                rights: RIGHT_CALL | RIGHT_PULSE,
            },
        );
    }
    // Zusatz-Slot `14` für `storage-drv`: zweites Peer-SharedMem zu `usb-drv`!
    if svc == ServiceId::Storage && usb_storage_shmem.0 != 0 {
        let _ = handles.insert_at(
            14,
            HandleEntry::SharedMem {
                mem_id: usb_storage_shmem,
                rights: RIGHT_READ | RIGHT_WRITE,
            },
        );
    }
    // 7. Hardware-Capabilities (`PciDevice`, `DeviceMmio`, `IrqControl`) — bei `vfs` immer 0!
    if svc != ServiceId::Vfs {
        for (i, &cap) in slot.hw_caps.iter().enumerate().take(slot.hw_cap_count) {
            let _ = handles.insert_at(CAP_DRV_HW_BASE + i as u32, cap);
        }
    }
}

/// Spawnt einen echten Ring-3-Treiber-Daemon (`PROCESS_FLAG_DAEMON`) aus `VerifiedElfCache`,
/// delegiert alle konfigurierten Capabilities (`ClockPage`, `HeapPool`, `DmaPool`, `SharedMem`,
/// Peer-`Endpoint` und `hw_caps`) und startet ihn bis zum ersten `RecvBlocked`.
pub fn spawn_and_start_service(svc: ServiceId) -> Option<ProcessId> {
    ensure_service_shmems();
    let slot = SUPERVISOR.lock().slot(svc);
    if !slot.elf_id.is_valid() {
        return None;
    }
    let elf_arc = crate::proc::elf_cache::lookup_verified_elf(slot.elf_id)?;
    let peer_pid = slot
        .peer_service
        .map(|ps| SUPERVISOR.lock().slot(ps).current_pid)
        .filter(|p| p.is_valid());
    let usb_storage_shmem = if svc == ServiceId::Storage {
        SUPERVISOR.lock().slot(ServiceId::Usb).peer_shmem
    } else {
        MemObjectId(0)
    };

    let pid = {
        let mut tbl = crate::proc::sched_proc::PROCESS_TABLE.lock();
        let mut backend = KernelFrameBackend;
        let pid = tbl
            .spawn(
                SpawnRequest {
                    elf: elf_arc,
                    applet_idx: 0,
                    base_priority: 24,
                    stack_pages_override: Some(12), // 48 KiB User-Stack für tiefe HAL-Aufrufe
                    supervisor: None,
                    has_supervisor_ctrl: true,
                },
                &mut backend,
            )
            .ok()?;

        if let Some(p) = tbl.get_mut(pid) {
            p.flags |= PROCESS_FLAG_DAEMON;
            install_service_handles(&mut p.handles, svc, pid, &slot, peer_pid, usb_storage_shmem);
        }
        pid
    };

    SUPERVISOR.lock().set_live_pid(svc, pid);
    rebind_downstream_endpoints(svc, pid);

    // Bis zum initialen `sys_recv` hochlaufen lassen (endet sauber in `RecvBlocked`).
    let _ = crate::proc::sched_proc::run_process_sync(pid);
    let is_waiting = crate::proc::sched_proc::PROCESS_TABLE
        .lock()
        .get(pid)
        .map(|p| p.state == ProcessState::RecvBlocked)
        .unwrap_or(false);
    if !is_waiting {
        return None;
    }
    Some(pid)
}

/// Aktualisiert nach einem Spawn/Respawn von `svc` alle abwärtsgerichteten Peer-`Endpoint`-Handles
/// (`usb -> storage`, `storage -> vfs`), damit laufende Nachbar-Server sofort die neue Generation sehen.
pub fn rebind_downstream_endpoints(svc: ServiceId, new_pid: ProcessId) {
    let downstream = match svc {
        ServiceId::Usb => Some(ServiceId::Storage),
        ServiceId::Storage => Some(ServiceId::Vfs),
        ServiceId::Vfs | ServiceId::Audio => None,
    };
    let Some(ds) = downstream else {
        return;
    };
    let ds_pid = SUPERVISOR.lock().slot(ds).current_pid;
    if !ds_pid.is_valid() {
        return;
    }
    let mut tbl = crate::proc::sched_proc::PROCESS_TABLE.lock();
    if let Some(p) = tbl.get_mut(ds_pid) {
        p.handles.slots[CAP_DRV_PEER_EP as usize] = HandleEntry::Endpoint {
            target: new_pid,
            rights: RIGHT_CALL | RIGHT_PULSE,
        };
    }
}

/// Führt den vollständigen Supervisor-Recovery-Zyklus nach einem echten Ring-3-Fault aus:
/// Teardown von `DMA`/`VT-d`/`IRQ` & altem Prozess-Slot, Respawn aus `VerifiedElfCache` und
/// Aufruf des registrierten Post-Respawn-Hooks.
pub fn recover_faulted_service(
    _svc: ServiceId,
    faulted_pid: ProcessId,
    fault_vec: u8,
    fault_cr2: u64,
    now_ms: u64,
) -> RecoveryOutcome {
    let outcome = {
        let mut supv = SUPERVISOR.lock();
        if let Some(svc) = supv.find_by_pid(faulted_pid) {
            supv.slot(svc)
                .for_each_pci_bdf(crate::ipc::dma_mem::hw_disable_pci_bme);
        }
        supv.handle_fault_with(
            faulted_pid,
            fault_vec,
            fault_cr2,
            now_ms,
            |pid| {
                crate::ipc::dma_mem::teardown_all_for_pid(pid);
                crate::ipc::irq_ctrl::mask_and_unbind_all_for_pid(pid);
                let mut tbl = crate::proc::sched_proc::PROCESS_TABLE.lock();
                tbl.wake_peers_on_death(pid);
                if tbl.get(pid).is_some() {
                    let mut backend = KernelFrameBackend;
                    tbl.teardown_slot(pid.slot as usize, &mut backend);
                }
            },
            |_pid| {},
            |service, elf_id| {
                if elf_id.is_valid() {
                    // Platzhalter-PID, wird sofort außerhalb des Supervisor-Locks durch echten Spawn ersetzt.
                    let next_gen = faulted_pid.generation.wrapping_add(1).max(1);
                    Some(ProcessId::new((100 + service.index()) as u16, next_gen))
                } else {
                    None
                }
            },
        )
    };

    let final_outcome = match outcome {
        RecoveryOutcome::Respawned {
            service,
            old_pid,
            restart_count,
            ..
        } => {
            // Echten neuen Ring-3-Treiber-Prozess aus `VerifiedElfCache` starten!
            let was_live = old_pid.slot < crate::proc::table::MAX_PROCESSES as u16;
            if was_live {
                if let Some(new_pid) = spawn_and_start_service(service) {
                    let hook_ptr = POST_RESPAWN_HOOK.load(core::sync::atomic::Ordering::Acquire);
                    if hook_ptr != 0 {
                        let hook: PostRespawnHookFn = unsafe { core::mem::transmute(hook_ptr) };
                        hook(service);
                    }
                    RecoveryOutcome::Respawned {
                        service,
                        old_pid,
                        new_pid,
                        restart_count,
                    }
                } else {
                    RecoveryOutcome::CrashLoopHalted { service, old_pid }
                }
            } else {
                outcome
            }
        }
        other => other,
    };

    log_recovery_outcome(final_outcome);
    final_outcome
}

fn log_recovery_outcome(outcome: RecoveryOutcome) {
    match outcome {
        RecoveryOutcome::Respawned {
            service,
            restart_count,
            ..
        } => {
            crate::platform::serial_write_str("[SUPV-RESTART] ");
            crate::platform::serial_write_str(service.name());
            crate::platform::serial_write_str(" recovered (restarts=");
            let mut buf = [0u8; 16];
            let mut n = restart_count;
            let mut idx = buf.len();
            if n == 0 {
                idx -= 1;
                buf[idx] = b'0';
            } else {
                while n > 0 && idx > 0 {
                    idx -= 1;
                    buf[idx] = b'0' + (n % 10) as u8;
                    n /= 10;
                }
            }
            if let Ok(s) = core::str::from_utf8(&buf[idx..]) {
                crate::platform::serial_write_str(s);
            }
            crate::platform::serial_write_str(")\n");
        }
        RecoveryOutcome::CrashLoopHalted { service, .. } => {
            crate::platform::serial_write_str("[SUPV-HALT] ");
            crate::platform::serial_write_str(service.name());
            crate::platform::serial_write_str(" crash-loop halted\n");
        }
        RecoveryOutcome::NotSupervised => {}
    }
}

/// Provoziert für `drvkill <usb|storage|vfs|audio>` einen gezielten **echten** Ring-3-Treiber-Fault
/// (`OP_DRV_INJECT_FAULT_COMMON` -> Null-Deref -> `#PF` in CPL=3!) und durchläuft die vollständige
/// Supervisor-Recovery-Kette (`DMA/VT-d/IRQ-Teardown` -> `PeerDead` -> Respawn aus `VerifiedElfCache`).
pub fn inject_driver_fault_and_recover(svc: ServiceId, now_ms: u64) -> RecoveryOutcome {
    let slot = SUPERVISOR.lock().slot(svc);
    let old_pid = slot.current_pid;
    if !old_pid.is_valid() {
        return RecoveryOutcome::NotSupervised;
    }

    if slot.live_process {
        // Echten Ring-3-Prozess per `OP_DRV_INJECT_FAULT_COMMON` in einen echten `#PF` treiben!
        // `call_service_words` erkennt `Ring3RunOutcome::Faulted` und ruft automatisch
        // `recover_faulted_service(...)` auf.
        let before_restarts = slot.restart_count;
        let _ = crate::ipc::driver_rpc::call_service_words(svc, OP_DRV_INJECT_FAULT_COMMON, [0; 5]);
        let after = SUPERVISOR.lock().slot(svc);
        if after.crash_loop_tripped {
            return RecoveryOutcome::CrashLoopHalted {
                service: svc,
                old_pid,
            };
        }
        if after.restart_count > before_restarts && after.current_pid.is_valid() {
            return RecoveryOutcome::Respawned {
                service: svc,
                old_pid,
                new_pid: after.current_pid,
                restart_count: after.restart_count,
            };
        }
        return RecoveryOutcome::CrashLoopHalted {
            service: svc,
            old_pid,
        };
    }

    // Fallback für noch nicht live gestartete Platzhalter-Slots (z. B. frühe Tests).
    recover_faulted_service(svc, old_pid, 14, 0, now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn faulted_driver_disables_bme_flushes_vtd_wakes_clients_peerdead_and_respawns() {
        let mut sup = SupervisorTable::new();
        let elf_id = ElfObjectId(7);
        sup.register_verified_elf(ServiceId::Usb, elf_id);

        let initial_pid = ProcessId::new(3, 1);
        sup.bind_pid(ServiceId::Usb, initial_pid);

        let steps = core::cell::RefCell::new(Vec::<&'static str>::new());
        let outcome = sup.handle_fault_with(
            initial_pid,
            14,
            0x0,
            1_000,
            |p| {
                assert_eq!(p, initial_pid);
                steps.borrow_mut().push("bme_off_irq_mask_vtd_flush");
            },
            |p| {
                assert_eq!(p, initial_pid);
                steps.borrow_mut().push("wake_clients_peerdead");
            },
            |svc, eid| {
                assert_eq!(svc, ServiceId::Usb);
                assert_eq!(eid, elf_id);
                steps.borrow_mut().push("respawn_from_cache");
                Some(ProcessId::new(3, 2))
            },
        );
        assert_eq!(
            *steps.borrow(),
            alloc::vec![
                "bme_off_irq_mask_vtd_flush",
                "wake_clients_peerdead",
                "respawn_from_cache"
            ]
        );
        assert_eq!(
            outcome,
            RecoveryOutcome::Respawned {
                service: ServiceId::Usb,
                old_pid: ProcessId::new(3, 1),
                new_pid: ProcessId::new(3, 2),
                restart_count: 1,
            }
        );

        // Crash-Loop-Bremse: 5 weitere Abstürze innerhalb von 5000 ms lösen `CrashLoopHalted` aus!
        let mut cur = ProcessId::new(3, 2);
        let mut halted = false;
        for i in 0..MAX_RESTARTS_IN_WINDOW {
            let res = sup.handle_fault_with(
                cur,
                14,
                0x0,
                1_100 + (i as u64) * 100,
                |_| {},
                |_| {},
                |_, _| Some(ProcessId::new(3, cur.generation + 1)),
            );
            match res {
                RecoveryOutcome::Respawned { new_pid, .. } => cur = new_pid,
                RecoveryOutcome::CrashLoopHalted { service, .. } => {
                    assert_eq!(service, ServiceId::Usb);
                    halted = true;
                    break;
                }
                RecoveryOutcome::NotSupervised => panic!("muss ueberwacht sein"),
            }
        }
        assert!(halted, "Crash-Loop-Bremse muss bei >= 5 Crashes/5s greifen");
        assert!(sup.slot(ServiceId::Usb).crash_loop_tripped);
    }

    #[test]
    fn usb_driver_receives_self_endpoint_with_right_pulse_only() {
        let mut sup = SupervisorTable::new();
        sup.configure_shmem(ServiceId::Usb, MemObjectId(1), MemObjectId(2), None);
        sup.configure_shmem(
            ServiceId::Storage,
            MemObjectId(3),
            MemObjectId(4),
            Some(ServiceId::Usb),
        );
        sup.configure_shmem(
            ServiceId::Vfs,
            MemObjectId(5),
            MemObjectId(4),
            Some(ServiceId::Storage),
        );

        let usb_pid = ProcessId::new(10, 2);
        let mut usb_handles = HandleTable::new();
        install_service_handles(
            &mut usb_handles,
            ServiceId::Usb,
            usb_pid,
            &sup.slot(ServiceId::Usb),
            None,
            MemObjectId(0),
        );
        assert_eq!(
            usb_handles.get(CAP_DRV_SELF_EP),
            Some(&HandleEntry::Endpoint {
                target: usb_pid,
                rights: RIGHT_PULSE,
            })
        );

        // `storage-drv` belegt Slot 14 mit `usb_storage_shmem`, erhält aber kein `CAP_DRV_SELF_EP`.
        let stg_pid = ProcessId::new(11, 1);
        let mut stg_handles = HandleTable::new();
        install_service_handles(
            &mut stg_handles,
            ServiceId::Storage,
            stg_pid,
            &sup.slot(ServiceId::Storage),
            Some(usb_pid),
            MemObjectId(2),
        );
        assert!(stg_handles.get(CAP_DRV_SELF_EP).is_none());
        assert_eq!(
            stg_handles.get(14),
            Some(&HandleEntry::SharedMem {
                mem_id: MemObjectId(2),
                rights: RIGHT_READ | RIGHT_WRITE,
            })
        );

        // `vfs-server` erhält weder `CAP_DRV_SELF_EP` noch HW-/DMA-Capabilities.
        let vfs_pid = ProcessId::new(12, 1);
        let mut vfs_handles = HandleTable::new();
        install_service_handles(
            &mut vfs_handles,
            ServiceId::Vfs,
            vfs_pid,
            &sup.slot(ServiceId::Vfs),
            Some(stg_pid),
            MemObjectId(0),
        );
        assert!(vfs_handles.get(CAP_DRV_SELF_EP).is_none());
        assert!(vfs_handles.get(CAP_DRV_DMA_POOL).is_none());
    }
}
