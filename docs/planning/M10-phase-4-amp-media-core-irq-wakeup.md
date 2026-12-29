# M10 – Phase 4: Bootzeit-Offensive II – Asymmetrischer Media-Core (`AMP light` auf `AP1`) & `< 1 ms` Input-IRQ-Wakeup (`[PERF-03]`, `[PERF-04]`, `[TD-04]`, Backlog §14)

**Master-Plan:** [`M10.md`](M10.md) · **Vorherige Phase:**
[`M10-phase-3-sub2s-boot-splash-automount-usb.md`](M10-phase-3-sub2s-boot-splash-automount-usb.md) · **Nächste
Phase:** [`M10-phase-5-nerd-tty-vim-pipes-rprompt-ux14.md`](M10-phase-5-nerd-tty-vim-pipes-rprompt-ux14.md)  
**Ziel-Release:** `v0.10.0` · **Abgedeckte Backlog-Tickets:** `[PERF-03]`, `[PERF-04]`, `[TD-04]`, Backlog §14
(Kern-1-Auslagerung)

---

## 1. Zielsetzung & Motivation

Alle unterstützten Intel-MacBooks (`A1181` Core 2 Duo P7350 bis `A1502` Core i5-5287U) besitzen mindestens **2
physische CPU-Kerne**, nutzen bisher aber ausschließlich Kern 0 (`BSP`), der während langer Treiber-Inits
kooperativ `pump_audio()` und `BootScreenRenderer::tick()` einstreuen muss. Phase 4 weckt genau **einen
zweiten physischen Kern (`AP1`)** als dedizierten, deterministischen **Media- & Vorback-Kern (`AMP light`)**
und senkt die Tastatur-Reaktionszeit im HUD auf **`< 1 ms`**:

1. **`AP1`-Bring-up per `INIT-SIPI-SIPI` (überlappt mit der `10-ms`-HPET-Kalibrierung, `[PERF-03]`):**
   - Kompaktes `16→32→64-Bit`-AP-Trampolin in einer reservierten, nach dem Boot wieder geschützten
     `4-KiB`-Seite in `ZoneDma32` (`< 1 MiB`, z. B. `0x8000`).
   - Das laut Intel-MP-Spec nötige `10-ms`-Wartefenster nach dem `INIT`-IPI wird **kostenneutral** mit dem
     ohnehin laufenden `10-ms`-HPET-Kalibrierfenster des LAPIC-Timers in `arch/apic.rs` überlappt (`~0 ms`
     zusätzliche Bootzeit!).
   - Meldet ACPI-MADT nur `1` aktiven Kern (z. B. `qemu -smp 1`), bleibt der Kernel nahtlos und ohne Fehler im
     Single-Core-Modus.
2. **Auslagerung von `120-Hz`-Splash, `AudioOutput::pump` & `GlyphAtlas`/Panel-Vorbacken auf Kern 1 (Backlog
   §14):**
   - Sobald `mm::init()` und `acpi`/`apic` stehen, übernimmt **`AP1`** exklusiv:
     1. das unterbrechungsfreie `120-Hz`-Ticken des `BootScreenRenderer` + `AudioOutput::pump` (auf Kern 0
        entfallen sämtliche `pump_audio`-Callbacks in PCI/USB/AHCI/NVMe!),
     2. **parallel** zu den USB-/Storage-Wartezeiten von Kern 0 das vollständige Vorbacken des
        `106×2`-Spline-`GLYPH_ATLAS` sowie der statischen Smoked-Paper-Glass-/Kupfer-Rahmen-Basis im RAM!
   - Sobald Kern 0 `KERNEL_DRIVERS_READY` signalisiert, startet das bereits fertig vorgebackene Panel ohne
     jede Render-Pause in den überlappten Slide-In; im laufenden Betrieb kann `AP1` bei Idle per `hlt` +
     LAPIC-IPI-Doorbell stromsparend schlafen oder Background/Audio/Compositing bedienen.
3. **Echte `CoopScheduler`-Taktung & sofortiger Input-IRQ-Breakout (`< 1 ms`, `[PERF-04]`, `[TD-04]`):**
   - In `hud/loop_tick.rs` werden `HudFooter10Hz` und `RtcSolar1Hz` tatsächlich über `CoopScheduler` getaktet
     und mit echten `RDTSC`-Laufzeiten in `sched` ausgewiesen (keine `0 µs` No-Op-Einträge mehr).
   - Die `hlt`-Warteschleife in `pace_frame` prüft nach jedem Aufwachen sofort
     `PCI_IRQ_PENDING != 0 || rt.input.has_pending() || serial_rx_ready()` und bricht vor der
     `8,3-ms`-Frame-Deadline unverzüglich aus, um `UsbHidPoll` und den Prompt-/Cursor-Dirty-Row-Blit in
     **`< 1 ms`** auszuführen.

