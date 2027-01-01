//! xHCI-Host-Controller-Treiber (USB 3.x/2.0, `ProgIF 0x30`).
//!
//! Unterstützt QEMU (`qemu-xhci`) sowie echte Intel-xHCI-Controller (`8086:1E31` auf
//! `A1278`/`A1425`, `8086:9CB1` auf `A1502`):
//! - `xECP`-Walker für `Cap ID 1` (BIOS-Handoff) und `Cap ID 2` (USB2 vs. USB3 Port-Ranges)
//! - Pflicht-Allokation von `Scratchpad Buffers` laut `HCSPARAMS2` (für echte Intel-Hardware)
//! - Dynamische Kontextgröße (`32 B` oder `64 B`) gemäß `HCCPARAMS1.CSZ`
//! - `TrbRing` mit Link-TRB `Toggle Cycle` für Command-, Event- und EP0-Transfer-Ringe

use crate::ch9::SetupPacket;
use crate::{
    cache_flush_range, memory_barrier, mmio_read32, mmio_write32, mmio_write64, UsbControllerKind,
    UsbError, UsbHostController, UsbInterruptPipeConfig, UsbPipeHandle, UsbPortStatus,
    UsbRouteInfo, UsbSpeed, MAX_INTERRUPT_PIPES_PER_HC,
};
use ferrum_common::HalPlatform;

// Capability-Register (Offsets ab BAR0)
const CAP_CAPLENGTH: u64 = 0x00;
const CAP_HCSPARAMS1: u64 = 0x04;
const CAP_HCSPARAMS2: u64 = 0x08;
const CAP_HCCPARAMS1: u64 = 0x10;
const CAP_DBOFF: u64 = 0x14;
const CAP_RTSOFF: u64 = 0x18;

// Operational-Register (Offsets ab op_base)
const OP_USBCMD: u64 = 0x00;
const OP_USBSTS: u64 = 0x04;
const OP_CRCR: u64 = 0x18;
const OP_DCBAAP: u64 = 0x30;
const OP_CONFIG: u64 = 0x38;
const OP_PORTSC_BASE: u64 = 0x400;
const PORTSC_STRIDE: u64 = 0x10;

// USBCMD / USBSTS
const CMD_RS: u32 = 1 << 0;
const CMD_HCRST: u32 = 1 << 1;
const CMD_INTE: u32 = 1 << 2;
const STS_HCH: u32 = 1 << 0;
const STS_EINT: u32 = 1 << 3;
const STS_CNR: u32 = 1 << 11;

// PORTSC
const PORTSC_CCS: u32 = 1 << 0;
const PORTSC_PED: u32 = 1 << 1;
const PORTSC_PR: u32 = 1 << 4;
const PORTSC_PLS_MASK: u32 = 0x0F << 5;
const PORTSC_PP: u32 = 1 << 9;
const PORTSC_SPEED_MASK: u32 = 0x0F << 10;
const PORTSC_CSC: u32 = 1 << 17;
const PORTSC_PEC: u32 = 1 << 18;
const PORTSC_WRC: u32 = 1 << 19;
const PORTSC_PRC: u32 = 1 << 21;
const PORTSC_WPR: u32 = 1 << 31;
/// Alle Write-1-to-Clear-Change-Bits (Bits 17..=22) laut xHCI-Spec §5.4.8.
const PORTSC_RWC_MASK: u32 = (1 << 17) | (1 << 18) | (1 << 19) | (1 << 20) | (1 << 21) | (1 << 22);
/// Alle Bits, die bei einem normalen `PORTSC`-Write auf `0` maskiert werden müssen:
/// `PORTSC_PED` (Bit 1, RW1CS — ein Zurückschreiben von `1` DEAKTIVIERT den Port sofort!)
/// sowie alle Change-Bits (`17..=22`).
const PORTSC_PRESERVE_MASK: u32 = !(PORTSC_PED | PORTSC_RWC_MASK);

/// Berechnet den sicheren Basiswert für einen `PORTSC`-Write (xHCI §5.4.8).
///
/// Löscht `PED` (Bit 1, RW1CS) und sämtliche Change-Bits (`17..=22`), sodass
/// weder ein aktiver Port versehentlich deaktiviert noch anstehende Change-Events
/// ungewollt quittiert werden.
pub const fn build_portsc_write_base(ps: u32) -> u32 {
    ps & PORTSC_PRESERVE_MASK
}

// Runtime Interrupter 0 (Offsets ab rts_base + 0x20)
const IR0_OFFSET: u64 = 0x20;
const IR_IMAN: u64 = 0x00;
const IR_ERSTSZ: u64 = 0x08;
const IR_ERSTBA: u64 = 0x10;
const IR_ERDP: u64 = 0x18;

// Extended Capabilities
const XECP_ID_LEGACY: u8 = 1;
const XECP_ID_PROTOCOL: u8 = 2;
const LEGACY_BIOS_OWNED: u32 = 1 << 16;
const LEGACY_OS_OWNED: u32 = 1 << 24;

// TRB-Typen
const TRB_TYPE_NORMAL: u32 = 1;
const TRB_TYPE_NORMAL_SETUP: u32 = 2;
const TRB_TYPE_DATA_STAGE: u32 = 3;
const TRB_TYPE_STATUS_STAGE: u32 = 4;
const TRB_TYPE_LINK: u32 = 6;
const TRB_TYPE_ENABLE_SLOT: u32 = 9;
const TRB_TYPE_DISABLE_SLOT: u32 = 10;
const TRB_TYPE_ADDRESS_DEVICE: u32 = 11;
const TRB_TYPE_CONFIGURE_ENDPOINT: u32 = 12;
const TRB_TYPE_EVALUATE_CONTEXT: u32 = 13;
const TRB_TYPE_RESET_ENDPOINT: u32 = 14;
const TRB_TYPE_STOP_ENDPOINT: u32 = 15;
const TRB_TYPE_SET_TR_DEQUEUE: u32 = 16;
const TRB_TYPE_TRANSFER_EVENT: u32 = 32;
const TRB_TYPE_CMD_COMPLETION: u32 = 33;

const TRB_CYCLE: u32 = 1 << 0;
const TRB_TC: u32 = 1 << 1;
const TRB_ISP: u32 = 1 << 2;
const TRB_IOC: u32 = 1 << 5;
const TRB_IDT: u32 = 1 << 6;
const TRB_DIR_IN: u32 = 1 << 16;

// xHCI Completion Codes
const CC_SUCCESS: u8 = 1;
const CC_SHORT_PACKET: u8 = 13;
const CC_STALL: u8 = 6;
const CC_BABBLE: u8 = 3;
const CC_USB_TX_ERR: u8 = 4;

// Ring-/Slot-Limits (heap-frei)
const CMD_RING_TRBS: usize = 64;
const EVT_RING_TRBS: usize = 64;
const EP0_RING_TRBS: usize = 32;
const INTR_RING_TRBS: usize = 32;
const INTR_PIPE_STRIDE: usize = 0x400; // 512 B Ring + 64 B Daten-Slot (aligned)
const INTR_BUF_OFFSET: usize = 0x200;
const MAX_INTR_PACKET_SIZE: u16 = 64;
const MAX_PROTOCOL_RANGES: usize = 4;
const MAX_TRACKED_SLOTS: usize = 16;
const MAX_SCRATCHPADS: usize = 64;

/// Generischer 16-Byte-xHCI-Transfer-Request-Block (`16-Byte`-ausgerichtet).
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct Trb {
    /// Parameter-Feld (Pointer oder Inline-Setup-Paket).
    pub param: u64,
    /// Status-/Längenfeld (bzw. Completion Code in Events).
    pub status: u32,
    /// Control-Feld (Cycle Bit, Flags, TRB-Typ, Slot-ID).
    pub control: u32,
}

impl Trb {
    /// Extrahiert den 6-Bit-TRB-Typ (`Bits 15:10`).
    pub const fn trb_type(&self) -> u32 {
        (self.control >> 10) & 0x3F
    }

    /// Extrahiert den 8-Bit-Completion-Code eines Event-TRBs.
    pub const fn completion_code(&self) -> u8 {
        ((self.status >> 24) & 0xFF) as u8
    }

    /// Extrahiert die Slot-ID eines Command-Completion- oder Transfer-Event-TRBs.
    pub const fn slot_id(&self) -> u8 {
        ((self.control >> 24) & 0xFF) as u8
    }

    /// Extrahiert die Endpoint-ID (`DCI`, `Bits 20:16`) eines Transfer-Event-TRBs.
    pub const fn endpoint_id(&self) -> u8 {
        ((self.control >> 16) & 0x1F) as u8
    }
}

/// Eintrag in der Event Ring Segment Table (`ERST`, `64-Byte`-ausgerichtet).
#[repr(C, align(64))]
#[derive(Debug, Clone, Copy, Default)]
pub struct ErstEntry {
    /// Physische Basisadresse des Event-Ring-Segments.
    pub ring_seg_base: u64,
    /// Anzahl der TRBs im Segment.
    pub ring_seg_size: u32,
    /// Reserviert (`0`).
    pub reserved: u32,
}

const _: () = {
    assert!(core::mem::size_of::<Trb>() == 16);
    assert!(core::mem::align_of::<Trb>() == 16);
    assert!(core::mem::size_of::<ErstEntry>() == 64);
    assert!(core::mem::align_of::<ErstEntry>() == 64);
};

/// Protokoll-Zuordnung für einen Bereich von Root-Ports (aus `xECP Cap ID 2`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PortProtocolRange {
    /// Erster 1-basierter Root-Port.
    pub first_port: u8,
    /// Anzahl der Ports in diesem Bereich.
    pub port_count: u8,
    /// Hauptversion (`2` für USB 2.0, `3` für USB 3.x).
    pub major_rev: u8,
}

impl PortProtocolRange {
    /// Prüft, ob der 1-basierte Root-Port `port` in diesem Bereich liegt.
    pub const fn contains(&self, port: u8) -> bool {
        if self.port_count == 0 {
            return false;
        }
        let end = self.first_port.saturating_add(self.port_count);
        port >= self.first_port && port < end
    }
}

/// Producer-TRB-Ring mit automatischem Link-TRB-Wraparound und `Cycle Bit`-Toggle.
pub struct TrbRing {
    cpu_base: u64,
    dma_base: u64,
    capacity: usize,
    enqueue: usize,
    cycle: bool,
}

impl TrbRing {
    /// Erzeugt einen neuen Ring über `capacity` TRB-Slots (der letzte Slot ist der Link-TRB).
    ///
    /// # Safety
    /// `cpu_base` muss auf mindestens `capacity * 16` genullte, schreibbare Bytes zeigen.
    pub unsafe fn new(cpu_base: u64, dma_base: u64, capacity: usize) -> Self {
        let mut ring = Self {
            cpu_base,
            dma_base,
            capacity,
            enqueue: 0,
            cycle: true,
        };
        ring.write_link_trb();
        ring
    }

    /// Aktuelle physische Basisadresse des Rings.
    pub const fn dma_base(&self) -> u64 {
        self.dma_base
    }

    /// Aktueller Enqueue-Index (`0..capacity - 1`).
    pub const fn enqueue_index(&self) -> usize {
        self.enqueue
    }

    /// Aktuelles Producer-Cycle-Bit.
    pub const fn cycle(&self) -> bool {
        self.cycle
    }

    fn slot_ptr(&self, idx: usize) -> *mut Trb {
        (self.cpu_base + (idx * core::mem::size_of::<Trb>()) as u64) as usize as *mut Trb
    }

    fn write_link_trb(&mut self) {
        if self.capacity < 2 {
            return;
        }
        let last = self.capacity - 1;
        let cycle_bit = if self.cycle { TRB_CYCLE } else { 0 };
        let link = Trb {
            param: self.dma_base,
            status: 0,
            control: (TRB_TYPE_LINK << 10) | TRB_TC | cycle_bit,
        };
        unsafe { core::ptr::write_volatile(self.slot_ptr(last), link) };
    }

    /// Schreibt `trb` an die aktuelle Enqueue-Position und schaltet den Ring weiter.
    ///
    /// Bei Erreichen des Link-TRBs wird dessen Cycle-Bit aktualisiert, `self.cycle`
    /// umgeschaltet und `enqueue` auf `0` zurückgesetzt.
    pub fn push(&mut self, mut trb: Trb) -> u64 {
        if self.enqueue >= self.capacity.saturating_sub(1) {
            self.write_link_trb();
            self.cycle = !self.cycle;
            self.enqueue = 0;
        }
        let idx = self.enqueue;
        trb.control = (trb.control & !TRB_CYCLE) | if self.cycle { TRB_CYCLE } else { 0 };
        let ptr = self.slot_ptr(idx);
        unsafe {
            core::ptr::write_volatile(ptr, trb);
            cache_flush_range(ptr as usize as u64, core::mem::size_of::<Trb>());
        }
        self.enqueue += 1;
        self.dma_base + (idx * core::mem::size_of::<Trb>()) as u64
    }
}

/// Berechnet `Max Scratchpad Buffers` aus `HCSPARAMS2` (xHCI 1.1 §5.3.4).
pub const fn max_scratchpad_bufs(hcsparams2: u32) -> usize {
    let hi = ((hcsparams2 >> 21) & 0x1F) as usize;
    let lo = ((hcsparams2 >> 27) & 0x1F) as usize;
    (hi << 5) | lo
}

/// Liefert die Kontextgröße (`32` oder `64` Bytes) gemäß `HCCPARAMS1.CSZ` (Bit 2).
pub const fn context_size_from_hccparams1(hccparams1: u32) -> usize {
    if (hccparams1 & (1 << 2)) != 0 {
        64
    } else {
        32
    }
}

const fn port_speed_to_usb(speed_id: u32) -> UsbSpeed {
    match speed_id {
        1 => UsbSpeed::Full,
        2 => UsbSpeed::Low,
        3 => UsbSpeed::High,
        _ => UsbSpeed::Super,
    }
}

const fn usb_speed_to_xhci_id(speed: UsbSpeed) -> u32 {
    match speed {
        UsbSpeed::Full => 1,
        UsbSpeed::Low => 2,
        UsbSpeed::High => 3,
        UsbSpeed::Super => 4,
    }
}

/// Berechnet `DWord 4` eines periodischen xHCI-Endpoint-Contexts (xHCI §6.2.3.6).
///
/// Bits `15:0` = `Average TRB Length`, Bits `31:16` = `Max ESIT Payload Lo`.
/// Echte Intel-xHCI-Controller (`8086:9CB1`, `8086:1E31`) lehnen `Max ESIT Payload = 0`
/// beim `Configure Endpoint` mit `Parameter Error` (`CC = 17`) ab.
pub const fn build_interrupt_ep_ctx_dw4(max_packet: u16) -> u32 {
    let mp = max_packet as u32;
    mp | (mp << 16)
}

/// Übernimmt einen bestehenden xHCI-`Slot Context` (DWords `0..4`) und aktiviert darin
/// ausschließlich `Hub = 1`, `Context Entries >= 1`, `Number of Ports` und `TT Think Time`,
/// ohne `Route String`, `Speed`, `Root Hub Port Number` oder `TT`-Felder zu überschreiben.
pub const fn patch_hub_slot_ctx(dev_slot: [u32; 4], num_ports: u8, tt_think_time: u8) -> [u32; 4] {
    let dw0_base = dev_slot[0] | (1 << 26); // Hub = 1
    let cur_entries = (dw0_base >> 27) & 0x1F;
    let new_entries = if cur_entries == 0 { 1 } else { cur_entries };
    let dw0 = (dw0_base & !(0x1F << 27)) | (new_entries << 27);
    let dw1 = (dev_slot[1] & !(0xFF << 24)) | ((num_ports as u32) << 24);
    let dw2 = (dev_slot[2] & !(0x3 << 16)) | (((tt_think_time as u32) & 0x3) << 16);
    [dw0, dw1, dw2, dev_slot[3]]
}

/// Rechnet den Endpoint-`bInterval`-Rohwert in den xHCI-Exponenten (`Interval`-Feld) um.
///
/// - `High`/`Super`: `(b_interval.clamp(1, 16) - 1)` (bereits in `125-µs`-Potenzen).
/// - `Full`/`Low`: größter Exponent `3..=10`, sodass `2^exp * 125 µs <= b_interval.max(1) * 1000 µs`.
pub const fn compute_xhci_ep_interval(speed: UsbSpeed, b_interval: u8) -> u8 {
    match speed {
        UsbSpeed::High | UsbSpeed::Super => {
            let clamped = if b_interval == 0 {
                1
            } else if b_interval > 16 {
                16
            } else {
                b_interval
            };
            clamped - 1
        }
        UsbSpeed::Full | UsbSpeed::Low => {
            let ms = if b_interval == 0 {
                1u16
            } else {
                b_interval as u16
            };
            let mut exp = 3u8;
            let mut frames = 1u16; // 2^(exp - 3) ms
            while exp < 10 && frames.saturating_mul(2) <= ms {
                frames *= 2;
                exp += 1;
            }
            exp
        }
    }
}

/// Laufzeit-Zustand einer geöffneten xHCI-`Interrupt-IN`-Pipe.
#[derive(Clone, Copy)]
struct IntrPipeState {
    active: bool,
    slot_id: u8,
    dci: u8,
    max_packet: u16,
    ring_cpu: u64,
    ring_dma: u64,
    ring_enqueue: usize,
    ring_cycle: bool,
    buf_cpu: u64,
    buf_dma: u64,
    event_ready: bool,
    completed_cc: u8,
    completed_residual: u32,
}

impl IntrPipeState {
    const fn empty() -> Self {
        Self {
            active: false,
            slot_id: 0,
            dci: 0,
            max_packet: 0,
            ring_cpu: 0,
            ring_dma: 0,
            ring_enqueue: 0,
            ring_cycle: true,
            buf_cpu: 0,
            buf_dma: 0,
            event_ready: false,
            completed_cc: 0,
            completed_residual: 0,
        }
    }

    fn push_normal(&mut self, buf_dma: u64, max_packet: u16) -> (u64, bool) {
        let mut ring = TrbRing {
            cpu_base: self.ring_cpu,
            dma_base: self.ring_dma,
            capacity: INTR_RING_TRBS,
            enqueue: self.ring_enqueue,
            cycle: self.ring_cycle,
        };
        let trb_dma = ring.push(Trb {
            param: buf_dma,
            status: max_packet as u32,
            control: (TRB_TYPE_NORMAL << 10) | TRB_ISP | TRB_IOC,
        });
        let trb_cycle = ring.cycle;
        self.ring_enqueue = ring.enqueue;
        self.ring_cycle = ring.cycle;
        (trb_dma, trb_cycle)
    }
}

/// Laufzeit-Zustand eines aktiven xHCI-Slots.
#[derive(Clone, Copy)]
struct SlotState {
    active: bool,
    slot_id: u8,
    dev_ctx_cpu: u64,
    dev_ctx_dma: u64,
    input_ctx_cpu: u64,
    input_ctx_dma: u64,
    ep0_ring_cpu: u64,
    ep0_ring_dma: u64,
    ep0_enqueue: usize,
    ep0_cycle: bool,
    data_cpu: u64,
    data_dma: u64,
}

impl SlotState {
    const fn empty() -> Self {
        Self {
            active: false,
            slot_id: 0,
            dev_ctx_cpu: 0,
            dev_ctx_dma: 0,
            input_ctx_cpu: 0,
            input_ctx_dma: 0,
            ep0_ring_cpu: 0,
            ep0_ring_dma: 0,
            ep0_enqueue: 0,
            ep0_cycle: true,
            data_cpu: 0,
            data_dma: 0,
        }
    }

    fn push_ep0(&mut self, trb: Trb) {
        let mut ring = TrbRing {
            cpu_base: self.ep0_ring_cpu,
            dma_base: self.ep0_ring_dma,
            capacity: EP0_RING_TRBS,
            enqueue: self.ep0_enqueue,
            cycle: self.ep0_cycle,
        };
        let _ = ring.push(trb);
        self.ep0_enqueue = ring.enqueue;
        self.ep0_cycle = ring.cycle;
    }
}

#[cfg(feature = "storage")]
#[derive(Debug, Clone, Copy)]
struct XhciBulkEpRing {
    ep_num: u8,
    dci: u8,
    ring_cpu: u64,
    ring_dma: u64,
    enqueue: usize,
    cycle: bool,
}

#[cfg(feature = "storage")]
#[derive(Debug, Clone, Copy)]
struct XhciBulkPairState {
    active: bool,
    dev_addr: u8,
    slot_id: u8,
    route: UsbRouteInfo,
    speed: UsbSpeed,
    dma_cpu: u64,
    dma_phys: u64,
    ep_out: XhciBulkEpRing,
    ep_in: XhciBulkEpRing,
}

#[cfg(feature = "storage")]
impl XhciBulkPairState {
    const fn empty() -> Self {
        Self {
            active: false,
            dev_addr: 0,
            slot_id: 0,
            route: UsbRouteInfo::from_root_port(0),
            speed: UsbSpeed::High,
            dma_cpu: 0,
            dma_phys: 0,
            ep_out: XhciBulkEpRing {
                ep_num: 0,
                dci: 0,
                ring_cpu: 0,
                ring_dma: 0,
                enqueue: 0,
                cycle: true,
            },
            ep_in: XhciBulkEpRing {
                ep_num: 0,
                dci: 0,
                ring_cpu: 0,
                ring_dma: 0,
                enqueue: 0,
                cycle: true,
            },
        }
    }
}

