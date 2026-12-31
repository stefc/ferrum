//! Generationsbasierte Prozess-Identität (`ProcessId`), `Rights`-Bitmaske,
//! `Errno`-Syscall-Fehlercodes und 32-Slot-Capability-Tabelle (`HandleTable`).
//!
//! Striktes *No Ambient Authority*-Modell gemäß `docs/spec/PROCESS_IPC_SPEC.md` §2 & §4:
//! Jeder Zugriff erfolgt über einen lokalen Integer-Index (`0..32`), und Delegation
//! bei `sys_spawn` kann Rechte ausschließlich abschwächen (*Attenuation-Only*),
//! niemals eskalieren.

use crate::proc::elf_cache::ElfObjectId;

/// Maximale Anzahl gleichzeitig offener Capabilities pro Prozess.
pub const MAX_HANDLES: usize = 32;

/// Synchrones Request-Response (`sys_call`) erlaubt.
pub const RIGHT_CALL: u16 = 1 << 0;
/// Asynchrone 64-Bit-Benachrichtigung (`sys_pulse`) erlaubt.
pub const RIGHT_PULSE: u16 = 1 << 1;
/// Lesezugriff (Service / `SharedMem` / `ReadOnlyKernelPage`).
pub const RIGHT_READ: u16 = 1 << 2;
/// Schreibzugriff (Service / `SharedMem`).
pub const RIGHT_WRITE: u16 = 1 << 3;
/// Darf bei `sys_spawn` (mit gleichen oder abgeschwächten Rechten) vererbt werden.
pub const RIGHT_DELEGATE: u16 = 1 << 4;
/// Erlaubt `sys_spawn` aus einem `VerifiedElf`-Handle.
pub const RIGHT_EXEC: u16 = 1 << 5;
/// Exklusives Installationsrecht (`CAP_BIT_STORAGE_INSTALL`, nur für `install.elf`).
pub const RIGHT_INSTALL: u16 = 1 << 6;
/// Maske aller definierten Rechte-Bits.
pub const RIGHTS_ALL: u16 = RIGHT_CALL
    | RIGHT_PULSE
    | RIGHT_READ
    | RIGHT_WRITE
    | RIGHT_DELEGATE
    | RIGHT_EXEC
    | RIGHT_INSTALL;

/// Standardisierte negative Syscall-Fehlercodes gemäß `docs/spec/PROCESS_IPC_SPEC.md` §7.4.
#[repr(i64)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Errno {
    InvalidHandle = -1,
    PeerDead = -2,
    InvalidArgs = -3,
    OutOfMemory = -4,
    InvalidElf = -5,
    WouldDeadlock = -6,
    Timeout = -7,
    LeaseBounds = -8,
    InvalidSignature = -9,
    InvalidApplet = -10,
}

impl Errno {
    #[inline]
    pub const fn as_u64(self) -> u64 {
        (self as i64) as u64
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidHandle => "InvalidHandle",
            Self::PeerDead => "PeerDead",
            Self::InvalidArgs => "InvalidArgs",
            Self::OutOfMemory => "OutOfMemory",
            Self::InvalidElf => "InvalidElf",
            Self::WouldDeadlock => "WouldDeadlock",
            Self::Timeout => "Timeout",
            Self::LeaseBounds => "LeaseBounds",
            Self::InvalidSignature => "InvalidSignature",
            Self::InvalidApplet => "InvalidApplet",
        }
    }
}

/// Generationsbasierte Prozess-ID (Anti-ABA bei Slot-Reuse & `Parked`-Übergängen).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ProcessId {
    pub slot: u16,
    pub generation: u16,
}

impl ProcessId {
    pub const INVALID: Self = Self {
        slot: u16::MAX,
        generation: 0,
    };

    /// Reserviertes Sentinel für synchrone Ring-0 → Ring-3-Treiber-RPCs (`driver_rpc`).
    pub const KERNEL_RPC: Self = Self {
        slot: u16::MAX - 1,
        generation: 1,
    };

    #[inline]
    pub const fn new(slot: u16, generation: u16) -> Self {
        Self { slot, generation }
    }

    #[inline]
    pub const fn is_valid(self) -> bool {
        self.slot != u16::MAX && self.slot != u16::MAX - 1 && self.generation != 0
    }

