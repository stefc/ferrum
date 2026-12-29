# M5 – Phase 5: 8259-PIC, Local APIC, I/O-APIC, HPET-kalibrierter `1000-Hz`-Timer & System-Shell

**Master-Plan:** [`docs/planning/M5.md`](planning/M5.md) · **Vorherige Phase:**
[`docs/M5-phase-4-acpi-reclaim.md`](M5-phase-4-acpi-reclaim.md)  
**Ziel-Release:** `v0.6.0` · **Voraussetzungen:** Phasen 1–4 abgeschlossen (`AcpiInfo` & `mm::map_mmio_uc`
verfügbar)

---

## 1. Zielsetzung & Motivation

Phase 5 vollendet **Milestone M5 (Sprint 5: Interrupts, Timer, ACPI)**:

1. **Saubere Stilllegung des Legacy-8259A-PIC** (Remap auf `0x20..0x2F` + Vollmaskierung), damit keine
   kollidierenden Legacy-IRQs auf den
   CPU-Exception-Vektoren (`0..31`) landen.
2. **Aktivierung von Local APIC & I/O-APIC** anhand des `MADT`-Snapshots aus Phase 4 (mit `UC`-MMIO-Mapping).
3. **Präziser Hardware-Zeitgeber (`1000 Hz` = `1 ms` Tick):** HPET-Initialisierung + dreistufige Kalibrierung
   des Local-APIC-Timers (`HPET` →
   `ACPI PM-Timer` → `RDTSC`) im Periodic Mode auf Vektor **`0x30`**.
4. **Kontrolliertes `sti` & stromsparender `hlt`/RDTSC-Hybrid-Pacer:** Erstmals läuft `ferrum-kernel` mit
   aktivierten Hardware-Interrupts und legt die
   CPU in den Pacer-Pausen per `hlt` schlafen, ohne die mikrosekundengenaue 120-Hz-Framezeit oder laufende
   AVX-/SSE2-Operationen zu stören.
5. **HUD-, Footer- & Shell-Integration:** Sichtbare ACPI-/APIC-/Tick-Anzeige auf dem Bildschirm sowie die
   Befehle `acpi`, `timer` (`irq`), `uptime`,
   `reboot` und `poweroff` – gefolgt vom Dokumentations-Cleanup für `v0.6.0`.

---

## 2. Kritische Hardware- & ABI-Invarianten

> [!CAUTION]
> **Zero-SIMD-Clobber-Invariante in allen Hardware-IRQ-Stubs (`YMM`/`XMM`-Schutz)!** Im Kernel-Hauptloop
> laufen durchgehend 128-Bit-SSE2- und
> 256-Bit-AVX/AVX2-Operationen (`vmovntdq`/`movntdq`-Framebuffer-Streaming, `audio_dt`-Synthese,
> `SoftPipe`-Shader). Im System-V-AMD64-ABI gelten
> `xmm0..xmm15` / `ymm0..ymm15` als **caller-saved** – ein normaler Rust-`extern "C"`-Funktionsaufruf aus
> einem ISR heraus dürfte `xmm0` überschreiben
> und würde den unterbrochenen Grafik-/Audio-Loop still korrumpieren! **Lösung in `arch/irq.rs`:**
> - Die M5-ISRs (`0x30` APIC-Timer, `0x27`/`0x2F` PIC-Spurious, `0xFE` APIC-Error, `0xFF` APIC-Spurious)
>   werden als **reine
>   Integer-`global_asm!`-Fastpaths** implementiert (`push rax; push rdx; ...; pop rdx; pop rax; iretq`):
>   - **0 berührte XMM/YMM-Register**, **0 Stack-Realignment-Overhead**, **< 15 ns Ausführungszeit pro
>     Millisekunde**.
> - Für zukünftige komplexere Rust-Geräte-ISRs (M6/M7 USB/AHCI) wird bereits ein generisches
>   `irq_rust_trampoline`-Gerüst vorbereitet, das neben den
>   GPRs den FPU/SIMD-Zustand schützt bzw. in reinen Integer-Top-Halves (`Ringpuffer + AtomicFlag`) bleibt.

