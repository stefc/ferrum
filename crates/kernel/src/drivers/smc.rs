//! Strikt **Read-Only** Apple-SMC-Treiber (`Ports 0x300` / `0x304`, `[UX-04]`, Backlog §14).
//!
//! Sicherheitsvertrag:
//! - Sendet **ausschließlich** `SMC_CMD_READ_KEY` (`0x10`) — niemals `0x11` (`Write Key`)!
//! - Timeout strikt begrenzt (`<= 2 ms` via `RDTSC`).
//! - Liefert Port `0x304` `0xFF` (z. B. QEMU/OVMF ohne Apple-SMC) oder läuft das erste Kommando
//!   in ein Timeout, wird der SMC dauerhaft als [`SmcPresent::No`] markiert (`0 µs` Folgekosten).

/// Apple-SMC Data-Port (`R/W`).
pub const SMC_PORT_DATA: u16 = 0x300;
/// Apple-SMC Command-/Status-Port.
pub const SMC_PORT_CMD: u16 = 0x304;
/// Ausschließlich erlaubtes Read-Key-Kommando (kein `0x11` Write!).
pub const SMC_CMD_READ_KEY: u8 = 0x10;

/// Status-Flags in Port `0x304`.
const SMC_STATUS_DATA_READY: u8 = 0x01;
const SMC_STATUS_IBF: u8 = 0x02;

/// Vorhandensein des Apple-SMC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmcPresent {
    Unknown,
    No,
    Yes,
}

/// Gecachter `1-Hz`-Snapshot der Apple-SMC- & Batterie-Telemetrie (niemals im Render-Loop lesen!).
#[derive(Clone, Copy, Debug)]
pub struct SmcSnapshot {
    pub present: SmcPresent,
    pub cpu_temp_c_x10: Option<i16>,
    pub cpu_die_temp_c_x10: Option<i16>,
    pub fan0_rpm: Option<u16>,
    pub battery_present: bool,
    pub ac_online: bool,
    pub charging: bool,
    pub charge_pct: Option<u8>,
    pub health_pct: Option<u8>,
    pub remaining_mah: Option<u16>,
    pub full_charge_mah: Option<u16>,
    pub design_cap_mah: Option<u16>,
    pub cycles: Option<u16>,
    pub voltage_mv: Option<u16>,
    pub current_ma: Option<i16>,
    pub intel_dts_temp_c: Option<i16>,
}

impl Default for SmcSnapshot {
    fn default() -> Self {
        Self::empty()
    }
}

impl SmcSnapshot {
    pub const fn empty() -> Self {
        Self {
            present: SmcPresent::Unknown,
            cpu_temp_c_x10: None,
            cpu_die_temp_c_x10: None,
            fan0_rpm: None,
            battery_present: false,
            ac_online: true,
            charging: false,
            charge_pct: None,
            health_pct: None,
            remaining_mah: None,
            full_charge_mah: None,
            design_cap_mah: None,
            cycles: None,
            voltage_mv: None,
            current_ma: None,
            intel_dts_temp_c: None,
        }
    }
}

/// Port-I/O-Abstraktion für Host-Tests (`MockSmcPorts`) und Bare-Metal (`X86SmcPorts`).
pub trait SmcPortIo {
    fn inb(&mut self, port: u16) -> u8;
    fn outb(&mut self, port: u16, val: u8);
    fn read_tsc(&self) -> u64;
}

/// Bare-Metal-`x86_64`-Port-I/O für Apple-SMC (`0x300`/`0x304`).
pub struct X86SmcPorts;

impl SmcPortIo for X86SmcPorts {
    #[inline]
    fn inb(&mut self, port: u16) -> u8 {
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        unsafe {
            let v: u8;
            core::arch::asm!(
                "in al, dx",
                out("al") v,
                in("dx") port,
                options(nomem, nostack, preserves_flags)
            );
            v
        }
        #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
        {
            let _ = port;
            0xFF
        }
    }

    #[inline]
    fn outb(&mut self, port: u16, val: u8) {
        #[cfg(all(target_arch = "x86_64", target_os = "none"))]
        unsafe {
            core::arch::asm!(
                "out dx, al",
                in("dx") port,
                in("al") val,
                options(nomem, nostack, preserves_flags)
            );
        }
        #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
        {
            let _ = (port, val);
        }
    }

    #[inline]
    fn read_tsc(&self) -> u64 {
        crate::platform::read_tsc()
    }
}

fn wait_ibf_clear<P: SmcPortIo>(io: &mut P, timeout_ticks: u64) -> bool {
    let start = io.read_tsc();
    for _ in 0..50_000 {
        let st = io.inb(SMC_PORT_CMD);
        if st == 0xFF {
            return false;
        }
        if (st & SMC_STATUS_IBF) == 0 {
            return true;
        }
        if timeout_ticks > 0 && io.read_tsc().wrapping_sub(start) >= timeout_ticks {
            return false;
        }
        core::hint::spin_loop();
    }
    false
}

