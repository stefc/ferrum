//! Prozesstabelle (`Process`, `ProcessTable`), 4-Level-User-Adressraum, `ProcessControl`
//! (`OP_PROC_INSPECT`/`OP_PROC_KILL`) und striktes Anti-Zombie-Reaping.
//!
//! **Sicherheits-Invarianten:**
//! - `Process` wird **niemals** auf dem `16-KiB`-Kernel-Stack konstruiert, sondern ausschließlich
//!   über `alloc_zeroed` + [`Process::init_in_place`], wobei jedes Enum-/`Option`-/`Vec`-Feld
//!   explizit per `ptr::write` initialisiert wird (immun gegen die `alloc_zeroed`-Niche-Falle!).
//! - Jede User-`PML4` kopiert `PML4[256..512]` von `KERNEL_MASTER_PML4` und besitzt einen
//!   eigenen, guard-geschützten `16-KiB`-Kernel-Syscall-Stack (`TSS.rsp0` / `PerCpuSyscallData`)
//!   sowie einen User-Stack ab `0x0000_7FFF_FFFF_F000` mit ungemappter `4-KiB`-Guard-Page.

use alloc::alloc::{alloc_zeroed, Layout};
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::arch::exceptions::UserFaultInfo;
use crate::arch::syscall::{SyscallFrame, DEFAULT_USER_RFLAGS};
use crate::mm::paging::{phys_addr_mask, PTE_NX, PTE_PRESENT, PTE_USER, PTE_WRITABLE};
use crate::proc::elf_cache::{
    free_rw_mappings, FrameBackend, KernelFrameBackend, ProcessRwMapping, VerifiedElfObject,
};
use crate::proc::fpu;
use crate::proc::handle::{Errno, HandleTable, ProcessId};
use crate::proc::parked::ParkedPool;

/// Maximale Anzahl gleichzeitiger Prozess-Slots im Kernel.
pub const MAX_PROCESSES: usize = 32;

/// Oberkante des abwärts wachsenden User-Stacks (`4-KiB`-Guard-Page liegt unterhalb des Stacks).
pub const USER_STACK_TOP: u64 = 0x0000_7FFF_FFFF_F000;
/// Untere Grenze des dynamischen `sys_mem_map`-Fensters (`SharedMem` & `ReadOnlyKernelPage`).
pub const USER_DYN_MAP_START: u64 = 0x0000_4000_0000_0000;
/// Obere inklusive Grenze des dynamischen `sys_mem_map`-Fensters.
pub const USER_DYN_MAP_END: u64 = 0x0000_6FFF_FFFF_FFFF;
/// Maximal erlaubte User-Stack-Größe (`64 KiB` = 16 Seiten).
pub const MAX_USER_STACK_PAGES: u16 = 16;

/// `ProcessControl` Op-Code: Prozesszustand / Exit-Code / Fault-Register inspizieren.
pub const OP_PROC_INSPECT: u16 = 0x0001;
/// `ProcessControl` Op-Code: Prozess sofort nach `Dead` beenden (Hard-Kill / Fault-Reap).
pub const OP_PROC_KILL: u16 = 0x0002;

/// Supervisor-Pulse-Bit: Kindprozess regulär über `sys_exit` beendet.
pub const PULSE_CHILD_EXIT: u64 = 1 << 0;
/// Supervisor-Pulse-Bit: Kindprozess durch Ring-3-Exception in `Faulted` eingefroren.
pub const PULSE_CHILD_FAULT: u64 = 1 << 1;
/// Kooperatives Beendigungs-Pulse-Bit (z. B. für Cache-Flush vor Shutdown).
#[allow(dead_code)]
pub const PULSE_TERM_REQ: u64 = 1 << 2;

/// Hubris-Memory-Lease-Deskriptor (`16 B`, identisch zwischen Ring 3 und Ring 0).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeaseDesc {
    pub user_vaddr: u64,
    pub len: u32,
    pub flags: u32,
}

/// Lease-Flag: Client-Speicher darf gelesen werden (`&[u8]`).
pub const LEASE_READ: u32 = 1 << 0;
/// Lease-Flag: Client-Speicher darf beschrieben werden (`&mut [u8]`).
pub const LEASE_WRITE: u32 = 1 << 1;

/// Lebenszyklus-Zustand eines Ring-3-Prozesses (`docs/PROCESS_IPC_SPEC.md` §6.1).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessState {
    Created = 0,
    Ready = 1,
    Running = 2,
    SendBlocked = 3,
    RecvBlocked = 4,
    ReplyBlocked = 5,
    Parked = 6,
    Faulted = 7,
    Dead = 8,
}

impl ProcessState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "Created",
            Self::Ready => "Ready",
            Self::Running => "Running",
            Self::SendBlocked => "SendBlk",
            Self::RecvBlocked => "RecvBlk",
            Self::ReplyBlocked => "ReplyBlk",
            Self::Parked => "Parked",
            Self::Faulted => "Faulted",
            Self::Dead => "Dead",
        }
    }
}

/// Verfolgt dynamische `sys_mem_map`-Bereiche eines Prozesses zum vollständigen Unmap beim Parken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DynamicMapping {
    pub vaddr: u64,
    pub page_count: usize,
    pub writable: bool,
}

/// Ergebnis eines 4-Level-User-PTE-Walks (verwendet von `sys_lease_io` für `SMAP`-sicheres Kopieren).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserPteWalk {
    pub phys_page: u64,
    pub writable: bool,
    pub executable: bool,
    pub user: bool,
}

/// Gespeicherte Callee-Saved-Register für kooperative/preemptive Kontextwechsel.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct CpuContext {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rip: u64,
}

/// Process Control Block (PCB) eines Ring-3-Prozesses.
pub struct Process {
    pub id: ProcessId,
    pub state: ProcessState,
    pub base_priority: u8,
    pub effective_priority: u8,
    pub pml4_phys: u64,
    pub pcid: u16,
    pub applet_idx: u16,
    pub stack_pages: u16,
    pub has_supervisor_ctrl: bool,
    pub kernel_stack_block_phys: u64,
    pub kernel_stack_guard_phys: u64,
    pub kernel_stack_top: u64,
    pub fpu_state_phys: u64,
    pub parked_deadline_ms: u64,
    pub context: CpuContext,
    pub saved_frame: SyscallFrame,
    pub handles: HandleTable,
    pub pending_pulses: u64,
    pub active_leases: [LeaseDesc; 4],
    pub active_lease_count: u8,
    pub supervisor: Option<ProcessId>,
    pub exit_code: i64,
    pub fault_info: Option<UserFaultInfo>,
    pub image_arc: Option<Arc<VerifiedElfObject>>,
    pub user_stack_frames: Vec<u64>,
    pub rw_mappings: Vec<ProcessRwMapping>,
    pub dyn_mappings: Vec<DynamicMapping>,
    // IPC-Zustand (Phase 5 nutzt diese Felder ohne Kernel-Heap-Allokation!)
    pub ipc_reply_token: u64,
    pub ipc_wait_target: Option<ProcessId>,
    pub ipc_deadline_ms: u64,
    pub ipc_pulse_mask: u64,
    pub ipc_msg_words: [u64; 5],
    pub ipc_msg_op: u16,
    pub ipc_msg_lease_count: u8,
    pub ipc_msg_flags: u8,
    pub ipc_msg_sender: Option<ProcessId>,
    pub ipc_status: i64,
    pub pi_boost_from: Option<ProcessId>,
}