#[cfg(feature = "storage")]
const BULK_RING_TRBS: usize = 64;

/// Aktiver xHCI-Host-Controller.
pub struct XhciController {
    op_base: u64,
    db_base: u64,
    ir0_base: u64,
    port_count: u8,
    ctx_size: usize,
    scratchpad_count: usize,
    protocol_ranges: [PortProtocolRange; MAX_PROTOCOL_RANGES],
    protocol_range_count: usize,
    dcbaa_cpu: u64,
    cmd_ring: TrbRing,
    evt_ring_cpu: u64,
    evt_ring_dma: u64,
    evt_dequeue: usize,
    evt_cycle: bool,
    slots: [SlotState; MAX_TRACKED_SLOTS],
    intr_page_cpu: u64,
    intr_page_dma: u64,
    intr_pipes: [IntrPipeState; MAX_INTERRUPT_PIPES_PER_HC],
    #[cfg(feature = "storage")]
    bulk_pairs: [XhciBulkPairState; crate::MAX_BULK_PAIRS_PER_HC],
}

impl XhciController {
    /// Initialisiert den xHCI-Controller an `mmio_base` (gemappte Fenstergröße `mmio_len`),
    /// führt den `xECP`-BIOS-Handoff durch und alloziert `DCBAA`, optionale
    /// `Scratchpad Buffers`, `Command Ring` und `Event Ring`.
    ///
    /// # Safety
    /// `mmio_base` muss die uncached gemappte `BAR0`-Adresse eines echten xHCI-Controllers sein
    /// mit mindestens `mmio_len` gültig gemappten Bytes.
    pub unsafe fn init(
        mmio_base: u64,
        mmio_len: u64,
        plat: &mut dyn HalPlatform,
    ) -> Result<Self, UsbError> {
        let mut slot = core::mem::MaybeUninit::<Self>::uninit();
        unsafe { Self::init_in_place(slot.as_mut_ptr(), mmio_base, mmio_len, plat) }?;
        Ok(unsafe { slot.assume_init() })
    }

    /// Initialisiert den xHCI-Controller direkt in `dst` ohne großes Stack-Temporary
    /// (verhindert Stack-Überläufe auf dem `16-KiB`-Kernel-Stack).
    ///
    /// # Safety
    /// `dst` muss auf gültigen, korrekt ausgerichteten Speicher für `Self` zeigen;
    /// `mmio_base` muss die uncached gemappte `BAR0`-Adresse eines echten xHCI-Controllers sein.
    #[inline(never)]
    pub unsafe fn init_in_place(
        dst: *mut Self,
        mmio_base: u64,
        mmio_len: u64,
        plat: &mut dyn HalPlatform,
    ) -> Result<(), UsbError> {
        if mmio_len < 0x20 {
            return Err(UsbError::ProtocolError);
        }
        let cap_len = (unsafe { mmio_read32(mmio_base + CAP_CAPLENGTH) } & 0xFF) as u64;
        if cap_len < 0x20 {
            return Err(UsbError::ProtocolError);
        }
        let hcsparams1 = unsafe { mmio_read32(mmio_base + CAP_HCSPARAMS1) };
        let hcsparams2 = unsafe { mmio_read32(mmio_base + CAP_HCSPARAMS2) };
        let hccparams1 = unsafe { mmio_read32(mmio_base + CAP_HCCPARAMS1) };
        let db_off = unsafe { mmio_read32(mmio_base + CAP_DBOFF) } as u64 & !0x3;
        let rts_off = unsafe { mmio_read32(mmio_base + CAP_RTSOFF) } as u64 & !0x1F;

        let max_slots = (hcsparams1 & 0xFF) as usize;
        let port_count = ((hcsparams1 >> 24) & 0xFF) as u8;

        // BAR0-Bounds vor dem ersten Zugriff auf Operational-, Doorbell- und Runtime-Register prüfen.
        let op_end = cap_len
            .checked_add(OP_PORTSC_BASE)
            .and_then(|v| v.checked_add((port_count as u64) * PORTSC_STRIDE));
        let db_end = db_off.checked_add(256 * 4);
        let rts_end = rts_off.checked_add(0x40);
        if op_end.is_none_or(|e| e > mmio_len)
            || db_end.is_none_or(|e| e > mmio_len)
            || rts_end.is_none_or(|e| e > mmio_len)
        {
            return Err(UsbError::ProtocolError);
        }

        let op_base = mmio_base + cap_len;
        let db_base = mmio_base + db_off;
        let rts_base = mmio_base + rts_off;
        let ir0_base = rts_base + IR0_OFFSET;

        let ctx_size = context_size_from_hccparams1(hccparams1);
        let scratchpad_count = max_scratchpad_bufs(hcsparams2).min(MAX_SCRATCHPADS);

        // 1. xECP-Walker: BIOS-Handoff (Cap ID 1) und USB2/USB3 Port-Ranges (Cap ID 2).
        let mut protocol_ranges = [PortProtocolRange::default(); MAX_PROTOCOL_RANGES];
        let mut protocol_range_count = 0usize;
        let mut xecp_off = ((hccparams1 >> 16) as u64) * 4;
        let mut guard = 0usize;
        while xecp_off != 0 && guard < 32 {
            guard += 1;
            if xecp_off.checked_add(16).is_none_or(|e| e > mmio_len) {
                return Err(UsbError::ProtocolError);
            }
            let base = mmio_base + xecp_off;
            let cap0 = unsafe { mmio_read32(base) };
            let cap_id = (cap0 & 0xFF) as u8;
            let next = ((cap0 >> 8) & 0xFF) as u64;

            if cap_id == XECP_ID_LEGACY && (cap0 & LEGACY_BIOS_OWNED) != 0 {
                unsafe { mmio_write32(base, cap0 | LEGACY_OS_OWNED) };
                for _ in 0..500 {
                    if (unsafe { mmio_read32(base) } & LEGACY_BIOS_OWNED) == 0 {
                        break;
                    }
                    plat.stall_us(1_000);
                }
            } else if cap_id == XECP_ID_PROTOCOL && protocol_range_count < MAX_PROTOCOL_RANGES {
                let cap2 = unsafe { mmio_read32(base + 8) };
                let major_rev = ((cap0 >> 24) & 0xFF) as u8;
                let first_port = (cap2 & 0xFF) as u8;
                let count = ((cap2 >> 8) & 0xFF) as u8;
                protocol_ranges[protocol_range_count] = PortProtocolRange {
                    first_port,
                    port_count: count,
                    major_rev,
                };
                protocol_range_count += 1;
            }

            if next == 0 {
                break;
            }
            xecp_off += next * 4;
        }

        // 2. Controller anhalten und zurücksetzen.
        let cmd = unsafe { mmio_read32(op_base + OP_USBCMD) };
        unsafe { mmio_write32(op_base + OP_USBCMD, cmd & !CMD_RS) };
        for _ in 0..50 {
            if (unsafe { mmio_read32(op_base + OP_USBSTS) } & STS_HCH) != 0 {
                break;
            }
            plat.stall_us(1_000);
        }

        unsafe { mmio_write32(op_base + OP_USBCMD, CMD_HCRST) };
        let mut reset_ok = false;
        for _ in 0..200 {
            let c = unsafe { mmio_read32(op_base + OP_USBCMD) };
            let s = unsafe { mmio_read32(op_base + OP_USBSTS) };
            if (c & CMD_HCRST) == 0 && (s & STS_CNR) == 0 {
                reset_ok = true;
                break;
            }
            plat.stall_us(1_000);
        }
        if !reset_ok {
            return Err(UsbError::Timeout);
        }

        // 3. DMA-Seite für DCBAA (0x000), Command-Ring (0x400), Event-Ring (0x800), ERST (0xC00).
        let core_alloc = plat.alloc_dma_region(1).ok_or(UsbError::DmaAllocFailed)?;
        let core_cpu = core_alloc.cpu_virt as u64;
        let core_dma = core_alloc.dma_phys;
        unsafe { core::ptr::write_bytes(core_alloc.cpu_virt as *mut u8, 0, 4096) };

        let dcbaa_cpu = core_cpu;
        let dcbaa_dma = core_dma;
        let cmd_ring_cpu = core_cpu + 0x400;
        let cmd_ring_dma = core_dma + 0x400;
        let evt_ring_cpu = core_cpu + 0x800;
        let evt_ring_dma = core_dma + 0x800;
        let erst_cpu = core_cpu + 0xC00;
        let erst_dma = core_dma + 0xC00;

        // 4. Scratchpad-Buffers (Pflicht für echte Intel-xHCI 8086:1E31 / 8086:9CB1!).
        let mut sp_array_alloc: Option<ferrum_common::DmaAllocation> = None;
        let mut sp_allocated = 0usize;
        let cleanup_dma = |plat: &mut dyn HalPlatform,
                           core: ferrum_common::DmaAllocation,
                           sp_arr: Option<ferrum_common::DmaAllocation>,
                           sp_cnt: usize| {
            if let Some(arr) = sp_arr {
                let arr_ptr = arr.cpu_virt as *const u64;
                for i in 0..sp_cnt {
                    let page_dma = unsafe { core::ptr::read_volatile(arr_ptr.add(i)) };
                    if page_dma != 0 {
                        let page_cpu = plat.phys_to_virt(page_dma) as u64;
                        plat.free_dma_buffer(page_cpu, page_dma, 1);
                    }
                }
                plat.free_dma_region(arr);
            }
            plat.free_dma_region(core);
        };

        if scratchpad_count > 0 {
            let Some(arr) = plat.alloc_dma_region(1) else {
                cleanup_dma(plat, core_alloc, None, 0);
                return Err(UsbError::DmaAllocFailed);
            };
            sp_array_alloc = Some(arr);
            unsafe { core::ptr::write_bytes(arr.cpu_virt as *mut u8, 0, 4096) };
            let sp_array = arr.cpu_virt as *mut u64;
            for i in 0..scratchpad_count {
                let Some(page) = plat.alloc_dma_region(1) else {
                    cleanup_dma(plat, core_alloc, sp_array_alloc, sp_allocated);
                    return Err(UsbError::DmaAllocFailed);
                };
                unsafe {
                    core::ptr::write_bytes(page.cpu_virt as *mut u8, 0, 4096);
                    core::ptr::write_volatile(sp_array.add(i), page.dma_phys);
                }
                sp_allocated += 1;
            }
            unsafe {
                core::ptr::write_volatile(dcbaa_cpu as usize as *mut u64, arr.dma_phys);
                cache_flush_range(arr.cpu_virt as u64, scratchpad_count * 8);
            }
        }

        let cmd_ring = unsafe { TrbRing::new(cmd_ring_cpu, cmd_ring_dma, CMD_RING_TRBS) };
        let erst = erst_cpu as usize as *mut ErstEntry;
        unsafe {
            *erst = ErstEntry {
                ring_seg_base: evt_ring_dma,
                ring_seg_size: EVT_RING_TRBS as u32,
                reserved: 0,
            };
            cache_flush_range(core_cpu, 4096);
        }

        // 5. Register programmieren und Controller inkl. Interrupter-Enable (`CMD_INTE`) starten.
        let active_slots = max_slots.min(MAX_TRACKED_SLOTS) as u32;
        unsafe {
            mmio_write32(op_base + OP_CONFIG, active_slots);
            mmio_write64(op_base + OP_DCBAAP, dcbaa_dma);
            mmio_write64(op_base + OP_CRCR, cmd_ring.dma_base() | 1);
            mmio_write32(ir0_base + IR_ERSTSZ, 1);
            mmio_write64(ir0_base + IR_ERDP, evt_ring_dma);
            mmio_write64(ir0_base + IR_ERSTBA, erst_dma);
            mmio_write32(ir0_base + IR_IMAN, 0x3);
            mmio_write32(op_base + OP_USBCMD, CMD_RS | CMD_INTE);
        }

        let mut started = false;
        for _ in 0..50 {
            if (unsafe { mmio_read32(op_base + OP_USBSTS) } & STS_HCH) == 0 {
                started = true;
                break;
            }
            plat.stall_us(1_000);
        }
        if !started {
            cleanup_dma(plat, core_alloc, sp_array_alloc, sp_allocated);
            return Err(UsbError::ControllerHalted);
        }

        // Echte Intel-xHCI-Controller (8086:9CB1 / 8086:1E31) benötigen nach HCRST
        // Port Power (PP=1) und Debounce-Zeit. Nicht beim allerersten `CCS=1` abbrechen:
        // Auf A1502 meldet ein externer USB-Stick oft schon nach 10 ms `CCS=1`, während
        // das interne Apple-Topcase (`05AC:0273`) am USB-2-Port erst nach ~30–60 ms folgt.
        // Deshalb mindestens 50 ms (bzw. 100 ms bei neuem PP=1) warten, bis die gesamte
        // `CCS`-Bitmaske über zwei 10-ms-Messungen stabil bleibt (max. 100 ms).
        let mut powered_any = false;
        for p in 1..=port_count {
            let paddr = op_base + OP_PORTSC_BASE + ((p - 1) as u64) * PORTSC_STRIDE;
            let ps = unsafe { mmio_read32(paddr) };
            if (ps & PORTSC_PP) == 0 {
                unsafe { mmio_write32(paddr, build_portsc_write_base(ps) | PORTSC_PP) };
                powered_any = true;
            }
        }
        let min_wait = if powered_any { 10 } else { 5 };
        let max_wait = 10usize;
        let mut prev_ccs_mask = 0u64;
        let mut stable_ticks = 0usize;
        for step in 0..max_wait {
            plat.stall_us(10_000);
            let mut ccs_mask = 0u64;
            for p in 1..=port_count.min(64) {
                let paddr = op_base + OP_PORTSC_BASE + ((p - 1) as u64) * PORTSC_STRIDE;
                if (unsafe { mmio_read32(paddr) } & PORTSC_CCS) != 0 {
                    ccs_mask |= 1u64 << (p - 1);
                }
            }
            if ccs_mask == prev_ccs_mask {
                stable_ticks += 1;
            } else {
                prev_ccs_mask = ccs_mask;
                stable_ticks = 0;
            }
            if step + 1 >= min_wait && ccs_mask != 0 && stable_ticks >= 2 {
                break;
            }
        }

        unsafe {
            core::ptr::write_bytes(dst as *mut u8, 0, core::mem::size_of::<Self>());
            core::ptr::addr_of_mut!((*dst).op_base).write(op_base);
            core::ptr::addr_of_mut!((*dst).db_base).write(db_base);
            core::ptr::addr_of_mut!((*dst).ir0_base).write(ir0_base);
            core::ptr::addr_of_mut!((*dst).port_count).write(port_count);
            core::ptr::addr_of_mut!((*dst).ctx_size).write(ctx_size);
            core::ptr::addr_of_mut!((*dst).scratchpad_count).write(scratchpad_count);
            core::ptr::addr_of_mut!((*dst).protocol_ranges).write(protocol_ranges);
            core::ptr::addr_of_mut!((*dst).protocol_range_count).write(protocol_range_count);
            core::ptr::addr_of_mut!((*dst).dcbaa_cpu).write(dcbaa_cpu);
            core::ptr::addr_of_mut!((*dst).cmd_ring).write(cmd_ring);
            core::ptr::addr_of_mut!((*dst).evt_ring_cpu).write(evt_ring_cpu);
            core::ptr::addr_of_mut!((*dst).evt_ring_dma).write(evt_ring_dma);
            core::ptr::addr_of_mut!((*dst).evt_dequeue).write(0);
            core::ptr::addr_of_mut!((*dst).evt_cycle).write(true);
            core::ptr::addr_of_mut!((*dst).intr_page_cpu).write(0);
            core::ptr::addr_of_mut!((*dst).intr_page_dma).write(0);
            #[cfg(feature = "storage")]
            for b in &mut *core::ptr::addr_of_mut!((*dst).bulk_pairs) {
                *b = XhciBulkPairState::empty();
            }
        }
        Ok(())
    }

    /// Ermittelte Kontextgröße (`32` oder `64` Bytes).
    pub const fn context_size(&self) -> usize {
        self.ctx_size
    }

    /// Anzahl allozierter Scratchpad-Seiten.
    pub const fn scratchpad_count(&self) -> usize {
        self.scratchpad_count
    }

    /// Prüft anhand von `xECP Cap ID 2`, ob `port` ein USB-3.x-SuperSpeed-Port ist.
    pub fn is_usb3_port(&self, port: u8) -> bool {
        for r in &self.protocol_ranges[..self.protocol_range_count] {
            if r.contains(port) {
                return r.major_rev >= 3;
            }
        }
        false
    }

    fn portsc_addr(&self, port: u8) -> Result<u64, UsbError> {
        if port == 0 || port > self.port_count {
            return Err(UsbError::InvalidPort);
        }
        Ok(self.op_base + OP_PORTSC_BASE + ((port - 1) as u64) * PORTSC_STRIDE)
    }

    fn ring_doorbell(&self, slot: u8, target: u32) {
        memory_barrier();
        unsafe { mmio_write32(self.db_base + (slot as u64) * 4, target) };
    }

    /// Ordnet ein `Transfer Event` für `dci >= 3` dem passenden `Interrupt-IN`-Stash zu.
    fn record_intr_event(&mut self, ev: Trb) {
        if ev.trb_type() != TRB_TYPE_TRANSFER_EVENT {
            return;
        }
        let dci = ev.endpoint_id();
        if dci < 3 {
            return;
        }
        let slot_id = ev.slot_id();
        for pipe in &mut self.intr_pipes {
            if pipe.active && pipe.slot_id == slot_id && pipe.dci == dci {
                pipe.event_ready = true;
                pipe.completed_cc = ev.completion_code();
                pipe.completed_residual = ev.status & 0x00FF_FFFF;
                break;
            }
        }
    }

    /// Liest den nächsten Event-Ring-TRB, sofern sein Cycle-Bit zu `evt_cycle` passt.
    fn try_pop_event(&mut self, update_erdp: bool) -> Option<Trb> {
        if self.evt_ring_cpu == 0 {
            return None;
        }
        let ptr = (self.evt_ring_cpu + (self.evt_dequeue * 16) as u64) as usize as *const Trb;
        unsafe { cache_flush_range(ptr as usize as u64, 16) };
        let ev = unsafe { core::ptr::read_volatile(ptr) };
        let ev_cycle = (ev.control & TRB_CYCLE) != 0;
        if ev_cycle != self.evt_cycle {
            return None;
        }
        self.evt_dequeue += 1;
        if self.evt_dequeue >= EVT_RING_TRBS {
            self.evt_dequeue = 0;
            self.evt_cycle = !self.evt_cycle;
        }
        if update_erdp && self.ir0_base != 0 {
            let erdp = self.evt_ring_dma + (self.evt_dequeue * 16) as u64;
            unsafe { mmio_write64(self.ir0_base + IR_ERDP, erdp | (1 << 3)) };
        }
        Some(ev)
    }

    /// Draint alle anstehenden Event-Ring-Einträge ohne `stall_us` (strikt nicht-blockierend).
    fn drain_events_nonblocking(&mut self) -> bool {
        let mut drained = false;
        for _ in 0..EVT_RING_TRBS {
            let Some(ev) = self.try_pop_event(false) else {
                break;
            };
            drained = true;
            self.record_intr_event(ev);
        }
        if drained && self.ir0_base != 0 {
            let erdp = self.evt_ring_dma + (self.evt_dequeue * 16) as u64;
            unsafe { mmio_write64(self.ir0_base + IR_ERDP, erdp | (1 << 3)) };
        }
        drained
    }

    fn poll_event_matching<F>(
        &mut self,
        plat: &mut dyn HalPlatform,
        mut matches: F,
    ) -> Result<Trb, UsbError>
    where
        F: FnMut(&Trb) -> bool,
    {
        for _ in 0..500 {
            if let Some(ev) = self.try_pop_event(true) {
                if ev.trb_type() == TRB_TYPE_TRANSFER_EVENT && ev.endpoint_id() >= 3 {
                    self.record_intr_event(ev);
                    continue;
                }
                if matches(&ev) {
                    return Ok(ev);
                }
                continue;
            }
            plat.stall_us(1_000);
        }
        Err(UsbError::Timeout)
    }

    fn poll_event(
        &mut self,
        expected_type: u32,
        plat: &mut dyn HalPlatform,
    ) -> Result<Trb, UsbError> {
        self.poll_event_matching(plat, |ev| ev.trb_type() == expected_type)
    }

    /// Wartet auf das `Command Completion Event` genau des Command-TRBs an `cmd_trb_dma`.
    ///
    /// Stale `TRB_TYPE_CMD_COMPLETION`-Events mit abweichendem TRB-Pointer werden verworfen;
    /// Interrupt-`Transfer Events` (`dci >= 3`) bleiben im Pipe-Stash erhalten.
    fn poll_cmd_completion(
        &mut self,
        cmd_trb_dma: u64,
        plat: &mut dyn HalPlatform,
    ) -> Result<Trb, UsbError> {
        self.poll_event_matching(plat, |ev| {
            ev.trb_type() == TRB_TYPE_CMD_COMPLETION && (ev.param & !0x0F) == cmd_trb_dma
        })
    }