> [!IMPORTANT]
> **APIC-EOI-Regeln & Vektor-Layout:** | Vektoren | Zweck | `LAPIC EOI` senden? | |---|---|---| |
> `0x00..=0x1F` | CPU-Exceptions (`exceptions.rs`,
> `#DF` auf `IST1`) | Nein (terminiert in `panic.rs`) | | `0x20..=0x2F` | Remappte & maskierte
> Legacy-8259A-PIC-IRQs (`0x27`/`0x2F` Spurious-Fänger) |
> **Nein** (käme vom 8259, nicht vom LAPIC) | | **`0x30` (`48`)** | **Local-APIC-Timer (`1000 Hz` Periodic)**
> | **Ja** (`[LAPIC + 0xB0] = 0`) | |
> `0x31..=0xFD` | Reserviert für I/O-APIC- & MSI-Geräte (M6–M8: USB, AHCI, UART) | Ja | | **`0xFE` (`254`)** |
> **Local-APIC-Error (`LVT Error`)** |
> **Ja** (nach `ESR`-Reset) | | **`0xFF` (`255`)** | **Local-APIC-Spurious (`SVR`)** | **Nein!** (Intel SDM
> Vol. 3A §10.9) |

> [!WARNING]
> **Crash-Ruhe in `panic.rs`:** Sobald eine Exception (`0..=31`) oder ein Rust-`panic!` eintritt, müssen
> **vor** dem Zeichnen der eingefärbten Krabbe
> sofort `cli` ausgeführt und der Local-APIC-Timer per `LVT_TIMER |= 1 << 16` maskiert werden
> (`arch::apic::stop_on_crash()`).

---

## 3. Architektur- & Interrupt-Fluss

```mermaid
flowchart TD
    BOOT["Phase 4: AcpiInfo\n(MADT + FADT + HPET)"] --> PIC["1. arch::pic::remap_and_disable()\nICW1..4 -> 0x20..0x2F, Mask 0xFF"]
    PIC --> IDT["2. arch::idt::register_irq_handlers()\n0x27, 0x2F, 0x30 (Timer), 0xFE, 0xFF"]
    IDT --> LAPIC["3. arch::apic::init_lapic_and_ioapic()\nMSR 0x1B, map_mmio_uc(0xFEE00000 & 0xFEC00000)\nSVR=0x1FF, IOAPIC Redirs masked"]
    LAPIC --> TIMER["4. arch::timer::init_and_calibrate()\nmap_mmio_uc(HPET 0xFED00000)\n10 ms (HPET -> PM_TMR -> TSC) -> 1000 Hz @ 0x30"]
    TIMER --> STI["5. arch::enable_interrupts() ('sti')\nTIMER_TICKS_MS zählt exakt mit 1000 Hz"]
    STI --> PACER["6. Hauptloop Hybrid-Pacer\nRest > 1500 µs -> 'hlt' bis 1-ms-Tick\nRest <= 1500 µs -> präzises RDTSC-Finish"]
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Legacy-8259A-PIC (`crates/kernel/src/arch/pic.rs`)

#### [NEW] `crates/kernel/src/arch/pic.rs`
- Konstanten: `PIC1_CMD = 0x20`, `PIC1_DATA = 0x21`, `PIC2_CMD = 0xA0`, `PIC2_DATA = 0xA1`,
  `IO_WAIT_PORT = 0x80`.
- `#[cfg(all(target_arch = "x86_64", target_os = "none"))] pub unsafe fn remap_and_disable()`:
  1. Sendet `ICW1_INIT | ICW1_ICW4` (`0x11`) an Master & Slave.
  2. Setzt Vektor-Offsets `0x20` (Master) und `0x28` (Slave).
  3. Setzt Kaskadierung (`0x04` Master, `0x02` Slave) und `ICW4_8086` (`0x01`), jeweils getrennt durch
     `out 0x80, al`.
  4. Schreibt `0xFF` in `PIC1_DATA` und `PIC2_DATA` (alle 16 Leitungen dauerhaft maskiert) und sendet
     vorsorglich Non-Specific-EOI (`0x20`) an beide
     Controller.

---

### 4.2 Local APIC & I/O-APIC (`crates/kernel/src/arch/apic.rs`)