impl Process {
    /// Initialisiert einen rohen, z. B. per `alloc_zeroed` bezogenen Speicherblock vollständig
    /// in-place, sodass **kein** Enum-/`Option`-/`Vec`-Feld ungültige Niche-Bits tragen kann.
    ///
    /// # Safety
    /// `raw` muss 8-Byte-aligned sein und auf gültigen, beschreibbaren Speicher der Größe
    /// `size_of::<Process>()` zeigen.
    pub unsafe fn init_in_place(raw: *mut Self, slot: u16, generation: u16) {
        unsafe {
            core::ptr::addr_of_mut!((*raw).id).write(ProcessId::new(slot, generation));
            core::ptr::addr_of_mut!((*raw).state).write(ProcessState::Created);
            core::ptr::addr_of_mut!((*raw).base_priority).write(0);
            core::ptr::addr_of_mut!((*raw).effective_priority).write(0);
            core::ptr::addr_of_mut!((*raw).pml4_phys).write(0);
            core::ptr::addr_of_mut!((*raw).pcid).write(0);
            core::ptr::addr_of_mut!((*raw).applet_idx).write(0);
            core::ptr::addr_of_mut!((*raw).stack_pages).write(0);
            core::ptr::addr_of_mut!((*raw).has_supervisor_ctrl).write(false);
            core::ptr::addr_of_mut!((*raw).kernel_stack_block_phys).write(0);
            core::ptr::addr_of_mut!((*raw).kernel_stack_guard_phys).write(0);
            core::ptr::addr_of_mut!((*raw).kernel_stack_top).write(0);
            core::ptr::addr_of_mut!((*raw).fpu_state_phys).write(0);
            core::ptr::addr_of_mut!((*raw).parked_deadline_ms).write(0);
            core::ptr::addr_of_mut!((*raw).context).write(CpuContext::default());
            core::ptr::addr_of_mut!((*raw).saved_frame).write(SyscallFrame::default());
            HandleTable::init_in_place(core::ptr::addr_of_mut!((*raw).handles));
            core::ptr::addr_of_mut!((*raw).pending_pulses).write(0);
            core::ptr::addr_of_mut!((*raw).active_leases).write([LeaseDesc::default(); 4]);
            core::ptr::addr_of_mut!((*raw).active_lease_count).write(0);
            core::ptr::addr_of_mut!((*raw).supervisor).write(None);
            core::ptr::addr_of_mut!((*raw).exit_code).write(0);
            core::ptr::addr_of_mut!((*raw).fault_info).write(None);
            core::ptr::addr_of_mut!((*raw).image_arc).write(None);
            core::ptr::addr_of_mut!((*raw).user_stack_frames).write(Vec::new());
            core::ptr::addr_of_mut!((*raw).rw_mappings).write(Vec::new());
            core::ptr::addr_of_mut!((*raw).dyn_mappings).write(Vec::new());
            core::ptr::addr_of_mut!((*raw).ipc_reply_token).write(0);
            core::ptr::addr_of_mut!((*raw).ipc_wait_target).write(None);
            core::ptr::addr_of_mut!((*raw).ipc_deadline_ms).write(0);
            core::ptr::addr_of_mut!((*raw).ipc_pulse_mask).write(0);
            core::ptr::addr_of_mut!((*raw).ipc_msg_words).write([0; 5]);
            core::ptr::addr_of_mut!((*raw).ipc_msg_op).write(0);
            core::ptr::addr_of_mut!((*raw).ipc_msg_lease_count).write(0);
            core::ptr::addr_of_mut!((*raw).ipc_msg_flags).write(0);
            core::ptr::addr_of_mut!((*raw).ipc_msg_sender).write(None);
            core::ptr::addr_of_mut!((*raw).ipc_status).write(0);
            core::ptr::addr_of_mut!((*raw).pi_boost_from).write(None);
        }
    }

    /// Alloziert einen neuen [`Process`] heap-direkt über `alloc_zeroed` + [`Self::init_in_place`]
    /// (vermeidet jeglichen Stack-Temporary auf dem `16-KiB`-Kernel-Stack!).
    #[inline(never)]
    pub fn alloc_boxed(slot: u16, generation: u16) -> Option<Box<Self>> {
        let layout = Layout::new::<Self>();
        let raw = unsafe { alloc_zeroed(layout) as *mut Self };
        if raw.is_null() {
            return None;
        }
        unsafe {
            Self::init_in_place(raw, slot, generation);
            Some(Box::from_raw(raw))
        }
    }

    /// Name des laufenden Applets (für `ps`).
    pub fn applet_name(&self) -> &str {
        self.image_arc
            .as_ref()
            .and_then(|img| img.applet(self.applet_idx as usize))
            .map(|a| a.name_str())
            .unwrap_or("?")
    }

    /// Geschätzte prozess-exklusive RAM-Nutzung in KiB (RW + User-Stack + Kernel-Stack + FPU).
    pub fn private_mem_kib(&self) -> usize {
        let rw_pages: usize = self.rw_mappings.iter().map(|m| m.frames.len()).sum();
        let ustack_pages = self.user_stack_frames.len();
        let kstack_pages = if self.kernel_stack_block_phys != 0 {
            4
        } else {
            0
        };
        let fpu_pages = usize::from(self.fpu_state_phys != 0);
        (rw_pages + ustack_pages + kstack_pages + fpu_pages + 4) * 4
    }
}

/// Parameter für [`ProcessTable::spawn`].
pub struct SpawnRequest {
    pub elf: Arc<VerifiedElfObject>,
    pub applet_idx: u16,
    pub base_priority: u8,
    pub stack_pages_override: Option<u16>,
    pub supervisor: Option<ProcessId>,
    pub has_supervisor_ctrl: bool,
}

/// Kompakte Momentaufnahme eines Prozess-Slots für `ps`.
#[derive(Clone, Copy, Debug)]
pub struct ProcessSummary {
    pub id: ProcessId,
    pub state: ProcessState,
    pub base_priority: u8,
    pub effective_priority: u8,
    pub pcid: u16,
    pub applet_idx: u16,
    pub applet_name: [u8; 16],
    pub private_kib: usize,
    pub handle_count: usize,
    pub exit_code: i64,
    pub fault_vec: Option<u8>,
}

/// 4-Level-Paging-Helfer auf einem beliebigen [`FrameBackend`]: mappt eine User-4-KiB-Seite.
pub fn map_user_4k<B: FrameBackend>(
    pml4_phys: u64,
    vaddr: u64,
    phys: u64,
    flags: u64,
    max_phys_bits: u8,
    backend: &mut B,
) -> bool {
    let mask = phys_addr_mask(max_phys_bits);
    let mut table_phys = pml4_phys & mask;
    let indices = [
        ((vaddr >> 39) & 0x1FF) as usize,
        ((vaddr >> 30) & 0x1FF) as usize,
        ((vaddr >> 21) & 0x1FF) as usize,
        ((vaddr >> 12) & 0x1FF) as usize,
    ];
    // Zwischenebenen PML4 -> PDPT -> PD mit PRESENT | WRITABLE | USER anlegen.
    let inter_flags = PTE_PRESENT | PTE_WRITABLE | PTE_USER;
    for &idx in &indices[..3] {
        let entry_ptr = (backend.phys_to_virt(table_phys) + idx * 8) as *mut u64;
        let cur = unsafe { core::ptr::read_volatile(entry_ptr) };
        if (cur & PTE_PRESENT) == 0 {
            let Some(next_phys) = backend.alloc_zeroed_frame() else {
                return false;
            };
            unsafe {
                core::ptr::write_volatile(entry_ptr, (next_phys & mask) | inter_flags);
            }
            table_phys = next_phys & mask;
        } else {
            if (cur & PTE_USER) == 0 {
                unsafe {
                    core::ptr::write_volatile(entry_ptr, cur | PTE_USER | PTE_WRITABLE);
                }
            }
            table_phys = cur & mask;
        }
    }
    let pte_ptr = (backend.phys_to_virt(table_phys) + indices[3] * 8) as *mut u64;
    let leaf = (phys & mask) | (flags | PTE_PRESENT | PTE_USER);
    unsafe {
        core::ptr::write_volatile(pte_ptr, leaf);
    }
    true
}