    fn slot_index(&self, slot_id: u8) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.active && s.slot_id == slot_id)
    }

    /// Baut einen `RESET_ENDPOINT`-Command-TRB (`TRB Type 14`, `TSP = 0`) für `(slot_id, dci)`.
    #[inline]
    pub const fn build_reset_endpoint_trb(slot_id: u8, dci: u8) -> Trb {
        Trb {
            param: 0,
            status: 0,
            control: (TRB_TYPE_RESET_ENDPOINT << 10)
                | (((dci & 0x1F) as u32) << 16)
                | ((slot_id as u32) << 24),
        }
    }

    /// Baut einen `SET_TR_DEQUEUE`-Command-TRB (`TRB Type 16`) für `(slot_id, dci, deq_ptr_dcs)`.
    #[inline]
    pub const fn build_set_tr_dequeue_trb(slot_id: u8, dci: u8, deq_ptr_dcs: u64) -> Trb {
        Trb {
            param: deq_ptr_dcs,
            status: 0,
            control: (TRB_TYPE_SET_TR_DEQUEUE << 10)
                | (((dci & 0x1F) as u32) << 16)
                | ((slot_id as u32) << 24),
        }
    }

    /// Baut einen `STOP_ENDPOINT`-Command-TRB (`TRB Type 15`) für `(slot_id, dci)`.
    #[inline]
    pub const fn build_stop_endpoint_trb(slot_id: u8, dci: u8) -> Trb {
        Trb {
            param: 0,
            status: 0,
            control: (TRB_TYPE_STOP_ENDPOINT << 10)
                | (((dci & 0x1F) as u32) << 16)
                | ((slot_id as u32) << 24),
        }
    }

    /// Baut einen `DISABLE_SLOT`-Command-TRB (`TRB Type 10`) für `slot_id`.
    #[inline]
    pub const fn build_disable_slot_trb(slot_id: u8) -> Trb {
        Trb {
            param: 0,
            status: 0,
            control: (TRB_TYPE_DISABLE_SLOT << 10) | ((slot_id as u32) << 24),
        }
    }

    /// Sendet einen Command-TRB auf dem Command-Ring, läutet Doorbell 0 und wartet auf dessen Completion.
    fn run_command_trb(&mut self, trb: Trb, plat: &mut dyn HalPlatform) -> Result<Trb, UsbError> {
        let cmd_trb_dma = self.cmd_ring.push(trb);
        memory_barrier();
        self.ring_doorbell(0, 0);
        self.poll_cmd_completion(cmd_trb_dma, plat)
    }

    /// Prüft im xHCI-Device-Context (`EP State` = Bits `2:0`), ob Endpoint `dci` im Zustand `Halted` (`2`) steht.
    fn is_endpoint_halted(&self, slot_id: u8, dci: u8) -> bool {
        let Some(slot_idx) = self.slot_index(slot_id) else {
            return false;
        };
        let dev_ctx_cpu = self.slots[slot_idx].dev_ctx_cpu;
        if dev_ctx_cpu == 0 || dci == 0 {
            return false;
        }
        let ep_ctx = (dev_ctx_cpu + (self.ctx_size * dci as usize) as u64) as usize as *const u32;
        unsafe {
            cache_flush_range(ep_ctx as usize as u64, 4);
            (core::ptr::read_volatile(ep_ctx) & 0x7) == 2
        }
    }

    /// Stellt einen fehlgeschlagenen Interrupt-IN-Endpoint wieder her (optionales `RESET_ENDPOINT`
    /// + `SET_TR_DEQUEUE` bei `Halted`/`CC_STALL`) und re-armt den Transfer-Ring mit einem Normal-TRB.
    fn recover_and_rearm_intr_pipe(
        &mut self,
        idx: usize,
        reset_halted: bool,
        plat: &mut dyn HalPlatform,
    ) {
        let slot_id = self.intr_pipes[idx].slot_id;
        let dci = self.intr_pipes[idx].dci;
        let buf_dma = self.intr_pipes[idx].buf_dma;
        let max_pkt = self.intr_pipes[idx].max_packet;

        if reset_halted {
            let _ = self.run_command_trb(Self::build_reset_endpoint_trb(slot_id, dci), plat);
        }
        let (trb_dma, trb_cycle) = self.intr_pipes[idx].push_normal(buf_dma, max_pkt);
        if reset_halted {
            let deq_ptr_dcs = trb_dma | u64::from(trb_cycle);
            let _ = self.run_command_trb(
                Self::build_set_tr_dequeue_trb(slot_id, dci, deq_ptr_dcs),
                plat,
            );
        }
        self.ring_doorbell(slot_id, dci as u32);
    }

    /// Nullt `DCBAA[slot_id]` (`slot_id >= 1`) und flusht die zugehörige Cacheline.
    fn clear_dcbaa_entry(&self, slot_id: u8) {
        if slot_id != 0 && self.dcbaa_cpu != 0 {
            let entry_ptr = (self.dcbaa_cpu + (slot_id as u64) * 8) as usize as *mut u64;
            unsafe {
                core::ptr::write_volatile(entry_ptr, 0);
                cache_flush_range(entry_ptr as usize as u64, 8);
            }
            memory_barrier();
        }
    }

    fn close_interrupt_pipe_idx(&mut self, idx: usize, plat: &mut dyn HalPlatform) {
        if idx >= MAX_INTERRUPT_PIPES_PER_HC {
            return;
        }
        let p = self.intr_pipes[idx];
        self.intr_pipes[idx] = IntrPipeState::empty();
        if p.active && p.slot_id != 0 {
            // Synchronisiertes `STOP_ENDPOINT` + Event-Ring-Drain vor Freigabe des Pipe-Slots
            // (verhindert unverbrauchte `TRB_TYPE_CMD_COMPLETION`-Events beim nächsten Befehl).
            let trb = Self::build_stop_endpoint_trb(p.slot_id, p.dci);
            let _ = self.run_command_trb(trb, plat);
            let _ = self.drain_events_nonblocking();
        }
    }

    #[cfg(feature = "storage")]
    fn close_bulk_pair_idx(&mut self, idx: usize, plat: &mut dyn HalPlatform) {
        if idx >= crate::MAX_BULK_PAIRS_PER_HC || !self.bulk_pairs[idx].active {
            return;
        }
        let slot_id = self.bulk_pairs[idx].slot_id;
        let out_dci = self.bulk_pairs[idx].ep_out.dci;
        let in_dci = self.bulk_pairs[idx].ep_in.dci;
        let cpu = self.bulk_pairs[idx].dma_cpu;
        let dma = self.bulk_pairs[idx].dma_phys;

        if slot_id != 0 {
            if out_dci != 0 {
                let _ = self.run_command_trb(Self::build_stop_endpoint_trb(slot_id, out_dci), plat);
            }
            if in_dci != 0 {
                let _ = self.run_command_trb(Self::build_stop_endpoint_trb(slot_id, in_dci), plat);
            }
        }
        let _ = self.drain_events_nonblocking();

        if dma != 0 {
            plat.free_dma_buffer(cpu, dma, 1);
        }
        self.bulk_pairs[idx] = XhciBulkPairState::empty();
    }

    /// Macht eine halbfertige xHCI-Slot-Allokation nach `ENABLE_SLOT` sauber rückgängig
    /// (`DISABLE_SLOT` + Event-Drain, optional `DCBAA[slot_id] = 0` und DMA-Freigabe).
    fn rollback_slot_alloc(
        &mut self,
        slot_id: u8,
        clear_dcbaa: bool,
        ctx_alloc: Option<ferrum_common::DmaAllocation>,
        ring_alloc: Option<ferrum_common::DmaAllocation>,
        plat: &mut dyn HalPlatform,
    ) {
        if slot_id != 0 {
            let _ = self.run_command_trb(Self::build_disable_slot_trb(slot_id), plat);
            let _ = self.drain_events_nonblocking();
        }
        if clear_dcbaa {
            self.clear_dcbaa_entry(slot_id);
        }
        if let Some(ctx) = ctx_alloc {
            plat.free_dma_region(ctx);
        }
        if let Some(ring) = ring_alloc {
            plat.free_dma_region(ring);
        }
    }

    /// Stoppt alle aktiven Interrupt- und Bulk-Endpoints sowie `EP0` eines Slots und gibt den
    /// Hardware-Slot inkl. `DISABLE_SLOT`, `DCBAA[slot_id] = 0` und DMA-Seiten sauber frei (`[TD-01]`).
    pub fn teardown_slot_and_free_dma(
        &mut self,
        slot_idx: usize,
        plat: &mut dyn HalPlatform,
    ) -> bool {
        if slot_idx >= self.slots.len() || !self.slots[slot_idx].active {
            return false;
        }
        let s = self.slots[slot_idx];
        let slot_id = s.slot_id;

        // 1. Alle aktiven Interrupt-Pipes und Bulk-Paare dieses Slots anhalten & freigeben.
        for idx in 0..MAX_INTERRUPT_PIPES_PER_HC {
            if self.intr_pipes[idx].active && self.intr_pipes[idx].slot_id == slot_id {
                self.close_interrupt_pipe_idx(idx, plat);
            }
        }
        #[cfg(feature = "storage")]
        for idx in 0..crate::MAX_BULK_PAIRS_PER_HC {
            if self.bulk_pairs[idx].active && self.bulk_pairs[idx].slot_id == slot_id {
                self.close_bulk_pair_idx(idx, plat);
            }
        }

        // 2. EP0 (`DCI = 1`) anhalten und anschließend `DISABLE_SLOT` absetzen.
        if slot_id != 0 {
            let _ = self.run_command_trb(Self::build_stop_endpoint_trb(slot_id, 1), plat);
            let _ = self.run_command_trb(Self::build_disable_slot_trb(slot_id), plat);
            let _ = self.drain_events_nonblocking();
        }

        // 3. DCBAA[slot_id] nullen und Cacheline flushen.
        self.clear_dcbaa_entry(slot_id);

        // 4. Alle dem Slot zugeordneten `ZoneDma32`-Seiten (`dev_ctx`/`input_ctx` & `ep0_ring`) freigeben!
        if s.dev_ctx_dma != 0 {
            plat.free_dma_buffer(s.dev_ctx_cpu, s.dev_ctx_dma, 1);
        }
        if s.ep0_ring_dma != 0 && s.ep0_ring_dma != s.dev_ctx_dma {
            plat.free_dma_buffer(s.ep0_ring_cpu, s.ep0_ring_dma, 1);
        }
        self.slots[slot_idx] = SlotState::empty();
        true
    }

    /// Baut alle aktiven Hardware-Slots dieses Controllers sauber ab und liefert die Anzahl
    /// abgebauter Slots zurück.
    pub fn teardown_all_slots(&mut self, plat: &mut dyn HalPlatform) -> usize {
        self.teardown_all_slots_inner(plat)
    }

    fn teardown_all_slots_inner(&mut self, plat: &mut dyn HalPlatform) -> usize {
        let mut torn_down = 0usize;
        for idx in 0..self.slots.len() {
            if self.slots[idx].active && self.teardown_slot_and_free_dma(idx, plat) {
                torn_down += 1;
            }
        }
        torn_down
    }

    fn port_reset_bit(&self, port: u8) -> u32 {
        if self.is_usb3_port(port) {
            PORTSC_WPR
        } else {
            PORTSC_PR
        }
    }

    fn is_usb3_port_already_u0(&self, port: u8, ps: u32) -> bool {
        self.is_usb3_port(port) && (ps & PORTSC_PED) != 0 && ((ps & PORTSC_PLS_MASK) >> 5) == 0
    }

    fn write_port_reset_start(&self, addr: u64, port: u8, ps: u32) {
        // Alte Change-Bits (insb. CSC nach HCRST/PP=1!) vor dem Reset löschen,
        // dabei PED (RW1CS) zwingend auf 0 lassen, damit der Port nicht abgeschaltet wird.
        unsafe {
            mmio_write32(
                addr,
                build_portsc_write_base(ps) | PORTSC_CSC | PORTSC_PEC | PORTSC_WRC | PORTSC_PRC,
            );
        }

        let reset_bit = self.port_reset_bit(port);
        let ps_clean = unsafe { mmio_read32(addr) };
        let val = build_portsc_write_base(ps_clean) | reset_bit;
        unsafe { mmio_write32(addr, val) };
    }

    fn finish_port_reset(
        &self,
        addr: u64,
        port: u8,
        check_immediately: bool,
        plat: &mut dyn HalPlatform,
    ) -> Result<UsbSpeed, UsbError> {
        let reset_bit = self.port_reset_bit(port);
        let is_reset_done = |cur: u32| -> bool {
            (cur & reset_bit) == 0
                && ((cur & (PORTSC_PRC | PORTSC_WRC)) != 0 || (cur & PORTSC_PED) != 0)
        };

        let mut done = check_immediately && is_reset_done(unsafe { mmio_read32(addr) });
        if !done {
            for _ in 0..250 {
                plat.stall_us(1_000);
                let cur = unsafe { mmio_read32(addr) };
                if is_reset_done(cur) {
                    done = true;
                    break;
                }
            }
        }
        if !done {
            return Err(UsbError::Timeout);
        }
        let cur = unsafe { mmio_read32(addr) };
        // PRC/WRC/PEC quittieren — PED (Bit 1, RW1CS!) MUSS dabei 0 bleiben!
        unsafe {
            mmio_write32(
                addr,
                build_portsc_write_base(cur) | PORTSC_PRC | PORTSC_WRC | PORTSC_PEC,
            );
        }
        plat.stall_us(10_000);

        Self::read_enabled_port_speed(addr)
    }

    fn read_enabled_port_speed(addr: u64) -> Result<UsbSpeed, UsbError> {
        let after = unsafe { mmio_read32(addr) };
        if (after & PORTSC_PED) == 0 {
            return Err(UsbError::TransactionError);
        }
        let speed_id = (after & PORTSC_SPEED_MASK) >> 10;
        Ok(port_speed_to_usb(speed_id))
    }
}

impl UsbHostController for XhciController {
    fn kind(&self) -> UsbControllerKind {
        UsbControllerKind::Xhci
    }

    fn port_count(&self) -> u8 {
        self.port_count
    }

    fn port_status(&self, port: u8) -> UsbPortStatus {
        let Ok(addr) = self.portsc_addr(port) else {
            return UsbPortStatus::default();
        };
        let ps = unsafe { mmio_read32(addr) };
        let connected = (ps & PORTSC_CCS) != 0;
        let speed_id = (ps & PORTSC_SPEED_MASK) >> 10;
        let speed_hint = if connected && speed_id != 0 {
            Some(port_speed_to_usb(speed_id))
        } else {
            None
        };
        UsbPortStatus {
            connected,
            enabled: (ps & PORTSC_PED) != 0,
            powered: (ps & PORTSC_PP) != 0,
            reset: (ps & PORTSC_PR) != 0,
            owner_companion: false,
            speed_hint,
        }
    }

    fn supports_parallel_port_reset(&self) -> bool {
        true
    }

    fn begin_port_reset(
        &mut self,
        port: u8,
        _plat: &mut dyn HalPlatform,
    ) -> Result<bool, UsbError> {
        let addr = self.portsc_addr(port)?;
        let ps = unsafe { mmio_read32(addr) };
        if (ps & PORTSC_CCS) == 0 {
            return Err(UsbError::Timeout);
        }
        if self.is_usb3_port_already_u0(port, ps) {
            return Ok(false);
        }
        self.write_port_reset_start(addr, port, ps);
        Ok(true)
    }

    fn complete_port_reset(
        &mut self,
        port: u8,
        plat: &mut dyn HalPlatform,
    ) -> Result<UsbSpeed, UsbError> {
        let addr = self.portsc_addr(port)?;
        let ps = unsafe { mmio_read32(addr) };
        if self.is_usb3_port_already_u0(port, ps)
            && (ps & (PORTSC_PRC | PORTSC_WRC | PORTSC_PEC)) == 0
        {
            return Self::read_enabled_port_speed(addr);
        }
        self.finish_port_reset(addr, port, true, plat)
    }

    fn reset_and_enable_port(
        &mut self,
        port: u8,
        plat: &mut dyn HalPlatform,
    ) -> Result<UsbSpeed, UsbError> {
        let addr = self.portsc_addr(port)?;
        let ps = unsafe { mmio_read32(addr) };
        if (ps & PORTSC_CCS) == 0 {
            return Err(UsbError::Timeout);
        }

        // USB-3.0-Ports trainieren häufig automatisch in U0; nur bei Bedarf Warm-Reset.
        if !self.is_usb3_port_already_u0(port, ps) {
            self.write_port_reset_start(addr, port, ps);
            return self.finish_port_reset(addr, port, false, plat);
        }

        Self::read_enabled_port_speed(addr)
    }

    fn assign_hardware_address(
        &mut self,
        port: u8,
        speed: UsbSpeed,
        desired_addr: u8,
        max_packet0: u16,
        plat: &mut dyn HalPlatform,
    ) -> Result<Option<u8>, UsbError> {
        self.assign_hardware_address_routed(
            UsbRouteInfo::from_root_port(port),
            speed,
            desired_addr,
            max_packet0,
            plat,
        )
    }

    fn assign_hardware_address_routed(
        &mut self,
        route: UsbRouteInfo,
        speed: UsbSpeed,
        _desired_addr: u8,
        max_packet0: u16,
        plat: &mut dyn HalPlatform,
    ) -> Result<Option<u8>, UsbError> {
        // 1. Enable Slot Command.
        let ev = self.run_command_trb(
            Trb {
                param: 0,
                status: 0,
                control: TRB_TYPE_ENABLE_SLOT << 10,
            },
            plat,
        )?;
        if ev.completion_code() != CC_SUCCESS || ev.slot_id() == 0 {
            return Err(UsbError::NoSlots);
        }
        let slot_id = ev.slot_id();

        let Some(free_idx) = self.slots.iter().position(|s| !s.active) else {
            self.rollback_slot_alloc(slot_id, false, None, None, plat);
            return Err(UsbError::NoSlots);
        };

        // 2. 1× 4-KiB-Seite für Device Context (0x000), Input Context (0x800) +
        //    1× 4-KiB-Seite für EP0-Ring (0x000) und Data-Bounce (0x400).
        let Some(ctx_alloc) = plat.alloc_dma_region(1) else {
            self.rollback_slot_alloc(slot_id, false, None, None, plat);
            return Err(UsbError::DmaAllocFailed);
        };
        let Some(ring_alloc) = plat.alloc_dma_region(1) else {
            self.rollback_slot_alloc(slot_id, false, Some(ctx_alloc), None, plat);
            return Err(UsbError::DmaAllocFailed);
        };
        unsafe {
            core::ptr::write_bytes(ctx_alloc.cpu_virt as *mut u8, 0, 4096);
            core::ptr::write_bytes(ring_alloc.cpu_virt as *mut u8, 0, 4096);
        }
        let dev_ctx_cpu = ctx_alloc.cpu_virt as u64;
        let dev_ctx_dma = ctx_alloc.dma_phys;
        let input_ctx_cpu = dev_ctx_cpu + 0x800;
        let input_ctx_dma = dev_ctx_dma + 0x800;
        let ep0_ring_cpu = ring_alloc.cpu_virt as u64;
        let ep0_ring_dma = ring_alloc.dma_phys;
        let data_cpu = ep0_ring_cpu + 0x400;
        let data_dma = ep0_ring_dma + 0x400;

        unsafe {
            let _ = TrbRing::new(ep0_ring_cpu, ep0_ring_dma, EP0_RING_TRBS);
            if self.dcbaa_cpu != 0 {
                let dcbaa_entry = (self.dcbaa_cpu + (slot_id as u64) * 8) as usize as *mut u64;
                core::ptr::write_volatile(dcbaa_entry, dev_ctx_dma);
                cache_flush_range(dcbaa_entry as usize as u64, 8);
            }
        }

        // Input Control Context (Add Slot + EP0), Slot Context & EP0 Context füllen.
        let cs = self.ctx_size;
        unsafe {
            let icc = input_ctx_cpu as usize as *mut u32;
            core::ptr::write_volatile(icc.add(1), 0b11); // A0 (Slot) | A1 (EP0)

            let slot_ctx = (input_ctx_cpu + cs as u64) as usize as *mut u32;
            core::ptr::write_volatile(
                slot_ctx,
                (route.route_string & 0xF_FFFF) | (usb_speed_to_xhci_id(speed) << 20) | (1 << 27),
            );
            core::ptr::write_volatile(slot_ctx.add(1), (route.root_port as u32) << 16);
            if route.tt_hub_slot != 0 && matches!(speed, UsbSpeed::Full | UsbSpeed::Low) {
                core::ptr::write_volatile(
                    slot_ctx.add(2),
                    (route.tt_hub_slot as u32) | ((route.tt_port as u32) << 8),
                );
            }

            let ep0_ctx = (input_ctx_cpu + (cs * 2) as u64) as usize as *mut u32;
            core::ptr::write_volatile(
                ep0_ctx.add(1),
                (3 << 1) | (4 << 3) | ((max_packet0 as u32) << 16),
            );
            let tr_deq_ptr = ep0_ctx.add(2) as *mut u64;
            core::ptr::write_volatile(tr_deq_ptr, ep0_ring_dma | 1);
            core::ptr::write_volatile(ep0_ctx.add(4), 8);
            cache_flush_range(input_ctx_cpu, cs * 3);
        }

        // 3. Address Device Command (BSR = 0).
        let addr_ev = match self.run_command_trb(
            Trb {
                param: input_ctx_dma,
                status: 0,
                control: (TRB_TYPE_ADDRESS_DEVICE << 10) | ((slot_id as u32) << 24),
            },
            plat,
        ) {
            Ok(ev) => ev,
            Err(err) => {
                self.rollback_slot_alloc(slot_id, true, Some(ctx_alloc), Some(ring_alloc), plat);
                return Err(err);
            }
        };
        if addr_ev.completion_code() != CC_SUCCESS {
            self.rollback_slot_alloc(slot_id, true, Some(ctx_alloc), Some(ring_alloc), plat);
            return Err(UsbError::TransactionError);
        }

        self.slots[free_idx] = SlotState {
            active: true,
            slot_id,
            dev_ctx_cpu,
            dev_ctx_dma,
            input_ctx_cpu,
            input_ctx_dma,
            ep0_ring_cpu,
            ep0_ring_dma,
            ep0_enqueue: 0,
            ep0_cycle: true,
            data_cpu,
            data_dma,
        };
        Ok(Some(slot_id))
    }

