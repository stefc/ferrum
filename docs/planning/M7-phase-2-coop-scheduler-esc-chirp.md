# M7 – Phase 2: Kooperativer `1000-Hz`-Timer-Scheduler & Akustisches `Esc`-Boot-Feedback

**Master-Plan:** [`M7.md`](M7.md) · **Vorherige Phase:**
[`M7-phase-1-uefi-bootservices-reclaim.md`](M7-phase-1-uefi-bootservices-reclaim.md) ·
**Nächste Phase:** [`M7-phase-3-usb-hubs-tt-composite.md`](M7-phase-3-usb-hubs-tt-composite.md)  
**Ziel-Release:** `v0.7.0` · **Backlog-Referenzen:** [`docs/backlog-plan.md` §6.2](../backlog-plan.md),
[`docs/roadmap.md` Sprint 5 & M2 Follow-up](../roadmap.md)

---

## 1. Zielsetzung & Motivation

Phase 2 erledigt zwei lange offene Backlog-Tickets aus Sprint 2 und Sprint 5, die unmittelbar die
Zeitsteuerung und das Eingabe-Feedback für Milestone
7 liefern:

1. **Kooperativer `1000-Hz`-Task-Scheduler (`crates/kernel/src/sched/mod.rs` — Backlog Sprint 5 /
   [`backlog-plan.md` §6.2](../backlog-plan.md)):**
   - Mit M7 wachsen die periodischen Echtzeit-Aufgaben im Kernel deutlich an:
     - **USB-HID-Interrupt-Pipe-Drain** (`8 ms` Intervall + sofortiges IRQ-Wakeup bei `PCI_IRQ_PENDING != 0`),
     - **Typematic Software-Key-Repeat** (`16 ms` Taktprüfung gegen `400 ms` Delay / `33 ms` Intervall),
     - **USB-Port-/Hub-Hotplug-Check** (`250 ms` nicht-blockierender `CSC`-Scan für an-/abgesteckte
       USB-Tastaturen),
     - **Telemetrie-Footer** (`100 ms` / `10 Hz`) und **CMOS-RTC / NOAA-Solar-Refresh** (`1.000 ms` / `1 Hz`).
   - Statt weiterer handgestrickter `last_*_ms`-Zähler in `HudRuntimeState` bündelt ein kompakter, heap- und
     allokationsfrei tickender
     **`CoopScheduler`** alle periodischen und One-Shot-Jobs mit deterministischer Prioritätsreihenfolge,
     Drift-/Burst-Schutz und
     `RDTSC`-Mikrosekunden-Profiling (`sched`-Shell-Befehl).
2. **Akustisches Feedback bei erkanntem `Esc`-Tastendruck im Bootloader (`crates/common` & `crates/boot` —
   Backlog M2 Follow-up in
   [`roadmap.md`](../roadmap.md)):**
   - Drückt der Benutzer beim Start auf echter MacBook-Hardware `Esc`, um in die `FerrumOS`-Textkonsole zu
     wechseln, gab es bisher keinerlei
     unmittelbare akustische Bestätigung.
   - Sobald `ferrum-boot` `BootKeyEvent::Esc` erkennt und ein HDA-Ausgabepfad aktiv (und nicht per
     `ChimeVolume` Bit 7 stummgeschaltet) ist, bestätigt
     ein kurzer, pegelbegrenzter **Sägezahn-Zweiklang-Chirp (`~220 ms`)** sofort hörbar den Moduswechsel.

---

## 2. Architektur- & Hardware-Invarianten

> [!IMPORTANT]
> **1. Kooperativ im normalen Kernel-Kontext — `0` Arbeit im Hardware-ISR!**
> - Der `1000-Hz`-APIC-Timer-Interrupt (`Vektor 0x30` in
>   [`crates/kernel/src/arch/irq.rs`](../../crates/kernel/src/arch/irq.rs)) bleibt unangetastet
>   ein **3-Instruktionen-Zero-SIMD-Fastpath** (`lock add TIMER_TICKS_MS, 1` + `LAPIC EOI` + `iretq`).
> - `CoopScheduler::poll(now_ms, now_tsc, ctx)` läuft ausschließlich im regulären Ring-0-Thread-Kontext von
>   `hud_loop.rs` auf dem
>   `16-KiB`-Kernel-Stack — dadurch dürfen alle Task-Callbacks regulär Locks (`IrqSpinLock`), MMIO, SIMD und
>   Heap-Container nutzen, ohne jemals
>   Interrupt-Register zu korrumpieren.