/// Entmappt eine User-4-KiB-Seite in `pml4_phys` (gibt `Some(phys)` zurück, falls gemappt).
pub fn unmap_user_4k<B: FrameBackend>(
    pml4_phys: u64,
    vaddr: u64,
    max_phys_bits: u8,
    backend: &B,
) -> Option<u64> {
    let mask = phys_addr_mask(max_phys_bits);
    let indices = [
        ((vaddr >> 39) & 0x1FF) as usize,
        ((vaddr >> 30) & 0x1FF) as usize,
        ((vaddr >> 21) & 0x1FF) as usize,
        ((vaddr >> 12) & 0x1FF) as usize,
    ];
    let mut table_phys = pml4_phys & mask;
    for &idx in &indices[..3] {
        let entry = unsafe {
            core::ptr::read_volatile((backend.phys_to_virt(table_phys) + idx * 8) as *const u64)
        };
        if (entry & PTE_PRESENT) == 0 {
            return None;
        }
        table_phys = entry & mask;
    }
    let pte_ptr = (backend.phys_to_virt(table_phys) + indices[3] * 8) as *mut u64;
    let old = unsafe { core::ptr::read_volatile(pte_ptr) };
    if (old & PTE_PRESENT) == 0 {
        return None;
    }
    unsafe {
        core::ptr::write_volatile(pte_ptr, 0);
    }
    Some(old & mask)
}

/// Läuft rein lesend durch eine User-`PML4` und liefert physische Seite + Schutzbits
/// (genutzt von `sys_lease_io` für 100 % `SMAP`-sicheren Zugriff über `phys_to_virt`!).
pub fn walk_user_pte<B: FrameBackend>(
    pml4_phys: u64,
    vaddr: u64,
    max_phys_bits: u8,
    backend: &B,
) -> Option<UserPteWalk> {
    if vaddr >= crate::arch::syscall::USER_CANONICAL_LIMIT || pml4_phys == 0 {
        return None;
    }
    let mask = phys_addr_mask(max_phys_bits);
    let indices = [
        ((vaddr >> 39) & 0x1FF) as usize,
        ((vaddr >> 30) & 0x1FF) as usize,
        ((vaddr >> 21) & 0x1FF) as usize,
        ((vaddr >> 12) & 0x1FF) as usize,
    ];
    let mut table_phys = pml4_phys & mask;
    let mut eff_user = true;
    let mut eff_writable = true;
    let mut eff_nx = false;

    for &idx in &indices[..3] {
        let entry = unsafe {
            core::ptr::read_volatile((backend.phys_to_virt(table_phys) + idx * 8) as *const u64)
        };
        if (entry & PTE_PRESENT) == 0 {
            return None;
        }
        eff_user &= (entry & PTE_USER) != 0;
        eff_writable &= (entry & PTE_WRITABLE) != 0;
        eff_nx |= (entry & PTE_NX) != 0;
        table_phys = entry & mask;
    }
    let leaf = unsafe {
        core::ptr::read_volatile((backend.phys_to_virt(table_phys) + indices[3] * 8) as *const u64)
    };
    if (leaf & PTE_PRESENT) == 0 {
        return None;
    }
    eff_user &= (leaf & PTE_USER) != 0;
    eff_writable &= (leaf & PTE_WRITABLE) != 0;
    eff_nx |= (leaf & PTE_NX) != 0;

    Some(UserPteWalk {
        phys_page: leaf & mask,
        writable: eff_writable,
        executable: !eff_nx,
        user: eff_user,
    })
}

/// Gibt ausschließlich die Lower-Half-Seitentabellen (`PML4[0..256]`) und die Root-`PML4`
/// selbst frei; die geteilte Higher-Half (`PML4[256..512]`) bleibt unangetastet!
pub fn teardown_user_address_space<B: FrameBackend>(
    pml4_phys: u64,
    max_phys_bits: u8,
    backend: &mut B,
) {
    if pml4_phys == 0 {
        return;
    }
    let mask = phys_addr_mask(max_phys_bits);
    let pml4_virt = backend.phys_to_virt(pml4_phys & mask);
    for i4 in 0..256usize {
        let e4 = unsafe { core::ptr::read_volatile((pml4_virt + i4 * 8) as *const u64) };
        if (e4 & PTE_PRESENT) == 0 {
            continue;
        }
        let pdpt_phys = e4 & mask;
        let pdpt_virt = backend.phys_to_virt(pdpt_phys);
        for i3 in 0..512usize {
            let e3 = unsafe { core::ptr::read_volatile((pdpt_virt + i3 * 8) as *const u64) };
            if (e3 & PTE_PRESENT) == 0 {
                continue;
            }
            let pd_phys = e3 & mask;
            let pd_virt = backend.phys_to_virt(pd_phys);
            for i2 in 0..512usize {
                let e2 = unsafe { core::ptr::read_volatile((pd_virt + i2 * 8) as *const u64) };
                if (e2 & PTE_PRESENT) == 0 || (e2 & crate::mm::paging::PDE_PS_2M) != 0 {
                    continue;
                }
                let pt_phys = e2 & mask;
                backend.free_frame(pt_phys);
            }
            backend.free_frame(pd_phys);
        }
        backend.free_frame(pdpt_phys);
    }
    backend.free_frame(pml4_phys & mask);
}

/// Alloziert einen guard-geschützten `16-KiB`-Kernel-Syscall-Stack auf Bare-Metal
/// (8 Seiten: Seite 0 ungemappte Guard-Page, Seiten 1..5 = 16 KiB Stack) bzw.
/// im Host-Test über `FrameBackend`.
fn alloc_kernel_syscall_stack<B: FrameBackend>(backend: &mut B) -> Option<(u64, u64, u64)> {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        let _ = backend;
        let block = crate::mm::alloc_pages(8)?;
        let guard = block;
        if !crate::mm::unmap_4k_guard(guard) {
            crate::mm::free_pages(block, 8);
            return None;
        }
        let stack_bottom = crate::mm::phys_to_virt(block + 4096) as u64;
        let stack_top = stack_bottom + 16 * 1024;
        Some((block, guard, stack_top))
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        let frame = backend.alloc_zeroed_frame()?;
        let stack_top = (backend.phys_to_virt(frame) as u64) + 4096;
        Some((frame, 0, stack_top))
    }
}

/// Gibt einen zuvor über [`alloc_kernel_syscall_stack`] bezogenen Kernel-Syscall-Stack frei.
fn free_kernel_syscall_stack<B: FrameBackend>(block: u64, guard: u64, backend: &mut B) {
    if block == 0 {
        return;
    }
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        let _ = backend;
        if guard != 0 {
            let _ = crate::mm::ensure_mapped_wb(guard, 4096);
        }
        crate::mm::free_pages(block, 8);
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        let _ = guard;
        backend.free_frame(block);
    }
}

/// Zentrale Kernel-Prozesstabelle inkl. `ParkedPool` und `PCID`-Allokator (`1..=4095`).
pub struct ProcessTable {
    slots: [Option<Box<Process>>; MAX_PROCESSES],
    /// Letzte vergebene Generation pro Slot (beginnt bei `1`, rotiert mit `wrapping_add(1)`).
    generations: [u16; MAX_PROCESSES],
    parked: ParkedPool,
    /// Bitmap für belegte PCIDs (`1..=4095`; Bit 0 = Kernel PCID 0 immer reserviert).
    pcid_bitmap: [u64; 64],
    next_reply_token: u64,
    force_pcid_test: Option<bool>,
    pub total_spawns: u64,
    pub total_exits: u64,
    pub total_faults: u64,
}