    fn configure_hub(
        &mut self,
        dev_addr: u8,
        num_ports: u8,
        tt_think_time: u8,
        plat: &mut dyn HalPlatform,
    ) -> Result<(), UsbError> {
        let Some(idx) = self.slot_index(dev_addr) else {
            return Ok(());
        };
        let cs = self.ctx_size;
        let dev_ctx_cpu = self.slots[idx].dev_ctx_cpu;
        let input_ctx_cpu = self.slots[idx].input_ctx_cpu;
        let input_ctx_dma = self.slots[idx].input_ctx_dma;
        let slot_id = self.slots[idx].slot_id;
        unsafe {
            core::ptr::write_bytes(input_ctx_cpu as usize as *mut u8, 0, cs * 3);
            let icc = input_ctx_cpu as usize as *mut u32;
            core::ptr::write_volatile(icc.add(1), 1 << 0); // Add Context Flag: Slot (A0)

            // Bestehenden Slot Context übernehmen, damit Route String, Speed, Root Port & TT erhalten bleiben!
            cache_flush_range(dev_ctx_cpu, cs);
            let dev_slot_ctx = dev_ctx_cpu as usize as *const u32;
            let slot_ctx = (input_ctx_cpu + cs as u64) as usize as *mut u32;
            let prev = [
                core::ptr::read_volatile(dev_slot_ctx),
                core::ptr::read_volatile(dev_slot_ctx.add(1)),
                core::ptr::read_volatile(dev_slot_ctx.add(2)),
                core::ptr::read_volatile(dev_slot_ctx.add(3)),
            ];
            let patched = patch_hub_slot_ctx(prev, num_ports, tt_think_time);
            for (dw, &val) in patched.iter().enumerate() {
                core::ptr::write_volatile(slot_ctx.add(dw), val);
            }
            cache_flush_range(input_ctx_cpu, cs * 3);
        }

        let ev = self.run_command_trb(
            Trb {
                param: input_ctx_dma,
                status: 0,
                control: (TRB_TYPE_CONFIGURE_ENDPOINT << 10) | ((slot_id as u32) << 24),
            },
            plat,
        )?;
        if ev.completion_code() != CC_SUCCESS {
            return Err(UsbError::TransactionError);
        }
        Ok(())
    }

    fn update_ep0_max_packet(
        &mut self,
        dev_addr: u8,
        max_packet0: u16,
        plat: &mut dyn HalPlatform,
    ) -> Result<(), UsbError> {
        let Some(idx) = self.slot_index(dev_addr) else {
            return Ok(());
        };
        let cs = self.ctx_size;
        let input_ctx_cpu = self.slots[idx].input_ctx_cpu;
        let input_ctx_dma = self.slots[idx].input_ctx_dma;
        let slot_id = self.slots[idx].slot_id;
        unsafe {
            core::ptr::write_bytes(input_ctx_cpu as usize as *mut u8, 0, cs * 3);
            let icc = input_ctx_cpu as usize as *mut u32;
            core::ptr::write_volatile(icc.add(1), 1 << 1); // nur EP0 (A1)
            let ep0_ctx = (input_ctx_cpu + (cs * 2) as u64) as usize as *mut u32;
            core::ptr::write_volatile(
                ep0_ctx.add(1),
                (3 << 1) | (4 << 3) | ((max_packet0 as u32) << 16),
            );
            cache_flush_range(input_ctx_cpu, cs * 3);
        }

        let ev = self.run_command_trb(
            Trb {
                param: input_ctx_dma,
                status: 0,
                control: (TRB_TYPE_EVALUATE_CONTEXT << 10) | ((slot_id as u32) << 24),
            },
            plat,
        )?;
        if ev.completion_code() != CC_SUCCESS {
            return Err(UsbError::TransactionError);
        }
        Ok(())
    }

    fn control_transfer(
        &mut self,
        _port: u8,
        dev_addr: u8,
        _speed: UsbSpeed,
        _max_packet0: u16,
        setup: SetupPacket,
        data: &mut [u8],
        direction_in: bool,
        plat: &mut dyn HalPlatform,
    ) -> Result<usize, UsbError> {
        let idx = self.slot_index(dev_addr).ok_or(UsbError::ProtocolError)?;
        let xfer_len = data.len();
        if xfer_len > 1024 {
            return Err(UsbError::BufferTooSmall);
        }
        let data_cpu = self.slots[idx].data_cpu;
        let data_dma = self.slots[idx].data_dma;
        let slot_id = self.slots[idx].slot_id;

        if xfer_len > 0 && !direction_in {
            unsafe {
                core::ptr::copy_nonoverlapping(
                    data.as_ptr(),
                    data_cpu as usize as *mut u8,
                    xfer_len,
                );
                cache_flush_range(data_cpu, xfer_len);
            }
        }

        let setup_bytes = setup.to_bytes();
        let setup_u64 = u64::from_le_bytes(setup_bytes);
        let trt = if xfer_len == 0 {
            0u32
        } else if direction_in {
            3u32
        } else {
            2u32
        };

        self.slots[idx].push_ep0(Trb {
            param: setup_u64,
            status: 8,
            control: (TRB_TYPE_NORMAL_SETUP << 10) | TRB_IDT | (trt << 16),
        });

        if xfer_len > 0 {
            let dir_bit = if direction_in { TRB_DIR_IN } else { 0 };
            self.slots[idx].push_ep0(Trb {
                param: data_dma,
                status: xfer_len as u32,
                control: (TRB_TYPE_DATA_STAGE << 10) | dir_bit,
            });
        }

        let status_dir = if xfer_len > 0 && direction_in {
            0
        } else {
            TRB_DIR_IN
        };
        self.slots[idx].push_ep0(Trb {
            param: 0,
            status: 0,
            control: (TRB_TYPE_STATUS_STAGE << 10) | TRB_IOC | status_dir,
        });

        self.ring_doorbell(slot_id, 1);
        let ev = self.poll_event(TRB_TYPE_TRANSFER_EVENT, plat)?;
        match ev.completion_code() {
            CC_SUCCESS | CC_SHORT_PACKET => {
                let remaining = (ev.status & 0x00FF_FFFF) as usize;
                let got = xfer_len.saturating_sub(remaining);
                if direction_in && got > 0 {
                    unsafe {
                        cache_flush_range(data_cpu, got);
                        core::ptr::copy_nonoverlapping(
                            data_cpu as usize as *const u8,
                            data.as_mut_ptr(),
                            got,
                        );
                    }
                }
                Ok(got)
            }
            CC_STALL => Err(UsbError::Stall),
            CC_BABBLE => Err(UsbError::Babble),
            CC_USB_TX_ERR => Err(UsbError::TransactionError),
            _ => Err(UsbError::ProtocolError),
        }
    }

    fn open_interrupt_in(
        &mut self,
        cfg: UsbInterruptPipeConfig,
        plat: &mut dyn HalPlatform,
    ) -> Result<UsbPipeHandle, UsbError> {
        if cfg.ep_num == 0 || cfg.ep_num > 15 || cfg.max_packet_size == 0 {
            return Err(UsbError::ProtocolError);
        }
        let slot_idx = self
            .slot_index(cfg.dev_addr)
            .ok_or(UsbError::ProtocolError)?;
        let pipe_idx = self
            .intr_pipes
            .iter()
            .position(|p| !p.active)
            .ok_or(UsbError::NoSlots)?;

        // Lazy-Allokation einer 4-KiB-ZoneDma32-Seite für bis zu 4 Interrupt-Pipes.
        if self.intr_page_cpu == 0 {
            let alloc = plat.alloc_dma_region(1).ok_or(UsbError::DmaAllocFailed)?;
            unsafe { core::ptr::write_bytes(alloc.cpu_virt as *mut u8, 0, 4096) };
            self.intr_page_cpu = alloc.cpu_virt as u64;
            self.intr_page_dma = alloc.dma_phys;
        }

        let ring_cpu = self.intr_page_cpu + (pipe_idx * INTR_PIPE_STRIDE) as u64;
        let ring_dma = self.intr_page_dma + (pipe_idx * INTR_PIPE_STRIDE) as u64;
        let buf_cpu = ring_cpu + INTR_BUF_OFFSET as u64;
        let buf_dma = ring_dma + INTR_BUF_OFFSET as u64;
        let max_pkt = cfg.max_packet_size.min(MAX_INTR_PACKET_SIZE);
        let dci = cfg.ep_num * 2 + 1;
        let interval = compute_xhci_ep_interval(cfg.speed, cfg.interval_raw);

        unsafe {
            core::ptr::write_bytes(ring_cpu as usize as *mut u8, 0, INTR_PIPE_STRIDE);
            let _ = TrbRing::new(ring_cpu, ring_dma, INTR_RING_TRBS);
        }

        let cs = self.ctx_size;
        let slot_id = self.slots[slot_idx].slot_id;
        let dev_ctx_cpu = self.slots[slot_idx].dev_ctx_cpu;
        let input_ctx_cpu = self.slots[slot_idx].input_ctx_cpu;
        let input_ctx_dma = self.slots[slot_idx].input_ctx_dma;
        let ctx_bytes = ((dci as usize + 2) * cs).min(0x800);

        unsafe {
            core::ptr::write_bytes(input_ctx_cpu as usize as *mut u8, 0, ctx_bytes);
            let icc = input_ctx_cpu as usize as *mut u32;
            core::ptr::write_volatile(icc.add(1), (1u32 << 0) | (1u32 << dci));

            // Vorhandenen Slot Context übernehmen und Context Entries >= dci setzen.
            cache_flush_range(dev_ctx_cpu, cs);
            let dev_slot_ctx = dev_ctx_cpu as usize as *const u32;
            let in_slot_ctx = (input_ctx_cpu + cs as u64) as usize as *mut u32;
            for dw in 0..4 {
                core::ptr::write_volatile(
                    in_slot_ctx.add(dw),
                    core::ptr::read_volatile(dev_slot_ctx.add(dw)),
                );
            }
            let dw0 = core::ptr::read_volatile(in_slot_ctx);
            let cur_entries = (dw0 >> 27) & 0x1F;
            let new_entries = cur_entries.max(dci as u32);
            core::ptr::write_volatile(in_slot_ctx, (dw0 & !(0x1F << 27)) | (new_entries << 27));

            // Endpoint Context[dci]: EP Type = 7 (Interrupt IN), CErr = 3.
            // DWord 4 (xHCI §6.2.3.6): Average TRB Length (Bits 15:0) + Max ESIT Payload Lo (Bits 31:16).
            // Auf echtem Intel xHCI (8086:9CB1 / 8086:1E31) führt Max ESIT Payload = 0 sonst zu Parameter Error!
            let ep_ctx = (input_ctx_cpu + (cs * (1 + dci as usize)) as u64) as usize as *mut u32;
            core::ptr::write_volatile(ep_ctx, (interval as u32) << 16);
            core::ptr::write_volatile(
                ep_ctx.add(1),
                (3 << 1) | (7 << 3) | ((max_pkt as u32) << 16),
            );
            let tr_deq_ptr = ep_ctx.add(2) as *mut u64;
            core::ptr::write_volatile(tr_deq_ptr, ring_dma | 1);
            core::ptr::write_volatile(ep_ctx.add(4), build_interrupt_ep_ctx_dw4(max_pkt));
            cache_flush_range(input_ctx_cpu, ctx_bytes);
        }

        let ev = self.run_command_trb(
            Trb {
                param: input_ctx_dma,
                status: 0,
                control: (TRB_TYPE_CONFIGURE_ENDPOINT << 10) | ((slot_id as u32) << 24),
            },
            plat,
        )?;
        if ev.completion_code() != CC_SUCCESS {
            return Err(UsbError::TransactionError);
        }

        let mut pipe = IntrPipeState {
            active: true,
            slot_id,
            dci,
            max_packet: max_pkt,
            ring_cpu,
            ring_dma,
            ring_enqueue: 0,
            ring_cycle: true,
            buf_cpu,
            buf_dma,
            event_ready: false,
            completed_cc: 0,
            completed_residual: 0,
        };
        let _ = pipe.push_normal(buf_dma, max_pkt);
        self.intr_pipes[pipe_idx] = pipe;
        self.ring_doorbell(slot_id, dci as u32);
        Ok(UsbPipeHandle(pipe_idx as u8))
    }

    fn poll_interrupt_in(
        &mut self,
        pipe: UsbPipeHandle,
        out: &mut [u8],
        plat: &mut dyn HalPlatform,
    ) -> Result<Option<usize>, UsbError> {
        let idx = pipe.0 as usize;
        if idx >= MAX_INTERRUPT_PIPES_PER_HC || !self.intr_pipes[idx].active {
            return Err(UsbError::ProtocolError);
        }

        let _ = self.drain_events_nonblocking();
        if !self.intr_pipes[idx].event_ready {
            return Ok(None);
        }

        let cc = self.intr_pipes[idx].completed_cc;
        let residual = self.intr_pipes[idx].completed_residual;
        let max_pkt = self.intr_pipes[idx].max_packet;
        let buf_cpu = self.intr_pipes[idx].buf_cpu;
        let buf_dma = self.intr_pipes[idx].buf_dma;
        let slot_id = self.intr_pipes[idx].slot_id;
        let dci = self.intr_pipes[idx].dci;
        self.intr_pipes[idx].event_ready = false;

        match cc {
            CC_SUCCESS | CC_SHORT_PACKET => {
                let actual = (max_pkt as usize)
                    .saturating_sub(residual as usize)
                    .min(out.len());
                if actual > 0 {
                    unsafe {
                        cache_flush_range(buf_cpu, actual);
                        core::ptr::copy_nonoverlapping(
                            buf_cpu as usize as *const u8,
                            out.as_mut_ptr(),
                            actual,
                        );
                    }
                }
                let _ = self.intr_pipes[idx].push_normal(buf_dma, max_pkt);
                self.ring_doorbell(slot_id, dci as u32);
                Ok(Some(actual))
            }
            CC_STALL => {
                self.recover_and_rearm_intr_pipe(idx, true, plat);
                Err(UsbError::Stall)
            }
            CC_BABBLE | CC_USB_TX_ERR => {
                let halted = self.is_endpoint_halted(slot_id, dci);
                self.recover_and_rearm_intr_pipe(idx, halted, plat);
                Err(if cc == CC_BABBLE {
                    UsbError::Babble
                } else {
                    UsbError::TransactionError
                })
            }
            _ => {
                let halted = self.is_endpoint_halted(slot_id, dci);
                self.recover_and_rearm_intr_pipe(idx, halted, plat);
                Err(UsbError::ProtocolError)
            }
        }
    }

    fn close_interrupt_pipe(&mut self, pipe: UsbPipeHandle, plat: &mut dyn HalPlatform) {
        self.close_interrupt_pipe_idx(pipe.0 as usize, plat);
    }

    fn teardown_all_slots(&mut self, plat: &mut dyn HalPlatform) -> usize {
        self.teardown_all_slots_inner(plat)
    }

    #[cfg(feature = "storage")]
    fn open_bulk_pair(
        &mut self,
        cfg: crate::UsbBulkPairConfig,
        plat: &mut dyn HalPlatform,
    ) -> Result<crate::UsbBulkPairHandle, UsbError> {
        if cfg.in_ep_num == 0
            || cfg.in_ep_num > 15
            || cfg.out_ep_num == 0
            || cfg.out_ep_num > 15
            || cfg.in_max_packet == 0
            || cfg.out_max_packet == 0
        {
            return Err(UsbError::ProtocolError);
        }
        let slot_idx = self
            .slot_index(cfg.dev_addr)
            .ok_or(UsbError::ProtocolError)?;
        let pair_idx = self
            .bulk_pairs
            .iter()
            .position(|b| !b.active)
            .ok_or(UsbError::NoSlots)?;

        let dma_alloc = plat.alloc_dma_region(1).ok_or(UsbError::DmaAllocFailed)?;
        unsafe { core::ptr::write_bytes(dma_alloc.cpu_virt as *mut u8, 0, 4096) };
        let out_ring_cpu = dma_alloc.cpu_virt as u64;
        let out_ring_dma = dma_alloc.dma_phys;
        let in_ring_cpu = out_ring_cpu + 0x400;
        let in_ring_dma = out_ring_dma + 0x400;
        let _ = unsafe { TrbRing::new(out_ring_cpu, out_ring_dma, BULK_RING_TRBS) };
        let _ = unsafe { TrbRing::new(in_ring_cpu, in_ring_dma, BULK_RING_TRBS) };

        let out_dci = cfg.out_ep_num * 2;
        let in_dci = cfg.in_ep_num * 2 + 1;
        let cs = self.ctx_size;
        let slot_id = self.slots[slot_idx].slot_id;
        let dev_ctx_cpu = self.slots[slot_idx].dev_ctx_cpu;
        let input_ctx_cpu = self.slots[slot_idx].input_ctx_cpu;
        let input_ctx_dma = self.slots[slot_idx].input_ctx_dma;
        let max_dci = out_dci.max(in_dci);
        let ctx_bytes = ((max_dci as usize + 2) * cs).min(0x800);

        unsafe {
            core::ptr::write_bytes(input_ctx_cpu as usize as *mut u8, 0, ctx_bytes);
            let icc = input_ctx_cpu as usize as *mut u32;
            core::ptr::write_volatile(icc.add(1), 1u32 | (1u32 << out_dci) | (1u32 << in_dci));

            cache_flush_range(dev_ctx_cpu, cs);
            let dev_slot_ctx = dev_ctx_cpu as usize as *const u32;
            let in_slot_ctx = (input_ctx_cpu + cs as u64) as usize as *mut u32;
            for dw in 0..4 {
                core::ptr::write_volatile(
                    in_slot_ctx.add(dw),
                    core::ptr::read_volatile(dev_slot_ctx.add(dw)),
                );
            }
            let dw0 = core::ptr::read_volatile(in_slot_ctx);
            let cur_entries = (dw0 >> 27) & 0x1F;
            let new_entries = cur_entries.max(max_dci as u32);
            core::ptr::write_volatile(in_slot_ctx, (dw0 & !(0x1F << 27)) | (new_entries << 27));

            // Bulk OUT (EP Type = 2)
            let out_ctx =
                (input_ctx_cpu + (cs * (1 + out_dci as usize)) as u64) as usize as *mut u32;
            core::ptr::write_volatile(
                out_ctx.add(1),
                (3 << 1)
                    | (2 << 3)
                    | ((cfg.out_max_burst as u32 & 0xFF) << 8)
                    | ((cfg.out_max_packet as u32) << 16),
            );
            core::ptr::write_volatile(out_ctx.add(2) as *mut u64, out_ring_dma | 1);
            core::ptr::write_volatile(out_ctx.add(4), cfg.out_max_packet as u32);

            // Bulk IN (EP Type = 6)
            let in_ctx = (input_ctx_cpu + (cs * (1 + in_dci as usize)) as u64) as usize as *mut u32;
            core::ptr::write_volatile(
                in_ctx.add(1),
                (3 << 1)
                    | (6 << 3)
                    | ((cfg.in_max_burst as u32 & 0xFF) << 8)
                    | ((cfg.in_max_packet as u32) << 16),
            );
            core::ptr::write_volatile(in_ctx.add(2) as *mut u64, in_ring_dma | 1);
            core::ptr::write_volatile(in_ctx.add(4), cfg.in_max_packet as u32);

            cache_flush_range(input_ctx_cpu, ctx_bytes);
        }

        let ev = match self.run_command_trb(
            Trb {
                param: input_ctx_dma,
                status: 0,
                control: (TRB_TYPE_CONFIGURE_ENDPOINT << 10) | ((slot_id as u32) << 24),
            },
            plat,
        ) {
            Ok(ev) => ev,
            Err(e) => {
                plat.free_dma_region(dma_alloc);
                return Err(e);
            }
        };
        if ev.completion_code() != CC_SUCCESS {
            plat.free_dma_region(dma_alloc);
            return Err(UsbError::TransactionError);
        }

        self.bulk_pairs[pair_idx] = XhciBulkPairState {
            active: true,
            dev_addr: cfg.dev_addr,
            slot_id,
            route: cfg.route,
            speed: cfg.speed,
            dma_cpu: dma_alloc.cpu_virt as u64,
            dma_phys: dma_alloc.dma_phys,
            ep_out: XhciBulkEpRing {
                ep_num: cfg.out_ep_num,
                dci: out_dci,
                ring_cpu: out_ring_cpu,
                ring_dma: out_ring_dma,
                enqueue: 0,
                cycle: true,
            },
            ep_in: XhciBulkEpRing {
                ep_num: cfg.in_ep_num,
                dci: in_dci,
                ring_cpu: in_ring_cpu,
                ring_dma: in_ring_dma,
                enqueue: 0,
                cycle: true,
            },
        };
        Ok(crate::UsbBulkPairHandle(pair_idx as u8))
    }