#### [NEW] `crates/kernel/src/arch/apic.rs`
1. **Local APIC (xAPIC MMIO):**
   - Liest `IA32_APIC_BASE` (`MSR 0x1B`):
     - Prüft Bit 10 (`EXTD` / x2APIC): Falls `0`, stellt Bit 11 (`EN`) sicher, ermittelt
       `phys_base = if acpi.lapic_phys != 0 { acpi.lapic_phys } else { msr & 0x000F_FFFF_FFFF_F000 }`.
     - Ruft `crate::mm::map_mmio_uc(phys_base, 4096)` auf und speichert `phys_base` in
       `pub(crate) static LAPIC_MMIO_BASE: AtomicU64` (wird auch
       direkt vom `global_asm!`-ISR für das EOI gelesen!).
   - Initialisiert Register (`read_volatile` / `write_volatile` auf `u32`):
     - `TPR` (`0x080`) = `0`
     - `DFR` (`0x0E0`) = `0xFFFF_FFFF` (Flat Model), `LDR` (`0x0D0`)
     - Maskiert `LVT_TIMER` (`0x320`), `LVT_THERMAL` (`0x330`), `LVT_PERF` (`0x340`), `LVT_LINT0` (`0x350`),
       `LVT_LINT1` (`0x360`) mit
       `LVT_MASKED = 1 << 16`.
     - Setzt `LVT_ERR` (`0x370`) = `0xFE`, schreibt zweimal `0` nach `ESR` (`0x280`) zum Zurücksetzen.
     - Aktiviert `SVR` (`0x0F0`) = `0x01FF` (Bit 8 = APIC Software Enable, Vektor `0xFF`) und sendet einmal
       `EOI` (`0x0B0` = `0`).
   - Hilfsfunktionen:
     - `pub fn lapic_id()-> u8`
     - `pub fn stop_on_crash()` (maskiert `LVT_TIMER` ohne Locks, falls `LAPIC_MMIO_BASE != 0`)
     - `pub unsafe fn timer_setup_oneshot_max(divide_conf: u32)` & `pub fn timer_current_count()-> u32` (für
       die Kalibrierung)
     - `pub unsafe fn timer_start_periodic(vector: u8, divide_conf: u32, initial_count: u32)`

2. **I/O-APIC:**
   - Für jeden `ioapic` in `acpi.ioapics[..acpi.ioapic_count]`:
     - `crate::mm::map_mmio_uc(ioapic.mmio_phys, 4096)`
     - Indirekter Zugriff über `IOREGSEL` (`base + 0x00`) und `IOWIN` (`base + 0x10`).
     - Liest `IOAPICVER` (Index `0x01`) → `max_redir = ((ver >> 16) & 0xFF) as u8`.
     - Maskiert alle Einträge `0..=max_redir` definiert (`low = 1 << 16`, `high = 0`).
   - Stellt
     `pub unsafe fn route_isa_irq(isa_irq: u8, vector: u8, dest_apic_id: u8, masked: bool, acpi: &AcpiInfo)-> Option<u32>`
     bereit (übersetzt
     `isa_irq` über `acpi.isos` in `(gsi, active_low, level_triggered)` und programmiert den passenden
     I/O-APIC – sofort bereit für M6/M7!).

---

### 4.3 IDT-Erweiterung & Zero-SIMD-IRQ-Stubs (`crates/kernel/src/arch/irq.rs` & `idt.rs`)

#### [MODIFY] [`crates/kernel/src/arch/idt.rs`](../crates/kernel/src/arch/idt.rs)
- Ergänzt eine Funktion zum nachträglichen Registrieren einzelner Hardware-IRQ-Gates in `IDT` (vor `sti`):
  ```rust
  pub unsafe fn set_irq_handler(vector: u8, handler_addr: u64) {
      unsafe {
          let idt_ptr = core::ptr::addr_of_mut!(IDT);
          (*idt_ptr).set_handler(vector as usize, handler_addr, 0);
      }
  }
  ```

#### [NEW] `crates/kernel/src/arch/irq.rs`
- Exportiert atomare Zähler (mit `#[no_mangle]` oder `sym`-Operanden in `global_asm!`, sauber ohne
  Namenskollisionen über `sym`):
  - `pub static TIMER_TICKS_MS: AtomicU64 = AtomicU64::new(0);`
  - `pub static APIC_SPURIOUS_COUNT: AtomicU64 = AtomicU64::new(0);`
  - `pub static APIC_ERROR_COUNT: AtomicU64 = AtomicU64::new(0);`
  - `pub static PIC_SPURIOUS_COUNT: AtomicU64 = AtomicU64::new(0);`
