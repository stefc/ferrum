//! EHCI-Host-Controller-Treiber (USB 2.0, `ProgIF 0x20`).
//!
//! Unterstützt `A1181` (Nvidia MCP79 + Companion-Handoff an OHCI), `A1278` und `A1425`.
//! Alle DMA-Deskriptoren (`Reclaim-Head-QH`, `Transfer-QH`, `8 × qTD`) sowie der
//! Setup- und 1-KiB-Daten-Bounce-Buffer liegen in **einer** 4-KiB-`ZoneDma32`-Seite.

use crate::ch9::SetupPacket;
use crate::{
    cache_flush_range, memory_barrier, mmio_read32, mmio_read8, mmio_write32, UsbControllerKind,
    UsbError, UsbHostController, UsbPortStatus, UsbSpeed,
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
const OP_CTRLDSSEGMENT: u64 = 0x10;
const OP_ASYNCLISTADDR: u64 = 0x18;
const OP_CONFIGFLAG: u64 = 0x40;
const OP_PORTSC_BASE: u64 = 0x44;

// USBCMD-Bits
const CMD_RS: u32 = 1 << 0;
const CMD_HCRESET: u32 = 1 << 1;
const CMD_ASE: u32 = 1 << 5;
const CMD_INT_THRESHOLD_8MF: u32 = 0x08 << 16;

// USBSTS-Bits
const STS_USBINT: u32 = 1 << 0;
const STS_USBERRINT: u32 = 1 << 1;
const STS_PCD: u32 = 1 << 2;
const STS_HSE: u32 = 1 << 4;
const STS_HCHALTED: u32 = 1 << 12;
const STS_ACK_MASK: u32 = 0x3F;

// PORTSC-Bits
const PORTSC_CCS: u32 = 1 << 0;
const PORTSC_CSC: u32 = 1 << 1;
const PORTSC_PED: u32 = 1 << 2;
const PORTSC_PEC: u32 = 1 << 3;
const PORTSC_OCC: u32 = 1 << 5;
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

// Offsets innerhalb der 4-KiB-ZoneDma32-Seite
const OFF_RECLAIM_QH: usize = 0x000;
const OFF_TRANSFER_QH: usize = 0x040;
const OFF_QTDS: usize = 0x080;
const MAX_QTDS: usize = 8;
const OFF_SETUP_BUF: usize = 0x200;
const OFF_DATA_BUF: usize = 0x400;
const MAX_DATA_BUF: usize = 1024;

/// EHCI Queue Head (`32-Byte`-ausgerichtet, auf `64 B` für Cacheline-Trennung gepolstert).
#[repr(C, align(32))]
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
    /// Overlay: 5 Seitenzeiger (`buffer[0..5]`).
    pub buffer: [u32; 5],
    /// Padding auf exakt `64` Bytes (Cacheline).
    pub _pad: [u32; 4],
}

/// EHCI Queue Element Transfer Descriptor (`32 Bytes`, `32-Byte`-ausgerichtet).
#[repr(C, align(32))]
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
}