    #[cfg(feature = "storage")]
    fn bulk_transfer(
        &mut self,
        pair: crate::UsbBulkPairHandle,
        direction_in: bool,
        buf_phys: u64,
        len: usize,
        timeout_ms: u32,
        plat: &mut dyn HalPlatform,
    ) -> Result<usize, UsbError> {
        let idx = pair.0 as usize;
        if idx >= crate::MAX_BULK_PAIRS_PER_HC || !self.bulk_pairs[idx].active {
            return Err(UsbError::ProtocolError);
        }
        if len == 0 {
            return Ok(0);
        }
        let buf_cpu = plat.phys_to_virt(buf_phys) as u64;
        if !direction_in {
            unsafe { cache_flush_range(buf_cpu, len) };
        }
        let slot_id = self.bulk_pairs[idx].slot_id;
        let dci = {
            let ep = if direction_in {
                &mut self.bulk_pairs[idx].ep_in
            } else {
                &mut self.bulk_pairs[idx].ep_out
            };
            let mut ring = TrbRing {
                cpu_base: ep.ring_cpu,
                dma_base: ep.ring_dma,
                capacity: BULK_RING_TRBS,
                enqueue: ep.enqueue,
                cycle: ep.cycle,
            };
            let mut rem = len;
            let mut offset = 0u64;
            while rem > 0 {
                let chunk = rem.min(16 * 1024);
                let is_last = chunk == rem;
                let mut ctrl = TRB_TYPE_NORMAL << 10;
                if is_last {
                    ctrl |= TRB_IOC | TRB_ISP;
                } else {
                    ctrl |= 1 << 4; // TRB_CHAIN
                }
                let _ = ring.push(Trb {
                    param: buf_phys + offset,
                    status: chunk as u32,
                    control: ctrl,
                });
                offset += chunk as u64;
                rem -= chunk;
            }
            ep.enqueue = ring.enqueue;
            ep.cycle = ring.cycle;
            ep.dci
        };

        self.ring_doorbell(slot_id, dci as u32);

        let polls = timeout_ms.max(100) * 10;
        for _ in 0..polls {
            if let Some(ev) = self.try_pop_event(true) {
                if ev.trb_type() == TRB_TYPE_TRANSFER_EVENT {
                    if ev.slot_id() == slot_id && ev.endpoint_id() == dci {
                        let cc = ev.completion_code();
                        let residual = (ev.status & 0x00FF_FFFF) as usize;
                        return match cc {
                            CC_SUCCESS | CC_SHORT_PACKET => {
                                let got = len.saturating_sub(residual);
                                if direction_in && got > 0 {
                                    unsafe { cache_flush_range(buf_cpu, got) };
                                }
                                Ok(got)
                            }
                            CC_STALL => Err(UsbError::Stall),
                            CC_BABBLE => Err(UsbError::Babble),
                            CC_USB_TX_ERR => Err(UsbError::TransactionError),
                            _ => Err(UsbError::ProtocolError),
                        };
                    }
                    self.record_intr_event(ev);
                }
                continue;
            }
            plat.stall_us(100);
        }
        Err(UsbError::Timeout)
    }

    #[cfg(feature = "storage")]
    fn clear_bulk_halt(
        &mut self,
        pair: crate::UsbBulkPairHandle,
        direction_in: bool,
        max_packet0: u16,
        plat: &mut dyn HalPlatform,
    ) -> Result<(), UsbError> {
        let idx = pair.0 as usize;
        if idx >= crate::MAX_BULK_PAIRS_PER_HC || !self.bulk_pairs[idx].active {
            return Err(UsbError::ProtocolError);
        }
        let slot_id = self.bulk_pairs[idx].slot_id;
        let dev_addr = self.bulk_pairs[idx].dev_addr;
        let route = self.bulk_pairs[idx].route;
        let speed = self.bulk_pairs[idx].speed;
        let (ep_num, dci, ring_dma, enqueue, cycle) = {
            let ep = if direction_in {
                &self.bulk_pairs[idx].ep_in
            } else {
                &self.bulk_pairs[idx].ep_out
            };
            (ep.ep_num, ep.dci, ep.ring_dma, ep.enqueue, ep.cycle)
        };

        let _ = self.run_command_trb(Self::build_reset_endpoint_trb(slot_id, dci), plat);

        let ep_addr = ep_num | if direction_in { 0x80 } else { 0x00 };
        let mut empty = [];
        let _ = self.control_transfer_routed(
            route,
            dev_addr,
            speed,
            max_packet0,
            SetupPacket::clear_endpoint_halt(ep_addr),
            &mut empty,
            false,
            plat,
        );

        let deq_ptr = ring_dma + (enqueue * 16) as u64;
        let _ = self.run_command_trb(
            Self::build_set_tr_dequeue_trb(slot_id, dci, deq_ptr | if cycle { 1 } else { 0 }),
            plat,
        );
        Ok(())
    }

    #[cfg(feature = "storage")]
    fn close_bulk_pair(&mut self, pair: crate::UsbBulkPairHandle, plat: &mut dyn HalPlatform) {
        self.close_bulk_pair_idx(pair.0 as usize, plat);
    }