    /// Packt `(generation << 16) | slot` in 32 Bit für `PerCpuSyscallData.current_pid_raw`.
    #[inline]
    pub const fn pack(self) -> u32 {
        ((self.generation as u32) << 16) | (self.slot as u32)
    }

    /// Entpackt einen 32-Bit-Wert zurück in [`ProcessId`].
    #[inline]
    pub const fn unpack(raw: u32) -> Self {
        Self {
            slot: (raw & 0xFFFF) as u16,
            generation: (raw >> 16) as u16,
        }
    }
}

/// Identifiziert ein RAM-`SharedMem`-Objekt im Kernel.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MemObjectId(pub u32);

/// Schmale Ring-0-`KernelService`-Gateways („Pseudo-Inboxes“) in Microkernel-`Phase A` (M11).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelServiceKind {
    /// Read-Only-Speicher-Snapshot (`OP_QUERY_HEAP_STATS`, `OP_QUERY_MEM_DETAIL`, `OP_QUERY_SLUB_DETAIL`;
    /// mit `RIGHT_WRITE` zusätzlich `OP_RUN_HEAP_BENCH`).
    HeapStatsReadOnly = 1,
    /// Standard-Session-I/O (`OP_TTY_WRITE` via `LEASE_READ` & `OP_EXEC_GET_ARGS` via `LEASE_WRITE`).
    TtyWriteOnly = 2,
    /// Exklusiv für `__discover`: meldet `CommandDescriptor`-Batches an `COMMAND_REGISTRY`.
    DiscoveryRegister = 3,
    /// Read-Only-System-Snapshots für `coreutils.elf` (`version`, `help`, `sys`, `acpi`, `bootchart`, …).
    SysInfoReadOnly = 4,
    /// Session-Steuerung (`OP_TTY_CLEAR`, exklusiv für `clear`).
    SessionControl = 5,
    /// Dateisystem-Gateway (`RIGHT_READ` = `ro`, `RIGHT_WRITE` = `rw` unter `WriteProtectPolicy`).
    VfsGateway = 6,
    /// Exklusiv für `cd`: prüft Zielverzeichnis und aktualisiert Session-`cwd`.
    VfsChdir = 7,
    /// Exklusiv für `mount` / `umount`.
    VfsAdmin = 8,
    /// Tastatur-Gateway (`RIGHT_READ` = Status/Events, `RIGHT_WRITE` = Layout/Repeat-Rate).
    KbdGateway = 9,
    /// HUD-/Display-Gateway (`RIGHT_READ` = Status/Gen7-Test, `RIGHT_WRITE` = FPS/Slide/Light/Refresh).
    HudGateway = 10,
    /// Exklusiv für `reboot`, `poweroff`, `shutdown`.
    PowerControl = 11,
    /// Prozess- & IPC-Introspektion (`ps`, `capls`, `ipctrace`, `ipcbench`).
    ProcGateway = 12,
    /// Bus-, Storage- & SMC-Gateway (`pci`, `usb`, `lsblk`, `gpt`, `blk`, `battery`, `smc`).
    HwGateway = 13,
    /// Low-Level-CPU-/MMU-/ELF-Inspektor (`msr`, `ptwalk`, `elfinfo`, `xxd --phys`).
    CpuInspectGateway = 14,
}

impl KernelServiceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HeapStatsReadOnly => "HeapStatsRO",
            Self::TtyWriteOnly => "TtySession",
            Self::DiscoveryRegister => "DiscoveryReg",
            Self::SysInfoReadOnly => "SysInfoRO",
            Self::SessionControl => "SessionCtrl",
            Self::VfsGateway => "VfsGateway",
            Self::VfsChdir => "VfsChdir",
            Self::VfsAdmin => "VfsAdmin",
            Self::KbdGateway => "KbdGateway",
            Self::HudGateway => "HudGateway",
            Self::PowerControl => "PowerCtrl",
            Self::ProcGateway => "ProcGateway",
            Self::HwGateway => "HwGateway",
            Self::CpuInspectGateway => "CpuInspect",
        }
    }
}

/// Read-Only-Kernel-Seiten für Zero-Syscall-Mapping (`sys_mem_map`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KernelPageKind {
    /// `ClockPage` (`Seqlock` + `RDTSC`-Kalibrierung + UTC-Offset).
    ClockPage = 1,
}