impl Default for ProcessTable {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessTable {
    pub const fn new() -> Self {
        let mut pcid_bitmap = [0u64; 64];
        pcid_bitmap[0] = 1; // PCID 0 für Kernel reserviert.
        Self {
            slots: [const { None }; MAX_PROCESSES],
            generations: [1u16; MAX_PROCESSES],
            parked: ParkedPool::new(),
            pcid_bitmap,
            next_reply_token: 1,
            force_pcid_test: None,
            total_spawns: 0,
            total_exits: 0,
            total_faults: 0,
        }
    }

    #[cfg(test)]
    pub fn set_pcid_support_for_test(&mut self, enabled: bool) {
        self.force_pcid_test = Some(enabled);
    }

    #[inline]
    fn use_pcid(&self) -> bool {
        self.force_pcid_test
            .unwrap_or_else(crate::arch::cpu_caps::pcide_enabled)
    }

    /// Erzeugt ein frisches, eindeutiges Einmal-Token für eine `ReplyCap`.
    pub fn next_reply_token(&mut self) -> u64 {
        let tok = self.next_reply_token;
        self.next_reply_token = self.next_reply_token.wrapping_add(1).max(1);
        tok
    }

    fn alloc_pcid(&mut self) -> u16 {
        if !self.use_pcid() {
            return 0;
        }
        for (word_idx, word) in self.pcid_bitmap.iter_mut().enumerate() {
            if *word != u64::MAX {
                let bit = (!*word).trailing_zeros() as usize;
                let pcid = (word_idx * 64 + bit) as u16;
                if pcid > 0 && pcid < 4096 {
                    *word |= 1u64 << bit;
                    return pcid;
                }
            }
        }
        0
    }

    fn free_pcid(&mut self, pcid: u16) {
        if pcid == 0 || pcid >= 4096 {
            return;
        }
        let word_idx = (pcid as usize) / 64;
        let bit = (pcid as usize) % 64;
        self.pcid_bitmap[word_idx] &= !(1u64 << bit);
        crate::arch::cpu_caps::tlb_flush_pcid(pcid);
    }

    /// Rotiert die Generation eines Slots (überspringt `0` als ungültig).
    fn bump_generation(&mut self, slot: usize) -> u16 {
        let mut g = self.generations[slot].wrapping_add(1);
        if g == 0 {
            g = 1;
        }
        self.generations[slot] = g;
        g
    }

    /// Liefert schreibgeschützte Referenz auf einen lebenden/inspizierbaren Prozess
    /// mit exakt passender `(slot, generation)` (Anti-ABA!).
    pub fn get(&self, pid: ProcessId) -> Option<&Process> {
        let p = self.slots.get(pid.slot as usize)?.as_deref()?;
        if p.id == pid && p.state != ProcessState::Dead {
            Some(p)
        } else {
            None
        }
    }

    /// Liefert veränderbare Referenz auf einen Prozess mit exakt passender `(slot, generation)`.
    pub fn get_mut(&mut self, pid: ProcessId) -> Option<&mut Process> {
        let p = self.slots.get_mut(pid.slot as usize)?.as_deref_mut()?;
        if p.id == pid && p.state != ProcessState::Dead {
            Some(p)
        } else {
            None
        }
    }

    /// Direktzugriff auf einen Slot (für Tests und `ps`-Introspektion).
    pub fn slot_ref(&self, slot: usize) -> Option<&Process> {
        self.slots.get(slot)?.as_deref()
    }

    pub fn parked_pool(&self) -> &ParkedPool {
        &self.parked
    }

    pub fn parked_count(&self) -> usize {
        self.parked.len()
    }

