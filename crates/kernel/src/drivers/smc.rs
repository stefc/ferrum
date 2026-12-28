//! Strikt **Read-Only** Apple-SMC-Treiber (`Ports 0x300` / `0x304`, `[UX-04]`, Backlog §14).
//!
//! Sicherheitsvertrag:
//! - Sendet **ausschließlich** `SMC_CMD_READ_KEY` (`0x10`) — niemals `0x11` (`Write Key`)!
//! - Wartet vor und nach jedem Key sauber auf SMC-IDLE (`OBF=0 && IBF=0 && BUSY=0`), nutzt
//!   `16 µs`-LPC-Settle-Pacing zwischen `outb`/`inb`-Schritten (analog `APPLESMC_MIN_WAIT`),
//!   prüft `SMC_STATUS_CMD_ACCEPTED` (`0x04`) nach `0x10` und jedem Key-Byte und sperrt Keys,
//!   die einmal erfolgreich geantwortet haben, niemals dauerhaft (`succeeded_keys_mask`).
//! - Liefert Port `0x304` `0xFF` (z. B. QEMU/OVMF ohne Apple-SMC) oder antwortet kein
//!   einziger Basis-Key, wird der SMC dauerhaft als [`SmcPresent::No`] markiert (`0 µs` Folgekosten).

/// Apple-SMC Data-Port (`R/W`).
pub const SMC_PORT_DATA: u16 = 0x300;
/// Apple-SMC Command-/Status-Port.
pub const SMC_PORT_CMD: u16 = 0x304;
/// Ausschließlich erlaubtes Read-Key-Kommando (kein `0x11` Write!).
pub const SMC_CMD_READ_KEY: u8 = 0x10;

/// Status-Flags in Port `0x304`.
const SMC_STATUS_DATA_READY: u8 = 0x01;
const SMC_STATUS_IBF: u8 = 0x02;
const SMC_STATUS_CMD_ACCEPTED: u8 = 0x04;

/// Vorhandensein des Apple-SMC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmcPresent {
    Unknown,
    No,
    Yes,
}

/// Ergebnis eines einzelnen SMC-Key-Leseversuchs (trennt explizite Ablehnung von Timeout).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SmcReadStatus {
    Ok,
    /// SMC lehnte den Key explizit ab (`CMD_ACCEPTED == 0 && IBF == 0 && DATA_READY == 0`).
    Rejected,
    /// Transientes Timeout (z. B. langsamer H8S-SMC beim ersten SMBus-Poll).
    Timeout,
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
    /// Rohwerte der Batterie-/Netzteil-Flag-Keys für 1-Loop-Hardware-Diagnose.
    pub raw_batp: Option<u8>,
    pub raw_bbin: Option<u8>,
    pub raw_bnum: Option<u8>,
    pub raw_acin: Option<u8>,
    pub raw_bsin: Option<u8>,
    /// Anzahl durchgeführter Polls (verhindert voreiliges Blacklisting bei erstem Timeout).
    pub poll_count: u8,
    /// Einmal erkannte `B0*`-Endianness (`Some(true)` = Big-Endian, `Some(false)` = Little-Endian).
    pub b0_big_endian: Option<bool>,
    /// Bitmaske bereits einmal erfolgreich gelesener SMC-Keys (werden niemals geblacklistet).
    pub succeeded_keys_mask: u32,
    /// Bitmaske einmalig abgelehnter Keys (erst beim 2. Reject dauerhaft in `failed_keys_mask`).
    pub reject_seen_mask: u32,
    /// Bitmaske nicht unterstützter SMC-Keys dieses MacBook-Modells (`1` = dauerhaft überspringen).
    pub failed_keys_mask: u32,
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
            raw_batp: None,
            raw_bbin: None,
            raw_bnum: None,
            raw_acin: None,
            raw_bsin: None,
            poll_count: 0,
            b0_big_endian: None,
            succeeded_keys_mask: 0,
            reject_seen_mask: 0,
            failed_keys_mask: 0,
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