---

## 2. Betroffene Crates & Dateien

- **`crates/kernel/src/arch/{smp.rs,apic.rs,gdt.rs,mod.rs}`:**
  - `arch/smp.rs` (neu): `16→64-Bit`-AP-Trampolin (`global_asm!`), Per-Core-GDT + `TSS_AP1` (inkl. eigenem
    `IST1`-Stack!), Allokation des `16-KiB`-`AP1`-Stacks mit ungemappter `4-KiB`-Guard-Page, Per-Core-Init für
    `CR3`, `IA32_PAT`, `IA32_EFER.NXE`, `CR0.WP`, `SSE2` & `CPUID`-geprüftes `OSXSAVE`/`XCR0`, sowie
    `send_ipi(apic_id, vector)`.
- **`crates/kernel/src/media_worker.rs` (neu) & `crates/kernel/src/{main.rs,runtime.rs,panic.rs}`:**
  - Lockfreie `MediaCoreChannel`-State-Machine (`AtomicU8` Phase:
    `BootSplashAndPrebake -> HandoverToHud -> HudIdleOrAudio -> HaltedOnCrash`), atomare
    Fortschritts-/Statuszeilen-Übergabe von `BSP` an `AP1`.
  - `panic.rs`: Sendet sofort ein Stop-Signal/IPI an den Partner-Kern, bevor der 2-Plane-Crash-Screen
    gezeichnet wird (kein gleichzeitiges Schreiben beider Kerne in denselben Framebuffer!).
- **`crates/kernel/src/hud/loop_tick.rs`:**
  - Sofortiger Input-IRQ-Breakout in `pace_frame` + echte Ausführung von `KernelJob::HudFooter10Hz` und
    `KernelJob::RtcSolar1Hz` im `CoopScheduler`.

---

## 3. Hardware- & SMP-Sicherheits-Invarianten

> [!CAUTION]
> **1. Vollständige CPU-Feature-Symmetrie zwischen `BSP` und `AP1` (`A1181`..`A1502`):**
> - **Kein `OSXSAVE`/`XSETBV` ohne `CPUID`-Check auf `AP1`:** Auf dem `A1181` (Core 2 Duo) löst `CR4.OSXSAVE`
>   oder `xsetbv` sofort `#GP`/`#UD` aus — der `AP1`-Prolog nutzt exakt dieselbe `CPUID.01H:ECX[26,28]`-Weiche
>   wie `efi_start`!
> - **Zwingendes `IA32_PAT` (`0x0007_0501_0007_0406`) auf `AP1`:** `IA32_PAT` ist ein **per-logical-processor
>   MSR** (kein Package-weites Register). Fehlt `wrmsr(0x277)` auf `AP1`, laufen alle `AP1`-Framebuffer-Blits
>   trotz gesetztem `PTE_PAT_4K`/`PDE_PAT_2M` nicht mit `PA4 = WC`!
> - **Exklusiver Framebuffer-Besitz pro Phase:** Zu keinem Zeitpunkt schreiben `BSP` und `AP1` gleichzeitig in
>   das GOP-VRAM. Der Besitz wechselt mit `Acquire`/`Release`-Fence deterministisch an der Phasen-Schranke
>   `HandoverToHud` (bzw. bei Crash per Panic-Fence).

---

## 4. Pflicht-Unit-Tests & QEMU-Prüfungen (Phase 4)

1. **`crates/kernel/src/media_worker.rs` (`cargo test -p ferrum-kernel --lib`):**
   - `media_channel_state_transitions_enforce_exclusive_fb_ownership`: Prüft den atomaren Zustandsautomaten
     (`BootSplash -> PrebakeDone -> HandoverAck -> CrashFreeze`) inkl. Fallback, wenn `ap1_online == false`.
2. **`crates/kernel/src/hud/loop_tick.rs`:**
   - `pacer_breaks_out_immediately_on_pending_pci_or_input_irq`: Verifiziert, dass ein gesetztes
     `PCI_IRQ_PENDING`-Bit die Wartezeit sofort beendet und `HudFooter10Hz`/`RtcSolar1Hz` nicht-null
     Laufzeiten im `CoopScheduler` aufzeichnen.
3. **QEMU-SMP-Matrix:**
   - Boot-Test mit `-smp 2` **und** `-smp 1` auf `-cpu core2duo` (`kernel.a1181`), `ivy` (`kernel.a1278`) und
     `broadwell` (`kernel.a1502`).
