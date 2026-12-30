//! Kompakte Prozesstabelle (`Process`, `ProcessState`, `ProcessTable`-Storage).
//!
//! Der Adressraum-/Spawn-Code liegt modular in [`super::spawn`], das Anti-Zombie-Reaping
//! und `ProcessControl` in [`super::reap`] (`[TD-25]`).
//!
//! **Sicherheits-Invariante:** `Process` wird **niemals** auf dem `16-KiB`-Kernel-Stack
//! konstruiert, sondern ausschließlich über `alloc_zeroed` + [`Process::init_in_place`],
//! wobei jedes Enum-/`Option`-/`Vec`-Feld explizit per `ptr::write` initialisiert wird
//! (immun gegen die `alloc_zeroed`-Niche-Falle!).

use alloc::alloc::{alloc_zeroed, Layout};
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::arch::exceptions::UserFaultInfo;
use crate::arch::syscall::SyscallFrame;
use crate::proc::elf_cache::{ProcessRwMapping, VerifiedElfObject};
use crate::proc::handle::{HandleTable, ProcessId};
use crate::proc::parked::ParkedPool;

// Re-Exports für abwärtskompatible Pfade (`crate::proc::table::*`).
pub use crate::proc::spawn::{map_user_4k, unmap_user_4k, walk_user_pte};

/// Maximale Anzahl gleichzeitiger Prozess-Slots im Kernel.
pub const MAX_PROCESSES: usize = 32;

pub const USER_STACK_TOP: u64 = 0x0000_7FFF_FFFF_F000;
pub const USER_HEAP_START: u64 = 0x0000_2000_0000_0000;
pub const USER_HEAP_END: u64 = 0x0000_3FFF_FFFF_FFFF;
pub const USER_DYN_MAP_START: u64 = 0x0000_4000_0000_0000;
pub const USER_DYN_MAP_END: u64 = 0x0000_6FFF_FFFF_FFFF;
pub const MAX_USER_STACK_PAGES: u16 = 16;
pub const OP_PROC_INSPECT: u16 = 0x0001;
pub const OP_PROC_KILL: u16 = 0x0002;
pub const PULSE_CHILD_EXIT: u64 = 1 << 0;
pub const PULSE_CHILD_FAULT: u64 = 1 << 1;
#[allow(dead_code)]
pub const PULSE_TERM_REQ: u64 = 1 << 2;
pub const LEASE_READ: u32 = 1 << 0;
pub const LEASE_WRITE: u32 = 1 << 1;

/// Hubris-Memory-Lease-Deskriptor (`16 B`, identisch zwischen Ring 3 und Ring 0).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeaseDesc {
    pub user_vaddr: u64,
    pub len: u32,
    pub flags: u32,
}

/// Lebenszyklus-Zustand eines Ring-3-Prozesses (`docs/spec/PROCESS_IPC_SPEC.md` §6.1).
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

/// Art eines dynamischen `sys_mem_map`-Bereichs.
///
/// **Hardware-Invariante (`[TD-31]`):** Physische PCI-BAR-Seiten (`DeviceMmioBar`) dürfen beim
/// Unmap/Teardown **niemals** an `buddy::free_frame` zurückgegeben werden!
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DynamicMappingKind {
    RamSharedOrKernelPage = 0,
    DeviceMmioBar = 1,
    DmaBuffer = 2,
}

/// Verfolgt dynamische `sys_mem_map`-Bereiche eines Prozesses zum vollständigen Unmap beim Parken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DynamicMapping {
    pub vaddr: u64,
    pub page_count: usize,
    pub writable: bool,
    pub kind: DynamicMappingKind,
}

/// Ergebnis eines 4-Level-User-PTE-Walks (verwendet von `sys_lease_io` für `SMAP`-sicheres Kopieren).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserPteWalk {
    pub phys_page: u64,
    pub writable: bool,
    pub executable: bool,
    pub user: bool,
}

/// Gespeicherte Callee-Saved-Register für kooperative/präemptive Kontextwechsel.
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

/// Flag-Bit für dauerhafte, präemptiv auf `PerCpuRunQueue` geschedulte Ring-3-Treiber-Daemons (`[TD-30]`).
pub const PROCESS_FLAG_DAEMON: u8 = 1 << 0;