- `#[cfg(all(target_arch = "x86_64", target_os = "none"))]` `global_asm!`-Stubs mit `sym`-Referenzen:
  - **`irq_stub_apic_timer` (`0x30`):**
    ```asm
    irq_stub_apic_timer:
        push rax
        lock add qword ptr [rip + {ticks}], 1
        mov rax, qword ptr [rip + {lapic_base}]
        test rax, rax
        jz 2f
        mov dword ptr [rax + 0xB0], 0
    2:
        pop rax
        iretq
    ```
    *(Hinweis: `push rax` / `pop rax` allein würde `RFLAGS` durch `lock add` und `test` verändern! Daher wird
    **`push rax; push rdx` + kein
    Flag-Clobber oder? Moment:** `iretq` stellt `RIP`, `CS`, **`RFLAGS`**, `RSP` und `SS` direkt aus dem
    Hardware-Interrupt-Frame auf dem Stack wieder
    her! Die CPU hat `RFLAGS` beim Interrupt-Eintritt automatisch auf den Stack gepusht und restauriert
    `RFLAGS` beim `iretq` vollständig! Dadurch ist
    `lock add` + `test` vor `iretq` sogar zu 100 % Flag-sicher!)*
  - **`irq_stub_apic_spurious` (`0xFF`):** Inkrementiert `APIC_SPURIOUS_COUNT`, sendet **kein** `EOI`,
    `iretq`.
  - **`irq_stub_apic_error` (`0xFE`):** Liest/löscht `ESR` (`[rax + 0x280] = 0`), inkrementiert
    `APIC_ERROR_COUNT`, sendet `EOI` (`[rax + 0xB0] = 0`),
    `iretq`.
  - **`irq_stub_pic_spurious` (`0x27`, `0x2F`):** Inkrementiert `PIC_SPURIOUS_COUNT`, `iretq`.

---

### 4.4 HPET, APIC-Timer-Kalibrierung & ACPI-Power (`crates/kernel/src/arch/timer.rs` & `power.rs`)

#### [NEW] `crates/kernel/src/arch/timer.rs`
- **`TimerCalibrationSource`:** `Hpet`, `AcpiPmTimer`, `TscFallback`, `None`.
- **`TimerInfo` (`Copy`, `Default`):**
  - `pub source: TimerCalibrationSource`
  - `pub hpet_present: bool`, `pub hpet_freq_hz: u64`, `pub hpet_period_fs: u32`
  - `pub lapic_bus_hz: u64`, `pub lapic_ticks_per_ms: u32`, `pub target_hz: u32` (`1000`)
- **Ablauf von `init_and_start(acpi: &AcpiInfo, tsc_hz: u64)-> TimerInfo`:**
  1. Falls `acpi.hpet.present && acpi.hpet.mmio_phys != 0`:
     - `mm::map_mmio_uc(acpi.hpet.mmio_phys, 4096)`
     - Liest `GCAP_ID` (`offset 0x000`): `period_fs = (gcap >> 32) as u32`. Falls
       `(1_000..=100_000_000).contains(&period_fs)`, berechnet
       `hpet_freq_hz = 1_000_000_000_000_000u64 / period_fs as u64`.
     - Löscht `LEG_RT_CNF` (Bit 1) und setzt `ENABLE_CNF` (Bit 0) in `GEN_CONF` (`offset 0x010`).
  2. **Kalibrierung des Local-APIC-Timers (`Divide = 16`, `DIV_CONF = 0x03`):**
     - Startet LAPIC-Timer im One-Shot-Modus mit `initial_count = 0xFFFF_FFFF` (maskiert, kein IRQ während
       Messung).
     - Wartet exakt **`10 ms`**:
       - Pfad A (`HPET`): `target_delta = (hpet_freq_hz / 100).max(1)` Ticks auf `MAIN_CNT` (`0x0F0`).
       - Pfad B (`ACPI PM-Timer`, falls `acpi.fadt.pm_tmr_port != 0`): `35_795` Ticks (`3_579_545 / 100`) per
         `in eax, dx` mit
         24-/32-Bit-Wraparound-Maske (`0x00FF_FFFF` bzw. `0xFFFF_FFFF`).
       - Pfad C (`RDTSC`, falls `tsc_hz > 0`): `tsc_hz / 100` Zyklen.
     - Liest `elapsed = 0xFFFF_FFFFu32.saturating_sub(apic::timer_current_count())`.
     - Berechnet `ticks_per_ms = (elapsed / 10).max(64)` und
       `lapic_bus_hz = (ticks_per_ms as u64)* 16 * 1000`.
  3. **Start des periodischen `1000-Hz`-Timers:**
     - `apic::timer_start_periodic(0x30, 0x03, ticks_per_ms)`.