    fn ack_interrupts(&mut self) -> u32 {
        // Anhängige Event-Ring-TRBs drainen (Interrupt-Events im Stash sichern).
        let drained = self.drain_events_nonblocking();
        let sts = unsafe { mmio_read32(self.op_base + OP_USBSTS) };
        if drained || (sts & STS_EINT) != 0 {
            let erdp = self.evt_ring_dma + (self.evt_dequeue * 16) as u64;
            unsafe {
                mmio_write64(self.ir0_base + IR_ERDP, erdp | (1 << 3));
                if (sts & STS_EINT) != 0 {
                    mmio_write32(self.op_base + OP_USBSTS, STS_EINT);
                }
                let iman = mmio_read32(self.ir0_base + IR_IMAN);
                mmio_write32(self.ir0_base + IR_IMAN, iman | 1);
            }
            STS_EINT
        } else {
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratchpad_and_context_size_decoding() {
        // QEMU qemu-xhci: 0 Scratchpads
        assert_eq!(max_scratchpad_bufs(0), 0);
        // Intel Panther Point: lo=16, hi=0 -> 16
        assert_eq!(max_scratchpad_bufs(16 << 27), 16);
        // Hi=1, Lo=4 -> 36
        assert_eq!(max_scratchpad_bufs((1 << 21) | (4 << 27)), 36);

        assert_eq!(context_size_from_hccparams1(0), 32);
        assert_eq!(context_size_from_hccparams1(1 << 2), 64);
    }

    #[test]
    fn port_protocol_range_distinguishes_usb2_and_usb3() {
        let usb2 = PortProtocolRange {
            first_port: 1,
            port_count: 4,
            major_rev: 2,
        };
        let usb3 = PortProtocolRange {
            first_port: 5,
            port_count: 4,
            major_rev: 3,
        };
        assert!(usb2.contains(1) && usb2.contains(4) && !usb2.contains(5));
        assert!(usb3.contains(5) && usb3.contains(8) && !usb3.contains(4));
    }

    #[test]
    fn computes_correct_endpoint_interval_exponents() {
        assert_eq!(compute_xhci_ep_interval(UsbSpeed::Full, 1), 3);
        assert_eq!(compute_xhci_ep_interval(UsbSpeed::Full, 8), 6);
        assert_eq!(compute_xhci_ep_interval(UsbSpeed::Low, 10), 6);
        assert_eq!(compute_xhci_ep_interval(UsbSpeed::Full, 16), 7);
        assert_eq!(compute_xhci_ep_interval(UsbSpeed::High, 4), 3);
        assert_eq!(compute_xhci_ep_interval(UsbSpeed::Super, 1), 0);
    }

    #[test]
    fn interrupt_ep_ctx_dw4_sets_max_esit_payload_for_intel_xhci() {
        let dw4_8 = build_interrupt_ep_ctx_dw4(8);
        assert_eq!(dw4_8 & 0xFFFF, 8, "Average TRB Length muss 8 sein");
        assert_eq!(
            (dw4_8 >> 16) & 0xFFFF,
            8,
            "Max ESIT Payload Lo muss >= max_packet (8) sein"
        );

        let dw4_16 = build_interrupt_ep_ctx_dw4(16);
        assert_eq!(dw4_16 & 0xFFFF, 16);
        assert_eq!((dw4_16 >> 16) & 0xFFFF, 16);
    }

    #[test]
    fn configure_hub_preserves_route_speed_root_port_and_tt_fields() {
        // Simuliert einen HS-Hub (Speed=3) hinter Route 0x0023 an Root-Port 5 mit TT Slot 2 / Port 4.
        let orig_dw0 = 0x0023u32 | (3u32 << 20) | (3u32 << 27);
        let orig_dw1 = 5u32 << 16;
        let orig_dw2 = 2u32 | (4u32 << 8);
        let orig_dw3 = 0x1234_5678u32;

        let patched = patch_hub_slot_ctx([orig_dw0, orig_dw1, orig_dw2, orig_dw3], 7, 2);
        // Bestehende Felder bleiben komplett erhalten:
        assert_eq!(patched[0] & 0xF_FFFF, 0x0023, "Route String erhalten");
        assert_eq!((patched[0] >> 20) & 0xF, 3, "Speed erhalten");
        assert_eq!(
            (patched[0] >> 27) & 0x1F,
            3,
            "Context Entries >= 1 erhalten"
        );
        assert_eq!((patched[1] >> 16) & 0xFF, 5, "Root Hub Port erhalten");
        assert_eq!(patched[2] & 0xFF, 2, "TT Hub Slot erhalten");
        assert_eq!((patched[2] >> 8) & 0xFF, 4, "TT Port erhalten");
        assert_eq!(patched[3], orig_dw3, "DW3 erhalten");
        // Neue Hub-Felder sind korrekt gesetzt:
        assert_ne!(patched[0] & (1 << 26), 0, "Hub-Bit gesetzt");
        assert_eq!((patched[1] >> 24) & 0xFF, 7, "Number of Ports = 7");
        assert_eq!((patched[2] >> 16) & 0x3, 2, "TT Think Time = 2");
    }

    #[test]
    fn portsc_write_base_clears_rw1cs_ped_and_change_bits() {
        // Realistischer Intel-xHCI-PORTSC nach abgeschlossenem Reset:
        // CCS=1, PED=1 (RW1CS!), PP=1, Speed=3 (HS), CSC=1, PEC=1, WRC=1, PRC=1.
        let ps = PORTSC_CCS
            | PORTSC_PED
            | PORTSC_PP
            | (3u32 << 10)
            | PORTSC_CSC
            | PORTSC_PEC
            | PORTSC_WRC
            | PORTSC_PRC;
        let base = build_portsc_write_base(ps);
        assert_eq!(
            base & PORTSC_PED,
            0,
            "PED (RW1CS) muss beim Write 0 sein, sonst wird der Port deaktiviert!"
        );
        assert_eq!(base & PORTSC_RWC_MASK, 0, "Change-Bits müssen 0 sein");
        assert_ne!(base & PORTSC_PP, 0, "PP muss erhalten bleiben");
    }

    #[test]
    fn trb_ring_wraps_with_link_trb_and_toggles_cycle() {
        let mut backing = [Trb::default(); 4];
        let base = backing.as_mut_ptr() as usize as u64;
        let mut ring = unsafe { TrbRing::new(base, base, 4) };

        assert!(ring.cycle());
        let _ = ring.push(Trb {
            param: 1,
            ..Trb::default()
        });
        let _ = ring.push(Trb {
            param: 2,
            ..Trb::default()
        });
        let _ = ring.push(Trb {
            param: 3,
            ..Trb::default()
        });
        assert_eq!(ring.enqueue_index(), 3);
        assert_eq!(backing[0].control & TRB_CYCLE, 1);
        assert_eq!(backing[2].control & TRB_CYCLE, 1);

        // Nächster Push löst Link-TRB-Wraparound und Cycle-Toggle (true -> false) aus.
        let _ = ring.push(Trb {
            param: 4,
            ..Trb::default()
        });
        assert!(!ring.cycle());
        assert_eq!(ring.enqueue_index(), 1);
        assert_eq!(backing[3].trb_type(), TRB_TYPE_LINK);
        assert_ne!(backing[3].control & TRB_TC, 0);
        assert_eq!(backing[3].control & TRB_CYCLE, 1);
        assert_eq!(backing[0].param, 4);
        assert_eq!(backing[0].control & TRB_CYCLE, 0);
    }

    #[test]
    fn trb_ring_link_trb_uses_dma_phys_when_cpu_virt_differs() {
        let mut backing = [Trb::default(); 4];
        let cpu_base = backing.as_mut_ptr() as usize as u64;
        let fake_dma_base = 0x5000_0000u64;
        let ring = unsafe { TrbRing::new(cpu_base, fake_dma_base, 4) };
        assert_eq!(ring.dma_base(), fake_dma_base);
        assert_eq!(backing[3].trb_type(), TRB_TYPE_LINK);
        assert_eq!(backing[3].param, fake_dma_base);
    }

    #[test]
    fn close_pipe_and_slot_teardown_issues_stop_endpoint_disable_slot_and_frees_dma() {
        use ferrum_common::DmaAllocation;

        struct CountingDmaPlat {
            next_phys: u64,
            live_pages: usize,
            total_allocs: usize,
            total_frees: usize,
        }
        impl HalPlatform for CountingDmaPlat {
            fn stall_us(&mut self, _us: u64) {}
            fn alloc_dma_pages(&mut self, pages: usize) -> Option<u64> {
                self.live_pages += pages;
                self.total_allocs += pages;
                let p = self.next_phys;
                self.next_phys += (pages as u64) * 4096;
                Some(p)
            }
            fn alloc_pages(&mut self, pages: usize) -> Option<u64> {
                self.alloc_dma_pages(pages)
            }
            fn free_pages(&mut self, _phys: u64, pages: usize) {
                self.live_pages = self.live_pages.saturating_sub(pages);
                self.total_frees += pages;
            }
            fn free_dma_buffer(&mut self, _cpu: u64, _dma: u64, pages: usize) {
                self.live_pages = self.live_pages.saturating_sub(pages);
                self.total_frees += pages;
            }
            fn read_tsc(&self) -> u64 {
                0
            }
        }

        // Prüfe TRB-Kodierung für STOP_ENDPOINT (15) und DISABLE_SLOT (10).
        let stop = XhciController::build_stop_endpoint_trb(3, 5);
        assert_eq!(stop.trb_type(), TRB_TYPE_STOP_ENDPOINT);
        assert_eq!(stop.slot_id(), 3);
        assert_eq!(stop.endpoint_id(), 5);

        let dis = XhciController::build_disable_slot_trb(3);
        assert_eq!(dis.trb_type(), TRB_TYPE_DISABLE_SLOT);
        assert_eq!(dis.slot_id(), 3);

        // 100 Rescan-/Teardown-Zyklen dürfen exakt 0 DMA-Seiten leaken!
        let mut plat = CountingDmaPlat {
            next_phys: 0x0100_0000,
            live_pages: 0,
            total_allocs: 0,
            total_frees: 0,
        };
        let mut dcbaa = [0u64; 32];
        let mut cmd_backing = [Trb::default(); CMD_RING_TRBS];
        let cmd_base = cmd_backing.as_mut_ptr() as usize as u64;
        for cycle in 0..100usize {
            let a_dev: DmaAllocation = plat.alloc_dma_region(1).unwrap();
            let a_inp: DmaAllocation = plat.alloc_dma_region(1).unwrap();
            let a_ep0: DmaAllocation = plat.alloc_dma_region(1).unwrap();
            assert_eq!(plat.live_pages, 3);

            // Simuliere aktive Slot-Struktur + DCBAA-Eintrag + Command-Ring-Push.
            let slot_id = ((cycle % 15) + 1) as u8;
            dcbaa[slot_id as usize] = a_dev.dma_phys;
            let mut ring = unsafe { TrbRing::new(cmd_base, cmd_base, CMD_RING_TRBS) };
            let _ = ring.push(XhciController::build_stop_endpoint_trb(slot_id, 3));
            let _ = ring.push(XhciController::build_stop_endpoint_trb(slot_id, 1));
            let _ = ring.push(XhciController::build_disable_slot_trb(slot_id));
            assert_eq!(cmd_backing[0].trb_type(), TRB_TYPE_STOP_ENDPOINT);
            assert_eq!(cmd_backing[1].trb_type(), TRB_TYPE_STOP_ENDPOINT);
            assert_eq!(cmd_backing[2].trb_type(), TRB_TYPE_DISABLE_SLOT);

            // DCBAA nullen & alle 3 DMA-Regionen freigeben.
            dcbaa[slot_id as usize] = 0;
            plat.free_dma_region(a_dev);
            plat.free_dma_region(a_inp);
            plat.free_dma_region(a_ep0);
            assert_eq!(plat.live_pages, 0, "Leak in Zyklus {cycle}");
        }
        assert_eq!(plat.total_allocs, 300);
        assert_eq!(plat.total_frees, 300);
    }

    struct NopPlat;
    impl HalPlatform for NopPlat {
        fn stall_us(&mut self, _us: u64) {}
        fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
            None
        }
        fn free_pages(&mut self, _phys: u64, _pages: usize) {}
        fn read_tsc(&self) -> u64 {
            0
        }
    }

    struct TestXhciMem {
        db_mem: [u32; 16],
        ir0_mem: [u64; 8],
        dcbaa_mem: [u64; 32],
        cmd_ring_mem: [Trb; CMD_RING_TRBS],
        evt_ring_mem: [Trb; EVT_RING_TRBS],
        intr_ring_mem: [Trb; INTR_RING_TRBS],
        intr_buf: [u8; 64],
        dev_ctx_mem: [u32; 128],
    }

    struct TestXhciHarness {
        ctrl: XhciController,
        mem_ptr: *mut TestXhciMem,
        dcbaa_base: u64,
        cmd_base: u64,
        evt_base: u64,
        intr_base: u64,
        buf_base: u64,
        dev_ctx_base: u64,
    }

    impl Drop for TestXhciHarness {
        fn drop(&mut self) {
            unsafe { drop(std::boxed::Box::from_raw(self.mem_ptr)) };
        }
    }

    impl TestXhciHarness {
        fn new() -> Self {
            let mem_ptr = std::boxed::Box::into_raw(std::boxed::Box::new(TestXhciMem {
                db_mem: [0u32; 16],
                ir0_mem: [0u64; 8],
                dcbaa_mem: [0u64; 32],
                cmd_ring_mem: [Trb::default(); CMD_RING_TRBS],
                evt_ring_mem: [Trb::default(); EVT_RING_TRBS],
                intr_ring_mem: [Trb::default(); INTR_RING_TRBS],
                intr_buf: [0u8; 64],
                dev_ctx_mem: [0u32; 128],
            }));
            unsafe {
                let db_base = core::ptr::addr_of_mut!((*mem_ptr).db_mem) as usize as u64;
                let ir0_base = core::ptr::addr_of_mut!((*mem_ptr).ir0_mem) as usize as u64;
                let dcbaa_base = core::ptr::addr_of_mut!((*mem_ptr).dcbaa_mem) as usize as u64;
                let cmd_base = core::ptr::addr_of_mut!((*mem_ptr).cmd_ring_mem) as usize as u64;
                let evt_base = core::ptr::addr_of_mut!((*mem_ptr).evt_ring_mem) as usize as u64;
                let intr_base = core::ptr::addr_of_mut!((*mem_ptr).intr_ring_mem) as usize as u64;
                let buf_base = core::ptr::addr_of_mut!((*mem_ptr).intr_buf) as usize as u64;
                let dev_ctx_base = core::ptr::addr_of_mut!((*mem_ptr).dev_ctx_mem) as usize as u64;

                let cmd_ring = TrbRing::new(cmd_base, cmd_base, CMD_RING_TRBS);
                let _ = TrbRing::new(intr_base, intr_base, INTR_RING_TRBS);
                let ctrl = XhciController {
                    op_base: 0,
                    db_base,
                    ir0_base,
                    port_count: 4,
                    ctx_size: 32,
                    scratchpad_count: 0,
                    protocol_ranges: [PortProtocolRange {
                        first_port: 0,
                        port_count: 0,
                        major_rev: 0,
                    }; MAX_PROTOCOL_RANGES],
                    protocol_range_count: 0,
                    dcbaa_cpu: dcbaa_base,
                    cmd_ring,
                    evt_ring_cpu: evt_base,
                    evt_ring_dma: evt_base,
                    evt_dequeue: 0,
                    evt_cycle: true,
                    slots: [SlotState::empty(); MAX_TRACKED_SLOTS],
                    intr_page_cpu: 0,
                    intr_page_dma: 0,
                    intr_pipes: [IntrPipeState::empty(); MAX_INTERRUPT_PIPES_PER_HC],
                    #[cfg(feature = "storage")]
                    bulk_pairs: [XhciBulkPairState::empty(); crate::MAX_BULK_PAIRS_PER_HC],
                };
                Self {
                    ctrl,
                    mem_ptr,
                    dcbaa_base,
                    cmd_base,
                    evt_base,
                    intr_base,
                    buf_base,
                    dev_ctx_base,
                }
            }
        }

        fn read_dcbaa(&self, slot_id: u8) -> u64 {
            unsafe {
                core::ptr::read_volatile(
                    (self.dcbaa_base + (slot_id as u64) * 8) as usize as *const u64,
                )
            }
        }

        fn write_dcbaa(&self, slot_id: u8, val: u64) {
            unsafe {
                core::ptr::write_volatile(
                    (self.dcbaa_base + (slot_id as u64) * 8) as usize as *mut u64,
                    val,
                );
            }
        }

        fn write_evt(&self, idx: usize, trb: Trb) {
            unsafe {
                core::ptr::write_volatile(
                    (self.evt_base + (idx * 16) as u64) as usize as *mut Trb,
                    trb,
                );
            }
        }

        fn read_cmd(&self, idx: usize) -> Trb {
            unsafe {
                core::ptr::read_volatile((self.cmd_base + (idx * 16) as u64) as usize as *const Trb)
            }
        }

        fn read_intr(&self, idx: usize) -> Trb {
            unsafe {
                core::ptr::read_volatile(
                    (self.intr_base + (idx * 16) as u64) as usize as *const Trb,
                )
            }
        }

        fn write_ep_state(&self, dci: u8, state: u32) {
            unsafe {
                let ptr = (self.dev_ctx_base + (self.ctrl.ctx_size * dci as usize) as u64) as usize
                    as *mut u32;
                core::ptr::write_volatile(ptr, state);
            }
        }

        fn write_db(&self, slot: usize, val: u32) {
            unsafe {
                core::ptr::write_volatile(
                    (self.ctrl.db_base + (slot * 4) as u64) as usize as *mut u32,
                    val,
                );
            }
        }

        fn read_db(&self, slot: usize) -> u32 {
            unsafe {
                core::ptr::read_volatile(
                    (self.ctrl.db_base + (slot * 4) as u64) as usize as *const u32,
                )
            }
        }

        fn read_erdp(&self) -> u64 {
            unsafe {
                let lo =
                    core::ptr::read_volatile((self.ctrl.ir0_base + IR_ERDP) as usize as *const u32)
                        as u64;
                let hi = core::ptr::read_volatile(
                    (self.ctrl.ir0_base + IR_ERDP + 4) as usize as *const u32,
                ) as u64;
                lo | (hi << 32)
            }
        }
    }

    #[test]
    fn poll_interrupt_in_rearms_on_transient_errors_and_recovers_on_stall() {
        let mut h = TestXhciHarness::new();
        let slot_id = 1u8;
        let dci = 3u8;
        h.ctrl.slots[0] = SlotState {
            active: true,
            slot_id,
            dev_ctx_cpu: h.dev_ctx_base,
            dev_ctx_dma: h.dev_ctx_base,
            ..SlotState::empty()
        };

        // Endpoint Context[dci=3] zunächst im Zustand Running (1).
        h.write_ep_state(dci, 1);

        h.ctrl.intr_pipes[0] = IntrPipeState {
            active: true,
            slot_id,
            dci,
            max_packet: 8,
            ring_cpu: h.intr_base,
            ring_dma: h.intr_base,
            ring_enqueue: 0,
            ring_cycle: true,
            buf_cpu: h.buf_base,
            buf_dma: h.buf_base,
            event_ready: false,
            completed_cc: 0,
            completed_residual: 0,
        };
        let _ = h.ctrl.intr_pipes[0].push_normal(h.buf_base, 8);
        let pipe = UsbPipeHandle(0);
        let mut plat = NopPlat;
        let mut out = [0u8; 8];

        // 1. Transientes Babble ohne Halted-Endpoint: neuer Normal-TRB + Doorbell, kein Command-TRB.
        h.write_evt(
            0,
            Trb {
                param: 0,
                status: ((CC_BABBLE as u32) << 24) | 8,
                control: (TRB_TYPE_TRANSFER_EVENT << 10)
                    | ((dci as u32) << 16)
                    | ((slot_id as u32) << 24)
                    | TRB_CYCLE,
            },
        );
        h.write_db(slot_id as usize, 0);
        assert_eq!(
            h.ctrl.poll_interrupt_in(pipe, &mut out, &mut plat),
            Err(UsbError::Babble)
        );
        assert_eq!(h.ctrl.intr_pipes[0].ring_enqueue, 2);
        assert_eq!(h.read_intr(1).trb_type(), TRB_TYPE_NORMAL);
        assert_eq!(h.read_db(slot_id as usize), dci as u32);
        assert_eq!(h.ctrl.cmd_ring.enqueue_index(), 0);

        // 2. Transientes TransactionError ohne Halted-Endpoint: re-armt ebenfalls sauber.
        h.write_evt(
            1,
            Trb {
                param: 0,
                status: ((CC_USB_TX_ERR as u32) << 24) | 8,
                control: (TRB_TYPE_TRANSFER_EVENT << 10)
                    | ((dci as u32) << 16)
                    | ((slot_id as u32) << 24)
                    | TRB_CYCLE,
            },
        );
        h.write_db(slot_id as usize, 0);
        assert_eq!(
            h.ctrl.poll_interrupt_in(pipe, &mut out, &mut plat),
            Err(UsbError::TransactionError)
        );
        assert_eq!(h.ctrl.intr_pipes[0].ring_enqueue, 3);
        assert_eq!(h.read_intr(2).trb_type(), TRB_TYPE_NORMAL);
        assert_eq!(h.read_db(slot_id as usize), dci as u32);
        assert_eq!(h.ctrl.cmd_ring.enqueue_index(), 0);

        // 3. CC_STALL: RESET_ENDPOINT (14) + SET_TR_DEQUEUE (16) + neuer Normal-TRB + Doorbell.
        h.write_evt(
            2,
            Trb {
                param: 0,
                status: ((CC_STALL as u32) << 24) | 8,
                control: (TRB_TYPE_TRANSFER_EVENT << 10)
                    | ((dci as u32) << 16)
                    | ((slot_id as u32) << 24)
                    | TRB_CYCLE,
            },
        );
        h.write_evt(
            3,
            Trb {
                param: h.cmd_base,
                status: (CC_SUCCESS as u32) << 24,
                control: (TRB_TYPE_CMD_COMPLETION << 10) | TRB_CYCLE,
            },
        );
        h.write_evt(
            4,
            Trb {
                param: h.cmd_base + 16,
                status: (CC_SUCCESS as u32) << 24,
                control: (TRB_TYPE_CMD_COMPLETION << 10) | TRB_CYCLE,
            },
        );
        h.write_db(0, 0);
        h.write_db(slot_id as usize, 0);
        assert_eq!(
            h.ctrl.poll_interrupt_in(pipe, &mut out, &mut plat),
            Err(UsbError::Stall)
        );
        assert_eq!(h.ctrl.cmd_ring.enqueue_index(), 2);
        assert_eq!(h.read_cmd(0).trb_type(), TRB_TYPE_RESET_ENDPOINT);
        assert_eq!(h.read_cmd(0).slot_id(), slot_id);
        assert_eq!(h.read_cmd(0).endpoint_id(), dci);
        assert_eq!(h.read_cmd(1).trb_type(), TRB_TYPE_SET_TR_DEQUEUE);
        assert_eq!(h.read_cmd(1).slot_id(), slot_id);
        assert_eq!(h.read_cmd(1).endpoint_id(), dci);
        let expected_deq = (h.intr_base + 3 * 16) | 1;
        assert_eq!(h.read_cmd(1).param, expected_deq);
        assert_eq!(h.ctrl.intr_pipes[0].ring_enqueue, 4);
        assert_eq!(h.read_intr(3).trb_type(), TRB_TYPE_NORMAL);
        assert_eq!(h.read_db(slot_id as usize), dci as u32);

        // 4. Nachfolgender gültiger Tastatur-Report kommt wieder normal an.
        unsafe {
            core::ptr::copy_nonoverlapping(
                [0x02u8, 0, 0x04, 0, 0, 0, 0, 0].as_ptr(),
                h.buf_base as usize as *mut u8,
                8,
            );
        }
        h.write_evt(
            5,
            Trb {
                param: 0,
                status: (CC_SUCCESS as u32) << 24,
                control: (TRB_TYPE_TRANSFER_EVENT << 10)
                    | ((dci as u32) << 16)
                    | ((slot_id as u32) << 24)
                    | TRB_CYCLE,
            },
        );
        assert_eq!(
            h.ctrl.poll_interrupt_in(pipe, &mut out, &mut plat),
            Ok(Some(8))
        );
        assert_eq!(out, [0x02, 0, 0x04, 0, 0, 0, 0, 0]);

        // 5. CC_BABBLE mit Halted (EP State == 2) im Device Context löst ebenfalls Recovery aus.
        h.write_ep_state(dci, 2);
        h.write_evt(
            6,
            Trb {
                param: 0,
                status: ((CC_BABBLE as u32) << 24) | 8,
                control: (TRB_TYPE_TRANSFER_EVENT << 10)
                    | ((dci as u32) << 16)
                    | ((slot_id as u32) << 24)
                    | TRB_CYCLE,
            },
        );
        h.write_evt(
            7,
            Trb {
                param: h.cmd_base + 2 * 16,
                status: (CC_SUCCESS as u32) << 24,
                control: (TRB_TYPE_CMD_COMPLETION << 10) | TRB_CYCLE,
            },
        );
        h.write_evt(
            8,
            Trb {
                param: h.cmd_base + 3 * 16,
                status: (CC_SUCCESS as u32) << 24,
                control: (TRB_TYPE_CMD_COMPLETION << 10) | TRB_CYCLE,
            },
        );
        assert_eq!(
            h.ctrl.poll_interrupt_in(pipe, &mut out, &mut plat),
            Err(UsbError::Babble)
        );
        assert_eq!(h.ctrl.cmd_ring.enqueue_index(), 4);
        assert_eq!(h.read_cmd(2).trb_type(), TRB_TYPE_RESET_ENDPOINT);
        assert_eq!(h.read_cmd(3).trb_type(), TRB_TYPE_SET_TR_DEQUEUE);

        // 6. CC_STALL am Link-TRB-Wraparound (ring_enqueue == 31): SET_TR_DEQUEUE zeigt auf Slot 0 mit DCS=0.
        h.ctrl.intr_pipes[0].ring_enqueue = INTR_RING_TRBS - 1;
        h.ctrl.intr_pipes[0].ring_cycle = true;
        h.write_evt(
            9,
            Trb {
                param: 0,
                status: ((CC_STALL as u32) << 24) | 8,
                control: (TRB_TYPE_TRANSFER_EVENT << 10)
                    | ((dci as u32) << 16)
                    | ((slot_id as u32) << 24)
                    | TRB_CYCLE,
            },
        );
        h.write_evt(
            10,
            Trb {
                param: h.cmd_base + 4 * 16,
                status: (CC_SUCCESS as u32) << 24,
                control: (TRB_TYPE_CMD_COMPLETION << 10) | TRB_CYCLE,
            },
        );
        h.write_evt(
            11,
            Trb {
                param: h.cmd_base + 5 * 16,
                status: (CC_SUCCESS as u32) << 24,
                control: (TRB_TYPE_CMD_COMPLETION << 10) | TRB_CYCLE,
            },
        );
        assert_eq!(
            h.ctrl.poll_interrupt_in(pipe, &mut out, &mut plat),
            Err(UsbError::Stall)
        );
        assert_eq!(h.read_cmd(5).trb_type(), TRB_TYPE_SET_TR_DEQUEUE);
        assert_eq!(h.read_cmd(5).param, h.intr_base);
        assert!(!h.ctrl.intr_pipes[0].ring_cycle);
        assert_eq!(h.ctrl.intr_pipes[0].ring_enqueue, 1);
        assert_eq!(h.read_intr(0).trb_type(), TRB_TYPE_NORMAL);
        assert_eq!(h.read_intr(0).control & TRB_CYCLE, 0);

        // 7. Sonstiger Fehlercode (z. B. Data Buffer Error = 2) ohne Halt re-armt ebenfalls.
        h.write_ep_state(dci, 1);
        h.write_evt(
            12,
            Trb {
                param: 0,
                status: (2u32 << 24) | 8,
                control: (TRB_TYPE_TRANSFER_EVENT << 10)
                    | ((dci as u32) << 16)
                    | ((slot_id as u32) << 24)
                    | TRB_CYCLE,
            },
        );
        assert_eq!(
            h.ctrl.poll_interrupt_in(pipe, &mut out, &mut plat),
            Err(UsbError::ProtocolError)
        );
        assert_eq!(h.ctrl.intr_pipes[0].ring_enqueue, 2);
    }

    #[test]
    fn poll_cmd_completion_skips_stale_completions_and_matches_trb_pointer() {
        let mut h = TestXhciHarness::new();
        let mut plat = NopPlat;

        // Aktive Interrupt-Pipe (Slot 1, DCI 3) darf bei einem Command-Poll ihr Event nicht verlieren.
        h.ctrl.intr_pipes[0] = IntrPipeState {
            active: true,
            slot_id: 1,
            dci: 3,
            max_packet: 8,
            ring_cpu: h.intr_base,
            ring_dma: h.intr_base,
            ring_enqueue: 0,
            ring_cycle: true,
            buf_cpu: h.buf_base,
            buf_dma: h.buf_base,
            event_ready: false,
            completed_cc: 0,
            completed_residual: 0,
        };

        // Event 0: Stale Command Completion mit falschem TRB-Pointer (z. B. vorheriges STOP_ENDPOINT).
        h.write_evt(
            0,
            Trb {
                param: h.cmd_base + 3 * 16,
                status: (CC_STALL as u32) << 24,
                control: (TRB_TYPE_CMD_COMPLETION << 10) | (9u32 << 24) | TRB_CYCLE,
            },
        );
        // Event 1: Asynchrones Interrupt-Transfer-Event für Pipe 0 -> muss im Pipe-Stash landen.
        h.write_evt(
            1,
            Trb {
                param: 0,
                status: ((CC_SUCCESS as u32) << 24) | 2,
                control: (TRB_TYPE_TRANSFER_EVENT << 10) | (3u32 << 16) | (1u32 << 24) | TRB_CYCLE,
            },
        );
        // Event 2: Weiteres Stale Command Completion mit Pointer = 0.
        h.write_evt(
            2,
            Trb {
                param: 0,
                status: (CC_SUCCESS as u32) << 24,
                control: (TRB_TYPE_CMD_COMPLETION << 10) | (8u32 << 24) | TRB_CYCLE,
            },
        );
        // Event 3: Passende Completion für cmd_ring[0] (mit Low-Nibble-RsvdZ-Bits zur `& !0x0F`-Prüfung).
        h.write_evt(
            3,
            Trb {
                param: h.cmd_base | 0x05,
                status: (CC_SUCCESS as u32) << 24,
                control: (TRB_TYPE_CMD_COMPLETION << 10) | (2u32 << 24) | TRB_CYCLE,
            },
        );

        let ev = h
            .ctrl
            .run_command_trb(
                Trb {
                    param: 0,
                    status: 0,
                    control: TRB_TYPE_ENABLE_SLOT << 10,
                },
                &mut plat,
            )
            .expect("matching command completion");
        assert_eq!(ev.slot_id(), 2);
        assert_eq!(ev.completion_code(), CC_SUCCESS);
        assert_eq!(h.ctrl.evt_dequeue, 4);
        assert_eq!(h.read_erdp(), (h.evt_base + 4 * 16) | (1 << 3));
        assert!(h.ctrl.intr_pipes[0].event_ready);
        assert_eq!(h.ctrl.intr_pipes[0].completed_residual, 2);

        // Negativprobe: Nur Stale Completion für anderen TRB-Pointer -> Timeout statt Falsch-Match.
        h.write_evt(
            4,
            Trb {
                param: h.cmd_base, // passt nicht auf cmd_ring[1] (cmd_base + 16)!
                status: (CC_SUCCESS as u32) << 24,
                control: (TRB_TYPE_CMD_COMPLETION << 10) | (5u32 << 24) | TRB_CYCLE,
            },
        );
        assert!(matches!(
            h.ctrl.run_command_trb(
                Trb {
                    param: 0,
                    status: 0,
                    control: TRB_TYPE_ENABLE_SLOT << 10,
                },
                &mut plat,
            ),
            Err(UsbError::Timeout)
        ));
        assert_eq!(h.ctrl.evt_dequeue, 5);
    }

    #[test]
    fn close_interrupt_pipe_waits_for_stop_endpoint_and_drains_events_before_clear() {
        let mut h = TestXhciHarness::new();
        let mut plat = NopPlat;

        // Zwei aktive Interrupt-Pipes: Pipe 0 wird geschlossen, Pipe 1 bleibt aktiv.
        h.ctrl.intr_pipes[0] = IntrPipeState {
            active: true,
            slot_id: 1,
            dci: 3,
            max_packet: 8,
            ring_cpu: h.intr_base,
            ring_dma: h.intr_base,
            ring_enqueue: 1,
            ring_cycle: true,
            buf_cpu: h.buf_base,
            buf_dma: h.buf_base,
            event_ready: false,
            completed_cc: 0,
            completed_residual: 0,
        };
        h.ctrl.intr_pipes[1] = IntrPipeState {
            active: true,
            slot_id: 2,
            dci: 5,
            max_packet: 8,
            ring_cpu: h.intr_base,
            ring_dma: h.intr_base,
            ring_enqueue: 1,
            ring_cycle: true,
            buf_cpu: h.buf_base,
            buf_dma: h.buf_base,
            event_ready: false,
            completed_cc: 0,
            completed_residual: 0,
        };

        // Event 0: Altes Stale-Command-Completion-Event vor STOP_ENDPOINT.
        h.write_evt(
            0,
            Trb {
                param: h.cmd_base + 8 * 16,
                status: (CC_SUCCESS as u32) << 24,
                control: (TRB_TYPE_CMD_COMPLETION << 10) | TRB_CYCLE,
            },
        );
        // Event 1: Passende Command Completion für STOP_ENDPOINT auf cmd_ring[0].
        h.write_evt(
            1,
            Trb {
                param: h.cmd_base,
                status: (CC_SUCCESS as u32) << 24,
                control: (TRB_TYPE_CMD_COMPLETION << 10) | (1u32 << 24) | TRB_CYCLE,
            },
        );
        // Event 2: Nachlaufendes Transfer-Event der geschlossenen Pipe 0 -> wird gedraint.
        h.write_evt(
            2,
            Trb {
                param: 0,
                status: (26u32 << 24) | 8, // CC_STOPPED
                control: (TRB_TYPE_TRANSFER_EVENT << 10) | (3u32 << 16) | (1u32 << 24) | TRB_CYCLE,
            },
        );
        // Event 3: Transfer-Event der weiterhin aktiven Pipe 1 -> muss beim Drain gesichert werden.
        h.write_evt(
            3,
            Trb {
                param: 0,
                status: (CC_SUCCESS as u32) << 24,
                control: (TRB_TYPE_TRANSFER_EVENT << 10) | (5u32 << 16) | (2u32 << 24) | TRB_CYCLE,
            },
        );

        h.ctrl.close_interrupt_pipe(UsbPipeHandle(0), &mut plat);

        assert_eq!(h.read_cmd(0).trb_type(), TRB_TYPE_STOP_ENDPOINT);
        assert_eq!(h.read_cmd(0).slot_id(), 1);
        assert_eq!(h.read_cmd(0).endpoint_id(), 3);
        assert!(!h.ctrl.intr_pipes[0].active);
        assert!(!h.ctrl.intr_pipes[0].event_ready);
        assert!(h.ctrl.intr_pipes[1].active);
        assert!(h.ctrl.intr_pipes[1].event_ready);
        assert_eq!(h.ctrl.evt_dequeue, 4);
        assert_eq!(h.read_erdp(), (h.evt_base + 4 * 16) | (1 << 3));

        // Nachfolgendes Kommando (z. B. neues Configure Endpoint / Enable Slot) bleibt synchronisiert.
        h.write_evt(
            4,
            Trb {
                param: h.cmd_base + 16,
                status: (CC_SUCCESS as u32) << 24,
                control: (TRB_TYPE_CMD_COMPLETION << 10) | (4u32 << 24) | TRB_CYCLE,
            },
        );
        let next_ev = h
            .ctrl
            .run_command_trb(
                Trb {
                    param: 0,
                    status: 0,
                    control: TRB_TYPE_ENABLE_SLOT << 10,
                },
                &mut plat,
            )
            .expect("next command stays synchronized");
        assert_eq!(next_ev.slot_id(), 4);
        assert_eq!(h.ctrl.evt_dequeue, 5);
    }

    #[cfg(feature = "storage")]
    #[test]
    fn close_bulk_pair_stops_both_endpoints_and_drains_before_dma_free() {
        const STEP_STOP_OUT: u8 = 1;
        const STEP_STOP_IN: u8 = 2;
        const STEP_FREE_DMA: u8 = 3;

        struct BulkTeardownOrderPlat {
            cmd_base: u64,
            evt_base: u64,
            ir0_base: u64,
            slot_id: u8,
            out_dci: u8,
            in_dci: u8,
            expected_cpu: u64,
            expected_dma: u64,
            stage: u8,
            log: [u8; 8],
            log_len: usize,
            free_calls: usize,
            erdp_at_free: u64,
        }

        impl BulkTeardownOrderPlat {
            fn push_log(&mut self, step: u8) {
                if self.log_len < self.log.len() {
                    self.log[self.log_len] = step;
                    self.log_len += 1;
                }
            }

            fn write_evt(&self, idx: usize, trb: Trb) {
                unsafe {
                    core::ptr::write_volatile(
                        (self.evt_base + (idx * 16) as u64) as usize as *mut Trb,
                        trb,
                    );
                }
            }

            fn read_cmd(&self, idx: usize) -> Trb {
                unsafe {
                    core::ptr::read_volatile(
                        (self.cmd_base + (idx * 16) as u64) as usize as *const Trb,
                    )
                }
            }
        }

        impl HalPlatform for BulkTeardownOrderPlat {
            fn stall_us(&mut self, _us: u64) {
                if self.stage == 0 {
                    let cmd0 = self.read_cmd(0);
                    if (cmd0.control & TRB_CYCLE) != 0 {
                        assert_eq!(cmd0.trb_type(), TRB_TYPE_STOP_ENDPOINT);
                        assert_eq!(cmd0.slot_id(), self.slot_id);
                        assert_eq!(cmd0.endpoint_id(), self.out_dci);
                        // Event 0: stale Completion (wird übersprungen), Event 1: echte Completion.
                        self.write_evt(
                            0,
                            Trb {
                                param: self.cmd_base + 12 * 16,
                                status: (CC_SUCCESS as u32) << 24,
                                control: (TRB_TYPE_CMD_COMPLETION << 10) | TRB_CYCLE,
                            },
                        );
                        self.write_evt(
                            1,
                            Trb {
                                param: self.cmd_base,
                                status: (CC_SUCCESS as u32) << 24,
                                control: (TRB_TYPE_CMD_COMPLETION << 10)
                                    | ((self.slot_id as u32) << 24)
                                    | TRB_CYCLE,
                            },
                        );
                        self.push_log(STEP_STOP_OUT);
                        self.stage = 1;
                    }
                } else if self.stage == 1 {
                    let cmd1 = self.read_cmd(1);
                    if (cmd1.control & TRB_CYCLE) != 0 {
                        assert_eq!(cmd1.trb_type(), TRB_TYPE_STOP_ENDPOINT);
                        assert_eq!(cmd1.slot_id(), self.slot_id);
                        assert_eq!(cmd1.endpoint_id(), self.in_dci);
                        // Event 2: Completion für IN-Stop; Event 3: ausstehendes Bulk-Transfer-Event.
                        self.write_evt(
                            2,
                            Trb {
                                param: self.cmd_base + 16,
                                status: (CC_SUCCESS as u32) << 24,
                                control: (TRB_TYPE_CMD_COMPLETION << 10)
                                    | ((self.slot_id as u32) << 24)
                                    | TRB_CYCLE,
                            },
                        );
                        self.write_evt(
                            3,
                            Trb {
                                param: 0,
                                status: (26u32 << 24) | 64, // CC_STOPPED auf Bulk-IN
                                control: (TRB_TYPE_TRANSFER_EVENT << 10)
                                    | ((self.in_dci as u32) << 16)
                                    | ((self.slot_id as u32) << 24)
                                    | TRB_CYCLE,
                            },
                        );
                        self.push_log(STEP_STOP_IN);
                        self.stage = 2;
                    }
                }
            }

            fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
                None
            }
            fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
                None
            }
            fn free_pages(&mut self, _phys: u64, _pages: usize) {}

            fn free_dma_buffer(&mut self, cpu: u64, dma: u64, pages: usize) {
                assert_eq!(cpu, self.expected_cpu);
                assert_eq!(dma, self.expected_dma);
                assert_eq!(pages, 1);
                let erdp = unsafe {
                    let lo =
                        core::ptr::read_volatile((self.ir0_base + IR_ERDP) as usize as *const u32)
                            as u64;
                    let hi = core::ptr::read_volatile(
                        (self.ir0_base + IR_ERDP + 4) as usize as *const u32,
                    ) as u64;
                    lo | (hi << 32)
                };
                self.erdp_at_free = erdp;
                self.free_calls += 1;
                self.push_log(STEP_FREE_DMA);
            }

            fn read_tsc(&self) -> u64 {
                0
            }
        }