> [!WARNING]
> **2. Schutz vor Catch-up-Stürmen & Wahrung der `120-Hz`-Render-Deadline:**
> - Blockiert ein einmaliger Cold-Pfad (z. B. `usb --rescan` mit `50-ms`-Port-Reset) den Hauptloop für
>   `60 ms`, darf ein `8-ms`-Task danach **nicht**
>   `7×` hintereinander im selben Frame nachfeuern!
> - **Slip-Free Deadline mit Coalescing:** Liegt `now_ms >= next_due_ms`, wird der Task in diesem
>   `poll()`-Durchlauf **genau einmal** ausgeführt; sein
>   nächster Termin wird auf
>   `if now_ms - next_due_ms < interval_ms { next_due_ms + interval_ms } else { now_ms + interval_ms }`
>   gesetzt (driftfrei im
>   Normalbetrieb, burst-frei nach Stalls).
> - Pro `poll()`-Aufruf begrenzt `max_budget_us` (z. B. `2.500 µs` für `Background`-Tasks) niedrigpriorisierte
>   Hintergrundarbeit, während
>   `CriticalInput`-Tasks (`usb-hid-poll`, `kbd-typematic`) immer sofort drankommen.

> [!NOTE]
> **3. Core-2-Duo-Sicherheit & Dezibel-Disziplin für den `Esc`-Chirp (`A1181` bis `A1502`):**
> - `EscFeedbackSynth` liegt in `ferrum-common` und wird sowohl in `BOOTX64.EFI` als auch in `BOOTIA32.EFI`
>   (`i686-unknown-uefi-sse2.json`) übersetzt:
>   **reine Skalar-/Integer- bzw. SSE2-`f32`-Arithmetik ohne AVX/SSE4.1 und ohne `alloc`**.
> - Respektiert `nvram_handoff.chime_volume`: Ist Bit `7` (`Mute`) gesetzt oder `chime_volume == 0`, bleibt
>   das Gerät strikt stumm. Andernfalls wird
>   ein weich geglätteter (`5 ms` Attack, exponentieller Decay, Soft-Lowpass gegen scharfe Obertöne)
>   aufsteigender Zweiklang-Sägezahn-Impuls
>   (`F#4 = 370 Hz` → `C#5 = 554 Hz`, `220 ms` Gesamtdauer, `MASTER_GAIN = 0.08`) über den bereits laufenden
>   `AudioOutput` ausgegeben.

---

## 3. Scheduler-Ablaufdiagramm

```mermaid
flowchart LR
    IRQ30["APIC Timer 0x30 (1000 Hz)\nTIMER_TICKS_MS++ (Zero-SIMD)"] --> NOW["now_ms = timer_ticks_ms()"]
    IRQPCI["PCI/USB IRQ 0x40..4F\nPCI_IRQ_PENDING != 0"] -->|"sched.wake_now(HID_TASK)"| READY

    NOW --> READY["CoopScheduler::collect_ready(now_ms)\nsortiert nach (Priority, next_due_ms)"]
    READY --> T0["Prio 0 (CriticalInput):\n1. usb-hid-poll (8 ms / IRQ)\n2. kbd-typematic (16 ms)"]
    T0 --> T1["Prio 1 (DriverMaint):\n3. usb-hotplug (250 ms)"]
    T1 --> T2["Prio 2 (UiTelemetry):\n4. hud-footer (100 ms)\n5. rtc-solar (1000 ms)"]
```

---

## 4. Detaillierte Änderungen nach Dateien

### 4.1 Neues Kernel-Modul `crates/kernel/src/sched/mod.rs`

#### [NEW] `crates/kernel/src/sched/mod.rs` & [MODIFY] [`crates/kernel/src/lib.rs`](../../crates/kernel/src/lib.rs), [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs)