/// Kurze TSC-basierte Wartezeit in Mikrosekunden (entlastet den langsamen H8S/2117-LPC-Bus).
#[inline]
fn tsc_delay_us<P: SmcPortIo>(io: &P, tsc_hz: u64, us: u64) {
    if tsc_hz == 0 || us == 0 {
        return;
    }
    let ticks = ((tsc_hz as u128 * us as u128) / 1_000_000).max(1) as u64;
    let start = io.read_tsc();
    while io.read_tsc().wrapping_sub(start) < ticks {
        core::hint::spin_loop();
    }
}

/// Wartet, bis der Apple-SMC sauber im IDLE-Zustand (`OBF=0, IBF=0, BUSY=0`) ist, und leert
/// eventuell noch anstehende Ausgabebytes. Verhindert, dass ein Folge-Key das noch aktive
/// `CMD_ACCEPTED (0x04)` des Vorgänger-Keys als Bestätigung seines eigenen `0x10` fehlinterpretiert.
fn wait_smc_idle<P: SmcPortIo>(io: &mut P, tsc_hz: u64, max_us: u64) -> bool {
    let start = io.read_tsc();
    let timeout_ticks = if tsc_hz > 0 {
        ((tsc_hz as u128 * max_us as u128) / 1_000_000) as u64
    } else {
        0
    };
    for iter in 0..256usize {
        let st = io.inb(SMC_PORT_CMD);
        if st == 0xFF {
            return false;
        }
        if (st & SMC_STATUS_DATA_READY) != 0 {
            let _ = io.inb(SMC_PORT_DATA);
            tsc_delay_us(io, tsc_hz, 16);
            continue;
        }
        if (st & (SMC_STATUS_IBF | SMC_STATUS_CMD_ACCEPTED)) == 0 {
            tsc_delay_us(io, tsc_hz, 20);
            return true;
        }
        if timeout_ticks > 0 && io.read_tsc().wrapping_sub(start) >= timeout_ticks {
            break;
        }
        if tsc_hz == 0 && iter >= 64 {
            break;
        }
        tsc_delay_us(io, tsc_hz, 16);
    }
    io.inb(SMC_PORT_CMD) != 0xFF
}

/// Sendet ein SMC-Kommando (`0x10`) an `0x304` und wartet mit `16 µs`-Pacing auf `IBF=0 && BUSY=1`
/// (inkl. einmaligem Re-Send, falls der SMC beim ersten Versuch noch im Epilog war).
fn send_smc_cmd<P: SmcPortIo>(io: &mut P, cmd: u8, tsc_hz: u64, timeout_ticks: u64) -> bool {
    let retry_ticks = if tsc_hz > 0 { tsc_hz / 2_000 } else { 0 };
    for attempt in 0..2u8 {
        io.outb(SMC_PORT_CMD, cmd);
        tsc_delay_us(io, tsc_hz, 16);
        let start = io.read_tsc();
        for iter in 0..4_096usize {
            let st = io.inb(SMC_PORT_CMD);
            if st == 0xFF {
                return false;
            }
            if (st & (SMC_STATUS_IBF | SMC_STATUS_CMD_ACCEPTED)) == SMC_STATUS_CMD_ACCEPTED {
                return true;
            }
            let elapsed = io.read_tsc().wrapping_sub(start);
            if attempt == 0
                && (st & (SMC_STATUS_DATA_READY | SMC_STATUS_IBF | SMC_STATUS_CMD_ACCEPTED)) == 0
                && ((retry_ticks > 0 && elapsed >= retry_ticks) || (retry_ticks == 0 && iter >= 32))
            {
                break;
            }
            if timeout_ticks > 0 && elapsed >= timeout_ticks {
                return false;
            }
            tsc_delay_us(io, tsc_hz, 16);
        }
    }
    false
}