fn wait_obf_ready<P: SmcPortIo>(io: &mut P, timeout_ticks: u64) -> bool {
    let start = io.read_tsc();
    for _ in 0..50_000 {
        let st = io.inb(SMC_PORT_CMD);
        if st == 0xFF {
            return false;
        }
        if (st & SMC_STATUS_DATA_READY) != 0 {
            return true;
        }
        if timeout_ticks > 0 && io.read_tsc().wrapping_sub(start) >= timeout_ticks {
            return false;
        }
        core::hint::spin_loop();
    }
    false
}

/// Liest genau `out.len()` Bytes eines 4-Zeichen-Apple-SMC-Keys rein lesend (`0x10`).
pub fn read_smc_key<P: SmcPortIo>(io: &mut P, key: [u8; 4], out: &mut [u8], tsc_hz: u64) -> bool {
    // Sofortiger Abbruch ohne jedes Polling, wenn kein SMC vorhanden ist (0xFF).
    if io.inb(SMC_PORT_CMD) == 0xFF {
        return false;
    }
    let timeout_ticks = if tsc_hz > 0 { tsc_hz / 500 } else { 0 }; // max. 2 ms
    if !wait_ibf_clear(io, timeout_ticks) {
        return false;
    }
    io.outb(SMC_PORT_CMD, SMC_CMD_READ_KEY);
    for b in key {
        if !wait_ibf_clear(io, timeout_ticks) {
            return false;
        }
        io.outb(SMC_PORT_DATA, b);
    }
    if !wait_ibf_clear(io, timeout_ticks) {
        return false;
    }
    io.outb(SMC_PORT_DATA, out.len() as u8);
    for slot in out.iter_mut() {
        if !wait_obf_ready(io, timeout_ticks) {
            return false;
        }
        *slot = io.inb(SMC_PORT_DATA);
    }
    true
}

/// Dekodiert einen SMC-`sp78`-Festkommawert (Grad Celsius × 10).
#[inline]
pub fn decode_sp78_x10(b: [u8; 2]) -> i16 {
    let raw = i16::from_be_bytes(b);
    ((raw as i32 * 10) / 256) as i16
}

/// Dekodiert einen SMC-`fpe2`-Wert (Umdrehungen pro Minute).
#[inline]
pub fn decode_fpe2_rpm(b: [u8; 2]) -> u16 {
    u16::from_be_bytes(b) >> 2
}

/// Liest die optionale digitale Intel-CPU-Kerntemperatur über `CPUID.06H:EAX[0]`-geprüftes
/// `IA32_THERM_STATUS` (`0x19C`) / `IA32_TEMPERATURE_TARGET` (`0x1A2`).
pub fn read_intel_dts_temp_c() -> Option<i16> {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    {
        let max_leaf = core::arch::x86_64::__cpuid(0).eax;
        if max_leaf < 6 {
            return None;
        }
        let eax6 = core::arch::x86_64::__cpuid(6).eax;
        if (eax6 & 1) == 0 {
            return None;
        }
        let read_msr = |msr: u32| -> u64 {
            let lo: u32;
            let hi: u32;
            unsafe {
                core::arch::asm!(
                    "rdmsr",
                    in("ecx") msr,
                    out("eax") lo,
                    out("edx") hi,
                    options(nomem, nostack, preserves_flags)
                );
            }
            ((hi as u64) << 32) | (lo as u64)
        };
        let status = read_msr(0x19C);
        if (status & (1 << 31)) == 0 {
            return None;
        }
        let readout = ((status >> 16) & 0x7F) as i16;
        let tj_max = ((read_msr(0x1A2) >> 16) & 0xFF) as i16;
        let base_tj = if tj_max > 50 { tj_max } else { 100 };
        Some(base_tj.saturating_sub(readout))
    }
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    {
        None
    }
}