impl KernelPageKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ClockPage => "ClockPage",
        }
    }
}

/// Ein einzelner Slot der Prozess-Capability-Tabelle (`HandleTable`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandleEntry {
    Empty,
    Endpoint {
        target: ProcessId,
        rights: u16,
    },
    /// Einmal-Capability: beim `sys_recv` eingesetzt, beim `sys_reply` sofort konsumiert.
    ReplyCap {
        client: ProcessId,
        token: u64,
    },
    KernelService {
        kind: KernelServiceKind,
        rights: u16,
    },
    SharedMem {
        mem_id: MemObjectId,
        rights: u16,
    },
    ReadOnlyKernelPage {
        kind: KernelPageKind,
        rights: u16,
    },
    VerifiedElf {
        elf_id: ElfObjectId,
        rights: u16,
    },
    ProcessControl {
        target: ProcessId,
    },
    /// Geräte- und BAR-grenzengeprüfte MMIO-Capability (`UC` oder `PAT-WC`, Phase B).
    DeviceMmio {
        bdf: u16,
        bar_idx: u8,
        cache_wc: bool,
        base_phys: u64,
        page_count: u32,
        rights: u16,
    },
    /// BDF-isolierte PCI-Config-Space-Capability (`Phase B`).
    PciDevice {
        bdf: u16,
        class_code: u32,
        allowed_bars_mask: u8,
        rights: u16,
    },
    /// Zero-SIMD-IRQ-zu-Pulse-Capability (`0x40..=0x4F`, `Phase B`).
    IrqControl {
        vector: u8,
        bdf: u16,
        level_triggered: bool,
        rights: u16,
    },
    /// Kontingentierter `ZoneDma32`-DMA-Pool gebunden an eine `VT-d`-Domäne (`Phase B`).
    DmaPool {
        domain_id: u16,
        bdf: u16,
        max_pages: u16,
        rights: u16,
    },
    /// Einzelner physisch zusammenhängender `ZoneDma32`-DMA-Puffer (`Phase B`).
    DmaMem {
        dma_id: u32,
        rights: u16,
    },
    /// Kontingentierter anonymer User-Heap-Seiten-Pool (`OP_HEAP_ALLOC_PAGES`, `Phase B`).
    HeapPool {
        max_pages: u32,
        rights: u16,
    },
}

impl HandleEntry {
    /// Liefert `true`, wenn der Slot unbelegt ist.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    /// Liefert die Rechte-Bitmaske der Capability (falls vorhanden).
    pub const fn rights(&self) -> u16 {
        match *self {
            Self::Empty => 0,
            Self::Endpoint { rights, .. }
            | Self::KernelService { rights, .. }
            | Self::SharedMem { rights, .. }
            | Self::ReadOnlyKernelPage { rights, .. }
            | Self::VerifiedElf { rights, .. }
            | Self::DeviceMmio { rights, .. }
            | Self::PciDevice { rights, .. }
            | Self::IrqControl { rights, .. }
            | Self::DmaPool { rights, .. }
            | Self::DmaMem { rights, .. }
            | Self::HeapPool { rights, .. } => rights,
            Self::ReplyCap { .. } => RIGHT_CALL,
            Self::ProcessControl { .. } => RIGHT_CALL | RIGHT_READ | RIGHT_WRITE,
        }
    }

