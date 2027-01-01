//! EHCI-Host-Controller-Treiber (USB 2.0, `ProgIF 0x20`).
//!
//! Unterstützt `A1181` (Nvidia MCP79 + Companion-Handoff an OHCI), `A1278` und `A1425`.
//! Alle DMA-Deskriptoren (`Reclaim-Head-QH`, `Transfer-QH`, `8 × qTD`) sowie der
//! Setup- und 1-KiB-Daten-Bounce-Buffer liegen in **einer** 4-KiB-`ZoneDma32`-Seite.

use crate::ch9::SetupPacket;
use crate::{
    cache_flush_range, memory_barrier, mmio_read32, mmio_read8, mmio_write32, UsbControllerKind,
    UsbError, UsbHostController, UsbInterruptPipeConfig, UsbPipeHandle, UsbPortStatus,
    UsbRouteInfo, UsbSpeed, MAX_INTERRUPT_PIPES_PER_HC,
};
use ferrum_common::{HalPlatform, PciConfigBus};

// Capability-Register (Offsets ab BAR0)
const CAP_CAPLENGTH: u64 = 0x00;
const CAP_HCSPARAMS: u64 = 0x04;
const CAP_HCCPARAMS: u64 = 0x08;

// Operational-Register (Offsets ab op_base = BAR0 + CAPLENGTH)
const OP_USBCMD: u64 = 0x00;
const OP_USBSTS: u64 = 0x04;
const OP_USBINTR: u64 = 0x08;
const OP_FRINDEX: u64 = 0x0C;
const OP_CTRLDSSEGMENT: u64 = 0x10;
const OP_PERIODICLISTBASE: u64 = 0x14;
const OP_ASYNCLISTADDR: u64 = 0x18;
const OP_CONFIGFLAG: u64 = 0x40;
const OP_PORTSC_BASE: u64 = 0x44;

// USBCMD-Bits
const CMD_RS: u32 = 1 << 0;
const CMD_HCRESET: u32 = 1 << 1;
const CMD_PSE: u32 = 1 << 4;
const CMD_ASE: u32 = 1 << 5;
#[cfg(feature = "storage")]
const CMD_IAAD: u32 = 1 << 6;
const CMD_INT_THRESHOLD_8MF: u32 = 0x08 << 16;

// USBSTS-Bits
const STS_USBINT: u32 = 1 << 0;
const STS_USBERRINT: u32 = 1 << 1;
const STS_PCD: u32 = 1 << 2;
const STS_HSE: u32 = 1 << 4;
#[cfg(feature = "storage")]
const STS_IAA: u32 = 1 << 5;
const STS_HCHALTED: u32 = 1 << 12;
const STS_ASS: u32 = 1 << 15;
const STS_ACK_MASK: u32 = 0x3F;

// PORTSC-Bits
const PORTSC_CCS: u32 = 1 << 0;
const PORTSC_CSC: u32 = 1 << 1;
const PORTSC_PED: u32 = 1 << 2;
const PORTSC_PEC: u32 = 1 << 3;
const PORTSC_OCC: u32 = 1 << 5;
const PORTSC_SUSP: u32 = 1 << 7;
const PORTSC_PR: u32 = 1 << 8;
const PORTSC_LS_MASK: u32 = 0x3 << 10;
const PORTSC_LS_K_STATE: u32 = 0x1 << 10;
const PORTSC_PP: u32 = 1 << 12;
const PORTSC_PORT_OWNER: u32 = 1 << 13;
const PORTSC_RWC_MASK: u32 = PORTSC_CSC | PORTSC_PEC | PORTSC_OCC;

// QH / qTD Konstanten
const LINK_TERMINATE: u32 = 1 << 0;
const LINK_TYPE_QH: u32 = 1 << 1;
const QH_EPS_FULL: u32 = 0b00 << 12;
const QH_EPS_LOW: u32 = 0b01 << 12;
const QH_EPS_HIGH: u32 = 0b10 << 12;
const QH_DTC: u32 = 1 << 14;
const QH_H_RECLAIM: u32 = 1 << 15;
const QH_CONTROL_EP: u32 = 1 << 27;
const QH_INTR_SMASK_0: u32 = 0x01;
const QH_INTR_CMASK_234: u32 = 0x1C << 8;

const QTD_STATUS_ACTIVE: u32 = 1 << 7;
const QTD_STATUS_HALTED: u32 = 1 << 6;
const QTD_STATUS_DATA_BUF_ERR: u32 = 1 << 5;
const QTD_STATUS_BABBLE: u32 = 1 << 4;
const QTD_STATUS_XACT_ERR: u32 = 1 << 3;
const QTD_PID_OUT: u32 = 0b00 << 8;
const QTD_PID_IN: u32 = 0b01 << 8;
const QTD_PID_SETUP: u32 = 0b10 << 8;
const QTD_CERR_3: u32 = 3 << 10;
const QTD_IOC: u32 = 1 << 15;
const QTD_TOGGLE: u32 = 1 << 31;

// EECP / USBLEGSUP (EHCI-Spec §5.1)
const USBLEGSUP_CAP_ID: u8 = 0x01;
const USBLEGSUP_BIOS_OWNED: u32 = 1 << 16;
const USBLEGSUP_OS_OWNED: u32 = 1 << 24;

// Offsets innerhalb der 4-KiB-ZoneDma32-Seite (strikt 64-B-cacheline-isoliert + EHCI Appendix B 64-Bit):
//   0x000..0x080: Reclaim-Head-QH (128 B, inkl. 20 B Extended Buffer Pointers)
//   0x080..0x100: Transfer-QH     (128 B, inkl. 20 B Extended Buffer Pointers)
//   0x100..0x300: 8 × Control-qTD (je 64 B, inkl. 20 B Extended Buffer Pointers)
//   0x300..0x340: 8-B-Setup-Puffer (eigene 64-B-Cacheline)
//   0x400..0x800: 1-KiB-Control-Datenpuffer
//   0x800..0xC00: 4 × IntrPipeSlot à 0x100 B (256 B):
//                   +0x00: EhciQh (128 B), +0x80: EhciQtd (64 B), +0xC0: Datenpuffer (64 B)
const OFF_RECLAIM_QH: usize = 0x000;
const OFF_TRANSFER_QH: usize = 0x080;
const OFF_QTDS: usize = 0x100;
const MAX_QTDS: usize = 8;
const OFF_SETUP_BUF: usize = 0x300;
const OFF_DATA_BUF: usize = 0x400;
const MAX_DATA_BUF: usize = 1024;
const OFF_INTR_BASE: usize = 0x800;
const INTR_SLOT_STRIDE: usize = 0x100;
const INTR_QTD_OFFSET: usize = 0x080;
const INTR_BUF_OFFSET: usize = 0x0C0;
const MAX_INTR_PACKET_SIZE: u16 = 64;
const PERIODIC_FRAME_COUNT: usize = 1024;

/// EHCI Queue Head (`64-Byte`-ausgerichtet, `128 B` = 2 Cachelines).
///
/// Enthält zwingend die `5 × u32` `buffer_hi`-Felder aus **EHCI 1.0 Appendix B** (`+0x30..+0x44`),
/// da 64-Bit-fähige Intel-EHCI-Controller (`HCCPARAMS.AC64 == 1`, z. B. Panther Point `8086:1E26`/`1E2D`
/// auf `A1278` und `A1425`) immer die 68-Byte-64-Bit-QH-Struktur per DMA lesen und zurückschreiben.
#[repr(C, align(64))]
#[derive(Debug, Clone, Copy, Default)]
pub struct EhciQh {
    /// Horizontaler Link-Zeiger (`QH` / `iTD` / `Terminate`).
    pub horizontal_link: u32,
    /// Endpoint-Eigenschaften (Adresse, Speed, `MaxPacket`, `H`, `DTC`, `C`).
    pub ep_chars: u32,
    /// Endpoint-Fähigkeiten (`RL`, `Mult`, TT-Hub-Adresse/Port).
    pub ep_caps: u32,
    /// Aktueller `qTD`-Zeiger (von Hardware verwaltet).
    pub current_qtd: u32,
    /// Overlay: Nächster `qTD`-Zeiger.
    pub next_qtd: u32,
    /// Overlay: Alternativer nächster `qTD`-Zeiger.
    pub alt_next_qtd: u32,
    /// Overlay: Token (Status, PID, Toggle, Länge).
    pub token: u32,
    /// Overlay: 5 Seitenzeiger (`buffer[0..5]`, untere 32 Bit).
    pub buffer: [u32; 5],
    /// Overlay Appendix B (`AC64 == 1`): obere 32 Bit der 5 Seitenzeiger (`[63:32]`, immer `0` in `ZoneDma32`).
    pub buffer_hi: [u32; 5],
    /// Padding auf exakt `128` Bytes (2 Cachelines, verhindert jegliches Cacheline-Sharing).
    pub _pad: [u32; 15],
}

/// EHCI Queue Element Transfer Descriptor (`64-Byte`-ausgerichtet, `64 B` = 1 Cacheline).
///
/// Enthält zwingend die `5 × u32` `buffer_hi`-Felder aus **EHCI 1.0 Appendix B** (`+0x20..+0x34`).
/// Ohne `buffer_hi` liest ein `AC64 == 1`-Controller (Intel Panther Point) die Folgedaten an `+0x20`
/// als obere 32 Adressbits `[63:32]` und bricht sofort mit `STS_HSE` (PCI Master Abort) + `HCHalted` ab!
#[repr(C, align(64))]
#[derive(Debug, Clone, Copy, Default)]
pub struct EhciQtd {
    /// Nächster `qTD`-Zeiger (oder `LINK_TERMINATE`).
    pub next_qtd: u32,
    /// Alternativer nächster `qTD`-Zeiger.
    pub alt_next_qtd: u32,
    /// Status, PID, Fehlerzähler, Toggle und `Total Bytes to Transfer`.
    pub token: u32,
    /// 5 DMA-Seitenzeiger (`buffer[0]` enthält das Start-Offset in Bits `11:0`).
    pub buffer: [u32; 5],
    /// Appendix B (`AC64 == 1`): obere 32 Bit der 5 Seitenzeiger (`[63:32]`, immer `0` in `ZoneDma32`).
    pub buffer_hi: [u32; 5],
    /// Padding auf exakt `64` Bytes (1 Cacheline).
    pub _pad: [u32; 3],
}