/// Aktualisiert einen gecachten [`SmcSnapshot`] (strikt Read-Only, `0 µs` nach `SmcPresent::No`).
pub fn poll_smc_snapshot<P: SmcPortIo>(
    prev: &mut SmcSnapshot,
    io: &mut P,
    tsc_hz: u64,
) -> SmcSnapshot {
    if prev.present == SmcPresent::No {
        prev.intel_dts_temp_c = read_intel_dts_temp_c();
        return *prev;
    }
    if io.inb(SMC_PORT_CMD) == 0xFF {
        prev.present = SmcPresent::No;
        prev.battery_present = false;
        prev.ac_online = true;
        prev.intel_dts_temp_c = read_intel_dts_temp_c();
        return *prev;
    }

    let mut snap = SmcSnapshot::empty();
    let mut b1 = [0u8; 1];
    let mut b2 = [0u8; 2];

    if !read_smc_key(io, *b"BATP", &mut b1, tsc_hz) {
        prev.present = SmcPresent::No;
        prev.battery_present = false;
        prev.ac_online = true;
        prev.intel_dts_temp_c = read_intel_dts_temp_c();
        return *prev;
    }
    snap.present = SmcPresent::Yes;
    snap.battery_present = b1[0] != 0;

    if read_smc_key(io, *b"ACIN", &mut b1, tsc_hz) {
        snap.ac_online = b1[0] != 0;
    } else {
        snap.ac_online = true;
    }
    if read_smc_key(io, *b"TC0P", &mut b2, tsc_hz) {
        snap.cpu_temp_c_x10 = Some(decode_sp78_x10(b2));
    }
    if read_smc_key(io, *b"TC0D", &mut b2, tsc_hz) {
        snap.cpu_die_temp_c_x10 = Some(decode_sp78_x10(b2));
    }
    if read_smc_key(io, *b"F0Ac", &mut b2, tsc_hz) {
        snap.fan0_rpm = Some(decode_fpe2_rpm(b2));
    }
    if snap.battery_present {
        if read_smc_key(io, *b"B0AC", &mut b2, tsc_hz) {
            let cur = i16::from_le_bytes(b2);
            snap.current_ma = Some(cur);
            snap.charging = cur > 0 && snap.ac_online;
        }
        if read_smc_key(io, *b"B0RM", &mut b2, tsc_hz) {
            snap.remaining_mah = Some(u16::from_le_bytes(b2));
        }
        if read_smc_key(io, *b"B0FC", &mut b2, tsc_hz) {
            snap.full_charge_mah = Some(u16::from_le_bytes(b2));
        }
        if read_smc_key(io, *b"B0DC", &mut b2, tsc_hz) {
            snap.design_cap_mah = Some(u16::from_le_bytes(b2));
        }
        if read_smc_key(io, *b"B0CT", &mut b2, tsc_hz) {
            snap.cycles = Some(u16::from_le_bytes(b2));
        }
        if read_smc_key(io, *b"B0AV", &mut b2, tsc_hz) {
            snap.voltage_mv = Some(u16::from_le_bytes(b2));
        }
        if let (Some(rm), Some(fc)) = (snap.remaining_mah, snap.full_charge_mah) {
            if fc > 0 {
                snap.charge_pct = Some(((rm as u32 * 100) / fc as u32).min(100) as u8);
            }
        }
        if let (Some(fc), Some(dc)) = (snap.full_charge_mah, snap.design_cap_mah) {
            if dc > 0 {
                snap.health_pct = Some(((fc as u32 * 100) / dc as u32).min(150) as u8);
            }
        }
    }
    snap.intel_dts_temp_c = read_intel_dts_temp_c();
    *prev = snap;
    snap
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockSmcPorts {
        inb_count: usize,
        outb_count: usize,
        status_byte: u8,
    }

    impl SmcPortIo for MockSmcPorts {
        fn inb(&mut self, _port: u16) -> u8 {
            self.inb_count += 1;
            self.status_byte
        }

        fn outb(&mut self, _port: u16, _val: u8) {
            self.outb_count += 1;
        }

        fn read_tsc(&self) -> u64 {
            0
        }
    }

    #[test]
    fn smc_probe_aborts_instantly_when_port_returns_0xff() {
        let mut snap = SmcSnapshot::empty();
        let mut mock = MockSmcPorts {
            inb_count: 0,
            outb_count: 0,
            status_byte: 0xFF,
        };
        let res = poll_smc_snapshot(&mut snap, &mut mock, 3_000_000_000);
        assert_eq!(res.present, SmcPresent::No);
        assert!(!res.battery_present);
        assert!(res.ac_online);
        assert_eq!(
            mock.outb_count, 0,
            "bei 0xFF darf nichts geschrieben werden"
        );
        assert_eq!(
            mock.inb_count, 1,
            "sofortiger Abbruch nach erstem 0xFF-Read"
        );

        // Zweiter Aufruf berührt keinen einzigen I/O-Port mehr!
        let _ = poll_smc_snapshot(&mut snap, &mut mock, 3_000_000_000);
        assert_eq!(mock.inb_count, 1);

        // Festkomma-Dekodierung prüfen (52.5 C -> 525, 2400 RPM).
        assert_eq!(decode_sp78_x10([52, 128]), 525);
        assert_eq!(decode_fpe2_rpm([0x25, 0x80]), 2400);
    }
}