    /// Erzeugt eine delegierte Kopie mit abgeschwächten Rechten (*Attenuation-Only*).
    ///
    /// Regeln:
    /// 1. `Empty` und `ReplyCap` (Einmal-Token!) sind niemals delegierbar.
    /// 2. Die Quell-Capability muss `RIGHT_DELEGATE` tragen (ausgenommen `ProcessControl`
    ///    beim expliziten Weiterreichen ohne Rechte-Eskalation).
    /// 3. `requested_rights` darf ausschließlich eine Teilmenge von `src_rights` enthalten;
    ///    jeder Versuch, fehlende Rechte hinzuzufügen, wird mit `Err(Errno::InvalidArgs)`
    ///    abgelehnt!
    pub const fn attenuate_for_delegation(&self, requested_rights: u16) -> Result<Self, Errno> {
        if (requested_rights & !RIGHTS_ALL) != 0 {
            return Err(Errno::InvalidArgs);
        }
        match *self {
            Self::Empty | Self::ReplyCap { .. } => Err(Errno::InvalidHandle),
            Self::Endpoint { target, rights } => {
                if (rights & RIGHT_DELEGATE) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                if (requested_rights & !rights) != 0 {
                    return Err(Errno::InvalidArgs);
                }
                Ok(Self::Endpoint {
                    target,
                    rights: rights & requested_rights,
                })
            }
            Self::KernelService { kind, rights } => {
                if (rights & RIGHT_DELEGATE) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                if (requested_rights & !rights) != 0 {
                    return Err(Errno::InvalidArgs);
                }
                Ok(Self::KernelService {
                    kind,
                    rights: rights & requested_rights,
                })
            }
            Self::SharedMem { mem_id, rights } => {
                if (rights & RIGHT_DELEGATE) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                if (requested_rights & !rights) != 0 {
                    return Err(Errno::InvalidArgs);
                }
                Ok(Self::SharedMem {
                    mem_id,
                    rights: rights & requested_rights,
                })
            }
            Self::ReadOnlyKernelPage { kind, rights } => {
                if (rights & RIGHT_DELEGATE) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                if (requested_rights & !rights) != 0 || (requested_rights & RIGHT_WRITE) != 0 {
                    return Err(Errno::InvalidArgs);
                }
                Ok(Self::ReadOnlyKernelPage {
                    kind,
                    rights: rights & requested_rights,
                })
            }
            Self::VerifiedElf { elf_id, rights } => {
                if (rights & RIGHT_DELEGATE) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                if (requested_rights & !rights) != 0 {
                    return Err(Errno::InvalidArgs);
                }
                Ok(Self::VerifiedElf {
                    elf_id,
                    rights: rights & requested_rights,
                })
            }
            Self::ProcessControl { target } => {
                // `ProcessControl` trägt keine skalierbaren Rechtebits; eine Fremd-Eskalation
                // auf `RIGHT_EXEC`/`RIGHT_PULSE` wird dennoch strikt abgewiesen.
                let allowed = RIGHT_CALL | RIGHT_READ | RIGHT_WRITE | RIGHT_DELEGATE;
                if (requested_rights & !allowed) != 0 {
                    return Err(Errno::InvalidArgs);
                }
                Ok(Self::ProcessControl { target })
            }
            Self::DeviceMmio {
                bdf,
                bar_idx,
                cache_wc,
                base_phys,
                page_count,
                rights,
            } => {
                if (rights & RIGHT_DELEGATE) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                if (requested_rights & !rights) != 0 {
                    return Err(Errno::InvalidArgs);
                }
                Ok(Self::DeviceMmio {
                    bdf,
                    bar_idx,
                    cache_wc,
                    base_phys,
                    page_count,
                    rights: rights & requested_rights,
                })
            }
            Self::PciDevice {
                bdf,
                class_code,
                allowed_bars_mask,
                rights,
            } => {
                if (rights & RIGHT_DELEGATE) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                if (requested_rights & !rights) != 0 {
                    return Err(Errno::InvalidArgs);
                }
                Ok(Self::PciDevice {
                    bdf,
                    class_code,
                    allowed_bars_mask,
                    rights: rights & requested_rights,
                })
            }
            Self::IrqControl {
                vector,
                bdf,
                level_triggered,
                rights,
            } => {
                if (rights & RIGHT_DELEGATE) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                if (requested_rights & !rights) != 0 {
                    return Err(Errno::InvalidArgs);
                }
                Ok(Self::IrqControl {
                    vector,
                    bdf,
                    level_triggered,
                    rights: rights & requested_rights,
                })
            }
            Self::DmaPool {
                domain_id,
                bdf,
                max_pages,
                rights,
            } => {
                if (rights & RIGHT_DELEGATE) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                if (requested_rights & !rights) != 0 {
                    return Err(Errno::InvalidArgs);
                }
                Ok(Self::DmaPool {
                    domain_id,
                    bdf,
                    max_pages,
                    rights: rights & requested_rights,
                })
            }
            Self::DmaMem { dma_id, rights } => {
                if (rights & RIGHT_DELEGATE) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                if (requested_rights & !rights) != 0 {
                    return Err(Errno::InvalidArgs);
                }
                Ok(Self::DmaMem {
                    dma_id,
                    rights: rights & requested_rights,
                })
            }
            Self::HeapPool { max_pages, rights } => {
                if (rights & RIGHT_DELEGATE) == 0 {
                    return Err(Errno::InvalidHandle);
                }
                if (requested_rights & !rights) != 0 {
                    return Err(Errno::InvalidArgs);
                }
                Ok(Self::HeapPool {
                    max_pages,
                    rights: rights & requested_rights,
                })
            }
        }
    }