- **Datenstrukturen (`0` Heap-Allokationen, feste Größe `~768 Bytes`, liegt direkt in `KernelRuntimeState` auf
  dem Heap):**
  ```rust
  pub const MAX_SCHED_TASKS: usize = 16;

  #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
  #[repr(u8)]
  pub enum TaskPriority {
      CriticalInput = 0,
      DriverPoll = 1,
      UiTelemetry = 2,
      Background = 3,
  }

  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum TaskKind {
      Periodic { interval_ms: u32 },
      OneShot,
  }

  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub struct TaskHandle(pub u8);

  /// Eindeutige Job-Tags für den dispatchenden Kernel-Kontext (vermeidet Closure-Captures
  /// und hält den Scheduler 100 % in Host-Unit-Tests ohne Bare-Metal-State testbar!).
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum KernelJob {
      UsbHidPoll,
      KbdTypematic,
      UsbHotplugCheck,
      HudFooter10Hz,
      RtcSolar1Hz,
      Custom(u8),
  }

  #[derive(Clone, Copy, Debug)]
  pub struct SchedTaskSlot {
      pub active: bool,
      pub paused: bool,
      pub force_wake: bool,
      pub name: &'static str,
      pub job: KernelJob,
      pub priority: TaskPriority,
      pub kind: TaskKind,
      pub next_due_ms: u64,
      pub run_count: u64,
      pub coalesced_skips: u64,
      pub last_duration_us: u32,
      pub max_duration_us: u32,
  }
  ```
- **API des `CoopScheduler`:**
  - `pub const fn new() -> Self` / `pub fn reset(&mut self)` (für In-Place-Init in
    `alloc_kernel_runtime_state`).
  - `pub fn spawn_periodic(&mut self, name: &'static str, job: KernelJob, prio: TaskPriority, interval_ms: u32, now_ms: u64) -> Option<TaskHandle>`
  - `pub fn spawn_oneshot(&mut self, name: &'static str, job: KernelJob, prio: TaskPriority, delay_ms: u32, now_ms: u64) -> Option<TaskHandle>`
  - `pub fn wake_now(&mut self, handle: TaskHandle)` (markiert einen Task für sofortige Ausführung im
    aktuellen Frame — wird z. B. bei
    `PCI_IRQ_PENDING != 0` für `UsbHidPoll` gerufen!).
  - `pub fn next_ready(&mut self, now_ms: u64) -> Option<(TaskHandle, KernelJob)>`: Wählt in
    $O(\text{MAX\_SCHED\_TASKS})$ (`16` Slots, keine
    Allokation, kein Sortier-Stack!) den fälligen aktiven Slot mit der höchsten Priorität (kleinster
    `priority`-Wert, bei Gleichstand kleinstes
    `next_due_ms`, `force_wake` vor regulärer Fälligkeit), schreibt `next_due_ms` drift- und burst-sicher fort
    (`coalesced_skips += ...`) und
    deaktiviert `OneShot`-Slots nach Abruf.
  - `pub fn record_duration(&mut self, handle: TaskHandle, elapsed_ticks: u64, tsc_hz: u64)`: Aktualisiert
    `run_count`, `last_duration_us` und
    `max_duration_us`.
  - `pub fn time_until_next_due_ms(&self, now_ms: u64) -> u64`: Erlaubt dem `hlt`-Pacer zu wissen, wann
    spätestens der nächste Timer-Job fällig ist.

*(Design-Vorteil des `next_ready()`-Pull-Modells: Da der Scheduler `(TaskHandle, KernelJob)` liefert statt
Funktionszeiger mit riesigen Argumentlisten
zu speichern, braucht es keine `unsafe` Pointer-Aliasing-Tricks auf `KernelRuntimeState` und jeder einzelne
`match job`-Zweig in `hud_loop.rs` bleibt
eine saubere `#[inline(never)]`-Funktion mit `< 1 KiB` Stack-Frame!)*

---

### 4.2 Diagnose-Befehl `sched` / `tasks` (`crates/kernel/src/graphics/shell_cmd.rs`)

#### [MODIFY] [`crates/kernel/src/graphics/shell_cmd.rs`](../../crates/kernel/src/graphics/shell_cmd.rs)
- Ergänzt `sched` (Alias `tasks`) in `help` und im Befehlsdispatcher:
  ```text
  ID  NAME            PRIO  MODE       DUE_IN   RUNS     SKIP   LAST_US  MAX_US
  00  usb-hid-poll    P0    8ms        3ms      1,420    0      4        19
  01  kbd-typematic   P0    16ms       11ms     710      0      1        3
  02  hud-footer      P2    100ms      42ms     114      0      62       95
  03  usb-hotplug     P1    250ms      180ms    45       0      8        22
  04  rtc-solar       P2    1000ms     612ms    11       0      38       44
  ```