const _: () = {
    assert!(core::mem::size_of::<EhciQh>() == 128);
    assert!(core::mem::align_of::<EhciQh>() == 64);
    assert!(core::mem::offset_of!(EhciQh, buffer_hi) == 0x30);
    assert!(core::mem::size_of::<EhciQtd>() == 64);
    assert!(core::mem::align_of::<EhciQtd>() == 64);
    assert!(core::mem::offset_of!(EhciQtd, buffer_hi) == 0x20);
    assert!(OFF_INTR_BASE + MAX_INTERRUPT_PIPES_PER_HC * INTR_SLOT_STRIDE <= 4096);
};

/// Entscheidet, ob ein Root-Port an einen Companion-Controller (`OHCI`/`UHCI`)
/// übergeben werden muss (`PORTSC.PortOwner = 1`).
///
/// - Vor dem Reset (`after_reset == false`): Low-Speed (`LineStatus == 0b01`, K-State).
/// - Nach dem Reset (`after_reset == true`): kein High-Speed-Chirp (`PortEnable == 0`
///   → Full-Speed-Gerät wie `Apple Internal Keyboard / Trackpad` auf `MacBook5,2` `A1181`).
pub const fn should_handoff_to_companion(portsc: u32, n_cc: u8, after_reset: bool) -> bool {
    if n_cc == 0 {
        return false;
    }
    if after_reset {
        (portsc & PORTSC_PED) == 0
    } else {
        (portsc & PORTSC_LS_MASK) == PORTSC_LS_K_STATE
    }
}

/// Baut das `token`-Wort eines `EhciQtd`.
pub const fn build_qtd_token(pid_bits: u32, data_toggle: bool, total_bytes: u16, ioc: bool) -> u32 {
    let mut tok = QTD_STATUS_ACTIVE | pid_bits | QTD_CERR_3 | ((total_bytes as u32) << 16);
    if data_toggle {
        tok |= QTD_TOGGLE;
    }
    if ioc {
        tok |= QTD_IOC;
    }
    tok
}

/// Baut `(ep_chars, ep_caps)` für einen EHCI-Control-QH inkl. Split-Transaction-TT-Routing.
pub const fn build_qh_ep_words(
    route: UsbRouteInfo,
    dev_addr: u8,
    speed: UsbSpeed,
    max_packet0: u16,
) -> (u32, u32) {
    let eps_bits = match speed {
        UsbSpeed::Low => QH_EPS_LOW,
        UsbSpeed::Full => QH_EPS_FULL,
        UsbSpeed::High | UsbSpeed::Super => QH_EPS_HIGH,
    };
    let mut ep_chars =
        (dev_addr as u32 & 0x7F) | eps_bits | QH_DTC | ((max_packet0 as u32 & 0x7FF) << 16);
    let mut ep_caps = 1u32 << 30; // Mult = 1
    if !matches!(speed, UsbSpeed::High | UsbSpeed::Super) {
        // EHCI-Spec §3.6.1: RL (Nak Count Reload) MUSS für FS/LS-Endpoints 0 sein!
        ep_chars |= QH_CONTROL_EP;
        ep_caps |=
            ((route.tt_hub_addr as u32 & 0x7F) << 16) | ((route.tt_port as u32 & 0x7F) << 23);
    } else {
        ep_chars |= 4 << 28; // RL = 4 nur für native High-Speed-Control-Endpoints
    }
    (ep_chars, ep_caps)
}

/// Führt den `EECP`/`USBLEGSUP`-BIOS-to-OS-Handoff über den PCI-Konfigurationsraum aus
/// und liefert das zuletzt gelesene `USBLEGSUP`-Register zurück (`0`, falls nicht vorhanden).
pub fn handoff_bios_legacy(
    pci: &mut dyn PciConfigBus,
    bus: u8,
    dev: u8,
    func: u8,
    eecp_offset: u8,
    plat: &mut dyn HalPlatform,
) -> u32 {
    let mut offset = eecp_offset;
    let mut guard = 0usize;
    while (0x40..=0xFC).contains(&offset) && guard < 16 {
        guard += 1;
        let reg = pci.read_u32(bus, dev, func, offset & 0xFC);
        let cap_id = (reg & 0xFF) as u8;
        if cap_id == USBLEGSUP_CAP_ID {
            // Immer explizit OS_OWNED (Bit 24) setzen, auch wenn BIOS_OWNED bereits 0 war (Linux pci-quirks.c).
            pci.write_u32(bus, dev, func, offset & 0xFC, reg | USBLEGSUP_OS_OWNED);
            let mut cur = pci.read_u32(bus, dev, func, offset & 0xFC);
            if (cur & USBLEGSUP_BIOS_OWNED) != 0 {
                for _ in 0..500 {
                    cur = pci.read_u32(bus, dev, func, offset & 0xFC);
                    if (cur & USBLEGSUP_BIOS_OWNED) == 0 {
                        break;
                    }
                    plat.stall_us(1_000);
                }
                if (cur & USBLEGSUP_BIOS_OWNED) != 0 {
                    pci.write_u32(
                        bus,
                        dev,
                        func,
                        offset & 0xFC,
                        (cur & !USBLEGSUP_BIOS_OWNED) | USBLEGSUP_OS_OWNED,
                    );
                    cur = pci.read_u32(bus, dev, func, offset & 0xFC);
                }
            }
            // USBLEGCTLSTS (offset + 4): Alle SMI-Enables (Bits 15:0) auf 0 setzen und gelatchte
            // R/WC-Statusbits (Bits 31:29: BAR/PCI-Cmd/OS-Ownership-Change) per 1-Write löschen.
            let ctl_off = (offset & 0xFC).saturating_add(4);
            if ctl_off <= 0xFC {
                pci.write_u32(bus, dev, func, ctl_off, 0xE000_0000);
            }
            return cur;
        }
        offset = ((reg >> 8) & 0xFF) as u8;
    }
    0
}

/// Baut `(ep_chars, ep_caps)` für einen periodischen EHCI-Interrupt-QH.
///
/// Wichtig: `QH_DTC` bleibt **`0`**, damit der EHCI-Controller das `DATA0`/`DATA1`-
/// Toggle-Bit selbst im QH-Overlay (`qh.token & QTD_TOGGLE`) fortschreibt.
pub const fn build_interrupt_qh_ep_words(
    route: UsbRouteInfo,
    dev_addr: u8,
    ep_num: u8,
    speed: UsbSpeed,
    max_packet: u16,
) -> (u32, u32) {
    let eps_bits = match speed {
        UsbSpeed::Low => QH_EPS_LOW,
        UsbSpeed::Full => QH_EPS_FULL,
        UsbSpeed::High | UsbSpeed::Super => QH_EPS_HIGH,
    };
    let ep_chars = (dev_addr as u32 & 0x7F)
        | ((ep_num as u32 & 0x0F) << 8)
        | eps_bits
        | ((max_packet as u32 & 0x7FF) << 16);
    let mut ep_caps = (1u32 << 30) | QH_INTR_SMASK_0; // Mult = 1, S-mask = uFrame 0
    if !matches!(speed, UsbSpeed::High | UsbSpeed::Super) && route.tt_hub_addr != 0 {
        ep_caps |= QH_INTR_CMASK_234
            | ((route.tt_hub_addr as u32 & 0x7F) << 16)
            | ((route.tt_port as u32 & 0x7F) << 23);
    }
    (ep_chars, ep_caps)
}

/// Schaltet einen `Interrupt-IN`-`qTD` wieder scharf, **ohne `qh.token` (Data-Toggle) zu löschen**.
pub fn rearm_interrupt_qtd(
    qh: &mut EhciQh,
    qtd: &mut EhciQtd,
    qtd_phys: u32,
    buf_phys: u32,
    max_packet: u16,
) {
    qtd.next_qtd = LINK_TERMINATE;
    qtd.alt_next_qtd = LINK_TERMINATE;
    qtd.token = QTD_STATUS_ACTIVE | QTD_PID_IN | QTD_CERR_3 | ((max_packet as u32) << 16);
    qtd.buffer = [buf_phys, 0, 0, 0, 0];
    qtd.buffer_hi = [0; 5];

    qh.current_qtd = 0;
    qh.alt_next_qtd = LINK_TERMINATE;
    qh.buffer_hi = [0; 5];
    qh.next_qtd = qtd_phys;
}

/// Zustand eines belegten EHCI-`Interrupt-IN`-Slots.
#[derive(Clone, Copy)]
struct IntrPipeSlot {
    active: bool,
    max_packet: u16,
}

impl IntrPipeSlot {
    const fn empty() -> Self {
        Self {
            active: false,
            max_packet: 0,
        }
    }
}

/// Kompakte EHCI-Hardware-Diagnose inkl. First-Error-Freeze für echte MacBook-Bring-ups.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EhciDiag {
    pub hccparams: u32,
    pub portsc: u32,
    pub frindex: u32,
    pub usbsts: u32,
    pub usbcmd: u32,
    pub sts_after_rs: u32,
    pub sts_after_rst: u32,
    pub first_err_sts: u32,
    pub first_err_tok: u32,
    pub first_err_step: &'static str,
    pub legsup_after: u32,
    pub pci_cmd: u16,
    pub dma_phys: u32,
    pub async_list_addr: u32,
    pub ep0_ok_count: u32,
    pub first_err_req: u32,
    pub first_err_cur_qtd: u32,
}

#[cfg(feature = "storage")]
#[derive(Debug, Clone, Copy)]
struct EhciBulkPairSlot {
    active: bool,
    dev_addr: u8,
    route: UsbRouteInfo,
    speed: UsbSpeed,
    dma_cpu: u64,
    dma_phys: u32,
    in_ep_num: u8,
    in_max_packet: u16,
    in_toggle: bool,
    out_ep_num: u8,
    out_max_packet: u16,
    out_toggle: bool,
}

#[cfg(feature = "storage")]
impl EhciBulkPairSlot {
    const fn empty() -> Self {
        Self {
            active: false,
            dev_addr: 0,
            route: UsbRouteInfo::from_root_port(0),
            speed: UsbSpeed::High,
            dma_cpu: 0,
            dma_phys: 0,
            in_ep_num: 0,
            in_max_packet: 0,
            in_toggle: false,
            out_ep_num: 0,
            out_max_packet: 0,
            out_toggle: false,
        }
    }
}

/// Berechnet den neuen `DATA0`/`DATA1`-Toggle-Zustand nach einem Bulk-Transfer.
#[cfg(feature = "storage")]
pub const fn advance_bulk_toggle(cur_toggle: bool, transferred_bytes: usize, max_pkt: u16) -> bool {
    if transferred_bytes == 0 || max_pkt == 0 {
        return cur_toggle;
    }
    let packets = transferred_bytes.div_ceil(max_pkt as usize);
    if packets & 1 == 1 {
        !cur_toggle
    } else {
        cur_toggle
    }
}