    /// Kurzbezeichnung des Handle-Typs für `capls`.
    pub const fn kind_label(&self) -> &'static str {
        match self {
            Self::Empty => "Empty",
            Self::Endpoint { .. } => "Endpoint",
            Self::ReplyCap { .. } => "ReplyCap",
            Self::KernelService { .. } => "KernelService",
            Self::SharedMem { .. } => "SharedMem",
            Self::ReadOnlyKernelPage { .. } => "RoKernelPage",
            Self::VerifiedElf { .. } => "VerifiedElf",
            Self::ProcessControl { .. } => "ProcControl",
            Self::DeviceMmio { .. } => "DeviceMmio",
            Self::PciDevice { .. } => "PciDevice",
            Self::IrqControl { .. } => "IrqControl",
            Self::DmaPool { .. } => "DmaPool",
            Self::DmaMem { .. } => "DmaMem",
            Self::HeapPool { .. } => "HeapPool",
        }
    }
}

/// Userspace-Delegationsdeskriptor für `sys_spawn` (`caps_ptr`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CapDelegationSpec {
    pub src_handle: u32,
    pub dst_slot: u32,
    pub rights_mask: u16,
    pub _pad: u16,
}

/// Feste 32-Slot-Capability-Tabelle pro Prozess.
#[derive(Clone, Copy, Debug)]
pub struct HandleTable {
    pub slots: [HandleEntry; MAX_HANDLES],
}

impl Default for HandleTable {
    fn default() -> Self {
        Self::new()
    }
}

impl HandleTable {
    pub const fn new() -> Self {
        Self {
            slots: [HandleEntry::Empty; MAX_HANDLES],
        }
    }

    /// Initialisiert alle 32 Slots sicher per `ptr::write` direkt in rohem Speicher
    /// (verhindert die `alloc_zeroed`-Niche-Falle bei Rust-Enums!).
    ///
    /// # Safety
    /// `raw` muss auf gültigen, beschreibbaren Speicher der Größe `size_of::<HandleTable>()` zeigen.
    pub unsafe fn init_in_place(raw: *mut Self) {
        let slots_ptr = unsafe { core::ptr::addr_of_mut!((*raw).slots) as *mut HandleEntry };
        for i in 0..MAX_HANDLES {
            unsafe {
                slots_ptr.add(i).write(HandleEntry::Empty);
            }
        }
    }

    /// Schließt sämtliche offenen Capabilities (`0` Capability-Leaks beim `Parked`-Übergang!).
    pub fn clear_all(&mut self) {
        self.slots.fill(HandleEntry::Empty);
    }

    /// Fügt eine Capability in den ersten freien Slot ein.
    pub fn insert(&mut self, entry: HandleEntry) -> Option<u32> {
        let idx = self.slots.iter().position(|s| s.is_empty())?;
        self.slots[idx] = entry;
        Some(idx as u32)
    }

    /// Fügt eine Capability gezielt in Slot `idx` ein (schlägt fehl, wenn belegt oder `>= 32`).
    pub fn insert_at(&mut self, idx: u32, entry: HandleEntry) -> bool {
        let i = idx as usize;
        if i >= MAX_HANDLES || !self.slots[i].is_empty() {
            return false;
        }
        self.slots[i] = entry;
        true
    }

    /// Liest eine Capability an `handle`.
    #[inline]
    pub fn get(&self, handle: u32) -> Option<&HandleEntry> {
        let e = self.slots.get(handle as usize)?;
        if e.is_empty() {
            None
        } else {
            Some(e)
        }
    }

    /// Entnimmt und löscht eine Capability atomar (z. B. zum Einmal-Verbrauch eines `ReplyCap`).
    pub fn take(&mut self, handle: u32) -> Option<HandleEntry> {
        let slot = self.slots.get_mut(handle as usize)?;
        if slot.is_empty() {
            return None;
        }
        Some(core::mem::replace(slot, HandleEntry::Empty))
    }