---

### 4.3 Akustisches `Esc`-Feedback im Bootloader (`crates/common` & `crates/boot`)

#### [MODIFY] [`crates/common/src/synth.rs`](../../crates/common/src/synth.rs)
- Ergänzt eine schlanke, heap-freie Struktur `pub struct EscFeedbackSynth` (`24 Bytes` Zustand), die
  `ferrum_common::PcmSource`
  (`render_i16(&mut self, out_stereo: &mut [i16])`) implementiert:
  - `SAMPLE_RATE = 48_000`, Gesamtdauer `10_560` Stereo-Frames (`220 ms`; danach schreibt `render_i16` exakte
    Nullen `0` und
    `is_finished(&self) -> bool` liefert `true`).
  - Phase 1 (`0..90 ms`): Weich gefilterter Sägezahn + Grundton bei `369.99 Hz` (`F#4`, passend zur Tonart des
    FerrumOS-Boot-Chimes!), `5 ms` linearer
    Fade-In + exponentieller Decay.
  - Phase 2 (`90..220 ms`): Oktav-/Quint-Bestätigungston bei `554.37 Hz` (`C#5`) mit sanftem Ausklingen bis
    `-60 dBFS` auf `0` (verhindert jedes
    Knacken beim Übergang in die Stille).

#### [MODIFY] [`crates/boot/src/main.rs`](../../crates/boot/src/main.rs)
- Fügt
  `fn play_esc_feedback_if_enabled(bg_audio: &mut Option<BackgroundAudio>, nvram: &NvramBootHandoff, bs: *const BootServices)`
  ein:
  - Prüft `!chime_muted(nvram.chime_volume) && chime_volume(nvram.chime_volume) > 0`.
  - Falls `bg_audio` bereits läuft (oder HDA initialisiert ist): Pumpt `EscFeedbackSynth` in den nächsten
    aktiven Ring-Slice (bzw. spielt die `220 ms`
    über `stall_us(bs, 20_000)`-Schritte ab, bevor die Textkonsole in `halt_with_audio` übergeht) und
    protokolliert `esc_feedback: chirp 220ms played`
    im `boot.log`.

---

## 5. Verifikation & Abnahmekriterien (Phase 2)

1. **Host-Unit-Tests (`cargo test -p ferrum-common -p ferrum-kernel --lib`):**
   - `sched::tests::executes_in_priority_and_deadline_order`: Prüft, dass `CriticalInput` (`P0`) bei gleicher
     Fälligkeit immer vor `DriverPoll` (`P1`)
     und `UiTelemetry` (`P2`) gezogen wird.
   - `sched::tests::coalesces_missed_deadlines_without_burst_storm`: Simuliert einen `100-ms`-Zeitsprung für
     einen `8-ms`-Task → `next_ready` liefert
     den Task im aktuellen Tick genau **einmal** und zählt `coalesced_skips` hoch, statt `12×` hintereinander
     zu feuern.
   - `sched::tests::wake_now_preempts_future_deadline`: Prüft sofortiges Aufwecken eines `8-ms`-Tasks nach
     `1 ms` durch `wake_now` (PCI-IRQ-Fastpath).
   - `synth::tests::esc_feedback_synth_starts_and_ends_at_zero_without_clipping`: Prüft `|sample| <= 4096`,
     `sample[0] == 0` (kein Einschalt-Knacks),
     nicht-leere Energie in beiden Tönen (`F#4` und `C#5`) und exakte Nullen ab Frame `10_560`.
2. **Build- & Clippy-Matrix:**
   - Dual-EFI (`BOOTX64.EFI` + `BOOTIA32.EFI`) sowie alle 4 Bare-Metal-Kernels bauen mit `-D warnings`;
     `check-stack-sizes.py` grün.
3. **QEMU-Laufzeittest:**
   - `sched` auf `COM1` zeigt live hochzählende `RUNS` und realistische Mikrosekunden-Werte (`LAST_US`,
     `MAX_US`) für die umgestellten `10-Hz`-Footer-
     und `1-Hz`-RTC-Jobs.
   - `Esc`-Tastendruck beim UEFI-Start in QEMU wechselt sauber in den Textkonsolen-Boot und schreibt den
     `esc_feedback`-Eintrag ins `boot.log`.