/// Aktiver EHCI-Host-Controller mit voralloziertem 4-KiB-DMA-Pool
/// sowie einer zweiten 4-KiB-Seite für die `1024`-Einträge-Periodic-Frame-List.
pub struct EhciController {
    op_base: u64,
    hccparams: u32,
    port_count: u8,
    companion_count: u8,
    eecp_offset: u8,
    dma_cpu: u64,
    dma_phys: u32,
    periodic_cpu: u64,
    intr_pipes: [IntrPipeSlot; MAX_INTERRUPT_PIPES_PER_HC],
    #[cfg(feature = "storage")]
    bulk_pairs: [EhciBulkPairSlot; crate::MAX_BULK_PAIRS_PER_HC],
    sts_after_rs: u32,
    sts_after_rst: u32,
    first_err_sts: u32,
    first_err_tok: u32,
    first_err_step: &'static str,
    legsup_after: u32,
    pci_cmd: u16,
    ep0_ok_count: u32,
    first_err_req: u32,
    first_err_cur_qtd: u32,
}

impl EhciController {
    /// Initialisiert den EHCI-Controller an `mmio_base`, führt einen Reset durch,
    /// legt den 2-QH-Async-Ring in einer 4-KiB-`ZoneDma32`-Seite an und setzt `CONFIGFLAG = 1`.
    ///
    /// # Safety
    /// `mmio_base` muss die uncached gemappte `BAR0`-Adresse eines echten EHCI-Controllers sein.
    pub unsafe fn init(mmio_base: u64, plat: &mut dyn HalPlatform) -> Result<Self, UsbError> {
        let cap_len = unsafe { mmio_read8(mmio_base + CAP_CAPLENGTH) } as u64;
        if cap_len < 0x10 {
            return Err(UsbError::ProtocolError);
        }
        let op_base = mmio_base + cap_len;
        let hcsparams = unsafe { mmio_read32(mmio_base + CAP_HCSPARAMS) };
        let hccparams = unsafe { mmio_read32(mmio_base + CAP_HCCPARAMS) };
        let port_count = (hcsparams & 0x0F) as u8;
        let companion_count = ((hcsparams >> 12) & 0x0F) as u8;
        let eecp_offset = ((hccparams >> 8) & 0xFF) as u8;

        // 1. Laufenden Controller anhalten (inkl. Periodic-Schedule).
        let mut cmd = unsafe { mmio_read32(op_base + OP_USBCMD) };
        cmd &= !(CMD_RS | CMD_ASE | CMD_PSE);
        unsafe { mmio_write32(op_base + OP_USBCMD, cmd) };
        let mut halted = false;
        for _ in 0..50 {
            if (unsafe { mmio_read32(op_base + OP_USBSTS) } & STS_HCHALTED) != 0 {
                halted = true;
                break;
            }
            plat.stall_us(1_000);
        }
        if !halted {
            return Err(UsbError::Timeout);
        }

        // 2. Host-Controller-Reset auslösen.
        unsafe { mmio_write32(op_base + OP_USBCMD, CMD_HCRESET) };
        let mut reset_done = false;
        for _ in 0..100 {
            if (unsafe { mmio_read32(op_base + OP_USBCMD) } & CMD_HCRESET) == 0 {
                reset_done = true;
                break;
            }
            plat.stall_us(1_000);
        }
        if !reset_done {
            return Err(UsbError::Timeout);
        }
        plat.stall_us(1_000);

        // 3. 1× 4-KiB-ZoneDma32-Seite allozieren und nullen (`cpu_virt` vs. `dma_phys` getrennt).
        let dma_alloc = plat.alloc_dma_region(1).ok_or(UsbError::DmaAllocFailed)?;
        if dma_alloc.dma_phys > u32::MAX as u64 {
            plat.free_dma_region(dma_alloc);
            return Err(UsbError::DmaAllocFailed);
        }
        let dma_cpu = dma_alloc.cpu_virt as u64;
        let dma_phys = dma_alloc.dma_phys as u32;
        unsafe { core::ptr::write_bytes(dma_alloc.cpu_virt as *mut u8, 0, 4096) };

        // 3b. 2× 4-KiB-ZoneDma32-Seite für 1024-Einträge-Periodic-Frame-List.
        let Some(periodic_alloc) = plat.alloc_dma_region(1) else {
            plat.free_dma_region(dma_alloc);
            return Err(UsbError::DmaAllocFailed);
        };
        if periodic_alloc.dma_phys > u32::MAX as u64 {
            plat.free_dma_region(periodic_alloc);
            plat.free_dma_region(dma_alloc);
            return Err(UsbError::DmaAllocFailed);
        }
        let periodic_cpu = periodic_alloc.cpu_virt as u64;
        let periodic_phys = periodic_alloc.dma_phys as u32;
        let frame_list = periodic_alloc.cpu_virt as *mut u32;
        unsafe {
            for i in 0..PERIODIC_FRAME_COUNT {
                core::ptr::write_volatile(frame_list.add(i), LINK_TERMINATE);
            }
            cache_flush_range(periodic_cpu, 4096);
        }

        // 4. 2-QH-Ringliste initialisieren (Reclaim-Head H=1 -> Transfer-QH -> Reclaim-Head).
        let reclaim_phys = dma_phys + OFF_RECLAIM_QH as u32;
        let transfer_phys = dma_phys + OFF_TRANSFER_QH as u32;
        let reclaim_qh = (dma_cpu + OFF_RECLAIM_QH as u64) as usize as *mut EhciQh;
        let transfer_qh = (dma_cpu + OFF_TRANSFER_QH as u64) as usize as *mut EhciQh;
        unsafe {
            (*reclaim_qh).horizontal_link = transfer_phys | LINK_TYPE_QH;
            (*reclaim_qh).ep_chars = QH_H_RECLAIM;
            (*reclaim_qh).ep_caps = 1u32 << 30;
            (*reclaim_qh).next_qtd = LINK_TERMINATE;
            (*reclaim_qh).alt_next_qtd = LINK_TERMINATE;
            (*reclaim_qh).token = QTD_STATUS_HALTED;

            (*transfer_qh).horizontal_link = reclaim_phys | LINK_TYPE_QH;
            (*transfer_qh).ep_chars = 0;
            (*transfer_qh).ep_caps = 1u32 << 30;
            (*transfer_qh).next_qtd = LINK_TERMINATE;
            (*transfer_qh).alt_next_qtd = LINK_TERMINATE;
            (*transfer_qh).token = QTD_STATUS_HALTED;
            cache_flush_range(dma_cpu, 4096);
        }

        // 5. Linux-ehci-hcd.c-Startsequenz (wichtig für Intel Panther Point 8086:1E26/1E2D!):
        //    Erst CTRLDSSEGMENT/FRINDEX/Listen setzen, dann CMD_RS ALLEIN starten und auf
        //    HCHalted == 0 warten, dann CONFIGFLAG = 1. CMD_ASE wird erst beim ersten
        //    Control-Transfer aktiviert (keine verfrühten Async-Schedule-Fetches beim Port-Reset).
        let ppc = (hcsparams & (1 << 4)) != 0;
        let mut powered_any = false;
        let mut sts_after_rs = 0u32;
        unsafe {
            mmio_write32(op_base + OP_USBINTR, 0);
            mmio_write32(op_base + OP_USBSTS, STS_ACK_MASK);
            mmio_write32(op_base + OP_CTRLDSSEGMENT, 0);
            mmio_write32(op_base + OP_FRINDEX, 0);
            mmio_write32(op_base + OP_PERIODICLISTBASE, periodic_phys);
            mmio_write32(op_base + OP_ASYNCLISTADDR, reclaim_phys);
            let _ = mmio_read32(op_base + OP_ASYNCLISTADDR); // Posted-Write-Flush

            mmio_write32(op_base + OP_USBCMD, CMD_INT_THRESHOLD_8MF | CMD_RS);
            let _ = mmio_read32(op_base + OP_USBCMD);
            for _ in 0..50 {
                sts_after_rs = mmio_read32(op_base + OP_USBSTS);
                if (sts_after_rs & STS_HCHALTED) == 0 {
                    break;
                }
                plat.stall_us(1_000);
            }

            mmio_write32(op_base + OP_CONFIGFLAG, 1);
            let _ = mmio_read32(op_base + OP_CONFIGFLAG);

            if ppc {
                for p in 1..=port_count {
                    let paddr = op_base + OP_PORTSC_BASE + ((p - 1) as u64) * 4;
                    let ps = mmio_read32(paddr);
                    if (ps & PORTSC_PP) == 0 {
                        mmio_write32(paddr, (ps & !PORTSC_RWC_MASK) | PORTSC_PP);
                        powered_any = true;
                    }
                }
            }
        }
        // Nur voll 100 ms warten, wenn Ports wirklich neu bestromt wurden; sonst kurzes Debounce.
        let wait_ms = if powered_any { 10 } else { 3 };
        for _ in 0..wait_ms {
            plat.stall_us(10_000);
            let mut any_ccs = false;
            for p in 1..=port_count {
                let paddr = op_base + OP_PORTSC_BASE + ((p - 1) as u64) * 4;
                if (unsafe { mmio_read32(paddr) } & PORTSC_CCS) != 0 {
                    any_ccs = true;
                    break;
                }
            }
            if !powered_any && any_ccs {
                break;
            }
        }

        Ok(Self {
            op_base,
            hccparams,
            port_count,
            companion_count,
            eecp_offset,
            dma_cpu,
            dma_phys,
            periodic_cpu,
            intr_pipes: [IntrPipeSlot::empty(); MAX_INTERRUPT_PIPES_PER_HC],
            #[cfg(feature = "storage")]
            bulk_pairs: [EhciBulkPairSlot::empty(); crate::MAX_BULK_PAIRS_PER_HC],
            sts_after_rs,
            sts_after_rst: 0,
            first_err_sts: 0,
            first_err_tok: 0,
            first_err_step: "",
            legsup_after: 0,
            pci_cmd: 0,
            ep0_ok_count: 0,
            first_err_req: 0,
            first_err_cur_qtd: 0,
        })
    }

    fn record_first_err(&mut self, step: &'static str, sts: u32, tok: u32) {
        if self.first_err_step.is_empty() {
            self.first_err_step = step;
            self.first_err_sts = sts;
            self.first_err_tok = tok;
        }
    }