    /// Spawnt einen neuen Ring-3-Prozess aus einem gecachten [`VerifiedElfObject`] (`O(1)`):
    /// 1. Prüft zuerst den `Parked`-Warm-Hüllen-Pool (Fast-Rebirth `< 3 µs` ohne Page-Table-Churn!).
    /// 2. Bei Miss: baut neue User-`PML4`, klont RW-Frames, teilt RO-Frames (Refcount+1),
    ///    alloziert User-Stack + `16-KiB`-Kernel-Stack + FPU-Area.
    #[inline(never)]
    pub fn spawn<B: FrameBackend>(
        &mut self,
        req: SpawnRequest,
        backend: &mut B,
    ) -> Result<ProcessId, Errno> {
        let applet = req
            .elf
            .applet(req.applet_idx as usize)
            .ok_or(Errno::InvalidApplet)?;
        let entry_vaddr = applet.entry_vaddr;
        let stack_pages = req
            .stack_pages_override
            .unwrap_or(if applet.stack_pages == 0 {
                4
            } else {
                applet.stack_pages
            })
            .clamp(1, MAX_USER_STACK_PAGES);

        // 1. Fast-Path: Passende warme `Parked`-Hülle wiederbeleben!
        if let Some(parked_slot) =
            self.parked
                .take_matching(req.elf.id, req.applet_idx, stack_pages)
        {
            let new_gen = self.bump_generation(parked_slot as usize);
            let proc_box = self.slots[parked_slot as usize]
                .as_mut()
                .ok_or(Errno::OutOfMemory)?;
            // Vollständiger State-Reset (.data neu kopiert, .bss + User-Stack + FPU genullt!).
            if req.elf.restore_rw_in_place(&proc_box.rw_mappings, backend) {
                for &sframe in &proc_box.user_stack_frames {
                    unsafe {
                        core::ptr::write_bytes(backend.phys_to_virt(sframe) as *mut u8, 0, 4096);
                    }
                }
                if proc_box.fpu_state_phys != 0 {
                    unsafe {
                        fpu::init_clean_fpu_area(backend.phys_to_virt(proc_box.fpu_state_phys));
                    }
                }
                proc_box.id = ProcessId::new(parked_slot, new_gen);
                proc_box.state = ProcessState::Ready;
                proc_box.base_priority = req.base_priority;
                proc_box.effective_priority = req.base_priority;
                proc_box.supervisor = req.supervisor;
                proc_box.has_supervisor_ctrl = req.has_supervisor_ctrl;
                proc_box.parked_deadline_ms = 0;
                proc_box.pending_pulses = 0;
                proc_box.active_lease_count = 0;
                proc_box.exit_code = 0;
                proc_box.fault_info = None;
                proc_box.ipc_reply_token = 0;
                proc_box.ipc_wait_target = None;
                proc_box.ipc_deadline_ms = 0;
                proc_box.ipc_msg_sender = None;
                proc_box.pi_boost_from = None;
                proc_box.handles.clear_all();
                proc_box.saved_frame = SyscallFrame {
                    rcx: entry_vaddr,
                    r11: DEFAULT_USER_RFLAGS,
                    user_rsp: USER_STACK_TOP - 8,
                    ..SyscallFrame::default()
                };
                self.total_spawns = self.total_spawns.saturating_add(1);
                return Ok(proc_box.id);
            }
            // Falls unerwarteter Mismatch: sauber abreißen und regulär kalt spawnen.
            self.teardown_slot(parked_slot as usize, backend);
        }

        // 2. Freien Slot finden (bei Bedarf sofort synchron OOM-Shrink auf `Parked`-Pool!).
        let slot_idx = match self.slots.iter().position(|s| s.is_none()) {
            Some(i) => i,
            None => {
                if !self.shrink_parked_oom(backend) {
                    return Err(Errno::OutOfMemory);
                }
                self.slots
                    .iter()
                    .position(|s| s.is_none())
                    .ok_or(Errno::OutOfMemory)?
            }
        };

        let gen = self.bump_generation(slot_idx);
        let mut proc_box = Process::alloc_boxed(slot_idx as u16, gen).ok_or(Errno::OutOfMemory)?;
        let max_pa = crate::mm::paging::detect_max_phys_bits();

        // 3. Neue User-PML4 allozieren und Kernel-Oberhälfte (`PML4[256..512]`) teilen.
        let pml4_phys = match backend.alloc_zeroed_frame() {
            Some(p) => p,
            None => {
                self.shrink_parked_oom(backend);
                backend.alloc_zeroed_frame().ok_or(Errno::OutOfMemory)?
            }
        };
        let master_pml4 = crate::mm::kernel_master_pml4_phys();
        if master_pml4 != 0 {
            let src = (backend.phys_to_virt(master_pml4) + 256 * 8) as *const u64;
            let dst = (backend.phys_to_virt(pml4_phys) + 256 * 8) as *mut u64;
            unsafe {
                core::ptr::copy_nonoverlapping(src, dst, 256);
            }
        }

        // 4. RO/RX-Segmente aus VerifiedElf teilen (Refcount + 1) und in User-PML4 mappen.
        for ro in &req.elf.ro_segments {
            let flags = if ro.executable {
                PTE_PRESENT | PTE_USER
            } else {
                PTE_PRESENT | PTE_USER | PTE_NX
            };
            for (i, &phys) in ro.frames.iter().enumerate() {
                let va = ro.vaddr_start + (i as u64) * 4096;
                if !map_user_4k(pml4_phys, va, phys, flags, max_pa, backend) {
                    teardown_user_address_space(pml4_phys, max_pa, backend);
                    return Err(Errno::OutOfMemory);
                }
            }
        }

        // 5. Prozess-exklusive RW-Frames (.data kopiert, .bss genullt) klonen & mappen.
        let mut rw_mappings = match req.elf.clone_rw_into_frames(backend) {
            Ok(m) => m,
            Err(_) => {
                teardown_user_address_space(pml4_phys, max_pa, backend);
                return Err(Errno::OutOfMemory);
            }
        };
        for rw in &rw_mappings {
            let flags = PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX;
            for (i, &phys) in rw.frames.iter().enumerate() {
                let va = rw.vaddr_start + (i as u64) * 4096;
                if !map_user_4k(pml4_phys, va, phys, flags, max_pa, backend) {
                    free_rw_mappings(&mut rw_mappings, backend);
                    teardown_user_address_space(pml4_phys, max_pa, backend);
                    return Err(Errno::OutOfMemory);
                }
            }
        }

        // 6. User-Stack allozieren & abwärts von `USER_STACK_TOP` mappen (`4-KiB`-Guard darunter ungemappt!).
        let mut user_stack_frames = Vec::new();
        if user_stack_frames
            .try_reserve_exact(stack_pages as usize)
            .is_err()
        {
            free_rw_mappings(&mut rw_mappings, backend);
            teardown_user_address_space(pml4_phys, max_pa, backend);
            return Err(Errno::OutOfMemory);
        }
        let stack_base = USER_STACK_TOP - (stack_pages as u64) * 4096;
        for i in 0..(stack_pages as usize) {
            let Some(frame) = backend.alloc_zeroed_frame() else {
                for f in user_stack_frames {
                    backend.free_frame(f);
                }
                free_rw_mappings(&mut rw_mappings, backend);
                teardown_user_address_space(pml4_phys, max_pa, backend);
                return Err(Errno::OutOfMemory);
            };
            let va = stack_base + (i as u64) * 4096;
            if !map_user_4k(
                pml4_phys,
                va,
                frame,
                PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX,
                max_pa,
                backend,
            ) {
                backend.free_frame(frame);
                for f in user_stack_frames {
                    backend.free_frame(f);
                }
                free_rw_mappings(&mut rw_mappings, backend);
                teardown_user_address_space(pml4_phys, max_pa, backend);
                return Err(Errno::OutOfMemory);
            }
            user_stack_frames.push(frame);
        }

        // 7. FPU/SSE/AVX-Sicherungsseite (`4 KiB`, 64-B-aligned) + `16-KiB`-Kernel-Syscall-Stack.
        let Some(fpu_state_phys) = backend.alloc_zeroed_frame() else {
            for f in user_stack_frames {
                backend.free_frame(f);
            }
            free_rw_mappings(&mut rw_mappings, backend);
            teardown_user_address_space(pml4_phys, max_pa, backend);
            return Err(Errno::OutOfMemory);
        };
        unsafe {
            fpu::init_clean_fpu_area(backend.phys_to_virt(fpu_state_phys));
        }

        let Some((kstack_block, kstack_guard, kstack_top)) = alloc_kernel_syscall_stack(backend)
        else {
            backend.free_frame(fpu_state_phys);
            for f in user_stack_frames {
                backend.free_frame(f);
            }
            free_rw_mappings(&mut rw_mappings, backend);
            teardown_user_address_space(pml4_phys, max_pa, backend);
            return Err(Errno::OutOfMemory);
        };

        let mut pcid = self.alloc_pcid();
        if self.use_pcid() && pcid == 0 && self.shrink_parked_oom(backend) {
            pcid = self.alloc_pcid();
        }
        if pcid != 0 {
            crate::arch::cpu_caps::tlb_flush_pcid(pcid);
        }

        // RO-Sharing-Refcount erhöhen (erst wenn alle Allokationen erfolgreich sind!).
        req.elf.acquire_ref();

        proc_box.state = ProcessState::Ready;
        proc_box.base_priority = req.base_priority;
        proc_box.effective_priority = req.base_priority;
        proc_box.pml4_phys = pml4_phys;
        proc_box.pcid = pcid;
        proc_box.applet_idx = req.applet_idx;
        proc_box.stack_pages = stack_pages;
        proc_box.has_supervisor_ctrl = req.has_supervisor_ctrl;
        proc_box.kernel_stack_block_phys = kstack_block;
        proc_box.kernel_stack_guard_phys = kstack_guard;
        proc_box.kernel_stack_top = kstack_top;
        proc_box.fpu_state_phys = fpu_state_phys;
        proc_box.supervisor = req.supervisor;
        proc_box.image_arc = Some(req.elf);
        proc_box.user_stack_frames = user_stack_frames;
        proc_box.rw_mappings = rw_mappings;
        proc_box.saved_frame = SyscallFrame {
            rcx: entry_vaddr,
            r11: DEFAULT_USER_RFLAGS,
            user_rsp: USER_STACK_TOP - 8,
            ..SyscallFrame::default()
        };

        let pid = proc_box.id;
        self.slots[slot_idx] = Some(proc_box);
        self.total_spawns = self.total_spawns.saturating_add(1);
        Ok(pid)
    }

    /// Weckt alle Prozesse, die synchron auf `dead_pid` warten (`SendBlocked` / `ReplyBlocked`),
    /// mit `Err(PeerDead)`.
    pub fn wake_peers_on_death(&mut self, dead_pid: ProcessId) {
        for slot in self.slots.iter_mut().flatten() {
            if (slot.state == ProcessState::SendBlocked || slot.state == ProcessState::ReplyBlocked)
                && slot.ipc_wait_target == Some(dead_pid)
            {
                slot.state = ProcessState::Ready;
                slot.ipc_wait_target = None;
                slot.ipc_deadline_ms = 0;
                slot.active_lease_count = 0;
                slot.ipc_status = Errno::PeerDead as i64;
                slot.saved_frame.rax = Errno::PeerDead.as_u64();
            }
        }
    }