/// Sendet ein Key-Byte an `0x300` und wartet mit `16 µs`-Pacing auf `IBF=0 && BUSY=1`.
fn send_smc_data<P: SmcPortIo>(
    io: &mut P,
    byte: u8,
    tsc_hz: u64,
    timeout_ticks: u64,
    reject_grace_ticks: u64,
) -> SmcReadStatus {
    io.outb(SMC_PORT_DATA, byte);
    tsc_delay_us(io, tsc_hz, 16);
    let start = io.read_tsc();
    for iter in 0..4_096usize {
        let st = io.inb(SMC_PORT_CMD);
        if st == 0xFF {
            return SmcReadStatus::Timeout;
        }
        if (st & (SMC_STATUS_IBF | SMC_STATUS_CMD_ACCEPTED)) == SMC_STATUS_CMD_ACCEPTED {
            return SmcReadStatus::Ok;
        }
        let elapsed = io.read_tsc().wrapping_sub(start);
        if iter >= 32
            && (reject_grace_ticks == 0 || elapsed >= reject_grace_ticks)
            && (st & (SMC_STATUS_CMD_ACCEPTED | SMC_STATUS_IBF)) == 0
        {
            return SmcReadStatus::Rejected;
        }
        if timeout_ticks > 0 && elapsed >= timeout_ticks {
            return SmcReadStatus::Timeout;
        }
        tsc_delay_us(io, tsc_hz, 16);
    }
    SmcReadStatus::Timeout
}

fn wait_obf_ready_status<P: SmcPortIo>(
    io: &mut P,
    tsc_hz: u64,
    timeout_ticks: u64,
    reject_grace_ticks: u64,
) -> SmcReadStatus {
    let start = io.read_tsc();
    for iter in 0..4_096usize {
        let st = io.inb(SMC_PORT_CMD);
        if st == 0xFF {
            return SmcReadStatus::Timeout;
        }
        if (st & SMC_STATUS_DATA_READY) != 0 {
            return SmcReadStatus::Ok;
        }
        let elapsed = io.read_tsc().wrapping_sub(start);
        // Erst nach Ablauf der Grace-Zeit (>= 500 µs bzw. >= 32 Iterationen) als explizite
        // SMC-Ablehnung (`CMD_ACCEPTED == 0 && IBF == 0`) werten — verhindert Fehl-Abbrüche
        // beim langsameren Renesas-H8S-SMC im A1181 (`MacBook5,2`).
        if iter >= 32
            && (reject_grace_ticks == 0 || elapsed >= reject_grace_ticks)
            && (st & (SMC_STATUS_CMD_ACCEPTED | SMC_STATUS_IBF)) == 0
        {
            return SmcReadStatus::Rejected;
        }
        if timeout_ticks > 0 && elapsed >= timeout_ticks {
            return SmcReadStatus::Timeout;
        }
        tsc_delay_us(io, tsc_hz, 16);
    }
    SmcReadStatus::Timeout
}

fn read_smc_key_status<P: SmcPortIo>(
    io: &mut P,
    key: [u8; 4],
    out: &mut [u8],
    tsc_hz: u64,
) -> SmcReadStatus {
    if io.inb(SMC_PORT_CMD) == 0xFF {
        return SmcReadStatus::Timeout;
    }
    // Vor jedem Key auf sauberen IDLE-Zustand (`OBF=0, IBF=0, BUSY=0`) warten!
    if !wait_smc_idle(io, tsc_hz, 2_000) {
        return SmcReadStatus::Timeout;
    }

    // 16-ms-Timeout pro Schritt (kompatibel mit H8S/2117-SMBus-Reads auf A1181) + 500-µs-Reject-Grace.
    let timeout_ticks = if tsc_hz > 0 { tsc_hz / 62 } else { 0 };
    let reject_grace_ticks = if tsc_hz > 0 { tsc_hz / 2_000 } else { 0 };

    if !send_smc_cmd(io, SMC_CMD_READ_KEY, tsc_hz, timeout_ticks) {
        let _ = wait_smc_idle(io, tsc_hz, 2_000);
        return SmcReadStatus::Timeout;
    }
    for b in key {
        match send_smc_data(io, b, tsc_hz, timeout_ticks, reject_grace_ticks) {
            SmcReadStatus::Ok => {}
            err => {
                let _ = wait_smc_idle(io, tsc_hz, 2_000);
                return err;
            }
        }
    }
    io.outb(SMC_PORT_DATA, out.len() as u8);
    tsc_delay_us(io, tsc_hz, 16);
    for slot in out.iter_mut() {
        match wait_obf_ready_status(io, tsc_hz, timeout_ticks, reject_grace_ticks) {
            SmcReadStatus::Ok => {
                *slot = io.inb(SMC_PORT_DATA);
                tsc_delay_us(io, tsc_hz, 16);
            }
            err => {
                let _ = wait_smc_idle(io, tsc_hz, 2_000);
                return err;
            }
        }
    }
    // Nach dem letzten Datenbyte auf IDLE (`0x00`) warten, damit der Folge-Key sauber startet.
    let _ = wait_smc_idle(io, tsc_hz, 2_000);
    SmcReadStatus::Ok
}