    /// Speichert PCI-/BIOS-Handoff-Metadaten für die Read-Only-Diagnose.
    pub fn set_boot_diag(&mut self, legsup_after: u32, pci_cmd: u16) {
        self.legsup_after = legsup_after;
        self.pci_cmd = pci_cmd;
    }

    /// PCI-Extended-Capabilities-Offset (`EECP`) für den BIOS-Handoff.
    pub const fn eecp_offset(&self) -> u8 {
        self.eecp_offset
    }

    /// Anzahl der Companion-Controller (`HCSPARAMS.N_CC`).
    pub const fn companion_count(&self) -> u8 {
        self.companion_count
    }

    /// Liefert rohe Diagnoseregister `(PORTSC, FRINDEX, USBSTS)` für `port` (read-only).
    pub fn debug_regs(&self, port: u8) -> (u32, u32, u32) {
        let d = self.debug_diag(port);
        (d.portsc, d.frindex, d.usbsts)
    }

    /// Liefert erweiterte EHCI-Diagnoseregister inkl. First-Error-Freeze für `port` (read-only).
    pub fn debug_diag(&self, port: u8) -> EhciDiag {
        let portsc = self
            .portsc_addr(port)
            .map_or(0, |a| unsafe { mmio_read32(a) });
        let frindex = unsafe { mmio_read32(self.op_base + OP_FRINDEX) };
        let usbsts = unsafe { mmio_read32(self.op_base + OP_USBSTS) };
        let usbcmd = unsafe { mmio_read32(self.op_base + OP_USBCMD) };
        let async_list_addr = unsafe { mmio_read32(self.op_base + OP_ASYNCLISTADDR) };
        EhciDiag {
            hccparams: self.hccparams,
            portsc,
            frindex,
            usbsts,
            usbcmd,
            sts_after_rs: self.sts_after_rs,
            sts_after_rst: self.sts_after_rst,
            first_err_sts: self.first_err_sts,
            first_err_tok: self.first_err_tok,
            first_err_step: self.first_err_step,
            legsup_after: self.legsup_after,
            pci_cmd: self.pci_cmd,
            dma_phys: self.dma_phys,
            async_list_addr,
            ep0_ok_count: self.ep0_ok_count,
            first_err_req: self.first_err_req,
            first_err_cur_qtd: self.first_err_cur_qtd,
        }
    }

    fn portsc_addr(&self, port: u8) -> Result<u64, UsbError> {
        if port == 0 || port > self.port_count {
            return Err(UsbError::InvalidPort);
        }
        Ok(self.op_base + OP_PORTSC_BASE + ((port - 1) as u64) * 4)
    }

    fn handoff_port(&self, addr: u64, portsc: u32) {
        let val = (portsc & !PORTSC_RWC_MASK) | PORTSC_PORT_OWNER;
        unsafe { mmio_write32(addr, val) };
    }

    fn qtd_ptr(&self, idx: usize) -> *mut EhciQtd {
        (self.dma_cpu + OFF_QTDS as u64 + (idx * core::mem::size_of::<EhciQtd>()) as u64) as usize
            as *mut EhciQtd
    }

    fn qtd_phys(&self, idx: usize) -> u32 {
        self.dma_phys + OFF_QTDS as u32 + (idx * core::mem::size_of::<EhciQtd>()) as u32
    }

    const fn intr_slot_offset(slot: usize) -> usize {
        OFF_INTR_BASE + slot * INTR_SLOT_STRIDE
    }

    fn intr_qh_ptr(&self, slot: usize) -> *mut EhciQh {
        (self.dma_cpu + Self::intr_slot_offset(slot) as u64) as usize as *mut EhciQh
    }

    fn intr_qh_phys(&self, slot: usize) -> u32 {
        self.dma_phys + Self::intr_slot_offset(slot) as u32
    }

    fn intr_qtd_ptr(&self, slot: usize) -> *mut EhciQtd {
        (self.dma_cpu + (Self::intr_slot_offset(slot) + INTR_QTD_OFFSET) as u64) as usize
            as *mut EhciQtd
    }

    fn intr_qtd_phys(&self, slot: usize) -> u32 {
        self.dma_phys + (Self::intr_slot_offset(slot) + INTR_QTD_OFFSET) as u32
    }

    fn intr_buf_cpu(&self, slot: usize) -> u64 {
        self.dma_cpu + (Self::intr_slot_offset(slot) + INTR_BUF_OFFSET) as u64
    }

    fn intr_buf_phys(&self, slot: usize) -> u32 {
        self.dma_phys + (Self::intr_slot_offset(slot) + INTR_BUF_OFFSET) as u32
    }
}

impl UsbHostController for EhciController {
    fn kind(&self) -> UsbControllerKind {
        UsbControllerKind::Ehci
    }

    fn port_count(&self) -> u8 {
        self.port_count
    }

    fn port_status(&self, port: u8) -> UsbPortStatus {
        let Ok(addr) = self.portsc_addr(port) else {
            return UsbPortStatus::default();
        };
        let portsc = unsafe { mmio_read32(addr) };
        let owner_companion = (portsc & PORTSC_PORT_OWNER) != 0;
        let connected = (portsc & PORTSC_CCS) != 0;
        let speed_hint = if !connected || owner_companion {
            None
        } else if (portsc & PORTSC_LS_MASK) == PORTSC_LS_K_STATE {
            Some(UsbSpeed::Low)
        } else if (portsc & PORTSC_PED) != 0 {
            Some(UsbSpeed::High)
        } else {
            None
        };
        UsbPortStatus {
            connected,
            enabled: (portsc & PORTSC_PED) != 0,
            powered: (portsc & PORTSC_PP) != 0,
            reset: (portsc & PORTSC_PR) != 0,
            owner_companion,
            speed_hint,
        }
    }

    fn reset_and_enable_port(
        &mut self,
        port: u8,
        plat: &mut dyn HalPlatform,
    ) -> Result<UsbSpeed, UsbError> {
        let addr = self.portsc_addr(port)?;
        let portsc = unsafe { mmio_read32(addr) };
        if (portsc & PORTSC_PORT_OWNER) != 0 {
            return Err(UsbError::HandedOffToCompanion);
        }
        if (portsc & PORTSC_CCS) == 0 {
            return Err(UsbError::Timeout);
        }

        // Low-Speed-Gerät vor Reset direkt an Companion übergeben (z. B. OHCI auf A1181).
        if should_handoff_to_companion(portsc, self.companion_count, false) {
            self.handoff_port(addr, portsc);
            return Err(UsbError::HandedOffToCompanion);
        }

        // Sicherstellen, dass der Controller läuft (EHCI §2.3.9: PR-Ende benötigt RS=1).
        let cmd_cur = unsafe { mmio_read32(self.op_base + OP_USBCMD) };
        let sts_cur = unsafe { mmio_read32(self.op_base + OP_USBSTS) };
        if (sts_cur & STS_HSE) != 0 {
            self.record_first_err("rst-hse", sts_cur, 0);
            return Err(UsbError::ControllerHalted);
        }
        if (cmd_cur & CMD_RS) == 0 || (sts_cur & STS_HCHALTED) != 0 {
            unsafe { mmio_write32(self.op_base + OP_USBCMD, cmd_cur | CMD_RS) };
            for _ in 0..20 {
                if (unsafe { mmio_read32(self.op_base + OP_USBSTS) } & STS_HCHALTED) == 0 {
                    break;
                }
                plat.stall_us(1_000);
            }
            let sts_now = unsafe { mmio_read32(self.op_base + OP_USBSTS) };
            if (sts_now & STS_HCHALTED) != 0 {
                self.record_first_err("rst-hlt", sts_now, 0);
                return Err(UsbError::ControllerHalted);
            }
        }

        // 50-ms-Port-Reset (PortEnable & Suspend löschen, Change-Bits quittieren, PP erhalten).
        let reset_val = (portsc & !(PORTSC_RWC_MASK | PORTSC_PED | PORTSC_SUSP)) | PORTSC_PR;
        unsafe { mmio_write32(addr, reset_val) };
        plat.stall_us(50_000);

        let clear_reset =
            (unsafe { mmio_read32(addr) } & !(PORTSC_RWC_MASK | PORTSC_SUSP)) & !PORTSC_PR;
        unsafe { mmio_write32(addr, clear_reset) };

        let mut after = 0u32;
        for _ in 0..100 {
            plat.stall_us(1_000);
            after = unsafe { mmio_read32(addr) };
            if (after & PORTSC_PR) == 0 {
                break;
            }
        }
        if (after & PORTSC_PR) != 0 {
            // Zweiter Versuch, PR sauber zu beenden (Intel Panther Point 8086:1E26/1E2D).
            unsafe { mmio_write32(addr, (after & !PORTSC_RWC_MASK) & !PORTSC_PR) };
            for _ in 0..50 {
                plat.stall_us(1_000);
                after = unsafe { mmio_read32(addr) };
                if (after & PORTSC_PR) == 0 {
                    break;
                }
            }
        }
        self.sts_after_rst = unsafe { mmio_read32(self.op_base + OP_USBSTS) };
        if (after & PORTSC_PR) != 0 {
            self.record_first_err("rst-tmo", self.sts_after_rst, after);
            return Err(UsbError::Timeout);
        }

        // Kein High-Speed-Chirp -> Full-Speed-Gerät an Companion übergeben.
        if should_handoff_to_companion(after, self.companion_count, true) {
            self.handoff_port(addr, after);
            return Err(UsbError::HandedOffToCompanion);
        }
        if (after & PORTSC_PED) == 0 {
            return Err(UsbError::TransactionError);
        }
        plat.stall_us(10_000);
        Ok(UsbSpeed::High)
    }

    fn control_transfer(
        &mut self,
        port: u8,
        dev_addr: u8,
        speed: UsbSpeed,
        max_packet0: u16,
        setup: SetupPacket,
        data: &mut [u8],
        direction_in: bool,
        plat: &mut dyn HalPlatform,
    ) -> Result<usize, UsbError> {
        self.control_transfer_routed(
            UsbRouteInfo::from_root_port(port),
            dev_addr,
            speed,
            max_packet0,
            setup,
            data,
            direction_in,
            plat,
        )
    }