const _: () = {
    assert!(core::mem::size_of::<EhciQh>() == 64);
    assert!(core::mem::align_of::<EhciQh>() == 32);
    assert!(core::mem::size_of::<EhciQtd>() == 32);
    assert!(core::mem::align_of::<EhciQtd>() == 32);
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

/// Führt den `EECP`/`USBLEGSUP`-BIOS-to-OS-Handoff über den PCI-Konfigurationsraum aus.
pub fn handoff_bios_legacy(
    pci: &mut dyn PciConfigBus,
    bus: u8,
    dev: u8,
    func: u8,
    eecp_offset: u8,
    plat: &mut dyn HalPlatform,
) {
    let mut offset = eecp_offset;
    let mut guard = 0usize;
    while (0x40..=0xFC).contains(&offset) && guard < 16 {
        guard += 1;
        let reg = pci.read_u32(bus, dev, func, offset & 0xFC);
        let cap_id = (reg & 0xFF) as u8;
        if cap_id == USBLEGSUP_CAP_ID {
            if (reg & USBLEGSUP_BIOS_OWNED) != 0 {
                pci.write_u32(bus, dev, func, offset & 0xFC, reg | USBLEGSUP_OS_OWNED);
                for _ in 0..500 {
                    let cur = pci.read_u32(bus, dev, func, offset & 0xFC);
                    if (cur & USBLEGSUP_BIOS_OWNED) == 0 {
                        break;
                    }
                    plat.stall_us(1_000);
                }
            }
            return;
        }
        offset = ((reg >> 8) & 0xFF) as u8;
    }
}

/// Aktiver EHCI-Host-Controller mit voralloziertem 4-KiB-DMA-Pool.
pub struct EhciController {
    op_base: u64,
    port_count: u8,
    companion_count: u8,
    eecp_offset: u8,
    dma_cpu: u64,
    dma_phys: u32,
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

        // 1. Laufenden Controller anhalten.
        let mut cmd = unsafe { mmio_read32(op_base + OP_USBCMD) };
        cmd &= !(CMD_RS | CMD_ASE);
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

        // 3. 1× 4-KiB-ZoneDma32-Seite allozieren und nullen.
        let dma_cpu = plat.alloc_dma_pages(1).ok_or(UsbError::DmaAllocFailed)?;
        if dma_cpu > u32::MAX as u64 {
            plat.free_pages(dma_cpu, 1);
            return Err(UsbError::DmaAllocFailed);
        }
        unsafe { core::ptr::write_bytes(dma_cpu as usize as *mut u8, 0, 4096) };
        let dma_phys = dma_cpu as u32;

        // 4. 2-QH-Ringliste initialisieren (Reclaim-Head H=1 -> Transfer-QH -> Reclaim-Head).
        let reclaim_phys = dma_phys + OFF_RECLAIM_QH as u32;
        let transfer_phys = dma_phys + OFF_TRANSFER_QH as u32;
        let reclaim_qh = (dma_cpu + OFF_RECLAIM_QH as u64) as usize as *mut EhciQh;
        let transfer_qh = (dma_cpu + OFF_TRANSFER_QH as u64) as usize as *mut EhciQh;
        unsafe {
            (*reclaim_qh).horizontal_link = transfer_phys | LINK_TYPE_QH;
            (*reclaim_qh).ep_chars = QH_H_RECLAIM;
            (*reclaim_qh).next_qtd = LINK_TERMINATE;
            (*reclaim_qh).alt_next_qtd = LINK_TERMINATE;
            (*reclaim_qh).token = QTD_STATUS_HALTED;

            (*transfer_qh).horizontal_link = reclaim_phys | LINK_TYPE_QH;
            (*transfer_qh).ep_chars = 0;
            (*transfer_qh).next_qtd = LINK_TERMINATE;
            (*transfer_qh).alt_next_qtd = LINK_TERMINATE;
            (*transfer_qh).token = QTD_STATUS_HALTED;
            cache_flush_range(dma_cpu, 4096);
        }

        // 5. Register programmieren (CTRLDSSEGMENT = 0 für reine 32-Bit-DMA-Adressen).
        unsafe {
            mmio_write32(op_base + OP_CTRLDSSEGMENT, 0);
            mmio_write32(op_base + OP_USBINTR, 0);
            mmio_write32(op_base + OP_USBSTS, STS_ACK_MASK);
            mmio_write32(op_base + OP_ASYNCLISTADDR, reclaim_phys);
            mmio_write32(
                op_base + OP_USBCMD,
                CMD_INT_THRESHOLD_8MF | CMD_RS | CMD_ASE,
            );
            mmio_write32(op_base + OP_CONFIGFLAG, 1);
        }
        plat.stall_us(20_000);

        Ok(Self {
            op_base,
            port_count,
            companion_count,
            eecp_offset,
            dma_cpu,
            dma_phys,
        })
    }

    /// PCI-Extended-Capabilities-Offset (`EECP`) für den BIOS-Handoff.
    pub const fn eecp_offset(&self) -> u8 {
        self.eecp_offset
    }

    /// Anzahl der Companion-Controller (`HCSPARAMS.N_CC`).
    pub const fn companion_count(&self) -> u8 {
        self.companion_count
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

        // 50-ms-Port-Reset (PortEnable dabei löschen).
        let reset_val = (portsc & !(PORTSC_RWC_MASK | PORTSC_PED)) | PORTSC_PR;
        unsafe { mmio_write32(addr, reset_val) };
        plat.stall_us(50_000);

        let clear_reset = (unsafe { mmio_read32(addr) } & !PORTSC_RWC_MASK) & !PORTSC_PR;
        unsafe { mmio_write32(addr, clear_reset) };

        let mut after = 0u32;
        for _ in 0..20 {
            plat.stall_us(1_000);
            after = unsafe { mmio_read32(addr) };
            if (after & PORTSC_PR) == 0 {
                break;
            }
        }
        if (after & PORTSC_PR) != 0 {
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
        _port: u8,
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
                    alt_next_qtd: LINK_TERMINATE,
                    token: build_qtd_token(pid, true, xfer_len as u16, false),
                    buffer: [data_phys, 0, 0, 0, 0],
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
            };
        }
        let qtd_count = idx + 1;
        let _ = qtd_count;

        let eps_bits = match speed {
            UsbSpeed::Low => QH_EPS_LOW,
            UsbSpeed::Full => QH_EPS_FULL,
            UsbSpeed::High | UsbSpeed::Super => QH_EPS_HIGH,
        };
        let mut ep_chars = (dev_addr as u32 & 0x7F)
            | eps_bits
            | QH_DTC
            | ((max_packet0 as u32 & 0x7FF) << 16)
            | (4 << 28);
        if !matches!(speed, UsbSpeed::High | UsbSpeed::Super) {
            ep_chars |= QH_CONTROL_EP;
        }

        let transfer_qh = (self.dma_cpu + OFF_TRANSFER_QH as u64) as usize as *mut EhciQh;
        unsafe {
            (*transfer_qh).ep_chars = ep_chars;
            (*transfer_qh).ep_caps = 1 << 30; // Mult = 1
            (*transfer_qh).current_qtd = 0;
            (*transfer_qh).alt_next_qtd = LINK_TERMINATE;
            (*transfer_qh).token = 0;
            (*transfer_qh).next_qtd = self.qtd_phys(0);
            cache_flush_range(self.dma_cpu, 4096);
        }

        // Auf Abschluss der Status-qTD warten.
        let mut completed = false;
        let mut err_token = 0u32;
        for _ in 0..500 {
            memory_barrier();
            unsafe { cache_flush_range(self.dma_cpu + OFF_QTDS as u64, MAX_QTDS * 32) };
            let st_tok = unsafe { core::ptr::read_volatile(&(*status_qtd).token) };
            let se_tok = unsafe { core::ptr::read_volatile(&(*setup_qtd).token) };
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

        // Transfer-QH wieder entkoppeln.
        unsafe {
            (*transfer_qh).next_qtd = LINK_TERMINATE;
            (*transfer_qh).token = QTD_STATUS_HALTED;
            cache_flush_range(self.dma_cpu + OFF_TRANSFER_QH as u64, 64);
        }

        if !completed {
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

    fn ack_interrupts(&mut self) -> u32 {
        let sts = unsafe { mmio_read32(self.op_base + OP_USBSTS) };
        let ack = sts & (STS_USBINT | STS_USBERRINT | STS_PCD | STS_HSE);
        if ack != 0 {
            unsafe { mmio_write32(self.op_base + OP_USBSTS, ack) };
        }
        sts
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

    #[test]
    fn ehci_qtd_token_encodes_fields() {
        let tok = build_qtd_token(QTD_PID_IN, true, 18, true);
        assert_ne!(tok & QTD_STATUS_ACTIVE, 0);
        assert_ne!(tok & QTD_PID_IN, 0);
        assert_ne!(tok & QTD_TOGGLE, 0);
        assert_ne!(tok & QTD_IOC, 0);
        assert_eq!((tok >> 16) & 0x7FFF, 18);
    }
}