    /// Liefert ein asynchrones Pulse-Bitmuster an `target_pid` (weckt `RecvBlocked` bei Masken-Treffer).
    pub fn deliver_pulse_internal(&mut self, target_pid: ProcessId, bits: u64) -> bool {
        let Some(target) = self.get_mut(target_pid) else {
            return false;
        };
        target.pending_pulses |= bits;
        if target.state == ProcessState::RecvBlocked
            && (target.pending_pulses & target.ipc_pulse_mask) != 0
        {
            let matched = target.pending_pulses & target.ipc_pulse_mask;
            target.pending_pulses &= !matched;
            target.state = ProcessState::Ready;
            target.ipc_deadline_ms = 0;
            target.saved_frame.rax = 0;
            target.saved_frame.rdi = matched;
            target.ipc_status = 0;
        }
        true
    }

    /// Beendet einen Prozess über `sys_exit(code)`:
    /// - `code == 0` (ohne Fault): Sicherheits-Scrubbing + Übergang in den `Parked`-Pool!
    /// - `code != 0`: parkt **niemals**; räumt ohne Supervisor sofort nach `Dead` ab (Anti-Zombie!).
    pub fn exit_process<B: FrameBackend>(
        &mut self,
        pid: ProcessId,
        code: i64,
        now_ms: u64,
        backend: &mut B,
    ) {
        let Some(slot_idx) = self.get(pid).map(|p| p.id.slot as usize) else {
            return;
        };
        self.total_exits = self.total_exits.saturating_add(1);

        let (supervisor, has_sup_ctrl, image_id, applet_idx, stack_pages, pml4_phys, pcid) = {
            let p = self.slots[slot_idx].as_mut().unwrap();
            p.exit_code = code;
            p.active_lease_count = 0;
            p.ipc_wait_target = None;
            (
                p.supervisor,
                p.has_supervisor_ctrl,
                p.image_arc.as_ref().map(|e| e.id).unwrap_or_default(),
                p.applet_idx,
                p.stack_pages,
                p.pml4_phys,
                p.pcid,
            )
        };

        self.wake_peers_on_death(pid);
        if let Some(sup) = supervisor {
            self.deliver_pulse_internal(sup, PULSE_CHILD_EXIT);
        }

        // Dynamische `sys_mem_map`-Mappings (`0x4000_0000_0000..0x6FFF_FFFF_FFFF`) sofort entmappen!
        self.unmap_all_dynamic(slot_idx, backend);

        if code == 0 && image_id.is_valid() {
            // Sicherheits-Scrubbing vor dem Parken (`docs/PROCESS_IPC_SPEC.md` §6.3):
            // Alle Handles schließen, Generation rotieren (Anti-ABA!), TLB-Flush für dynamische Seiten.
            let new_gen = self.bump_generation(slot_idx);
            if let Some(p) = self.slots[slot_idx].as_mut() {
                p.handles.clear_all();
                p.pending_pulses = 0;
                p.id = ProcessId::new(slot_idx as u16, new_gen);
                p.state = ProcessState::Parked;
                p.parked_deadline_ms =
                    now_ms.saturating_add(crate::proc::parked::PARKED_IDLE_TTL_MS);
            }
            if pcid != 0 {
                crate::arch::cpu_caps::tlb_flush_pcid(pcid);
            } else if pml4_phys != 0 {
                crate::arch::cpu_caps::tlb_flush_pcid(0);
            }
            if let Some(evicted_slot) =
                self.parked
                    .push(slot_idx as u16, image_id, applet_idx, stack_pages, now_ms)
            {
                self.teardown_slot(evicted_slot as usize, backend);
            }
        } else if !has_sup_ctrl {
            // Striktes Anti-Zombie-Prinzip: `code != 0` ohne Supervisor sofort abräumen!
            self.teardown_slot(slot_idx, backend);
        } else if let Some(p) = self.slots[slot_idx].as_mut() {
            p.handles.clear_all();
            p.state = ProcessState::Faulted;
        }
    }

    /// Markiert einen Prozess nach einer Ring-3-CPU-Exception (`CS & 3 == 3`) als `Faulted`.
    ///
    /// - Parkt **niemals**!
    /// - Weckt blockierte Peers sofort mit `Err(PeerDead)`.
    /// - Benachrichtigt `supervisor` per `PULSE_CHILD_FAULT`.
    /// - Ohne offenes Supervisor-`ProcessControl`-Handle sofortiges Auto-Reap nach `Dead` (0 Zombies!).
    pub fn mark_faulted<B: FrameBackend>(
        &mut self,
        pid: ProcessId,
        info: UserFaultInfo,
        backend: &mut B,
    ) {
        let Some(slot_idx) = self.get(pid).map(|p| p.id.slot as usize) else {
            return;
        };
        self.total_faults = self.total_faults.saturating_add(1);

        let (supervisor, has_sup_ctrl) = {
            let p = self.slots[slot_idx].as_mut().unwrap();
            p.state = ProcessState::Faulted;
            p.fault_info = Some(info);
            p.active_lease_count = 0;
            p.ipc_wait_target = None;
            (p.supervisor, p.has_supervisor_ctrl)
        };

        self.wake_peers_on_death(pid);
        if let Some(sup) = supervisor {
            self.deliver_pulse_internal(sup, PULSE_CHILD_FAULT);
        }
        if !has_sup_ctrl {
            self.teardown_slot(slot_idx, backend);
        }
    }

    /// Behandelt `sys_call` auf ein `ProcessControl(target)`-Handle (`OP_PROC_INSPECT` / `OP_PROC_KILL`).
    pub fn handle_process_control<B: FrameBackend>(
        &mut self,
        target: ProcessId,
        op_code: u16,
        backend: &mut B,
    ) -> Result<[u64; 5], Errno> {
        let Some(slot_idx) = self.get(target).map(|p| p.id.slot as usize) else {
            return Err(Errno::PeerDead);
        };
        match op_code {
            OP_PROC_INSPECT => {
                let p = self.slots[slot_idx].as_ref().ok_or(Errno::PeerDead)?;
                let (vec_err, cr2, rip) = if let Some(fi) = p.fault_info {
                    (
                        ((fi.vector as u64) << 56) | (fi.error_code & 0x00FF_FFFF_FFFF_FFFF),
                        fi.cr2,
                        fi.rip,
                    )
                } else {
                    (0, 0, p.saved_frame.rcx)
                };
                Ok([p.state as u64, p.exit_code as u64, vec_err, cr2, rip])
            }
            OP_PROC_KILL => {
                self.wake_peers_on_death(target);
                self.parked.remove_slot(slot_idx as u16);
                self.teardown_slot(slot_idx, backend);
                Ok([ProcessState::Dead as u64, 0, 0, 0, 0])
            }
            _ => Err(Errno::InvalidArgs),
        }
    }

    /// Entmappt alle dynamischen `sys_mem_map`-Bereiche eines Prozess-Slots.
    pub fn unmap_all_dynamic<B: FrameBackend>(&mut self, slot_idx: usize, backend: &B) {
        let max_pa = crate::mm::paging::detect_max_phys_bits();
        let Some(p) = self.slots.get_mut(slot_idx).and_then(|s| s.as_mut()) else {
            return;
        };
        let pml4 = p.pml4_phys;
        if pml4 != 0 {
            for dm in p.dyn_mappings.drain(..) {
                for pg in 0..dm.page_count {
                    let va = dm.vaddr + (pg as u64) * 4096;
                    let _ = unmap_user_4k(pml4, va, max_pa, backend);
                }
            }
        } else {
            p.dyn_mappings.clear();
        }
    }