    fn control_transfer_routed(
        &mut self,
        route: UsbRouteInfo,
        dev_addr: u8,
        speed: UsbSpeed,
        max_packet0: u16,
        setup: SetupPacket,
        data: &mut [u8],
        direction_in: bool,
        plat: &mut dyn HalPlatform,
    ) -> Result<usize, UsbError> {
        let xfer_len = data.len().min(MAX_DATA_BUF);
        if data.len() > MAX_DATA_BUF {
            return Err(UsbError::BufferTooSmall);
        }

        // Async Schedule sauber pausieren (CMD_ASE=0 -> STS_ASS==0), bevor qTDs & transfer_qh
        // neu beschrieben werden (verhindert Hardware-QH-Cache-Races auf NVIDIA MCP79 / A1181!).
        unsafe {
            let cmd = mmio_read32(self.op_base + OP_USBCMD);
            if (cmd & CMD_ASE) != 0 {
                mmio_write32(self.op_base + OP_USBCMD, cmd & !CMD_ASE);
                let _ = mmio_read32(self.op_base + OP_USBCMD);
                for _ in 0..200 {
                    if (mmio_read32(self.op_base + OP_USBSTS) & STS_ASS) == 0 {
                        break;
                    }
                    plat.stall_us(100);
                }
            }
            mmio_write32(self.op_base + OP_USBSTS, STS_USBINT | STS_USBERRINT);
        }

        let setup_cpu = (self.dma_cpu + OFF_SETUP_BUF as u64) as usize as *mut u8;
        let setup_phys = self.dma_phys + OFF_SETUP_BUF as u32;
        let data_cpu = (self.dma_cpu + OFF_DATA_BUF as u64) as usize as *mut u8;
        let data_phys = self.dma_phys + OFF_DATA_BUF as u32;

        let setup_bytes = setup.to_bytes();
        unsafe {
            core::ptr::copy_nonoverlapping(setup_bytes.as_ptr(), setup_cpu, 8);
            if !direction_in && xfer_len > 0 {
                core::ptr::copy_nonoverlapping(data.as_ptr(), data_cpu, xfer_len);
            } else if xfer_len > 0 {
                core::ptr::write_bytes(data_cpu, 0, xfer_len);
            }
        }

        // qTD-Kette aufbauen: SETUP -> [DATA] -> STATUS.
        let mut idx = 0usize;
        let setup_qtd = self.qtd_ptr(idx);
        let setup_next = self.qtd_phys(idx + 1);
        unsafe {
            *setup_qtd = EhciQtd {
                next_qtd: setup_next,
                alt_next_qtd: LINK_TERMINATE,
                token: build_qtd_token(QTD_PID_SETUP, false, 8, false),
                buffer: [setup_phys, 0, 0, 0, 0],
                buffer_hi: [0; 5],
                _pad: [0; 3],
            };
        }
        idx += 1;

        let data_qtd_idx = if xfer_len > 0 {
            let q = self.qtd_ptr(idx);
            let next_p = self.qtd_phys(idx + 1);
            let pid = if direction_in {
                QTD_PID_IN
            } else {
                QTD_PID_OUT
            };
            unsafe {
                *q = EhciQtd {
                    next_qtd: next_p,
                    // EHCI 1.0 §4.10.2: Bei Short-Packet auf Control-DATA (z. B. GET_DESCRIPTOR(8)
                    // bei High-Speed MaxPacket=64 auf NVIDIA MCP79/A1181 oder kurzen Strings)
                    // muss der Controller über `alt_next_qtd` trotzdem die STATUS-qTD ausführen!
                    alt_next_qtd: next_p,
                    token: build_qtd_token(pid, true, xfer_len as u16, false),
                    buffer: [data_phys, 0, 0, 0, 0],
                    buffer_hi: [0; 5],
                    _pad: [0; 3],
                };
            }
            let ret = Some(idx);
            idx += 1;
            ret
        } else {
            None
        };

        let status_qtd = self.qtd_ptr(idx);
        let status_pid = if xfer_len > 0 && direction_in {
            QTD_PID_OUT
        } else {
            QTD_PID_IN
        };
        unsafe {
            *status_qtd = EhciQtd {
                next_qtd: LINK_TERMINATE,
                alt_next_qtd: LINK_TERMINATE,
                token: build_qtd_token(status_pid, true, 0, true),
                buffer: [0; 5],
                buffer_hi: [0; 5],
                _pad: [0; 3],
            };
        }
        let qtd_count = idx + 1;
        let _ = qtd_count;

        let (ep_chars, ep_caps) = build_qh_ep_words(route, dev_addr, speed, max_packet0);

        let reclaim_phys = self.dma_phys + OFF_RECLAIM_QH as u32;
        let transfer_phys = self.dma_phys + OFF_TRANSFER_QH as u32;
        let reclaim_qh = (self.dma_cpu + OFF_RECLAIM_QH as u64) as usize as *mut EhciQh;
        let transfer_qh = (self.dma_cpu + OFF_TRANSFER_QH as u64) as usize as *mut EhciQh;
        unsafe {
            // Reclaim-Head -> Transfer-QH -> Reclaim-Head Ringinvariante immer sicherstellen.
            (*reclaim_qh).horizontal_link = transfer_phys | LINK_TYPE_QH;
            (*transfer_qh).horizontal_link = reclaim_phys | LINK_TYPE_QH;
            (*transfer_qh).ep_chars = ep_chars;
            (*transfer_qh).ep_caps = ep_caps;
            (*transfer_qh).current_qtd = 0;
            (*transfer_qh).alt_next_qtd = LINK_TERMINATE;
            (*transfer_qh).buffer = [0; 5];
            (*transfer_qh).buffer_hi = [0; 5];
            (*transfer_qh).next_qtd = self.qtd_phys(0);
            (*transfer_qh).token = 0;
            cache_flush_range(self.dma_cpu, 4096);

            // Async Schedule frisch ab Reclaim-Head starten.
            mmio_write32(self.op_base + OP_ASYNCLISTADDR, reclaim_phys);
            let _ = mmio_read32(self.op_base + OP_ASYNCLISTADDR);
            let cmd = mmio_read32(self.op_base + OP_USBCMD);
            mmio_write32(self.op_base + OP_USBCMD, cmd | CMD_RS | CMD_ASE);
            let _ = mmio_read32(self.op_base + OP_USBCMD);
        }

        // Auf Abschluss der Status-qTD warten (mit sofortigem HSE/HCHalted-Abbruch & First-Error-Freeze!).
        let mut completed = false;
        let mut err_token = 0u32;
        let mut halted_sts = 0u32;
        for _ in 0..500 {
            memory_barrier();
            unsafe {
                cache_flush_range(
                    self.dma_cpu + OFF_QTDS as u64,
                    MAX_QTDS * core::mem::size_of::<EhciQtd>(),
                )
            };
            let sts_now = unsafe { mmio_read32(self.op_base + OP_USBSTS) };
            let st_tok = unsafe { core::ptr::read_volatile(&(*status_qtd).token) };
            let se_tok = unsafe { core::ptr::read_volatile(&(*setup_qtd).token) };
            if (sts_now & (STS_HSE | STS_HCHALTED)) != 0 {
                halted_sts = sts_now;
                err_token = se_tok;
                break;
            }
            if (se_tok & QTD_STATUS_HALTED) != 0 {
                err_token = se_tok;
                break;
            }
            if let Some(di) = data_qtd_idx {
                let d_tok = unsafe { core::ptr::read_volatile(&(*self.qtd_ptr(di)).token) };
                if (d_tok & QTD_STATUS_HALTED) != 0 {
                    err_token = d_tok;
                    break;
                }
            }
            if (st_tok & QTD_STATUS_ACTIVE) == 0 {
                if (st_tok & QTD_STATUS_HALTED) != 0 {
                    err_token = st_tok;
                } else {
                    completed = true;
                }
                break;
            }
            plat.stall_us(1_000);
        }

        // Diagnose-Snapshot VOR dem Abschalten von CMD_ASE erfassen!
        let sts_mid = unsafe { mmio_read32(self.op_base + OP_USBSTS) };
        let (diag_tok, cur_qtd_snap) = if !completed {
            unsafe {
                cache_flush_range(
                    self.dma_cpu + OFF_TRANSFER_QH as u64,
                    core::mem::size_of::<EhciQh>(),
                );
                let cq = core::ptr::read_volatile(&(*transfer_qh).current_qtd);
                let dt = if err_token == 0 {
                    let qh_b = core::ptr::read_volatile(&(*transfer_qh).token) & 0xFF;
                    let se_b = core::ptr::read_volatile(&(*setup_qtd).token) & 0xFF;
                    let d_b = data_qtd_idx
                        .map(|di| core::ptr::read_volatile(&(*self.qtd_ptr(di)).token) & 0xFF)
                        .unwrap_or(0);
                    let st_b = core::ptr::read_volatile(&(*status_qtd).token) & 0xFF;
                    (qh_b << 24) | (se_b << 16) | (d_b << 8) | st_b
                } else {
                    err_token
                };
                (dt, cq)
            }
        } else {
            (0, 0)
        };

        // Async Schedule sauber anhalten, dann Transfer-QH entkoppeln.
        unsafe {
            let cmd = mmio_read32(self.op_base + OP_USBCMD);
            if (cmd & CMD_ASE) != 0 {
                mmio_write32(self.op_base + OP_USBCMD, cmd & !CMD_ASE);
                let _ = mmio_read32(self.op_base + OP_USBCMD);
                for _ in 0..100 {
                    if (mmio_read32(self.op_base + OP_USBSTS) & STS_ASS) == 0 {
                        break;
                    }
                    plat.stall_us(100);
                }
            }
            (*transfer_qh).next_qtd = LINK_TERMINATE;
            (*transfer_qh).token = QTD_STATUS_HALTED;
            cache_flush_range(
                self.dma_cpu + OFF_TRANSFER_QH as u64,
                core::mem::size_of::<EhciQh>(),
            );
        }

        if !completed {
            let sts_snap = if halted_sts != 0 { halted_sts } else { sts_mid };
            if self.first_err_step.is_empty() {
                self.first_err_req = ((dev_addr as u32) << 24)
                    | ((setup.b_request as u32) << 16)
                    | (setup.w_length as u32);
                self.first_err_cur_qtd = cur_qtd_snap;
            }
            self.record_first_err("ep0", sts_snap, diag_tok);
            if halted_sts != 0 {
                return Err(UsbError::ControllerHalted);
            }
            if err_token == 0 {
                return Err(UsbError::Timeout);
            }
            if (err_token & QTD_STATUS_BABBLE) != 0 {
                return Err(UsbError::Babble);
            }
            if (err_token & QTD_STATUS_DATA_BUF_ERR) != 0 {
                return Err(UsbError::DataBufferError);
            }
            if (err_token & QTD_STATUS_XACT_ERR) != 0 {
                return Err(UsbError::TransactionError);
            }
            return Err(UsbError::Stall);
        }

        self.ep0_ok_count = self.ep0_ok_count.saturating_add(1);
        let transferred = if let Some(di) = data_qtd_idx {
            let d_tok = unsafe { core::ptr::read_volatile(&(*self.qtd_ptr(di)).token) };
            let remaining = ((d_tok >> 16) & 0x7FFF) as usize;
            let got = xfer_len.saturating_sub(remaining);
            if direction_in && got > 0 {
                unsafe {
                    cache_flush_range(self.dma_cpu + OFF_DATA_BUF as u64, got);
                    core::ptr::copy_nonoverlapping(data_cpu, data.as_mut_ptr(), got);
                }
            }
            got
        } else {
            0
        };

        Ok(transferred)
    }