/// Process Control Block (PCB) eines Ring-3-Prozesses.
pub struct Process {
    pub id: ProcessId,
    pub state: ProcessState,
    pub flags: u8,
    pub base_priority: u8,
    pub effective_priority: u8,
    pub quantum_subticks_left: u8,
    pub last_cpu: u8,
    pub in_runqueue: bool,
    pub has_started: bool,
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
    pub total_switches: u64,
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
    pub heap_next_vaddr: u64,
    pub heap_frames: Vec<(u64, u64)>,
    // IPC-Zustand (ohne Kernel-Heap-Allokation im Fastpath).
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
            core::ptr::addr_of_mut!((*raw).flags).write(0);
            core::ptr::addr_of_mut!((*raw).base_priority).write(0);
            core::ptr::addr_of_mut!((*raw).effective_priority).write(0);
            core::ptr::addr_of_mut!((*raw).quantum_subticks_left).write(0);
            core::ptr::addr_of_mut!((*raw).last_cpu).write(0);
            core::ptr::addr_of_mut!((*raw).in_runqueue).write(false);
            core::ptr::addr_of_mut!((*raw).has_started).write(false);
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
            core::ptr::addr_of_mut!((*raw).total_switches).write(0);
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
            core::ptr::addr_of_mut!((*raw).heap_next_vaddr).write(USER_HEAP_START);
            core::ptr::addr_of_mut!((*raw).heap_frames).write(Vec::new());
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

    /// Alloziert einen neuen [`Process`] heap-direkt über `alloc_zeroed` + [`Self::init_in_place`].
    #[inline(never)]
    pub fn alloc_boxed(slot: u16, generation: u16) -> Option<Box<Self>> {
        let raw = unsafe { alloc_zeroed(Layout::new::<Self>()) as *mut Self };
        if raw.is_null() {
            return None;
        }
        unsafe {
            Self::init_in_place(raw, slot, generation);
            Some(Box::from_raw(raw))
        }
    }

    /// Meldet `true`, wenn dieser Prozess ein dauerhafter, präemptiv geschedulter Ring-3-Daemon ist.
    #[inline]
    pub const fn is_daemon(&self) -> bool {
        (self.flags & PROCESS_FLAG_DAEMON) != 0
    }

    pub fn applet_name(&self) -> &str {
        self.image_arc
            .as_ref()
            .and_then(|img| img.applet(self.applet_idx as usize))
            .map(|a| a.name_str())
            .unwrap_or("?")
    }

    pub fn private_mem_kib(&self) -> usize {
        let rw_pages: usize = self.rw_mappings.iter().map(|m| m.frames.len()).sum();
        let kstack_pages = if self.kernel_stack_block_phys != 0 {
            4
        } else {
            0
        };
        (rw_pages
            + self.user_stack_frames.len()
            + self.heap_frames.len()
            + kstack_pages
            + usize::from(self.fpu_state_phys != 0)
            + 4)
            * 4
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

/// Zentrale Kernel-Prozesstabelle inkl. `ParkedPool` und `PCID`-Allokator (`1..=4095`).
pub struct ProcessTable {
    pub(super) slots: [Option<Box<Process>>; MAX_PROCESSES],
    generations: [u16; MAX_PROCESSES],
    pub(super) parked: ParkedPool,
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
    pub(super) fn use_pcid(&self) -> bool {
        self.force_pcid_test
            .unwrap_or_else(crate::arch::cpu_caps::pcide_enabled)
    }

    /// Erzeugt ein frisches, eindeutiges Einmal-Token für eine `ReplyCap`.
    pub fn next_reply_token(&mut self) -> u64 {
        let tok = self.next_reply_token;
        self.next_reply_token = self.next_reply_token.wrapping_add(1).max(1);
        tok
    }

    pub(super) fn alloc_pcid(&mut self) -> u16 {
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

    pub(super) fn free_pcid(&mut self, pcid: u16) {
        if pcid == 0 || pcid >= 4096 {
            return;
        }
        let word_idx = (pcid as usize) / 64;
        let bit = (pcid as usize) % 64;
        self.pcid_bitmap[word_idx] &= !(1u64 << bit);
        crate::arch::cpu_caps::tlb_flush_pcid(pcid);
    }

    /// Rotiert die Generation eines Slots (überspringt `0` als ungültig).
    pub(super) fn bump_generation(&mut self, slot: usize) -> u16 {
        let mut g = self.generations[slot].wrapping_add(1);
        if g == 0 {
            g = 1;
        }
        self.generations[slot] = g;
        g
    }

    /// Liefert schreibgeschützte Referenz auf einen lebenden/inspizierbaren Prozess (Anti-ABA!).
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
}