    /// Reißt einen Prozess-Slot vollständig nach `Dead` ab und gibt alle Buddy-Frames,
    /// Seitentabellen, PCID und den RO-Sharing-Refcount sauber frei.
    pub fn teardown_slot<B: FrameBackend>(&mut self, slot_idx: usize, backend: &mut B) {
        let Some(mut proc_box) = self.slots.get_mut(slot_idx).and_then(|s| s.take()) else {
            return;
        };
        let max_pa = crate::mm::paging::detect_max_phys_bits();
        proc_box.handles.clear_all();
        proc_box.state = ProcessState::Dead;

        if proc_box.pml4_phys != 0 {
            teardown_user_address_space(proc_box.pml4_phys, max_pa, backend);
            proc_box.pml4_phys = 0;
        }
        if proc_box.pcid != 0 {
            self.free_pcid(proc_box.pcid);
            proc_box.pcid = 0;
        }
        free_rw_mappings(&mut proc_box.rw_mappings, backend);
        for f in proc_box.user_stack_frames.drain(..) {
            backend.free_frame(f);
        }
        if proc_box.fpu_state_phys != 0 {
            backend.free_frame(proc_box.fpu_state_phys);
            proc_box.fpu_state_phys = 0;
        }
        free_kernel_syscall_stack(
            proc_box.kernel_stack_block_phys,
            proc_box.kernel_stack_guard_phys,
            backend,
        );
        if let Some(img) = proc_box.image_arc.take() {
            img.release_ref();
        }
        // Generation verbrennen, sodass alte ProcessIds garantiert nie mehr matchen.
        let _ = self.bump_generation(slot_idx);
    }

    /// Synchroner `O(1)`-OOM-Shrinker: reißt die älteste `Parked`-Hülle sofort nach `Dead` ab.
    pub fn shrink_parked_oom<B: FrameBackend>(&mut self, backend: &mut B) -> bool {
        if let Some(slot) = self.parked.evict_oldest_oom() {
            self.teardown_slot(slot as usize, backend);
            true
        } else {
            false
        }
    }

    /// Räumt abgelaufene `Parked`-Hüllen (`now_ms >= deadline_ms`) im `1-Hz`-Housekeeper ab.
    pub fn sweep_expired_parked<B: FrameBackend>(&mut self, now_ms: u64, backend: &mut B) -> usize {
        let (expired, cnt) = self.parked.drain_expired(now_ms);
        for &slot in &expired[..cnt] {
            self.teardown_slot(slot as usize, backend);
        }
        cnt
    }

    /// Wählt den nächsten lauffähigen (`Ready`) Prozess mit höchster `effective_priority`.
    pub fn pick_next_ready(&self) -> Option<ProcessId> {
        let mut best: Option<(ProcessId, u8)> = None;
        for proc_box in self.slots.iter().flatten() {
            if proc_box.state != ProcessState::Ready {
                continue;
            }
            let replace = match best {
                None => true,
                Some((_, prio)) => proc_box.effective_priority > prio,
            };
            if replace {
                best = Some((proc_box.id, proc_box.effective_priority));
            }
        }
        best.map(|(pid, _)| pid)
    }

    /// Liefert eine kompakte Liste aller belegten Slots für `ps`.
    pub fn snapshot_summaries(&self) -> Vec<ProcessSummary> {
        let mut out = Vec::new();
        for p in self.slots.iter().flatten() {
            let mut name = [0u8; 16];
            let s = p.applet_name().as_bytes();
            let n = s.len().min(15);
            name[..n].copy_from_slice(&s[..n]);
            out.push(ProcessSummary {
                id: p.id,
                state: p.state,
                base_priority: p.base_priority,
                effective_priority: p.effective_priority,
                pcid: p.pcid,
                applet_idx: p.applet_idx,
                applet_name: name,
                private_kib: p.private_mem_kib(),
                handle_count: p.handles.used_count(),
                exit_code: p.exit_code,
                fault_vec: p.fault_info.map(|f| f.vector),
            });
        }
        out
    }

    /// Komfort-Wrapper für den Kernel-`1-Hz`-Housekeeper (`KernelFrameBackend`).
    pub fn sweep_expired_parked_kernel(&mut self, now_ms: u64) -> usize {
        let mut backend = KernelFrameBackend;
        self.sweep_expired_parked(now_ms, &mut backend)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proc::elf_cache::VerifiedElfCache;
    use ferrum_common::ed25519::sign_for_test_bytes;
    use ferrum_common::uelf::{
        AppletEntry, ELF_SIG_DOMAIN, FERRUM_NOTE_NAME, NOTE_TYPE_APPLETS1, NOTE_TYPE_SIG1, PF_R,
        PF_W, PF_X,
    };

    #[repr(C, align(4096))]
    #[derive(Clone, Copy)]
    struct MockPage([u8; 4096]);

    struct MockBackend {
        base_phys: u64,
        arena: Box<[MockPage]>,
        used: Vec<bool>,
    }
    impl MockBackend {
        fn new(pages: usize) -> Self {
            Self {
                base_phys: 0x0000_0001_4000_0000,
                arena: alloc::vec![MockPage([0u8; 4096]); pages].into_boxed_slice(),
                used: alloc::vec![false; pages],
            }
        }
        fn used_pages(&self) -> usize {
            self.used.iter().filter(|&&u| u).count()
        }
    }
    impl FrameBackend for MockBackend {
        fn alloc_zeroed_frame(&mut self) -> Option<u64> {
            let idx = self.used.iter().position(|&u| !u)?;
            self.used[idx] = true;
            self.arena[idx].0.fill(0);
            Some(self.base_phys + (idx * 4096) as u64)
        }
        fn free_frame(&mut self, phys: u64) {
            if phys >= self.base_phys {
                let idx = ((phys - self.base_phys) as usize) / 4096;
                if idx < self.used.len() {
                    self.used[idx] = false;
                }
            }
        }
        fn phys_to_virt(&self, phys: u64) -> usize {
            let off = (phys - self.base_phys) as usize;
            (self.arena.as_ptr() as usize) + off
        }
    }

    fn make_test_elf() -> ([u8; 32], Vec<u8>) {
        let seed = [0x91u8; 32];
        let text = [0x90u8, 0xC3];
        let data = [0xAAu8, 0xBB];
        let mut nm = [0u8; 16];
        nm[..3].copy_from_slice(b"mem");
        let app0 = AppletEntry {
            name: nm,
            entry_vaddr: 0x0040_1000,
            required_caps: 0,
            stack_pages: 2,
            _pad: 0,
        };
        let mut msg = Vec::new();
        msg.extend_from_slice(ELF_SIG_DOMAIN);
        msg.extend_from_slice(&0x0040_1000u64.to_le_bytes());
        msg.extend_from_slice(&1u16.to_le_bytes());
        msg.extend_from_slice(&1u16.to_le_bytes());
        msg.extend_from_slice(&1u32.to_le_bytes());
        msg.extend_from_slice(&1u32.to_le_bytes());
        msg.extend_from_slice(&app0.to_le_bytes());
        msg.extend_from_slice(&0x0040_1000u64.to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&2u64.to_le_bytes());
        msg.extend_from_slice(&(PF_R | PF_X).to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&text);
        msg.extend_from_slice(&0x0040_2000u64.to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&2u64.to_le_bytes());
        msg.extend_from_slice(&(PF_R | PF_W).to_le_bytes());
        msg.extend_from_slice(&4096u64.to_le_bytes());
        msg.extend_from_slice(&data);
        let (pk, sig) = sign_for_test_bytes(&seed, &msg);

        let mut buf = alloc::vec![0u8; 0x3000];
        buf[0x1000..0x1002].copy_from_slice(&text);
        buf[0x2000..0x2002].copy_from_slice(&data);
        let note_off = buf.len() as u64;
        buf.extend_from_slice(&8u32.to_le_bytes());
        buf.extend_from_slice(&32u32.to_le_bytes());
        buf.extend_from_slice(&NOTE_TYPE_APPLETS1.to_le_bytes());
        buf.extend_from_slice(&FERRUM_NOTE_NAME);
        buf.extend_from_slice(&app0.to_le_bytes());
        buf.extend_from_slice(&8u32.to_le_bytes());
        buf.extend_from_slice(&72u32.to_le_bytes());
        buf.extend_from_slice(&NOTE_TYPE_SIG1.to_le_bytes());
        buf.extend_from_slice(&FERRUM_NOTE_NAME);
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&1u32.to_le_bytes());
        buf.extend_from_slice(&sig);
        let note_len = (buf.len() as u64) - note_off;

        buf[0..4].copy_from_slice(b"\x7FELF");
        buf[4] = 2;
        buf[5] = 1;
        buf[6] = 1;
        buf[16..18].copy_from_slice(&2u16.to_le_bytes());
        buf[18..20].copy_from_slice(&62u16.to_le_bytes());
        buf[20..24].copy_from_slice(&1u32.to_le_bytes());
        buf[24..32].copy_from_slice(&0x0040_1000u64.to_le_bytes());
        buf[32..40].copy_from_slice(&64u64.to_le_bytes());
        buf[52..54].copy_from_slice(&64u16.to_le_bytes());
        buf[54..56].copy_from_slice(&56u16.to_le_bytes());
        buf[56..58].copy_from_slice(&3u16.to_le_bytes());
        let write_ph = |dst: &mut [u8],
                        idx: usize,
                        pt: u32,
                        flags: u32,
                        off: u64,
                        va: u64,
                        fsz: u64,
                        msz: u64,
                        al: u64| {
            let b = 64 + idx * 56;
            dst[b..b + 4].copy_from_slice(&pt.to_le_bytes());
            dst[b + 4..b + 8].copy_from_slice(&flags.to_le_bytes());
            dst[b + 8..b + 16].copy_from_slice(&off.to_le_bytes());
            dst[b + 16..b + 24].copy_from_slice(&va.to_le_bytes());
            dst[b + 24..b + 32].copy_from_slice(&va.to_le_bytes());
            dst[b + 32..b + 40].copy_from_slice(&fsz.to_le_bytes());
            dst[b + 40..b + 48].copy_from_slice(&msz.to_le_bytes());
            dst[b + 48..b + 56].copy_from_slice(&al.to_le_bytes());
        };
        write_ph(
            &mut buf,
            0,
            1,
            PF_R | PF_X,
            0x1000,
            0x0040_1000,
            2,
            4096,
            4096,
        );
        write_ph(
            &mut buf,
            1,
            1,
            PF_R | PF_W,
            0x2000,
            0x0040_2000,
            2,
            4096,
            4096,
        );
        write_ph(&mut buf, 2, 4, PF_R, note_off, 0, note_len, 0, 4);
        (pk, buf)
    }