    fn open_interrupt_in(
        &mut self,
        cfg: UsbInterruptPipeConfig,
        _plat: &mut dyn HalPlatform,
    ) -> Result<UsbPipeHandle, UsbError> {
        if cfg.ep_num == 0 || cfg.ep_num > 15 || cfg.max_packet_size == 0 {
            return Err(UsbError::ProtocolError);
        }
        let slot = self
            .intr_pipes
            .iter()
            .position(|p| !p.active)
            .ok_or(UsbError::NoSlots)?;

        let max_pkt = cfg.max_packet_size.min(MAX_INTR_PACKET_SIZE);
        let (ep_chars, ep_caps) =
            build_interrupt_qh_ep_words(cfg.route, cfg.dev_addr, cfg.ep_num, cfg.speed, max_pkt);

        let qh = self.intr_qh_ptr(slot);
        let qtd = self.intr_qtd_ptr(slot);
        let qh_phys = self.intr_qh_phys(slot);
        let qtd_phys = self.intr_qtd_phys(slot);
        let buf_cpu = self.intr_buf_cpu(slot);
        let buf_phys = self.intr_buf_phys(slot);

        unsafe {
            core::ptr::write_bytes(
                buf_cpu as usize as *mut u8,
                0,
                MAX_INTR_PACKET_SIZE as usize,
            );
            *qh = EhciQh {
                horizontal_link: LINK_TERMINATE,
                ep_chars,
                ep_caps,
                current_qtd: 0,
                next_qtd: LINK_TERMINATE,
                alt_next_qtd: LINK_TERMINATE,
                token: 0,
                buffer: [0; 5],
                buffer_hi: [0; 5],
                _pad: [0; 15],
            };
            rearm_interrupt_qtd(&mut *qh, &mut *qtd, qtd_phys, buf_phys, max_pkt);
            cache_flush_range(qh as usize as u64, INTR_SLOT_STRIDE);

            // Alle 8 ms in die Periodic-Frame-List einhängen (disjunkte Offsets pro Slot 0..3).
            let frame_list = self.periodic_cpu as usize as *mut u32;
            let mut frame = slot;
            while frame < PERIODIC_FRAME_COUNT {
                core::ptr::write_volatile(frame_list.add(frame), qh_phys | LINK_TYPE_QH);
                frame += 8;
            }
            cache_flush_range(self.periodic_cpu, 4096);

            let cmd = mmio_read32(self.op_base + OP_USBCMD);
            mmio_write32(self.op_base + OP_USBCMD, cmd | CMD_PSE);
        }

        self.intr_pipes[slot] = IntrPipeSlot {
            active: true,
            max_packet: max_pkt,
        };
        Ok(UsbPipeHandle(slot as u8))
    }

    fn poll_interrupt_in(
        &mut self,
        pipe: UsbPipeHandle,
        out: &mut [u8],
        _plat: &mut dyn HalPlatform,
    ) -> Result<Option<usize>, UsbError> {
        let slot = pipe.0 as usize;
        if slot >= MAX_INTERRUPT_PIPES_PER_HC || !self.intr_pipes[slot].active {
            return Err(UsbError::ProtocolError);
        }
        let max_pkt = self.intr_pipes[slot].max_packet;
        let qh = self.intr_qh_ptr(slot);
        let qtd = self.intr_qtd_ptr(slot);
        let qtd_phys = self.intr_qtd_phys(slot);
        let buf_cpu = self.intr_buf_cpu(slot);
        let buf_phys = self.intr_buf_phys(slot);

        unsafe {
            memory_barrier();
            // Nur die qTD-Cacheline pollen, um laufende QH-Overlay-Writes des Controllers nicht zu stören.
            cache_flush_range(qtd as usize as u64, core::mem::size_of::<EhciQtd>());
            let token = core::ptr::read_volatile(&(*qtd).token);
            if (token & QTD_STATUS_ACTIVE) != 0 {
                return Ok(None);
            }
            if (token & QTD_STATUS_HALTED) != 0 {
                return Err(UsbError::Stall);
            }
            let remaining = ((token >> 16) & 0x7FFF) as usize;
            let actual = (max_pkt as usize).saturating_sub(remaining).min(out.len());
            if actual > 0 {
                cache_flush_range(buf_cpu, actual);
                core::ptr::copy_nonoverlapping(
                    buf_cpu as usize as *const u8,
                    out.as_mut_ptr(),
                    actual,
                );
            }
            rearm_interrupt_qtd(&mut *qh, &mut *qtd, qtd_phys, buf_phys, max_pkt);
            cache_flush_range(qtd as usize as u64, core::mem::size_of::<EhciQtd>());
            cache_flush_range(qh as usize as u64, core::mem::size_of::<EhciQh>());
            Ok(Some(actual))
        }
    }