    /// Delegiert eine Capability aus `src` unter strenger Rechte-Abschwächung in `self`.
    pub fn delegate_from(
        &mut self,
        src: &HandleTable,
        src_handle: u32,
        requested_rights: u16,
        dst_slot: Option<u32>,
    ) -> Result<u32, Errno> {
        let src_entry = src.get(src_handle).ok_or(Errno::InvalidHandle)?;
        let delegated = src_entry.attenuate_for_delegation(requested_rights)?;
        if let Some(slot) = dst_slot {
            if !self.insert_at(slot, delegated) {
                return Err(Errno::InvalidArgs);
            }
            Ok(slot)
        } else {
            self.insert(delegated).ok_or(Errno::OutOfMemory)
        }
    }

    /// Anzahl belegter Slots in dieser Tabelle.
    pub fn used_count(&self) -> usize {
        self.slots.iter().filter(|s| !s.is_empty()).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rights_delegation_can_only_attenuate_never_escalate() {
        let mut parent = HandleTable::new();
        let mut child = HandleTable::new();

        // 1. Handle MIT RIGHT_DELEGATE darf mit Teilmenge vererbt werden.
        let h_ep = parent
            .insert(HandleEntry::Endpoint {
                target: ProcessId::new(2, 1),
                rights: RIGHT_CALL | RIGHT_PULSE | RIGHT_DELEGATE,
            })
            .unwrap();
        let c_ep = child
            .delegate_from(&parent, h_ep, RIGHT_CALL, Some(0))
            .expect("attenuated delegation must succeed");
        assert_eq!(c_ep, 0);
        assert_eq!(
            child.get(0),
            Some(&HandleEntry::Endpoint {
                target: ProcessId::new(2, 1),
                rights: RIGHT_CALL,
            })
        );

        // Kind hat kein RIGHT_DELEGATE erhalten -> Weitervererbung abgelehnt!
        let mut grandchild = HandleTable::new();
        assert_eq!(
            grandchild.delegate_from(&child, 0, RIGHT_CALL, None),
            Err(Errno::InvalidHandle)
        );

        // 2. Eskalationsversuch (RIGHT_WRITE oder RIGHT_EXEC nicht in Quelle) -> InvalidArgs!
        assert_eq!(
            child.delegate_from(&parent, h_ep, RIGHT_CALL | RIGHT_WRITE, Some(1)),
            Err(Errno::InvalidArgs)
        );
        assert_eq!(
            child.delegate_from(&parent, h_ep, RIGHT_CALL | RIGHT_EXEC, Some(1)),
            Err(Errno::InvalidArgs)
        );

        // 3. Handle OHNE RIGHT_DELEGATE darf überhaupt nicht delegiert werden.
        let h_no_del = parent
            .insert(HandleEntry::KernelService {
                kind: KernelServiceKind::HeapStatsReadOnly,
                rights: RIGHT_CALL | RIGHT_READ,
            })
            .unwrap();
        assert_eq!(
            child.delegate_from(&parent, h_no_del, RIGHT_CALL, None),
            Err(Errno::InvalidHandle)
        );

        // 4. Einmal-ReplyCap ist niemals delegierbar.
        let h_reply = parent
            .insert(HandleEntry::ReplyCap {
                client: ProcessId::new(3, 1),
                token: 42,
            })
            .unwrap();
        assert_eq!(
            child.delegate_from(&parent, h_reply, RIGHT_CALL, None),
            Err(Errno::InvalidHandle)
        );

        // 5. ReadOnlyKernelPage darf niemals RIGHT_WRITE erhalten.
        let h_clk = parent
            .insert(HandleEntry::ReadOnlyKernelPage {
                kind: KernelPageKind::ClockPage,
                rights: RIGHT_READ | RIGHT_DELEGATE,
            })
            .unwrap();
        assert_eq!(
            child.delegate_from(&parent, h_clk, RIGHT_READ | RIGHT_WRITE, Some(2)),
            Err(Errno::InvalidArgs)
        );
        assert!(child
            .delegate_from(&parent, h_clk, RIGHT_READ, Some(2))
            .is_ok());
    }
}