    #[test]
    fn alloc_zeroed_process_init_leaves_no_enum_or_option_niche_corruption() {
        let layout = Layout::new::<Process>();
        for fill in [0x00u8, 0xFFu8] {
            let raw = unsafe { alloc::alloc::alloc(layout) as *mut Process };
            assert!(!raw.is_null());
            unsafe {
                core::ptr::write_bytes(raw as *mut u8, fill, layout.size());
                Process::init_in_place(raw, 5, 3);
                let p = Box::from_raw(raw);
                assert_eq!(p.id, ProcessId::new(5, 3));
                assert_eq!(p.state, ProcessState::Created);
                assert!(p.supervisor.is_none());
                assert!(p.fault_info.is_none());
                assert!(p.image_arc.is_none());
                assert!(p.ipc_wait_target.is_none());
                assert!(p.ipc_msg_sender.is_none());
                assert!(p.pi_boost_from.is_none());
                assert!(p.user_stack_frames.is_empty());
                assert!(p.rw_mappings.is_empty());
                assert!(p.dyn_mappings.is_empty());
                assert_eq!(p.handles.used_count(), 0);
                for slot in &p.handles.slots {
                    assert!(slot.is_empty());
                }
            }
        }
    }

    #[test]
    fn unsupervised_fault_or_nonzero_exit_reaps_immediately_without_zombies() {
        let (pk, elf) = make_test_elf();
        let mut backend = MockBackend::new(128);
        let mut cache = VerifiedElfCache::new();
        let elf_id = cache.verify_and_insert(&elf, &pk, 1, &mut backend).unwrap();
        let elf_obj = cache.get(elf_id).unwrap();
        let ro_frames = elf_obj.ro_frame_count();
        assert_eq!(elf_obj.refcount(), 1);

        let mut table = ProcessTable::new();

        // 1. Unsupervised `sys_exit(1)` -> darf NICHT parken und räumt sofort alles ab!
        let p1 = table
            .spawn(
                SpawnRequest {
                    elf: elf_obj.clone(),
                    applet_idx: 0,
                    base_priority: 5,
                    stack_pages_override: None,
                    supervisor: None,
                    has_supervisor_ctrl: false,
                },
                &mut backend,
            )
            .unwrap();
        assert_eq!(elf_obj.refcount(), 2);
        assert!(backend.used_pages() > ro_frames);
        table.exit_process(p1, 1, 500, &mut backend);
        assert_eq!(table.parked_count(), 0);
        assert!(table.slot_ref(p1.slot as usize).is_none());
        assert_eq!(elf_obj.refcount(), 1);
        assert_eq!(backend.used_pages(), ro_frames);

        // 2. Unsupervised Ring-3-Fault (`#PF`) -> darf NICHT parken, 0 Zombies, 0 Frame-Leaks!
        let p2 = table
            .spawn(
                SpawnRequest {
                    elf: elf_obj.clone(),
                    applet_idx: 0,
                    base_priority: 5,
                    stack_pages_override: None,
                    supervisor: None,
                    has_supervisor_ctrl: false,
                },
                &mut backend,
            )
            .unwrap();
        assert_eq!(elf_obj.refcount(), 2);
        table.mark_faulted(
            p2,
            UserFaultInfo {
                vector: 14,
                _pad: [0; 7],
                error_code: 4,
                cr2: 0x0,
                rip: 0x0040_1000,
                rsp: USER_STACK_TOP - 8,
                rflags: DEFAULT_USER_RFLAGS,
            },
            &mut backend,
        );
        assert_eq!(table.parked_count(), 0);
        assert!(table.slot_ref(p2.slot as usize).is_none());
        assert_eq!(elf_obj.refcount(), 1);
        assert_eq!(backend.used_pages(), ro_frames);

        // 3. Supervised Ring-3-Fault -> bleibt für OP_PROC_INSPECT inspizierbar bis OP_PROC_KILL!
        let p3 = table
            .spawn(
                SpawnRequest {
                    elf: elf_obj.clone(),
                    applet_idx: 0,
                    base_priority: 5,
                    stack_pages_override: None,
                    supervisor: None,
                    has_supervisor_ctrl: true,
                },
                &mut backend,
            )
            .unwrap();
        table.mark_faulted(
            p3,
            UserFaultInfo {
                vector: 14,
                _pad: [0; 7],
                error_code: 4,
                cr2: 0x10,
                rip: 0x0040_1001,
                rsp: USER_STACK_TOP - 8,
                rflags: DEFAULT_USER_RFLAGS,
            },
            &mut backend,
        );
        let inspect = table
            .handle_process_control(p3, OP_PROC_INSPECT, &mut backend)
            .expect("inspect faulted child");
        assert_eq!(inspect[0], ProcessState::Faulted as u64);
        assert_eq!(inspect[3], 0x10);
        assert_eq!(inspect[4], 0x0040_1001);
        let killed = table
            .handle_process_control(p3, OP_PROC_KILL, &mut backend)
            .expect("kill faulted child");
        assert_eq!(killed[0], ProcessState::Dead as u64);
        assert!(table.slot_ref(p3.slot as usize).is_none());
        assert_eq!(elf_obj.refcount(), 1);
        assert_eq!(backend.used_pages(), ro_frames);
    }
}