    fn close_interrupt_pipe(&mut self, pipe: UsbPipeHandle, _plat: &mut dyn HalPlatform) {
        let slot = pipe.0 as usize;
        if slot >= MAX_INTERRUPT_PIPES_PER_HC || !self.intr_pipes[slot].active {
            return;
        }
        unsafe {
            let frame_list = self.periodic_cpu as usize as *mut u32;
            let mut frame = slot;
            while frame < PERIODIC_FRAME_COUNT {
                core::ptr::write_volatile(frame_list.add(frame), LINK_TERMINATE);
                frame += 8;
            }
            cache_flush_range(self.periodic_cpu, 4096);

            let qh = self.intr_qh_ptr(slot);
            (*qh).horizontal_link = LINK_TERMINATE;
            (*qh).next_qtd = LINK_TERMINATE;
            cache_flush_range(qh as usize as u64, core::mem::size_of::<EhciQh>());
        }
        self.intr_pipes[slot] = IntrPipeSlot::empty();
        if self.intr_pipes.iter().all(|p| !p.active) {
            unsafe {
                let cmd = mmio_read32(self.op_base + OP_USBCMD);
                mmio_write32(self.op_base + OP_USBCMD, cmd & !CMD_PSE);
            }
        }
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
        let slot = self
            .bulk_pairs
            .iter()
            .position(|b| !b.active)
            .ok_or(UsbError::NoSlots)?;
        let dma_alloc = plat.alloc_dma_region(1).ok_or(UsbError::DmaAllocFailed)?;
        if dma_alloc.dma_phys > u32::MAX as u64 {
            plat.free_dma_region(dma_alloc);
            return Err(UsbError::DmaAllocFailed);
        }
        unsafe { core::ptr::write_bytes(dma_alloc.cpu_virt as *mut u8, 0, 4096) };
        self.bulk_pairs[slot] = EhciBulkPairSlot {
            active: true,
            dev_addr: cfg.dev_addr,
            route: cfg.route,
            speed: cfg.speed,
            dma_cpu: dma_alloc.cpu_virt as u64,
            dma_phys: dma_alloc.dma_phys as u32,
            in_ep_num: cfg.in_ep_num,
            in_max_packet: cfg.in_max_packet,
            in_toggle: false,
            out_ep_num: cfg.out_ep_num,
            out_max_packet: cfg.out_max_packet,
            out_toggle: false,
        };
        Ok(crate::UsbBulkPairHandle(slot as u8))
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
        let slot = pair.0 as usize;
        if slot >= crate::MAX_BULK_PAIRS_PER_HC || !self.bulk_pairs[slot].active {
            return Err(UsbError::ProtocolError);
        }
        if len == 0 {
            return Ok(0);
        }
        if len > 64 * 1024 || buf_phys > u32::MAX as u64 {
            return Err(UsbError::BufferTooSmall);
        }

        let bp = self.bulk_pairs[slot];
        let (ep_num, max_pkt, cur_toggle) = if direction_in {
            (bp.in_ep_num, bp.in_max_packet, bp.in_toggle)
        } else {
            (bp.out_ep_num, bp.out_max_packet, bp.out_toggle)
        };
        let eps_bits = match bp.speed {
            UsbSpeed::Low => QH_EPS_LOW,
            UsbSpeed::Full => QH_EPS_FULL,
            UsbSpeed::High | UsbSpeed::Super => QH_EPS_HIGH,
        };
        let rl = if matches!(bp.speed, UsbSpeed::High | UsbSpeed::Super) {
            8u32
        } else {
            0u32
        };
        let ep_chars = (bp.dev_addr as u32 & 0x7F)
            | ((ep_num as u32 & 0x0F) << 8)
            | eps_bits
            | QH_DTC
            | ((max_pkt as u32 & 0x7FF) << 16)
            | (rl << 28);
        let mut ep_caps = 1u32 << 30;
        if !matches!(bp.speed, UsbSpeed::High | UsbSpeed::Super) && bp.route.tt_hub_addr != 0 {
            ep_caps |= ((bp.route.tt_hub_addr as u32 & 0x7F) << 16)
                | ((bp.route.tt_port as u32 & 0x7F) << 23);
        }

        let qh_cpu = bp.dma_cpu;
        let qh_phys = bp.dma_phys;
        let qtd_base_cpu = bp.dma_cpu + 0x100;
        let qtd_base_phys = bp.dma_phys + 0x100;
        let buf_cpu = plat.phys_to_virt(buf_phys) as u64;
        let pid_bits = if direction_in {
            QTD_PID_IN
        } else {
            QTD_PID_OUT
        };

        if !direction_in {
            unsafe { cache_flush_range(buf_cpu, len) };
        }

        let mut rem = len;
        let mut cur_buf = buf_phys as u32;
        let mut qtd_count = 0usize;
        let mut toggle = cur_toggle;
        let mut chunk_sizes = [0usize; 4];

        while rem > 0 && qtd_count < 4 {
            let chunk = rem.min(16 * 1024);
            let is_last = chunk == rem;
            let next_qtd = if is_last {
                LINK_TERMINATE
            } else {
                qtd_base_phys + ((qtd_count + 1) as u32) * 64
            };
            let mut buffers = [0u32; 5];
            buffers[0] = cur_buf;
            let first_page_end = (cur_buf & !0xFFF).wrapping_add(4096);
            let mut filled_end = first_page_end;
            let mut bi = 1usize;
            while filled_end < cur_buf.wrapping_add(chunk as u32) && bi < 5 {
                buffers[bi] = filled_end;
                filled_end = filled_end.wrapping_add(4096);
                bi += 1;
            }
            let qtd = (qtd_base_cpu + (qtd_count as u64) * 64) as usize as *mut EhciQtd;
            unsafe {
                *qtd = EhciQtd {
                    next_qtd,
                    alt_next_qtd: LINK_TERMINATE,
                    token: build_qtd_token(pid_bits, toggle, chunk as u16, is_last),
                    buffer: buffers,
                    buffer_hi: [0; 5],
                    _pad: [0; 3],
                };
            }
            chunk_sizes[qtd_count] = chunk;
            toggle = advance_bulk_toggle(toggle, chunk, max_pkt);
            cur_buf = cur_buf.wrapping_add(chunk as u32);
            rem -= chunk;
            qtd_count += 1;
        }

        let head_phys = self.dma_phys + OFF_RECLAIM_QH as u32;
        let head_qh = (self.dma_cpu + OFF_RECLAIM_QH as u64) as usize as *mut EhciQh;
        let qh = qh_cpu as usize as *mut EhciQh;
        unsafe {
            *qh = EhciQh {
                horizontal_link: head_phys | LINK_TYPE_QH,
                ep_chars,
                ep_caps,
                current_qtd: 0,
                next_qtd: qtd_base_phys,
                alt_next_qtd: LINK_TERMINATE,
                token: 0,
                buffer: [0; 5],
                buffer_hi: [0; 5],
                _pad: [0; 15],
            };
            cache_flush_range(qh_cpu, 0x200);
            let cmd = mmio_read32(self.op_base + OP_USBCMD);
            if (cmd & CMD_ASE) == 0 {
                mmio_write32(self.op_base + OP_ASYNCLISTADDR, head_phys);
                mmio_write32(self.op_base + OP_USBCMD, cmd | CMD_ASE);
            }
            core::ptr::write_volatile(&mut (*head_qh).horizontal_link, qh_phys | LINK_TYPE_QH);
            cache_flush_range(head_qh as usize as u64, 64);
        }

        let polls = timeout_ms.max(100) * 10;
        let mut res = Err(UsbError::Timeout);
        for poll_idx in 0..polls {
            let mut all_done = true;
            let mut halted = false;
            let mut err_tok = 0u32;
            let mut total_got = 0usize;
            for (qi, &csz) in chunk_sizes.iter().enumerate().take(qtd_count) {
                let qtd = (qtd_base_cpu + (qi as u64) * 64) as usize as *const EhciQtd;
                unsafe { cache_flush_range(qtd as usize as u64, 64) };
                let tok = unsafe { core::ptr::read_volatile(&(*qtd).token) };
                if (tok & QTD_STATUS_HALTED) != 0 {
                    halted = true;
                    err_tok = tok;
                    break;
                }
                if (tok & QTD_STATUS_ACTIVE) != 0 {
                    all_done = false;
                    break;
                }
                let rem_b = ((tok >> 16) & 0x7FFF) as usize;
                total_got += csz.saturating_sub(rem_b);
                if rem_b > 0 {
                    break;
                }
            }
            if halted {
                res = if (err_tok & QTD_STATUS_BABBLE) != 0 {
                    Err(UsbError::Babble)
                } else if (err_tok & QTD_STATUS_XACT_ERR) != 0 {
                    Err(UsbError::TransactionError)
                } else {
                    Err(UsbError::Stall)
                };
                break;
            }
            if all_done {
                if direction_in && total_got > 0 {
                    unsafe { cache_flush_range(buf_cpu, total_got) };
                }
                let next_tog = advance_bulk_toggle(cur_toggle, total_got, max_pkt);
                if direction_in {
                    self.bulk_pairs[slot].in_toggle = next_tog;
                } else {
                    self.bulk_pairs[slot].out_toggle = next_tog;
                }
                res = Ok(total_got);
                break;
            }
            // Schnelles 10-µs-Polling für High-Speed-CBW/CSW (~20 µs), danach 100 µs.
            plat.stall_us(if poll_idx < 20 { 10 } else { 100 });
        }

        // QH sauber aus Async-Liste aushängen und den 2-QH-Control-Ring
        // (`reclaim_qh -> transfer_qh -> reclaim_qh`) wiederherstellen!
        // (Mit Doorbell-Wait nur bei aktivem Async Schedule; max. 1,5 ms > 1 voller
        // 1-ms-USB-Frame vermeidet 5-ms-Stalls bei MCP79-IAA-Quirk.)
        let transfer_phys = self.dma_phys + OFF_TRANSFER_QH as u32;
        unsafe {
            core::ptr::write_volatile(
                &mut (*head_qh).horizontal_link,
                transfer_phys | LINK_TYPE_QH,
            );
            cache_flush_range(head_qh as usize as u64, 64);
            if (mmio_read32(self.op_base + OP_USBSTS) & STS_ASS) != 0 {
                mmio_write32(self.op_base + OP_USBSTS, STS_IAA);
                let cmd = mmio_read32(self.op_base + OP_USBCMD);
                mmio_write32(self.op_base + OP_USBCMD, cmd | CMD_IAAD);
                for _ in 0..60 {
                    let sts = mmio_read32(self.op_base + OP_USBSTS);
                    if (sts & STS_IAA) != 0 {
                        mmio_write32(self.op_base + OP_USBSTS, STS_IAA);
                        break;
                    }
                    plat.stall_us(25);
                }
            }
        }
        res
    }

    #[cfg(feature = "storage")]
    fn clear_bulk_halt(
        &mut self,
        pair: crate::UsbBulkPairHandle,
        direction_in: bool,
        max_packet0: u16,
        plat: &mut dyn HalPlatform,
    ) -> Result<(), UsbError> {
        let slot = pair.0 as usize;
        if slot >= crate::MAX_BULK_PAIRS_PER_HC || !self.bulk_pairs[slot].active {
            return Err(UsbError::ProtocolError);
        }
        let bp = self.bulk_pairs[slot];
        let ep_addr = if direction_in {
            bp.in_ep_num | 0x80
        } else {
            bp.out_ep_num
        };
        let mut empty = [];
        let _ = self.control_transfer_routed(
            bp.route,
            bp.dev_addr,
            bp.speed,
            max_packet0,
            SetupPacket::clear_endpoint_halt(ep_addr),
            &mut empty,
            false,
            plat,
        );
        if direction_in {
            self.bulk_pairs[slot].in_toggle = false;
        } else {
            self.bulk_pairs[slot].out_toggle = false;
        }
        Ok(())
    }

    #[cfg(feature = "storage")]
    fn close_bulk_pair(&mut self, pair: crate::UsbBulkPairHandle, plat: &mut dyn HalPlatform) {
        let slot = pair.0 as usize;
        if slot < crate::MAX_BULK_PAIRS_PER_HC && self.bulk_pairs[slot].active {
            let cpu = self.bulk_pairs[slot].dma_cpu;
            let dma = self.bulk_pairs[slot].dma_phys as u64;
            if dma != 0 {
                plat.free_dma_buffer(cpu, dma, 1);
            }
            self.bulk_pairs[slot] = EhciBulkPairSlot::empty();
        }
    }