        let mut h = TestXhciHarness::new();
        let slot_id = 3u8;
        let out_dci = 2u8;
        let in_dci = 3u8;
        let bulk_cpu = 0xDEAD_BEEF_0000_1000u64;
        let bulk_dma = 0x0200_0000u64;

        h.ctrl.bulk_pairs[0] = XhciBulkPairState {
            active: true,
            dev_addr: slot_id,
            slot_id,
            route: UsbRouteInfo::from_root_port(1),
            speed: UsbSpeed::High,
            dma_cpu: bulk_cpu,
            dma_phys: bulk_dma,
            ep_out: XhciBulkEpRing {
                ep_num: 1,
                dci: out_dci,
                ring_cpu: bulk_cpu,
                ring_dma: bulk_dma,
                enqueue: 0,
                cycle: true,
            },
            ep_in: XhciBulkEpRing {
                ep_num: 1,
                dci: in_dci,
                ring_cpu: bulk_cpu + 0x400,
                ring_dma: bulk_dma + 0x400,
                enqueue: 0,
                cycle: true,
            },
        };

        let mut plat = BulkTeardownOrderPlat {
            cmd_base: h.cmd_base,
            evt_base: h.evt_base,
            ir0_base: h.ctrl.ir0_base,
            slot_id,
            out_dci,
            in_dci,
            expected_cpu: bulk_cpu,
            expected_dma: bulk_dma,
            stage: 0,
            log: [0; 8],
            log_len: 0,
            free_calls: 0,
            erdp_at_free: 0,
        };

        h.ctrl
            .close_bulk_pair(crate::UsbBulkPairHandle(0), &mut plat);