#### [NEW] `crates/kernel/src/arch/power.rs`
- `pub fn reboot(acpi: &AcpiInfo)-> !`:
  1. `cli`
  2. Falls `acpi.fadt.reset_reg` vorhanden: Schreibt `reset_value` an `SystemIo`-Port (`out dx, al`) bzw. nach
     `map_mmio_uc` an `SystemMemory`-Adresse
     + `10 ms` Wait.
  3. Fallback 1: PCI Reset Control Register Port `0xCF9` (`0x02`, kurz warten, dann `0x06`).
  4. Fallback 2: 8042 Keyboard Controller Reset (`0xFE` an Port `0x64`) + Triple-Fault-Fallback, danach
     `hlt`-Schleife.
- `pub fn poweroff(acpi: &AcpiInfo)-> !`:
  1. `cli`
  2. Falls `acpi.fadt.pm1a_cnt_port != 0` und `s5_slp_typa` bekannt (`SLP_EN = 1 << 13`):
     - Schreibt `((typa as u16) << 10) | (1 << 13)` als `u16` (`out dx, ax`) auf `pm1a_cnt_port` (und ggf.
       `typb` auf `pm1b_cnt_port`). *(Funktioniert
       sowohl auf echten Intel-MacBooks als auch auf QEMU Q35!)*
  3. Zusätzlicher QEMU-/Bochs-Fallback: `outw(0x604, 0x2000)` und `outw(0xB004, 0x2000)`.
  4. Sichere `cli; hlt`-Endlosschleife.

---

### 4.5 Kernel-Integration, HUD, Pacer, Shell & Doku-Cleanup

#### [MODIFY] [`crates/kernel/src/panic.rs`](../crates/kernel/src/panic.rs)
- Direkt zu Beginn von `handle_exception` und `handle_panic`: `cli` + `crate::arch::apic::stop_on_crash()`
  (neben dem bestehenden HDA-Stream-Stop).

#### [MODIFY] [`crates/kernel/src/main.rs`](../crates/kernel/src/main.rs)
#### [MODIFY] [`crates/kernel/src/graphics/diag.rs`](../crates/kernel/src/graphics/diag.rs)
#### [MODIFY] [`crates/kernel/src/graphics/footer.rs`](../crates/kernel/src/graphics/footer.rs)
#### [MODIFY] [`crates/kernel/src/graphics/shell_cmd.rs`](../crates/kernel/src/graphics/shell_cmd.rs)
- **Boot-Ablauf:**
  - Nach `mm::init` + Phase-2-Heap-Allokation läuft `let acpi_info = arch::acpi::init(boot_info.rsdp_addr);`,
    direkt gefolgt von
    `let reclaimed_pages = mm::reclaim_acpi_memory(boot_info);`.
  - Danach `let timer_info = unsafe { arch::init_interrupts_and_timer(&acpi_info, tsc_hz) };` und Freigabe von
    **`sti`**
    (`arch::enable_interrupts()`).
  - Boot-Log auf `COM1` & TTY-Scrollback:
    `[IRQ] PIC=masked LAPIC=0xFEE00000 IOAPIC=N HPET=...MHz TIMER=1000Hz(vec=0x30) IF=1`.
- **Hybrid-Pacer im Hauptloop (`main.rs`):**
  - Während `next_deadline_tsc.wrapping_sub(read_tsc()) < (1u64 << 63)`:
    - Wenn die verbleibende Zeit `> 1_500 µs` beträgt **und** `audio_ctx.is_none()` (also nach Ende des kurzen
      One-Shot-Boot-Sounds!), führt der Loop
      `arch::halt_until_next_irq()` (`hlt`) aus und wacht beim nächsten `1-ms`-APIC-Timer-Tick sofort wieder
      auf; die restlichen `< 1_500 µs` werden
      wie bisher per `spin_loop()` auf die Mikrosekunde genau ausgepaced. *(Während der ersten Sekunden mit
      aktivem One-Shot-Audio bleibt der reine
      Spin-Pacer aktiv, damit Audio-DMA-Refills `0` Jitter haben!)*