    fn ack_interrupts(&mut self) -> u32 {
        let sts = unsafe { mmio_read32(self.op_base + OP_USBSTS) };
        let ack = sts & (STS_USBINT | STS_USBERRINT | STS_PCD | STS_HSE);
        if ack != 0 {
            unsafe { mmio_write32(self.op_base + OP_USBSTS, ack) };
        }
        ack
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ehci_companion_handoff_rules_match_a1181() {
        // Ohne Companion-Controller niemals übergeben.
        assert!(!should_handoff_to_companion(PORTSC_LS_K_STATE, 0, false));
        assert!(!should_handoff_to_companion(0, 0, true));

        // Low-Speed (K-State) vor Reset -> übergeben.
        assert!(should_handoff_to_companion(PORTSC_LS_K_STATE, 2, false));
        // J-State vor Reset -> noch nicht übergeben.
        assert!(!should_handoff_to_companion(0x2 << 10, 2, false));

        // Nach Reset: PortEnable == 0 -> Full-Speed-Gerät -> an OHCI übergeben.
        assert!(should_handoff_to_companion(0, 2, true));
        // Nach Reset: PortEnable == 1 -> High-Speed -> bei EHCI behalten.
        assert!(!should_handoff_to_companion(PORTSC_PED, 2, true));
    }

    #[cfg(feature = "storage")]
    #[test]
    fn ehci_bulk_transfer_uses_dma_phys_in_qtd_and_cpu_virt_for_writes() {
        #[repr(C, align(4096))]
        struct AlignedPage([u8; 4096]);
        let mut main_page = AlignedPage([0u8; 4096]);
        let mut pair_page = AlignedPage([0u8; 4096]);
        let mut data_buf = AlignedPage([0u8; 4096]);
        let mut mmio = [0u32; 64];

        let fake_main_dma = 0x1000_0000u32;
        let fake_pair_dma = 0x1000_1000u32;
        let fake_data_dma = 0x1000_2000u64;
        let data_cpu = data_buf.0.as_mut_ptr() as usize;

        struct OffsetPlat {
            data_cpu: usize,
            data_dma: u64,
        }
        impl HalPlatform for OffsetPlat {
            fn stall_us(&mut self, _us: u64) {}
            fn alloc_dma_pages(&mut self, _p: usize) -> Option<u64> {
                None
            }
            fn alloc_pages(&mut self, _p: usize) -> Option<u64> {
                None
            }
            fn free_pages(&mut self, _phys: u64, _p: usize) {}
            fn phys_to_virt(&self, phys: u64) -> usize {
                if phys == self.data_dma {
                    self.data_cpu
                } else {
                    phys as usize
                }
            }
            fn read_tsc(&self) -> u64 {
                0
            }
        }

        let mut hc = EhciController {
            op_base: mmio.as_mut_ptr() as u64,
            hccparams: 1,
            port_count: 1,
            companion_count: 0,
            eecp_offset: 0,
            dma_cpu: main_page.0.as_mut_ptr() as u64,
            dma_phys: fake_main_dma,
            periodic_cpu: 0,
            intr_pipes: [IntrPipeSlot::empty(); MAX_INTERRUPT_PIPES_PER_HC],
            bulk_pairs: [EhciBulkPairSlot::empty(); crate::MAX_BULK_PAIRS_PER_HC],
            sts_after_rs: 0,
            sts_after_rst: 0,
            first_err_sts: 0,
            first_err_tok: 0,
            first_err_step: "",
            legsup_after: 0,
            pci_cmd: 0,
            ep0_ok_count: 0,
            first_err_req: 0,
            first_err_cur_qtd: 0,
        };
        hc.bulk_pairs[0] = EhciBulkPairSlot {
            active: true,
            dev_addr: 2,
            route: UsbRouteInfo::from_root_port(1),
            speed: UsbSpeed::High,
            dma_cpu: pair_page.0.as_mut_ptr() as u64,
            dma_phys: fake_pair_dma,
            in_ep_num: 1,
            in_max_packet: 512,
            in_toggle: false,
            out_ep_num: 2,
            out_max_packet: 512,
            out_toggle: false,
        };
        let mut plat = OffsetPlat {
            data_cpu,
            data_dma: fake_data_dma,
        };
        let _ = hc.bulk_transfer(
            crate::UsbBulkPairHandle(0),
            false,
            fake_data_dma,
            512,
            100,
            &mut plat,
        );
        let qh = unsafe { *(pair_page.0.as_ptr() as *const EhciQh) };
        let qtd = unsafe { *(pair_page.0.as_ptr().add(0x100) as *const EhciQtd) };
        let reclaim_qh = unsafe { *(main_page.0.as_ptr() as *const EhciQh) };
        assert_eq!(qh.next_qtd, fake_pair_dma + 0x100);
        assert_eq!(qtd.buffer[0], fake_data_dma as u32);
        // Nach bulk_transfer MUSS reclaim_qh wieder auf transfer_qh zeigen (nicht auf sich selbst!),
        // sonst scheitert jeder spätere EP0-Control-Transfer / Hotplug-Rescan auf diesem EHCI!
        assert_eq!(
            reclaim_qh.horizontal_link,
            (fake_main_dma + OFF_TRANSFER_QH as u32) | LINK_TYPE_QH
        );
    }

    #[test]
    fn ehci_qtd_token_encodes_fields() {
        let tok = build_qtd_token(QTD_PID_IN, true, 18, true);
        assert_ne!(tok & QTD_STATUS_ACTIVE, 0);
        assert_ne!(tok & QTD_PID_IN, 0);
        assert_ne!(tok & QTD_TOGGLE, 0);
        assert_ne!(tok & QTD_IOC, 0);
        assert_eq!((tok >> 16) & 0x7FFF, 18);
    }

    #[test]
    fn builds_split_transaction_qh_for_full_speed_behind_hs_hub() {
        let route = UsbRouteInfo {
            root_port: 1,
            depth: 2,
            route_string: 0x0023,
            parent_hub_addr: 2,
            parent_hub_port: 2,
            tt_hub_addr: 2,
            tt_hub_slot: 0,
            tt_port: 3,
        };
        let (ep_chars, ep_caps) = build_qh_ep_words(route, 7, UsbSpeed::Full, 8);
        assert_eq!(ep_chars & 0x7F, 7);
        assert_eq!(ep_chars & (0b11 << 12), QH_EPS_FULL);
        assert_ne!(ep_chars & QH_CONTROL_EP, 0);
        assert_eq!(
            ep_chars >> 28,
            0,
            "RL muss für Split-Control (FS/LS) 0 sein"
        );
        assert_eq!((ep_chars >> 16) & 0x7FF, 8);
        assert_eq!((ep_caps >> 16) & 0x7F, 2);
        assert_eq!((ep_caps >> 23) & 0x7F, 3);
        assert_eq!(ep_caps >> 30, 1);

        // Natives High-Speed-Control nutzt RL = 4 und kein QH_CONTROL_EP.
        let (hs_chars, _) =
            build_qh_ep_words(UsbRouteInfo::from_root_port(1), 1, UsbSpeed::High, 64);
        assert_eq!(hs_chars & QH_CONTROL_EP, 0);
        assert_eq!(hs_chars >> 28, 4);
    }

    #[test]
    fn preserves_data_toggle_bit_in_qh_overlay_across_rearm() {
        let route = UsbRouteInfo {
            root_port: 1,
            depth: 2,
            route_string: 0x0023,
            parent_hub_addr: 2,
            parent_hub_port: 2,
            tt_hub_addr: 2,
            tt_hub_slot: 0,
            tt_port: 3,
        };
        let (ep_chars, ep_caps) = build_interrupt_qh_ep_words(route, 4, 1, UsbSpeed::Full, 8);
        assert_eq!(ep_chars & QH_DTC, 0, "QH_DTC muss 0 sein (Hardware-Toggle)");
        assert_eq!((ep_chars >> 8) & 0x0F, 1);
        assert_eq!(ep_caps & 0xFF, QH_INTR_SMASK_0);
        assert_eq!((ep_caps >> 8) & 0xFF, 0x1C);
        assert_eq!((ep_caps >> 16) & 0x7F, 2);
        assert_eq!((ep_caps >> 23) & 0x7F, 3);

        // Natives High-Speed-Gerät benötigt keine C-mask.
        let (_, hs_caps) =
            build_interrupt_qh_ep_words(UsbRouteInfo::from_root_port(1), 5, 1, UsbSpeed::High, 8);
        assert_eq!(hs_caps & 0xFF, QH_INTR_SMASK_0);
        assert_eq!((hs_caps >> 8) & 0xFF, 0x00);

        // Nach erstem Paket hat die Hardware QTD_TOGGLE im QH-Overlay gesetzt.
        let mut qh = EhciQh {
            ep_chars,
            ep_caps,
            token: QTD_TOGGLE,
            ..EhciQh::default()
        };
        let mut qtd = EhciQtd::default();
        rearm_interrupt_qtd(&mut qh, &mut qtd, 0x1234_0840, 0x1234_0880, 8);

        assert_ne!(
            qh.token & QTD_TOGGLE,
            0,
            "QH-Toggle-Bit muss erhalten bleiben"
        );
        assert_eq!(qh.next_qtd, 0x1234_0840);
        assert_ne!(qtd.token & QTD_STATUS_ACTIVE, 0);
        assert_eq!(qtd.token & QTD_TOGGLE, 0);
        assert_eq!((qtd.token >> 16) & 0x7FFF, 8);
        assert_eq!(qtd.buffer_hi, [0; 5]);
        assert_eq!(qh.buffer_hi, [0; 5]);
    }

    #[test]
    fn ehci_64bit_appendix_b_layout_and_bios_handoff_set_os_owned() {
        // 1. Appendix B (`AC64 == 1`): qTD-64 benötigt 52 B -> 64 B Cacheline, QH-64 benötigt 68 B -> 128 B.
        assert_eq!(core::mem::offset_of!(EhciQtd, buffer_hi), 0x20);
        assert_eq!(core::mem::size_of::<EhciQtd>(), 64);
        assert_eq!(core::mem::offset_of!(EhciQh, buffer_hi), 0x30);
        assert_eq!(core::mem::size_of::<EhciQh>(), 128);
        assert!(OFF_RECLAIM_QH + core::mem::size_of::<EhciQh>() <= OFF_TRANSFER_QH);
        assert!(OFF_TRANSFER_QH + core::mem::size_of::<EhciQh>() <= OFF_QTDS);
        assert!(OFF_QTDS + MAX_QTDS * core::mem::size_of::<EhciQtd>() <= OFF_SETUP_BUF);
        assert!(OFF_SETUP_BUF + 64 <= OFF_DATA_BUF);
        assert!(OFF_DATA_BUF + MAX_DATA_BUF <= OFF_INTR_BASE);

        // 2. BIOS-Handoff muss OS_OWNED (Bit 24) auch dann setzen, wenn BIOS_OWNED schon 0 war.
        struct MockPci([u32; 64]);
        impl PciConfigBus for MockPci {
            fn read_u32(&self, _b: u8, _d: u8, _f: u8, off: u8) -> u32 {
                self.0[(off as usize / 4) & 63]
            }
            fn write_u32(&mut self, _b: u8, _d: u8, _f: u8, off: u8, val: u32) {
                let idx = (off as usize / 4) & 63;
                // Simuliere BIOS gibt Ownership sofort frei, sobald OS_OWNED gesetzt wird.
                if off == 0x68 && (val & USBLEGSUP_OS_OWNED) != 0 {
                    self.0[idx] = val & !USBLEGSUP_BIOS_OWNED;
                } else {
                    self.0[idx] = val;
                }
            }
        }
        struct NoopPlat;
        impl HalPlatform for NoopPlat {
            fn stall_us(&mut self, _us: u64) {}
            fn alloc_dma_pages(&mut self, _p: usize) -> Option<u64> {
                None
            }
            fn alloc_pages(&mut self, _p: usize) -> Option<u64> {
                None
            }
            fn free_pages(&mut self, _a: u64, _p: usize) {}
            fn read_tsc(&self) -> u64 {
                0
            }
        }

        let mut pci = MockPci([0; 64]);
        pci.0[0x68 / 4] = 0x0000_0001; // CapID=1, BIOS_OWNED=0, OS_OWNED=0 (wie auf A1278!)
        pci.0[0x6C / 4] = 0xE000_203F; // SMI-Enables + gelatchte R/WC-Bits
        let mut plat = NoopPlat;
        let after = handoff_bios_legacy(&mut pci, 0, 0x1A, 0, 0x68, &mut plat);
        assert_eq!(after >> 16, 0x0100, "OS_OWNED (Bit 24) muss gesetzt sein");
        assert_eq!(
            pci.0[0x6C / 4],
            0xE000_0000,
            "SMI-Enables gelöscht + R/WC quittiert"
        );
    }

    #[cfg(feature = "storage")]
    #[test]
    fn advances_bulk_data_toggle_correctly_across_odd_and_even_packet_transfers() {
        let t1 = advance_bulk_toggle(false, 512, 512);
        assert!(t1);
        let t2 = advance_bulk_toggle(t1, 13, 512);
        assert!(!t2);
        assert!(!advance_bulk_toggle(false, 1024, 512));
        assert!(advance_bulk_toggle(true, 0, 512));
    }
}