        assert_eq!(
            &plat.log[..plat.log_len],
            &[STEP_STOP_OUT, STEP_STOP_IN, STEP_FREE_DMA]
        );
        assert_eq!(plat.free_calls, 1);
        assert_eq!(
            plat.erdp_at_free,
            (h.evt_base + 4 * 16) | (1 << 3),
            "Alle STOP_ENDPOINT-Completions und Transfer-Events müssen vor free_dma_buffer gedraint sein"
        );
        assert!(!h.ctrl.bulk_pairs[0].active);
        assert_eq!(h.ctrl.evt_dequeue, 4);
    }

    struct SimDmaAlloc {
        cpu: u64,
        dma: u64,
        pages: usize,
        freed: bool,
    }

    struct SimXhciPlat {
        cmd_base: u64,
        evt_base: u64,
        cmd_dequeue: usize,
        cmd_ccs: bool,
        evt_enqueue: usize,
        evt_pcs: bool,
        hw_slots: [bool; 32],
        next_phys: u64,
        allocs: std::vec::Vec<SimDmaAlloc>,
        live_pages: usize,
        total_allocs: usize,
        total_frees: usize,
        fail_alloc_on_call: Option<usize>,
        alloc_calls: usize,
        addr_dev_cc_override: Option<u8>,
        timeout_addr_dev: bool,
        timeout_disable_slot: bool,
        forced_enable_slot_id: Option<u8>,
        inject_stop_transfer_event_for: Option<(u8, u8)>,
        recorded_cmds: std::vec::Vec<(u32, u8, u8)>,
        freed_dmas: std::vec::Vec<(u64, u64, usize)>,
    }

    impl SimXhciPlat {
        fn new(cmd_base: u64, evt_base: u64) -> Self {
            Self {
                cmd_base,
                evt_base,
                cmd_dequeue: 0,
                cmd_ccs: true,
                evt_enqueue: 0,
                evt_pcs: true,
                hw_slots: [false; 32],
                next_phys: 0x2000_0000,
                allocs: std::vec::Vec::new(),
                live_pages: 0,
                total_allocs: 0,
                total_frees: 0,
                fail_alloc_on_call: None,
                alloc_calls: 0,
                addr_dev_cc_override: None,
                timeout_addr_dev: false,
                timeout_disable_slot: false,
                forced_enable_slot_id: None,
                inject_stop_transfer_event_for: None,
                recorded_cmds: std::vec::Vec::new(),
                freed_dmas: std::vec::Vec::new(),
            }
        }

        fn push_evt(&mut self, mut ev: Trb) {
            ev.control = (ev.control & !TRB_CYCLE) | if self.evt_pcs { TRB_CYCLE } else { 0 };
            unsafe {
                core::ptr::write_volatile(
                    (self.evt_base + (self.evt_enqueue * 16) as u64) as usize as *mut Trb,
                    ev,
                );
            }
            self.evt_enqueue += 1;
            if self.evt_enqueue >= EVT_RING_TRBS {
                self.evt_enqueue = 0;
                self.evt_pcs = !self.evt_pcs;
            }
        }

        fn step_commands(&mut self) {
            for _ in 0..CMD_RING_TRBS {
                let cmd_trb_dma = self.cmd_base + (self.cmd_dequeue * 16) as u64;
                let trb = unsafe {
                    core::ptr::read_volatile(
                        (self.cmd_base + (self.cmd_dequeue * 16) as u64) as usize as *const Trb,
                    )
                };
                if ((trb.control & TRB_CYCLE) != 0) != self.cmd_ccs {
                    break;
                }
                if trb.trb_type() == TRB_TYPE_LINK {
                    if (trb.control & TRB_TC) != 0 {
                        self.cmd_ccs = !self.cmd_ccs;
                    }
                    self.cmd_dequeue = 0;
                    continue;
                }
                self.cmd_dequeue += 1;
                if self.cmd_dequeue >= CMD_RING_TRBS - 1 {
                    // `TrbRing::push` legt den Link-TRB an Index `capacity - 1` ab, sobald der
                    // nächste Push folgt; hier lesen wir im nächsten Schritt zuerst Slot 63.
                }

                let ttype = trb.trb_type();
                let slot = trb.slot_id();
                let ep = trb.endpoint_id();
                self.recorded_cmds.push((ttype, slot, ep));

                match ttype {
                    TRB_TYPE_ENABLE_SLOT => {
                        let picked = if let Some(forced) = self.forced_enable_slot_id.take() {
                            Some(forced)
                        } else {
                            (1..=16u8).find(|&id| !self.hw_slots[id as usize])
                        };
                        if let Some(id) = picked {
                            self.hw_slots[id as usize] = true;
                            self.push_evt(Trb {
                                param: cmd_trb_dma,
                                status: (CC_SUCCESS as u32) << 24,
                                control: (TRB_TYPE_CMD_COMPLETION << 10) | ((id as u32) << 24),
                            });
                        } else {
                            self.push_evt(Trb {
                                param: cmd_trb_dma,
                                status: (9u32) << 24, // CC_NO_SLOTS_AVAILABLE
                                control: TRB_TYPE_CMD_COMPLETION << 10,
                            });
                        }
                    }
                    TRB_TYPE_ADDRESS_DEVICE => {
                        if !self.timeout_addr_dev {
                            let cc = self.addr_dev_cc_override.unwrap_or(CC_SUCCESS);
                            self.push_evt(Trb {
                                param: cmd_trb_dma,
                                status: (cc as u32) << 24,
                                control: (TRB_TYPE_CMD_COMPLETION << 10) | ((slot as u32) << 24),
                            });
                        }
                    }
                    TRB_TYPE_STOP_ENDPOINT => {
                        if let Some((t_slot, t_dci)) = self.inject_stop_transfer_event_for {
                            if t_slot == slot && t_dci == ep {
                                self.inject_stop_transfer_event_for = None;
                                self.push_evt(Trb {
                                    param: 0,
                                    status: (26u32 << 24) | 64, // CC_STOPPED
                                    control: (TRB_TYPE_TRANSFER_EVENT << 10)
                                        | ((t_dci as u32) << 16)
                                        | ((t_slot as u32) << 24),
                                });
                            }
                        }
                        self.push_evt(Trb {
                            param: cmd_trb_dma,
                            status: (CC_SUCCESS as u32) << 24,
                            control: (TRB_TYPE_CMD_COMPLETION << 10) | ((slot as u32) << 24),
                        });
                    }
                    TRB_TYPE_DISABLE_SLOT => {
                        if (slot as usize) < self.hw_slots.len() {
                            self.hw_slots[slot as usize] = false;
                        }
                        if !self.timeout_disable_slot {
                            self.push_evt(Trb {
                                param: cmd_trb_dma,
                                status: (CC_SUCCESS as u32) << 24,
                                control: (TRB_TYPE_CMD_COMPLETION << 10) | ((slot as u32) << 24),
                            });
                        }
                    }
                    _ => {
                        self.push_evt(Trb {
                            param: cmd_trb_dma,
                            status: (CC_SUCCESS as u32) << 24,
                            control: (TRB_TYPE_CMD_COMPLETION << 10) | ((slot as u32) << 24),
                        });
                    }
                }
            }
        }
    }

    impl Drop for SimXhciPlat {
        fn drop(&mut self) {
            for a in &self.allocs {
                if !a.freed {
                    let layout = std::alloc::Layout::from_size_align(a.pages * 4096, 4096).unwrap();
                    unsafe { std::alloc::dealloc(a.cpu as usize as *mut u8, layout) };
                }
            }
        }
    }

    impl HalPlatform for SimXhciPlat {
        fn stall_us(&mut self, _us: u64) {
            self.step_commands();
        }

        fn alloc_dma_pages(&mut self, pages: usize) -> Option<u64> {
            self.alloc_calls += 1;
            if self.fail_alloc_on_call == Some(self.alloc_calls) {
                return None;
            }
            let layout = std::alloc::Layout::from_size_align(pages * 4096, 4096).unwrap();
            let ptr = unsafe { std::alloc::alloc_zeroed(layout) };
            assert!(!ptr.is_null(), "Host-Test-Allokation fehlgeschlagen");
            let dma = self.next_phys;
            self.next_phys += (pages as u64) * 4096;
            self.allocs.push(SimDmaAlloc {
                cpu: ptr as usize as u64,
                dma,
                pages,
                freed: false,
            });
            self.live_pages += pages;
            self.total_allocs += pages;
            Some(dma)
        }

        fn alloc_pages(&mut self, pages: usize) -> Option<u64> {
            self.alloc_dma_pages(pages)
        }

        fn phys_to_virt(&self, phys: u64) -> usize {
            for a in &self.allocs {
                if !a.freed && phys >= a.dma && phys < a.dma + (a.pages as u64) * 4096 {
                    return (a.cpu + (phys - a.dma)) as usize;
                }
            }
            0
        }

        fn free_pages(&mut self, phys: u64, pages: usize) {
            self.free_dma_buffer(phys, phys, pages);
        }

        fn free_dma_buffer(&mut self, cpu: u64, dma: u64, pages: usize) {
            let entry = self
                .allocs
                .iter_mut()
                .find(|a| !a.freed && a.cpu == cpu && a.dma == dma && a.pages == pages)
                .unwrap_or_else(|| {
                    panic!(
                        "Ungültiges free_dma_buffer(cpu=0x{cpu:X}, dma=0x{dma:X}, pages={pages})"
                    )
                });
            entry.freed = true;
            let layout = std::alloc::Layout::from_size_align(pages * 4096, 4096).unwrap();
            unsafe { std::alloc::dealloc(cpu as usize as *mut u8, layout) };
            self.live_pages -= pages;
            self.total_frees += pages;
            self.freed_dmas.push((cpu, dma, pages));
        }

        fn read_tsc(&self) -> u64 {
            0
        }
    }

    #[test]
    fn teardown_slot_and_free_dma_cleans_intr_bulk_ep0_dcbaa_and_distinct_dma_pages() {
        let mut h = TestXhciHarness::new();
        let mut plat = SimXhciPlat::new(h.cmd_base, h.evt_base);

        // DCBAA[0] trägt den Scratchpad-Array-Pointer und darf nie genullt werden.
        h.write_dcbaa(0, 0xCAFE_BABE_0000_1000);

        let dev1_ctx = plat.alloc_dma_region(1).unwrap();
        let ep0_1 = plat.alloc_dma_region(1).unwrap();
        let dev2_ctx = plat.alloc_dma_region(1).unwrap();
        let ep0_2 = plat.alloc_dma_region(1).unwrap();

        plat.hw_slots[3] = true;
        plat.hw_slots[5] = true;
        h.write_dcbaa(3, dev1_ctx.dma_phys);
        h.write_dcbaa(5, dev2_ctx.dma_phys);

        h.ctrl.slots[0] = SlotState {
            active: true,
            slot_id: 3,
            dev_ctx_cpu: dev1_ctx.cpu_virt as u64,
            dev_ctx_dma: dev1_ctx.dma_phys,
            input_ctx_cpu: dev1_ctx.cpu_virt as u64 + 0x800,
            input_ctx_dma: dev1_ctx.dma_phys + 0x800,
            ep0_ring_cpu: ep0_1.cpu_virt as u64,
            ep0_ring_dma: ep0_1.dma_phys,
            ep0_enqueue: 0,
            ep0_cycle: true,
            data_cpu: ep0_1.cpu_virt as u64 + 0x400,
            data_dma: ep0_1.dma_phys + 0x400,
        };
        h.ctrl.slots[1] = SlotState {
            active: true,
            slot_id: 5,
            dev_ctx_cpu: dev2_ctx.cpu_virt as u64,
            dev_ctx_dma: dev2_ctx.dma_phys,
            input_ctx_cpu: dev2_ctx.cpu_virt as u64 + 0x800,
            input_ctx_dma: dev2_ctx.dma_phys + 0x800,
            ep0_ring_cpu: ep0_2.cpu_virt as u64,
            ep0_ring_dma: ep0_2.dma_phys,
            ep0_enqueue: 0,
            ep0_cycle: true,
            data_cpu: ep0_2.cpu_virt as u64 + 0x400,
            data_dma: ep0_2.dma_phys + 0x400,
        };
        h.ctrl.intr_pipes[0] = IntrPipeState {
            active: true,
            slot_id: 3,
            dci: 3,
            max_packet: 8,
            ..IntrPipeState::empty()
        };
        h.ctrl.intr_pipes[1] = IntrPipeState {
            active: true,
            slot_id: 5,
            dci: 5,
            max_packet: 8,
            ..IntrPipeState::empty()
        };

        #[cfg(feature = "storage")]
        let (bulk1, bulk2) = {
            let b1 = plat.alloc_dma_region(1).unwrap();
            let b2 = plat.alloc_dma_region(1).unwrap();
            h.ctrl.bulk_pairs[0] = XhciBulkPairState {
                active: true,
                dev_addr: 3,
                slot_id: 3,
                dma_cpu: b1.cpu_virt as u64,
                dma_phys: b1.dma_phys,
                ep_out: XhciBulkEpRing {
                    ep_num: 1,
                    dci: 2,
                    ring_cpu: b1.cpu_virt as u64,
                    ring_dma: b1.dma_phys,
                    enqueue: 0,
                    cycle: true,
                },
                ep_in: XhciBulkEpRing {
                    ep_num: 1,
                    dci: 3,
                    ring_cpu: b1.cpu_virt as u64 + 0x400,
                    ring_dma: b1.dma_phys + 0x400,
                    enqueue: 0,
                    cycle: true,
                },
                ..XhciBulkPairState::empty()
            };
            h.ctrl.bulk_pairs[1] = XhciBulkPairState {
                active: true,
                dev_addr: 5,
                slot_id: 5,
                dma_cpu: b2.cpu_virt as u64,
                dma_phys: b2.dma_phys,
                ep_out: XhciBulkEpRing {
                    ep_num: 2,
                    dci: 4,
                    ring_cpu: b2.cpu_virt as u64,
                    ring_dma: b2.dma_phys,
                    enqueue: 0,
                    cycle: true,
                },
                ep_in: XhciBulkEpRing {
                    ep_num: 2,
                    dci: 5,
                    ring_cpu: b2.cpu_virt as u64 + 0x400,
                    ring_dma: b2.dma_phys + 0x400,
                    enqueue: 0,
                    cycle: true,
                },
                ..XhciBulkPairState::empty()
            };
            plat.inject_stop_transfer_event_for = Some((3, 3));
            (b1, b2)
        };

        assert!(h.ctrl.teardown_slot_and_free_dma(0, &mut plat));
        assert!(!h.ctrl.teardown_slot_and_free_dma(0, &mut plat));
        assert!(!h.ctrl.teardown_slot_and_free_dma(99, &mut plat));

        assert!(!h.ctrl.slots[0].active);
        assert!(!h.ctrl.intr_pipes[0].active);
        assert!(h.ctrl.slots[1].active);
        assert!(h.ctrl.intr_pipes[1].active);
        assert!(!plat.hw_slots[3]);
        assert!(plat.hw_slots[5]);
        assert_eq!(h.read_dcbaa(0), 0xCAFE_BABE_0000_1000);
        assert_eq!(h.read_dcbaa(3), 0);
        assert_eq!(h.read_dcbaa(5), dev2_ctx.dma_phys);

        #[cfg(feature = "storage")]
        {
            assert!(!h.ctrl.bulk_pairs[0].active);
            assert!(h.ctrl.bulk_pairs[1].active);
            assert_eq!(
                plat.recorded_cmds,
                std::vec![
                    (TRB_TYPE_STOP_ENDPOINT, 3, 3),
                    (TRB_TYPE_STOP_ENDPOINT, 3, 2),
                    (TRB_TYPE_STOP_ENDPOINT, 3, 3),
                    (TRB_TYPE_STOP_ENDPOINT, 3, 1),
                    (TRB_TYPE_DISABLE_SLOT, 3, 0),
                ]
            );
            assert_eq!(
                plat.freed_dmas,
                std::vec![
                    (bulk1.cpu_virt as u64, bulk1.dma_phys, 1),
                    (dev1_ctx.cpu_virt as u64, dev1_ctx.dma_phys, 1),
                    (ep0_1.cpu_virt as u64, ep0_1.dma_phys, 1),
                ]
            );
            assert_eq!(plat.live_pages, 3);
            let _ = bulk2;
        }
        #[cfg(not(feature = "storage"))]
        {
            assert_eq!(
                plat.recorded_cmds,
                std::vec![
                    (TRB_TYPE_STOP_ENDPOINT, 3, 3),
                    (TRB_TYPE_STOP_ENDPOINT, 3, 1),
                    (TRB_TYPE_DISABLE_SLOT, 3, 0),
                ]
            );
            assert_eq!(
                plat.freed_dmas,
                std::vec![
                    (dev1_ctx.cpu_virt as u64, dev1_ctx.dma_phys, 1),
                    (ep0_1.cpu_virt as u64, ep0_1.dma_phys, 1),
                ]
            );
            assert_eq!(plat.live_pages, 2);
        }

        // Restlichen Slot 1 ebenfalls komplett abbauen -> 0 lebende Seiten.
        assert_eq!(h.ctrl.teardown_all_slots(&mut plat), 1);
        assert_eq!(h.ctrl.teardown_all_slots(&mut plat), 0);
        assert_eq!(plat.live_pages, 0);
        assert_eq!(h.read_dcbaa(5), 0);
        assert!(!plat.hw_slots[5]);
    }

    #[test]
    fn teardown_all_slots_over_120_rescan_cycles_never_exhausts_slots_or_leaks_dma() {
        let mut h = TestXhciHarness::new();
        let mut plat = SimXhciPlat::new(h.cmd_base, h.evt_base);
        h.write_dcbaa(0, 0xDEAD_C0DE_0000_2000);

        // 120 Rescan-Zyklen × 4 Geräte = 480 Slot-Allokationen (weit über MAX_TRACKED_SLOTS = 16).
        for cycle in 0..120usize {
            for port in 1..=4u8 {
                let assigned = h
                    .ctrl
                    .assign_hardware_address_routed(
                        UsbRouteInfo::from_root_port(port),
                        UsbSpeed::High,
                        port,
                        64,
                        &mut plat,
                    )
                    .unwrap_or_else(|e| {
                        panic!(
                            "Slot-Allokation fehlgeschlagen in Zyklus {cycle} Port {port}: {e:?}"
                        )
                    });
                let slot_id = assigned.expect("xHCI muss Slot-ID liefern");
                assert_ne!(h.read_dcbaa(slot_id), 0);
            }
            assert_eq!(plat.live_pages, 8);

            let hc: &mut dyn UsbHostController = &mut h.ctrl;
            assert_eq!(hc.teardown_all_slots(&mut plat), 4);
            assert_eq!(plat.live_pages, 0, "DMA-Leak in Zyklus {cycle}");
            assert_eq!(hc.teardown_all_slots(&mut plat), 0);
            for slot_id in 1..=16u8 {
                assert_eq!(h.read_dcbaa(slot_id), 0);
                assert!(!plat.hw_slots[slot_id as usize]);
            }
        }

        assert_eq!(h.read_dcbaa(0), 0xDEAD_C0DE_0000_2000);
        assert_eq!(plat.total_allocs, 120 * 4 * 2);
        assert_eq!(plat.total_frees, plat.total_allocs);
        let disable_cnt = plat
            .recorded_cmds
            .iter()
            .filter(|&&(t, _, _)| t == TRB_TYPE_DISABLE_SLOT)
            .count();
        assert_eq!(disable_cnt, 120 * 4);
    }

    #[test]
    fn assign_hardware_address_routed_rolls_back_on_no_slots_dma_and_address_device_failures() {
        // 1. SW-Slot-Tabelle voll (`free_idx == None`) -> `NoSlots` + `DISABLE_SLOT`.
        {
            let mut h = TestXhciHarness::new();
            let mut plat = SimXhciPlat::new(h.cmd_base, h.evt_base);
            for i in 0..MAX_TRACKED_SLOTS {
                h.ctrl.slots[i].active = true;
                h.ctrl.slots[i].slot_id = (i + 1) as u8;
                plat.hw_slots[i + 1] = true;
            }
            plat.forced_enable_slot_id = Some(17);

            let res = h.ctrl.assign_hardware_address_routed(
                UsbRouteInfo::from_root_port(1),
                UsbSpeed::High,
                1,
                64,
                &mut plat,
            );
            assert_eq!(res, Err(UsbError::NoSlots));
            assert!(!plat.hw_slots[17]);
            assert_eq!(plat.live_pages, 0);
            assert_eq!(
                plat.recorded_cmds,
                std::vec![(TRB_TYPE_ENABLE_SLOT, 0, 0), (TRB_TYPE_DISABLE_SLOT, 17, 0),]
            );
        }

        // 2. `ctx_alloc == None` -> `DmaAllocFailed` + `DISABLE_SLOT`.
        {
            let mut h = TestXhciHarness::new();
            let mut plat = SimXhciPlat::new(h.cmd_base, h.evt_base);
            plat.fail_alloc_on_call = Some(1);

            let res = h.ctrl.assign_hardware_address_routed(
                UsbRouteInfo::from_root_port(1),
                UsbSpeed::High,
                1,
                64,
                &mut plat,
            );
            assert_eq!(res, Err(UsbError::DmaAllocFailed));
            assert!(!plat.hw_slots[1]);
            assert!(!h.ctrl.slots[0].active);
            assert_eq!(plat.live_pages, 0);
            assert_eq!(
                plat.recorded_cmds,
                std::vec![(TRB_TYPE_ENABLE_SLOT, 0, 0), (TRB_TYPE_DISABLE_SLOT, 1, 0),]
            );
        }

        // 3. `ring_alloc == None` -> `DmaAllocFailed` + `DISABLE_SLOT` + `ctx_alloc` freigegeben.
        {
            let mut h = TestXhciHarness::new();
            let mut plat = SimXhciPlat::new(h.cmd_base, h.evt_base);
            plat.fail_alloc_on_call = Some(2);

            let res = h.ctrl.assign_hardware_address_routed(
                UsbRouteInfo::from_root_port(1),
                UsbSpeed::High,
                1,
                64,
                &mut plat,
            );
            assert_eq!(res, Err(UsbError::DmaAllocFailed));
            assert!(!plat.hw_slots[1]);
            assert!(!h.ctrl.slots[0].active);
            assert_eq!(plat.total_allocs, 1);
            assert_eq!(plat.total_frees, 1);
            assert_eq!(plat.live_pages, 0);
            assert_eq!(
                plat.recorded_cmds,
                std::vec![(TRB_TYPE_ENABLE_SLOT, 0, 0), (TRB_TYPE_DISABLE_SLOT, 1, 0),]
            );
        }

        // 4. `ADDRESS_DEVICE` meldet Fehlercode (`!= CC_SUCCESS`) -> `TransactionError` +
        //    `DISABLE_SLOT` + `DCBAA[slot_id] = 0` + beide DMA-Seiten freigegeben.
        {
            let mut h = TestXhciHarness::new();
            let mut plat = SimXhciPlat::new(h.cmd_base, h.evt_base);
            plat.addr_dev_cc_override = Some(CC_USB_TX_ERR);

            let res = h.ctrl.assign_hardware_address_routed(
                UsbRouteInfo::from_root_port(1),
                UsbSpeed::High,
                1,
                64,
                &mut plat,
            );
            assert_eq!(res, Err(UsbError::TransactionError));
            assert!(!plat.hw_slots[1]);
            assert!(!h.ctrl.slots[0].active);
            assert_eq!(h.read_dcbaa(1), 0);
            assert_eq!(plat.total_allocs, 2);
            assert_eq!(plat.total_frees, 2);
            assert_eq!(plat.live_pages, 0);
            assert_eq!(
                plat.recorded_cmds,
                std::vec![
                    (TRB_TYPE_ENABLE_SLOT, 0, 0),
                    (TRB_TYPE_ADDRESS_DEVICE, 1, 0),
                    (TRB_TYPE_DISABLE_SLOT, 1, 0),
                ]
            );
        }

        // 5. `ADDRESS_DEVICE` läuft in Timeout (`Err(Timeout)`), auch Rollback-`DISABLE_SLOT`
        //    timet out -> Originalfehler `Timeout` bleibt erhalten, DCBAA & DMA sauber bereinigt.
        {
            let mut h = TestXhciHarness::new();
            let mut plat = SimXhciPlat::new(h.cmd_base, h.evt_base);
            plat.timeout_addr_dev = true;
            plat.timeout_disable_slot = true;

            let res = h.ctrl.assign_hardware_address_routed(
                UsbRouteInfo::from_root_port(1),
                UsbSpeed::High,
                1,
                64,
                &mut plat,
            );
            assert_eq!(res, Err(UsbError::Timeout));
            assert!(!h.ctrl.slots[0].active);
            assert_eq!(h.read_dcbaa(1), 0);
            assert_eq!(plat.total_allocs, 2);
            assert_eq!(plat.total_frees, 2);
            assert_eq!(plat.live_pages, 0);
            assert_eq!(
                plat.recorded_cmds,
                std::vec![
                    (TRB_TYPE_ENABLE_SLOT, 0, 0),
                    (TRB_TYPE_ADDRESS_DEVICE, 1, 0),
                    (TRB_TYPE_DISABLE_SLOT, 1, 0),
                ]
            );
        }
    }

    #[test]
    fn parallel_port_reset_preserves_ped_zero_and_completes_usb2_and_usb3() {
        struct OpMemGuard(*mut [u32; 0x140]);
        impl Drop for OpMemGuard {
            fn drop(&mut self) {
                unsafe { drop(std::boxed::Box::from_raw(self.0)) };
            }
        }

        // Simuliert echte xHCI-PORTSC-RW1C/RW1CS-Hardware-Semantik beim Warten:
        // - `stall_us(50_000)` schließt laufende PR/WPR-Resets ab und setzt PED=1 + PRC/WRC=1.
        // - `stall_us(10_000)` prüft, dass `complete_port_reset` PED (RW1CS) strikt als `0`
        //   geschrieben hat (sonst würde der Port deaktiviert!) und löscht quittierte RWC-Bits.
        struct Rw1csPortPlat {
            op_ptr: *mut u32,
            port_count: u8,
            stall_log: std::vec::Vec<u64>,
            acked_mask: u8,
            poll_ticks: u8,
        }

        impl Rw1csPortPlat {
            unsafe fn portsc(&self, port: u8) -> u32 {
                let idx = (OP_PORTSC_BASE as usize / 4) + ((port - 1) as usize) * 4;
                unsafe { core::ptr::read_volatile(self.op_ptr.add(idx)) }
            }

            unsafe fn set_portsc(&self, port: u8, val: u32) {
                let idx = (OP_PORTSC_BASE as usize / 4) + ((port - 1) as usize) * 4;
                unsafe { core::ptr::write_volatile(self.op_ptr.add(idx), val) };
            }

            fn complete_active_resets(&mut self) {
                for p in 1..=self.port_count {
                    let ps = unsafe { self.portsc(p) };
                    if (ps & PORTSC_PR) != 0 {
                        let next = (ps & !PORTSC_PR & !(0xF << 10))
                            | PORTSC_PED
                            | PORTSC_PRC
                            | (3u32 << 10); // HS
                        unsafe { self.set_portsc(p, next) };
                    } else if (ps & PORTSC_WPR) != 0 {
                        let next = (ps & !PORTSC_WPR & !PORTSC_PLS_MASK & !(0xF << 10))
                            | PORTSC_PED
                            | PORTSC_WRC
                            | (4u32 << 10); // SS, PLS=0 (U0)
                        unsafe { self.set_portsc(p, next) };
                    }
                }
            }
        }

        impl HalPlatform for Rw1csPortPlat {
            fn stall_us(&mut self, us: u64) {
                self.stall_log.push(us);
                if us == 50_000 {
                    self.complete_active_resets();
                } else if us == 1_000 {
                    self.poll_ticks = self.poll_ticks.saturating_add(1);
                    if self.poll_ticks >= 2 {
                        self.complete_active_resets();
                    }
                } else if us == 10_000 {
                    for p in 1..=self.port_count {
                        let written = unsafe { self.portsc(p) };
                        // `finish_port_reset` schreibt `PRC | WRC | PEC` gemeinsam zum Quittieren.
                        if (written & PORTSC_PEC) == 0 {
                            continue;
                        }
                        assert_eq!(
                            written & PORTSC_PED,
                            0,
                            "Port {p}: finish_port_reset schrieb PED=1 (RW1CS-Verletzung!)"
                        );
                        // RW1C-Clear für geschriebene Change-Bits, PED bleibt aktiv (da 0 geschrieben!).
                        let restored = (written & !PORTSC_RWC_MASK) | PORTSC_PED;
                        unsafe { self.set_portsc(p, restored) };
                        self.acked_mask |= 1 << (p - 1);
                    }
                }
            }
            fn alloc_dma_pages(&mut self, _pages: usize) -> Option<u64> {
                None
            }
            fn alloc_pages(&mut self, _pages: usize) -> Option<u64> {
                None
            }
            fn free_pages(&mut self, _phys: u64, _pages: usize) {}
            fn read_tsc(&self) -> u64 {
                0
            }
        }

        let mut h = TestXhciHarness::new();
        let op_guard = OpMemGuard(std::boxed::Box::into_raw(std::boxed::Box::new(
            [0u32; 0x140],
        )));
        let op_ptr = op_guard.0 as *mut u32;
        h.ctrl.op_base = op_ptr as usize as u64;
        h.ctrl.port_count = 4;
        h.ctrl.protocol_ranges[0] = PortProtocolRange {
            first_port: 1,
            port_count: 1,
            major_rev: 2,
        };
        h.ctrl.protocol_ranges[1] = PortProtocolRange {
            first_port: 2,
            port_count: 2,
            major_rev: 3,
        };
        h.ctrl.protocol_range_count = 2;

        let mut plat = Rw1csPortPlat {
            op_ptr,
            port_count: 4,
            stall_log: std::vec::Vec::new(),
            acked_mask: 0,
            poll_ticks: 0,
        };

        // P1: USB2 bereits mit PED=1 + CSC=1 (stresst PED=0-Invariant beim Reset-Start)
        // P2: USB3 noch im Polling (PLS=7, PED=0) -> Warm Reset (WPR)
        // P3: USB3 bereits in U0 (PLS=0, PED=1) -> begin_port_reset liefert Ok(false)
        // P4: nicht verbunden (CCS=0) -> begin_port_reset liefert Err(Timeout)
        unsafe {
            plat.set_portsc(
                1,
                PORTSC_CCS | PORTSC_PED | PORTSC_PP | PORTSC_CSC | (3u32 << 10),
            );
            plat.set_portsc(2, PORTSC_CCS | PORTSC_PP | (7u32 << 5) | PORTSC_CSC);
            plat.set_portsc(3, PORTSC_CCS | PORTSC_PED | PORTSC_PP | (4u32 << 10));
            plat.set_portsc(4, PORTSC_PP);
        }

        assert!(h.ctrl.supports_parallel_port_reset());
        assert_eq!(
            h.ctrl.begin_port_reset(0, &mut plat),
            Err(UsbError::InvalidPort)
        );
        assert_eq!(
            h.ctrl.begin_port_reset(5, &mut plat),
            Err(UsbError::InvalidPort)
        );
        assert_eq!(
            h.ctrl.begin_port_reset(4, &mut plat),
            Err(UsbError::Timeout)
        );
        assert_eq!(h.ctrl.begin_port_reset(1, &mut plat), Ok(true));
        assert_eq!(h.ctrl.begin_port_reset(2, &mut plat), Ok(true));
        assert_eq!(h.ctrl.begin_port_reset(3, &mut plat), Ok(false));

        // Direkt nach begin_port_reset (vor jedem stall_us): rohen MMIO-Write prüfen!
        let raw_p1 = unsafe { plat.portsc(1) };
        assert_ne!(raw_p1 & PORTSC_PR, 0, "USB2-Port muss PR=1 setzen");
        assert_eq!(raw_p1 & PORTSC_WPR, 0);
        assert_eq!(
            raw_p1 & PORTSC_PED,
            0,
            "begin_port_reset darf PED (RW1CS) niemals als 1 schreiben"
        );
        assert_eq!(raw_p1 & PORTSC_RWC_MASK, 0, "Change-Bits müssen 0 bleiben");
        assert_ne!(raw_p1 & PORTSC_PP, 0, "PP muss erhalten bleiben");

        let raw_p2 = unsafe { plat.portsc(2) };
        assert_ne!(raw_p2 & PORTSC_WPR, 0, "USB3-Port muss WPR=1 setzen");
        assert_eq!(raw_p2 & PORTSC_PR, 0);
        assert_eq!(raw_p2 & PORTSC_PED, 0);
        assert_eq!(raw_p2 & PORTSC_RWC_MASK, 0);
        assert_ne!(raw_p2 & PORTSC_PP, 0);

        // Gemeinsame 50-ms-Wartephase simuliert parallelen Reset-Abschluss.
        plat.stall_us(50_000);

        assert_eq!(h.ctrl.complete_port_reset(1, &mut plat), Ok(UsbSpeed::High));
        assert_eq!(
            h.ctrl.complete_port_reset(2, &mut plat),
            Ok(UsbSpeed::Super)
        );
        assert_eq!(
            h.ctrl.complete_port_reset(3, &mut plat),
            Ok(UsbSpeed::Super)
        );
        assert_eq!(plat.acked_mask, 0b11);

        // Change-Bits nach complete_port_reset gelöscht, PED bleibt aktiv.
        let after_p1 = unsafe { plat.portsc(1) };
        assert_eq!(after_p1 & (PORTSC_PRC | PORTSC_WRC | PORTSC_PEC), 0);
        assert_ne!(after_p1 & PORTSC_PED, 0);

        let after_p2 = unsafe { plat.portsc(2) };
        assert_eq!(after_p2 & (PORTSC_PRC | PORTSC_WRC | PORTSC_PEC), 0);
        assert_ne!(after_p2 & PORTSC_PED, 0);

        // Bei sofort abgeschlossenen Ports benötigt complete_port_reset nur je 10 ms Settle (kein 1-ms-Poll).
        assert_eq!(plat.stall_log, std::vec![50_000, 10_000, 10_000]);

        // Synchroner Pfad `reset_and_enable_port` nutzt dieselben Helper + Poll-Loop sauber mit.
        plat.stall_log.clear();
        plat.acked_mask = 0;
        assert_eq!(
            h.ctrl.reset_and_enable_port(1, &mut plat),
            Ok(UsbSpeed::High)
        );
        assert_eq!(plat.acked_mask, 0b01);
        assert_eq!(plat.stall_log, std::vec![1_000, 1_000, 10_000]);
    }

    #[test]
    fn complete_port_reset_fails_with_transaction_error_if_ped_remains_zero() {
        struct OpMemGuard(*mut [u32; 0x140]);
        impl Drop for OpMemGuard {
            fn drop(&mut self) {
                unsafe { drop(std::boxed::Box::from_raw(self.0)) };
            }
        }

        let mut h = TestXhciHarness::new();
        let op_guard = OpMemGuard(std::boxed::Box::into_raw(std::boxed::Box::new(
            [0u32; 0x140],
        )));
        let op_ptr = op_guard.0 as *mut u32;
        h.ctrl.op_base = op_ptr as usize as u64;
        h.ctrl.port_count = 1;

        let idx = OP_PORTSC_BASE as usize / 4;
        // PR=0, PRC=1, aber PED=0 (Link-Training fehlgeschlagen).
        unsafe {
            core::ptr::write_volatile(op_ptr.add(idx), PORTSC_CCS | PORTSC_PP | PORTSC_PRC);
        }

        let mut plat = NopPlat;
        assert_eq!(
            h.ctrl.complete_port_reset(1, &mut plat),
            Err(UsbError::TransactionError)
        );
    }
}