- **Split-Card (`diag.rs`) & Footer (`footer.rs`):**
  - Linke System-Karte erhält die neue Zeile `ACPI / IRQ`: z. B. `v2 4C IOAPIC HPET 1kHz` (zeigt
    ACPI-Revision, aktive Kerne aus `MADT`, I/O-APIC,
    Kalibrierquelle und `1kHz`-Timer).
  - Uptime-Sekundenzähler im Footer (`HH:MM:SS`) läuft sichtbar und wird über den echten
    `1000-Hz`-Interrupt-Zähler
    (`boot_offset_ms + arch::irq::timer_ticks_ms()`) gespeist!
- **Neue Shell-Befehle (`shell_cmd.rs`):**
  - `acpi`: Gibt alle erkannten Tabellen, `OEM_ID`, `MADT`-CPUs (APIC-IDs), `IOAPIC` s, `ISO`-Overrides
    (`IRQ -> GSI`), `FADT` (`PM_TMR`, `PM1a_CNT`,
    `RESET_REG`, `S5`), `HPET`, `MCFG`-ECAM-Segmente und `reclaimed_acpi` aus.
  - `timer` (Alias `irq` / `uptime`): Gibt Kalibrierquelle, `HPET`-Frequenz, `LAPIC`-Bus-/Timer-Frequenz,
    `timer_ticks_ms`, Uptime im Vergleich zu
    `RDTSC`, `IF`-Flag (`RFLAGS.IF == 1`) sowie `spurious`/`error`-Zähler aus.
  - `reboot`: Loggt `[POWER] Rebooting via ACPI/PCI...` und ruft `arch::power::reboot(&acpi_info)` auf.
  - `poweroff` (Alias `shutdown`): Loggt `[POWER] Powering off via ACPI S5...` und ruft
    `arch::power::poweroff(&acpi_info)` auf.

#### [DELETE] [`docs/hal-framebuf-plan.md`](../docs/hal-framebuf-plan.md) & [`docs/console-heap-plan.md`](../docs/console-heap-plan.md)
#### [MODIFY] [`docs/roadmap.md`](../docs/roadmap.md), [`docs/backlog-plan.md`](../docs/backlog-plan.md)
#### [MODIFY] [`docs/arch/architecture.md`](../arch/architecture.md), [`AGENTS.md`](../AGENTS.md)
- Markiert Milestone M5 sowie die vier erledigten Backlog-Pakete als umgesetzt, aktualisiert die
  Architektur-/Pfad-Referenzen und dokumentiert die
  neue Zero-SIMD-IRQ-Invariante in `AGENTS.md`.

---

## 5. Verifikationsplan für Phase 5 (Gesamtabnahme M5 / `v0.6.0`)

1. **Host-Tests, Format & Clippy über alle Profile:**
   ```bash
   make fmt
   make check
   make test
   make clippy
   cargo clippy -p ferrum-common -p ferrum-kernel --lib -- -D warnings
   make esp-release
   make image-release
   ```
2. **End-to-End-QEMU-Tests (`q35`, KVM, `-m 512M` & `-m 6144M`):**
   - **Timer-Tick- & Drift-Prüfung:** Nach 3 Sekunden Laufzeit über `COM1` `timer` senden →
     `timer_ticks_ms >= 2500`, `RFLAGS.IF = 1`, Abweichung
     zwischen `TIMER_TICKS_MS` und `RDTSC`-Delta `< 2 %`, `apic_errors == 0`.
   - **ACPI-Inspektion & Shutdown-Test:** Über `COM1` `acpi`, `date`, `mem`, `heap`, `tty` ausführen;
     anschließend `poweroff` senden und verifizieren,
     dass der QEMU-Prozess **von selbst sauber mit Exit-Code `0` terminiert** (echter ACPI-S5-Shutdown!).
   - **Core-2-Duo-Check (`-cpu core2duo` ohne KVM):** Bootet ohne `#UD`, `acpi` und `timer` melden aktive
     `1000-Hz`-Ticks.
   - **Visueller Screenshot-Check (`screendump`):** Split-Card zeigt die neue `ACPI / IRQ`-Zeile, Footer zeigt
     laufenden Sekundenzähler, lokale
     Zeitzone und stabile Framezeit (`~900 µs` / `120 fps`).
   - **Crash-Screen-Stabilität:** Fault-Test (`F9` Panic) auslösen und verifizieren, dass `stop_on_crash()`
     den Timer maskiert und der gelbe
     Krabben-Screen flackerfrei stehen bleibt.