/// Liest genau `out.len()` Bytes eines 4-Zeichen-Apple-SMC-Keys rein lesend (`0x10`).
#[allow(dead_code)]
pub fn read_smc_key<P: SmcPortIo>(io: &mut P, key: [u8; 4], out: &mut [u8], tsc_hz: u64) -> bool {
    read_smc_key_status(io, key, out, tsc_hz) == SmcReadStatus::Ok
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

/// Dekodiert 16-Bit-`B0*`-Werte anhand der erkannten Endianness (LE-SMBus vs. BE-`ui16`).
#[inline]
fn decode_u16_b0(b: [u8; 2], big_endian: bool) -> u16 {
    if big_endian {
        u16::from_be_bytes(b)
    } else {
        u16::from_le_bytes(b)
    }
}

#[inline]
fn decode_i16_b0(b: [u8; 2], big_endian: bool) -> i16 {
    if big_endian {
        i16::from_be_bytes(b)
    } else {
        i16::from_le_bytes(b)
    }
}

/// Dekodiert `BRSC` (Battery Remaining State of Charge, `ui16`, 0..=100 %) unabhängig von
/// Big-/Little-Endian oder 8.8-Festkomma im High-Byte.
#[inline]
fn decode_brsc_pct(b: [u8; 2]) -> Option<u8> {
    let be = u16::from_be_bytes(b);
    let le = u16::from_le_bytes(b);
    if be <= 100 {
        Some(be as u8)
    } else if le <= 100 {
        Some(le as u8)
    } else if (be >> 8) <= 100 {
        Some((be >> 8) as u8)
    } else {
        None
    }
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

    let mut snap = *prev;
    let poll_num = prev.poll_count.saturating_add(1);
    snap.poll_count = poll_num;
    let mut succeeded_mask = prev.succeeded_keys_mask;
    let mut reject_seen = prev.reject_seen_mask;
    let mut failed_mask = prev.failed_keys_mask & !succeeded_mask;
    let mut b1 = [0u8; 1];
    let mut b2 = [0u8; 2];

    let mut try_key = |bit: u8, key: [u8; 4], buf: &mut [u8]| -> bool {
        let mask_bit = 1u32 << bit;
        if (failed_mask & mask_bit) != 0 {
            return false;
        }
        match read_smc_key_status(io, key, buf, tsc_hz) {
            SmcReadStatus::Ok => {
                succeeded_mask |= mask_bit;
                reject_seen &= !mask_bit;
                true
            }
            SmcReadStatus::Rejected => {
                // Einmal erfolgreich gelesene Keys niemals sperren; ansonsten erst beim 2. Reject!
                if (succeeded_mask & mask_bit) == 0 {
                    if (reject_seen & mask_bit) != 0 {
                        failed_mask |= mask_bit;
                    } else {
                        reject_seen |= mask_bit;
                    }
                }
                false
            }
            SmcReadStatus::Timeout => {
                // Einmal erfolgreich gelesene Keys niemals sperren; sonst erst ab Poll 3.
                if (succeeded_mask & mask_bit) == 0 && poll_num >= 3 {
                    failed_mask |= mask_bit;
                }
                false
            }
        }
    };

    // Alle Batterie-/Netzteil-Präsenz-Keys unabhängig abfragen (`BATP == 0` bei Netzteil darf
    // niemals `BBIN`/`BNum` kurzschließen!).
    let mut any_ok = false;
    if try_key(0, *b"BATP", &mut b1) {
        snap.raw_batp = Some(b1[0]);
        any_ok = true;
    }
    if try_key(1, *b"BBIN", &mut b1) {
        snap.raw_bbin = Some(b1[0]);
        any_ok = true;
    }
    if try_key(2, *b"ACIN", &mut b1) {
        snap.raw_acin = Some(b1[0]);
        any_ok = true;
    }
    if try_key(12, *b"BNum", &mut b1) {
        snap.raw_bnum = Some(b1[0]);
        any_ok = true;
    }
    if try_key(13, *b"BSIn", &mut b1) {
        snap.raw_bsin = Some(b1[0]);
        any_ok = true;
    }

    if try_key(3, *b"TC0P", &mut b2) {
        snap.cpu_temp_c_x10 = Some(decode_sp78_x10(b2));
        any_ok = true;
    }
    if try_key(4, *b"TC0D", &mut b2) {
        snap.cpu_die_temp_c_x10 = Some(decode_sp78_x10(b2));
        any_ok = true;
    }
    if try_key(5, *b"F0Ac", &mut b2) {
        snap.fan0_rpm = Some(decode_fpe2_rpm(b2));
        any_ok = true;
    }

    if prev.present == SmcPresent::Unknown && !any_ok {
        prev.present = SmcPresent::No;
        prev.battery_present = false;
        prev.ac_online = true;
        prev.failed_keys_mask = failed_mask;
        prev.intel_dts_temp_c = read_intel_dts_temp_c();
        return *prev;
    }
    snap.present = SmcPresent::Yes;

    // Netzteilstatus (`ACIN` -> `BSIn[1]` -> `!BATP`).
    snap.ac_online = if let Some(acin) = snap.raw_acin {
        acin != 0
    } else if let Some(bsin) = snap.raw_bsin {
        (bsin & 0x02) != 0
    } else if let Some(batp) = snap.raw_batp {
        batp == 0
    } else {
        true
    };

    // Batterie-Präsenz: installiert (`BBIN`/`BNum`/`BSIn[6]`), im Akkubetrieb (`BATP` / `!ac_online`).
    let mut bat_present = snap.raw_bbin.is_some_and(|v| v != 0)
        || snap.raw_bnum.is_some_and(|v| v > 0)
        || snap.raw_batp.is_some_and(|v| v != 0)
        || snap.raw_bsin.is_some_and(|v| (v & 0x40) != 0)
        || !snap.ac_online;

    // Direkter Plausibilitäts-Probe auf `B0AV`/`B0FC`, falls alle Flag-Keys fehlen/0 lieferten.
    let mut b0av_raw: Option<[u8; 2]> = None;
    let mut b0_be = snap.b0_big_endian.unwrap_or(false);

    if try_key(11, *b"B0AV", &mut b2) {
        b0av_raw = Some(b2);
        let le_v = u16::from_le_bytes(b2);
        let be_v = u16::from_be_bytes(b2);
        if (5_000..=20_000).contains(&le_v) && !(5_000..=20_000).contains(&be_v) {
            b0_be = false;
            snap.b0_big_endian = Some(false);
        } else if !(5_000..=20_000).contains(&le_v) && (5_000..=20_000).contains(&be_v) {
            b0_be = true;
            snap.b0_big_endian = Some(true);
        }
        let mv = decode_u16_b0(b2, b0_be);
        if mv > 0 {
            snap.voltage_mv = Some(mv);
            bat_present = true;
        }
    }

    if (bat_present || b0av_raw.is_none()) && try_key(8, *b"B0FC", &mut b2) {
        if snap.b0_big_endian.is_none() {
            let le_fc = u16::from_le_bytes(b2);
            let be_fc = u16::from_be_bytes(b2);
            if (500..=15_000).contains(&le_fc) && !(500..=15_000).contains(&be_fc) {
                b0_be = false;
                snap.b0_big_endian = Some(false);
            } else if !(500..=15_000).contains(&le_fc) && (500..=15_000).contains(&be_fc) {
                b0_be = true;
                snap.b0_big_endian = Some(true);
            }
        }
        let fc = decode_u16_b0(b2, b0_be);
        if fc > 0 {
            snap.full_charge_mah = Some(fc);
            bat_present = true;
        }
    }

    snap.battery_present = bat_present;

    if snap.battery_present {
        if try_key(6, *b"B0AC", &mut b2) {
            let cur = decode_i16_b0(b2, b0_be);
            snap.current_ma = Some(cur);
            snap.charging = cur > 0 && snap.ac_online;
        } else if let Some(bsin) = snap.raw_bsin {
            // BSIn Bit 0: 0 = charging, 1 = not charging (bei vorhandenem AC).
            snap.charging = snap.ac_online && (bsin & 0x01) == 0;
        }
        if try_key(7, *b"B0RM", &mut b2) {
            snap.remaining_mah = Some(decode_u16_b0(b2, b0_be));
        }
        if try_key(9, *b"B0DC", &mut b2) {
            snap.design_cap_mah = Some(decode_u16_b0(b2, b0_be));
        }
        if try_key(10, *b"B0CT", &mut b2) {
            snap.cycles = Some(decode_u16_b0(b2, b0_be));
        }
        if let (Some(rm), Some(fc)) = (snap.remaining_mah, snap.full_charge_mah) {
            if fc > 0 {
                snap.charge_pct = Some(((rm as u32 * 100) / fc as u32).min(100) as u8);
            }
        }
        if snap.charge_pct.is_none() && try_key(14, *b"BRSC", &mut b2) {
            snap.charge_pct = decode_brsc_pct(b2);
        }
        if let (Some(fc), Some(dc)) = (snap.full_charge_mah, snap.design_cap_mah) {
            if dc > 0 {
                snap.health_pct = Some(((fc as u32 * 100) / dc as u32).min(150) as u8);
            }
        }
    }
    snap.succeeded_keys_mask = succeeded_mask;
    snap.reject_seen_mask = reject_seen;
    snap.failed_keys_mask = failed_mask & !succeeded_mask;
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

    #[derive(Clone, Copy)]
    enum MockProfile {
        /// A1502 am Netzteil: BATP=0 (nicht auf Akku!), BBIN=1, ACIN=1, TC0D fehlt.
        A1502OnAc,
        /// A1181 auf Akku: BATP/BBIN fehlen, ACIN=0, BNum=1, B0AV=11400 mV (BE), B0RM/B0FC (BE).
        A1181OnBattery,
    }

    struct ScriptedSmcPorts {
        profile: MockProfile,
        /// Simuliert die echte H8S/2117-Epilog-Phase: nach dem letzten Datenbyte bleibt
        /// `BUSY (0x04)` noch `epilogue_busy_polls` Status-Reads aktiv, bis IDLE (`0x00`) eintritt.
        /// Ein verfrühtes `0x10` während `epilogue_busy_polls > 0` triggert einen Protokollfehler!
        epilogue_busy_polls: u8,
        cmd_active: bool,
        last_cmd: u8,
        key_buf: [u8; 4],
        key_idx: usize,
        expecting_len: bool,
        resp_queue: [u8; 2],
        resp_len: usize,
        resp_pos: usize,
        reject_active: bool,
        queried_keys: alloc::vec::Vec<[u8; 4]>,
    }

    impl ScriptedSmcPorts {
        fn new(profile: MockProfile) -> Self {
            Self {
                profile,
                epilogue_busy_polls: 0,
                cmd_active: false,
                last_cmd: 0,
                key_buf: [0; 4],
                key_idx: 0,
                expecting_len: false,
                resp_queue: [0; 2],
                resp_len: 0,
                resp_pos: 0,
                reject_active: false,
                queried_keys: alloc::vec::Vec::new(),
            }
        }
    }

    impl SmcPortIo for ScriptedSmcPorts {
        fn inb(&mut self, port: u16) -> u8 {
            if port == SMC_PORT_CMD {
                if self.reject_active {
                    0x00
                } else if self.resp_pos < self.resp_len {
                    SMC_STATUS_CMD_ACCEPTED | SMC_STATUS_DATA_READY
                } else if self.epilogue_busy_polls > 0 {
                    self.epilogue_busy_polls -= 1;
                    SMC_STATUS_CMD_ACCEPTED
                } else if self.cmd_active {
                    SMC_STATUS_CMD_ACCEPTED
                } else {
                    0x00
                }
            } else if self.resp_pos < self.resp_len {
                let b = self.resp_queue[self.resp_pos];
                self.resp_pos += 1;
                if self.resp_pos == self.resp_len {
                    self.cmd_active = false;
                    // H8S/2117 hält `0x04` nach dem letzten Byte noch kurz aktiv!
                    self.epilogue_busy_polls = 3;
                }
                b
            } else {
                0
            }
        }

        fn outb(&mut self, port: u16, val: u8) {
            if port == SMC_PORT_CMD {
                // Verfrühtes `0x10` während H8S-Epilog korrumpiert den Vorgang wie auf echtem A1181!
                if self.epilogue_busy_polls > 0 {
                    self.reject_active = true;
                    self.cmd_active = false;
                    self.epilogue_busy_polls = 0;
                    return;
                }
                self.last_cmd = val;
                self.cmd_active = true;
                self.key_idx = 0;
                self.expecting_len = false;
                self.resp_len = 0;
                self.resp_pos = 0;
                self.reject_active = false;
            } else if self.last_cmd == SMC_CMD_READ_KEY && self.cmd_active {
                if self.key_idx < 4 {
                    self.key_buf[self.key_idx] = val;
                    self.key_idx += 1;
                    if self.key_idx == 4 {
                        self.expecting_len = true;
                    }
                } else if self.expecting_len {
                    self.expecting_len = false;
                    self.queried_keys.push(self.key_buf);
                    match (self.profile, &self.key_buf) {
                        (MockProfile::A1502OnAc, b"BATP") => {
                            // Am Netzteil liefert BATP=0 -> darf BBIN nicht überschatten!
                            self.resp_queue[0] = 0;
                            self.resp_len = 1;
                        }
                        (MockProfile::A1502OnAc, b"TC0D" | b"BNum" | b"BSIn") => {
                            self.reject_active = true;
                            self.cmd_active = false;
                        }
                        (MockProfile::A1502OnAc, b"BBIN" | b"ACIN") => {
                            self.resp_queue[0] = 1;
                            self.resp_len = 1;
                        }
                        (MockProfile::A1502OnAc, _) => {
                            self.resp_queue = [10, 0];
                            self.resp_len = (val as usize).min(2);
                        }
                        (MockProfile::A1181OnBattery, b"BATP" | b"BBIN" | b"BSIn") => {
                            self.reject_active = true;
                            self.cmd_active = false;
                        }
                        (MockProfile::A1181OnBattery, b"ACIN") => {
                            self.resp_queue[0] = 0;
                            self.resp_len = 1;
                        }
                        (MockProfile::A1181OnBattery, b"BNum") => {
                            self.resp_queue[0] = 1;
                            self.resp_len = 1;
                        }
                        (MockProfile::A1181OnBattery, b"B0AV") => {
                            self.resp_queue = 11_400u16.to_be_bytes();
                            self.resp_len = 2;
                        }
                        (MockProfile::A1181OnBattery, b"B0RM") => {
                            self.resp_queue = 3_600u16.to_be_bytes();
                            self.resp_len = 2;
                        }
                        (MockProfile::A1181OnBattery, b"B0FC") => {
                            self.resp_queue = 4_500u16.to_be_bytes();
                            self.resp_len = 2;
                        }
                        (MockProfile::A1181OnBattery, b"B0DC") => {
                            self.resp_queue = 5_000u16.to_be_bytes();
                            self.resp_len = 2;
                        }
                        (MockProfile::A1181OnBattery, b"B0AC") => {
                            self.resp_queue = (-1_250i16).to_be_bytes();
                            self.resp_len = 2;
                        }
                        (MockProfile::A1181OnBattery, b"B0CT") => {
                            self.resp_queue = 20u16.to_be_bytes();
                            self.resp_len = 2;
                        }
                        (MockProfile::A1181OnBattery, b"TC0D") => {
                            self.resp_queue = [48, 51]; // ~48.2 C
                            self.resp_len = 2;
                        }
                        (MockProfile::A1181OnBattery, b"F0Ac") => {
                            self.resp_queue = (2_000u16 << 2).to_be_bytes();
                            self.resp_len = 2;
                        }
                        (MockProfile::A1181OnBattery, _) => {
                            self.reject_active = true;
                            self.cmd_active = false;
                        }
                    }
                }
            }
        }

        fn read_tsc(&self) -> u64 {
            0
        }
    }

    #[test]
    fn smc_failed_keys_mask_caches_unsupported_keys_and_uses_bbin_fallback() {
        let mut snap = SmcSnapshot::empty();
        let mut io = ScriptedSmcPorts::new(MockProfile::A1502OnAc);
        let first = poll_smc_snapshot(&mut snap, &mut io, 0);
        assert_eq!(first.present, SmcPresent::Yes);
        assert!(
            first.battery_present,
            "BBIN=1 muss Batterie auch dann erkennen, wenn BATP=0 (Netzteilbetrieb) liefert"
        );
        assert!(first.ac_online);
        // Beim 1. Reject wird `reject_seen_mask` gesetzt, noch nicht dauerhaft gesperrt.
        assert_ne!(first.reject_seen_mask & (1 << 4), 0);
        assert_eq!(first.failed_keys_mask & (1 << 4), 0);
        assert!(io.queried_keys.contains(b"BATP"));
        assert!(io.queried_keys.contains(b"BBIN"));
        assert!(io.queried_keys.contains(b"TC0D"));

        // Beim 2. Poll wird `TC0D` erneut abgelehnt -> jetzt dauerhaft in `failed_keys_mask`.
        io.queried_keys.clear();
        let second = poll_smc_snapshot(&mut snap, &mut io, 0);
        assert!(second.battery_present);
        assert!(io.queried_keys.contains(b"TC0D"));
        assert_ne!(second.failed_keys_mask & (1 << 4), 0);

        // Ab dem 3. Poll wird dauerhaft abgelehntes `TC0D` nicht erneut abgefragt!
        io.queried_keys.clear();
        let third = poll_smc_snapshot(&mut snap, &mut io, 0);
        assert!(third.battery_present);
        assert!(!io.queried_keys.contains(b"TC0D"));
        assert!(io.queried_keys.contains(b"BBIN"));
    }

    #[test]
    fn smc_detects_a1181_battery_on_dc_and_auto_detects_b0_endianness() {
        let mut snap = SmcSnapshot::empty();
        let mut io = ScriptedSmcPorts::new(MockProfile::A1181OnBattery);
        // 3 Polls hintereinander mit echtem H8S/2117-Epilog-Busy: kein einziger erfolgreicher Key
        // darf durch Back-to-Back-Kollision verloren gehen oder geblacklistet werden!
        let _ = poll_smc_snapshot(&mut snap, &mut io, 0);
        let _ = poll_smc_snapshot(&mut snap, &mut io, 0);
        let res = poll_smc_snapshot(&mut snap, &mut io, 0);
        assert_eq!(res.present, SmcPresent::Yes);
        assert!(res.battery_present);
        assert!(!res.ac_online);
        assert!(!res.charging);
        assert_eq!(res.voltage_mv, Some(11_400));
        assert_eq!(res.remaining_mah, Some(3_600));
        assert_eq!(res.full_charge_mah, Some(4_500));
        assert_eq!(res.design_cap_mah, Some(5_000));
        assert_eq!(res.cycles, Some(20));
        assert_eq!(res.fan0_rpm, Some(2_000));
        assert_eq!(res.charge_pct, Some(80));
        assert_eq!(res.health_pct, Some(90));
        assert_eq!(res.current_ma, Some(-1_250));
        // Erfolgreiche Keys (`TC0D`, `F0Ac`, `B0AC`, `B0RM`, `B0FC`, `B0DC`, `B0CT`, `B0AV`)
        // dürfen niemals in `failed_keys_mask` landen!
        assert_eq!(res.failed_keys_mask & res.succeeded_keys_mask, 0);
        assert_eq!(decode_brsc_pct([0x00, 76]), Some(76));
        assert_eq!(decode_brsc_pct([76, 0x00]), Some(76));
        assert_eq!(decode_brsc_pct([76, 0x80]), Some(76));
    }
}
