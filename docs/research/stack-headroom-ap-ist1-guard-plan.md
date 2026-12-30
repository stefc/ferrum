# Plan: Stack-Headroom-Entschärfung (`init_acpi_and_runtime`), AP-`IST1`-Guard-Pages & paralleles Multi-AP-Boot

**Tracking:** Backlog-Ticket `[TD-33]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#56](https://github.com/stefc/ferrum/issues/56)

---

## 1. Kontext & Problemstellung

Beim Post-M11-Tech-Debt-Audit wurden im frühen Kernel- und SMP-Bring-up-Pfad vier eng zusammenhängende
Stabilitäts- und Latenzrisiken identifiziert (`[TD-33]`, [#56](https://github.com/stefc/ferrum/issues/56)):

1. **Kritischer `8-B`-Stack-Headroom in `init_acpi_and_runtime` (`2.040 / 2.048 B`):**
   Weil `AcpiInfo` (inkl. `MADT`-, `MCFG`- und neuer `DMAR`-/`DRHD`-/`RMRR`-Arrays) zusammen mit
   Formatierungspuffern direkt als lokale Stack-Variable in `init_acpi_and_runtime` lag, betrug das
   Stack-Frame im Release-Disassembly `2.040 B` — nur `8 B` unter dem harten CI-Gate von `2.048 B` pro
   Funktion ([`scripts/check-stack-sizes.py`](../../scripts/check-stack-sizes.py)). Jede minimale
   Compiler- oder Feldänderung hätte sofort das Build-Gate gebrochen.
2. **Fehlende Guard-Page & fehlendes OOM-Rollback beim AP-`IST1`-Stack (`arch/smp.rs`):**
   Während der `16-KiB`-AP-Kernel-Stack bereits eine ungemappte `4-KiB`-Guard-Page besaß, wurde der
   `32-KiB`-Double-Fault-Stack (`IST1`) sekundärer Kerne ohne führende Guard-Page alloziert, und ein OOM bei
   der zweiten Allokation gab den bereits entmappten ersten Block nicht vollständig frei.
3. **Blinder `stack_probe`-Fleck auf `AP2..AP3` (`2C/4T`-MacBooks):**
   [`crates/kernel/src/mm/stack_probe.rs`](../../crates/kernel/src/mm/stack_probe.rs) speicherte
   Stack-Grenzen und `0xAA55_AA55_AA55_AA55`-Sentinels nur für `BSP` und `AP1`, während die
   Hyper-Threading-Siblings
   `AP2` und `AP3` auf `A1278`, `A1425` und `A1502` weder mit Sentinels vorgefüllt noch überwachbar waren.
4. **Sequentielle `10-ms`-`INIT-IPI`-Wartepausen für `AP2..AP3` (`+20 ms` unnötige Bootzeit):**
   Während `AP1` sein `10-ms`-MP-Spec-`INIT`-Fenster bereits mit der `10-ms`-HPET-Kalibrierung überlappte,
   erhielten `AP2` und `AP3` ihr `INIT-IPI` erst nacheinander in `finish_all_aps_sipi`, was auf jedem
   `2C/4T`-MacBook `2 × 10 ms = 20 ms` reine Busy-Wait-Zeit auf dem `BSP` kostete.

**Ehrlicher Umsetzungsstatus auf `dev`:** Alle vier Kernpunkte von `[TD-33]` wurden in Milestone M12 Phase 1
in [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs),
[`crates/kernel/src/arch/smp.rs`](../../crates/kernel/src/arch/smp.rs) und
[`crates/kernel/src/mm/stack_probe.rs`](../../crates/kernel/src/mm/stack_probe.rs) **vollständig umgesetzt**
und durch [`scripts/check-stack-sizes.py`](../../scripts/check-stack-sizes.py), Host-Unit-Tests sowie die
QEMU-SMP-Matrix verifiziert. Dieses Dokument hält das realisierte Design samt aktuellen M13-Disassembly-Zahlen
fest, benennt ein verbleibendes kleines Telemetrie-Delta im Ring-3-`mem`-Befehl (Sichtbarkeit der
`AP1..AP3`-Watermarks in `MemDetailWire`) und definiert die echte MacBook-Hardware-Abnahme (`A1181`–`A1502`)
zum Schließen von `#56`.

---

## 2. Code-IST-Analyse & aktuelle Messwerte auf `dev`

### 2.1 Erreichte Stack-Frame-Reduktion in [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs)

- **`init_acpi_boxed` & ausgelagerte Log-Helfer (`main.rs` Z. `417–547`):**
  - `init_acpi_boxed(rsdp_addr)` (`#[inline(never)]`) alloziert `AcpiInfo` direkt per `alloc_zeroed` auf dem
    frisch initialisierten SLUB-/Buddy-Heap und füllt die Struktur in-place via
    `arch::acpi::init_into(rsdp_addr, &mut boxed)` (`AcpiInfo` enthält reine POD-/Zahlen-Arrays ohne
    Niche-Enums). Nach `mm::vtd::init(&acpi_info_box)` wird die Box sofort wieder freigegeben
    (`drop(acpi_info_box)`).
  - Zusätzlich wurden `log_stage_a_boot_code_reclaim`, `log_smp_status` und `log_vtd_init_status` jeweils mit
    `#[inline(never)]` und eigenen `StackBuf::<128..160>`-Frames aus `init_acpi_and_runtime` herausgezogen.
- **Aktuelle reale Disassembly-Werte (`python3 scripts/check-stack-sizes.py` auf `dev`, Stand M13
  `da6037f`):**

| Plattform-Kernel | `init_acpi_and_runtime` (vorher `2.040 B`) | Neuer Headroom zum `2.048-B`-Limit | `kernel_main` (`<= 1.536 B`) | Schwerste statische Call-Chain (`16.384 B` Stack) |
|---|---:|---:|---:|---:|
| `core2` (`A1181`) | **`968 B`** *(−1.072 B)* | **`1.080 B`** | **`248 B`** | `12.536 B` *(Tiefe 32)* |
| `ivy` (`A1278` / `A1425`) | **`936 B`** *(−1.104 B)* | **`1.112 B`** | **`232 B`** | `12.488 B` *(Tiefe 32)* |
| `broadwell` (`A1502`) | **`936 B`** *(−1.104 B)* | **`1.112 B`** | **`232 B`** | `13.160 B` *(Tiefe 32)* |

*(Beobachtung am aktuellen Top-1-Frame auf `dev`: `build_renderer_boxed` in `main.rs` Z. `180` liegt nach dem
M13-FGF-Font-Ausbau exakt auf `2.048 / 2.048 B` (`0 B` Reserve) — wird im Rahmen von `[TD-23]` /
[#47](https://github.com/stefc/ferrum/issues/47) bzw. optional in Phase 2 dieses Abschlusses durch
Box-In-Place
weiter abgesenkt.)*

### 2.2 Guard-geschützte AP-Stacks mit OOM-Rollback ([`crates/kernel/src/arch/smp.rs`](../../crates/kernel/src/arch/smp.rs) Z. `25–96`)

- `alloc_ap_stacks_with` kapselt die gesamte Stack-Bereitstellung für jeden AP host-testbar über injizierte
  Closures (`alloc_pages_fn`, `free_pages_fn`, `unmap_guard_fn`, `phys_to_virt_fn`):
  - **AP-Kernel-Stack:** `AP_KSTACK_ALLOC_PAGES = 8` (`Order 3` = `32 KiB` Block); die unterste Seite
    `kstack_block_phys` wird per `mm::unmap_4k_guard` hart in der Direct Physical Map entmappt, die oberen
    `16 KiB` (`kstack_block_phys + 4096 .. + 20480`) bilden `[kstack_bottom, kstack_top)`.
  - **AP-`IST1`-`#DF`-Stack:** `AP_IST1_ALLOC_PAGES = 16` (`Order 4` = `64 KiB` Block); die unterste Seite
    `ist1_block_phys` wird ebenfalls als ungemappte `4-KiB`-Guard-Page geschaltet, direkt darüber liegen die
    nutzbaren `32 KiB` (`AP_IST1_STACK_SIZE`) `[ist1_bottom, ist1_top)`.
  - **Vollständiges Rollback:** Schlägt die Allokation von `ist1_block_phys` oder das Entmappen von
    `ist1_guard_phys` fehl, gibt `alloc_ap_stacks_with` alle noch gemappten Seiten
    (`kstack_block_phys + 4096`,
    `AP_KSTACK_ALLOC_PAGES - 1`) deterministisch frei (abgesichert durch den Unit-Test
    `ap_stack_guard_and_parallel_init_plan_handles_oom_rollback`).

### 2.3 Paralleles Multi-AP-`INIT-IPI` (`arch/smp.rs` Z. `98–112`, `477–554`)

- `collect_parallel_init_targets(&topo)` sammelt beim Start von `begin_ap1_init` die APIC-IDs **aller**
  MADT-aktivierten Sekundärkerne (`cpu_idx` in `1..logical_count`, also `AP1..AP3` auf `2C/4T`).
- `begin_ap1_init` sendet unmittelbar vor dem `10-ms`-HPET-Kalibrierfenster (`timer::init_and_start`) jedem
  dieser APs parallel ein `INIT-IPI`.
- In `finish_all_aps_sipi` ist die `10-ms`-Reset-Erholungszeit somit für **alle** APs bereits verstrichen:
  `BSP` patchet pro Kern (`AP2..AP3`) lediglich kurz `stack_top` auf die Trampolin-Seite `0x8000` (`RW+NX` ->
  Patch -> `R+X`), sendet sofort `SIPI` (`~200 µs`) und schaltet `0x8000` nach dem letzten Kern dauerhaft auf
  `RW+NX` zurück. Auf realer Hardware (`v0.12.175+5deda6d` in
  [`docs/audio-benchmarks.md` §7](../audio-benchmarks.md))
  benötigt die gesamte Stufe `ACPI/APIC/IRQ` auf Non-Retina (`A1278` `2C/4T` & `A1181` `2C/2T`) dadurch nur
  noch **`13–14 ms`**!

### 2.4 All-AP-`stack_probe` & kleiner Restpunkt im `mem`-Applet (`mm/stack_probe.rs`, `uabi/src/wire.rs`)

- **Im Kernel bereits umgesetzt (`arch/smp.rs` Z. `340–347`, `mm/stack_probe.rs` Z. `18–20`, `59–65`,
  `195–211`):**
  - `AP_STACK_BOTTOM` und `AP_STACK_TOP` sind als `[AtomicU64; MAX_PROBE_CPUS]` (`8` Slots) ausgelegt.
  - Jeder startende AP (`AP1..AP7`) ruft in `ap_rust_entry()` `register_ap_stack_bounds(cpu_idx, sb, st)` und
    `fill_sentinel_range(sb, rsp - 128)` auf.
- **Ehrlicher Rest-Befund (`#[allow(dead_code)]` auf `scan_ap_stack_watermark`):**
  - `scan_ap_stack_watermark(cpu_idx)` (`mm/stack_probe.rs` Z. `195`) trägt derzeit noch
    `#[allow(dead_code)]`,
    weil `mm::kpi_snapshot()` (`mm/mod.rs` Z. `266`) und `MemDetailWire` (`crates/uabi/src/wire.rs` Z. `239`)
    aktuell nur `bsp_stack` und `ist1_stack` an das Ring-3-Applet `mem` (`crates/coreutils/src/main.rs`
    Z. `425–434`) exportieren! Um die High-Watermark aller Online-APs (`AP1..AP3`) auf echter MacBook-Hardware
    direkt per `mem` ablesen zu können, sollte `MemDetailWire` die AP-Stack-Watermarks mitführen.

---

## 3. Zielarchitektur & Technische Spezifikation

### 3.1 Paralleler SMP-Boot-Zeitstrahl & Guard-Page-Speicherlayout

```mermaid
sequenceDiagram
    participant BSP as BSP (Core 0, Thread 0)
    participant AP1 as AP1 (Core 1, Thread 0)
    participant AP23 as AP2..AP3 (HT-Siblings)

    BSP->>BSP: init_acpi_boxed (936..968 B Frame)\nalloc_ap_stacks(AP1) + write 0x8000 (R+X)
    BSP->>AP1: INIT-IPI (t = 0 ms)
    BSP->>AP23: INIT-IPI parallel an AP2 & AP3 (t = 0 ms)
    Note over BSP,AP23: Gemeinsame 10-ms-Überlappung während HPET/LAPIC-Kalibrierung auf BSP
    BSP->>AP1: SIPI (0x08) @ t = 10 ms
    AP1->>AP1: ap1_asm_entry -> GDT/TSS(IST1+Guard)\nPAT + CR3 + stack_probe::fill_sentinel(1)
    AP1-->>BSP: CURRENT_BOOT_AP_DONE = true (~200 us)
    loop Für cpu_idx in 2..logical_count (0 ms zusätzliches INIT-Wait!)
        BSP->>BSP: alloc_ap_stacks(cpu_idx) + patch stack_top @ 0x8000
        BSP->>AP23: SIPI (0x08)
        AP23->>AP23: GDT/TSS(IST1+Guard) + PAT + CR3\nstack_probe::fill_sentinel(cpu_idx) -> sti; hlt
        AP23-->>BSP: CURRENT_BOOT_AP_DONE = true
    end
    BSP->>BSP: set_trampoline_rx(0x8000, false) -> dauerhaft RW+NX
```

**Physisches/Virtuelles Layout pro AP (`alloc_ap_stacks_with`):**
- **Kernel-Stack-Block (`Order 3` = `8 × 4 KiB`):**
  - `[block + 0 KiB .. + 4 KiB)`: **ungemappte `4-KiB`-Guard-Page** (`#PF` bei Stack-Overflow),
  - `[block + 4 KiB .. + 20 KiB)`: **`16-KiB`-AP-Kernel-Stack**, gefüllt mit `0xAA55_AA55_AA55_AA55`.
- **`IST1`-`#DF`-Stack-Block (`Order 4` = `16 × 4 KiB`):**
  - `[block + 0 KiB .. + 4 KiB)`: **ungemappte `4-KiB`-Guard-Page** (verhindert stille Korruption selbst bei
    Double-Fault-Überlauf),
  - `[block + 4 KiB .. + 36 KiB)`: **`32-KiB`-AP-`IST1`-Stack** (`TSS.ist[0] = ist1_top`).

### 3.2 Erweiterung von `MemDetailWire` um All-AP-Stack-Watermarks (Abschluss-Delta)

Damit `scan_ap_stack_watermark(1..=7)` nicht ungenutzt bleibt und auf realer Hardware (`A1181` `2C/2T` sowie
`A1278`–`A1502` `2C/4T`) direkt im Shell-Befehl `mem` sichtbar ist:
- In [`crates/uabi/src/wire.rs`](../../crates/uabi/src/wire.rs) (`MemDetailWire`) werden drei kompakte Felder
  ergänzt (`online_ap_count: u32`, `ap_used_max: u32`, `ap_min_headroom: u32`, optional
  `ap_used_per_cpu: [u16; 8]`),
  gespeist aus `mm::stack_probe::scan_ap_stack_watermark(1..online_cpus)`.
- `applet_mem` in [`crates/coreutils/src/main.rs`](../../crates/coreutils/src/main.rs) gibt zusätzlich aus:
  `[STACK] AP1..AP3 max_used=<X>/16384 B (min_headroom=<Y> B, online_aps=<N>)`, und `#[allow(dead_code)]` in
  `mm/stack_probe.rs` entfällt komplett.

---

## 4. Phased Implementation Plan

### Phase 1 (Bereits auf `dev` erledigt — M12 Phase 1): Stack-Entlastung, AP-Guards & Parallel-`INIT`
- **Status:** Erledigt in [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs),
  [`crates/kernel/src/arch/smp.rs`](../../crates/kernel/src/arch/smp.rs) und
  [`crates/kernel/src/mm/stack_probe.rs`](../../crates/kernel/src/mm/stack_probe.rs).

### Phase 2 (Kleines Telemetrie- & Reserve-Delta auf `dev`): Live-AP-Watermark in `mem` & `build_renderer_boxed`-Reserve
- **Dateien:** [`crates/kernel/src/mm/stack_probe.rs`](../../crates/kernel/src/mm/stack_probe.rs),
  [`crates/kernel/src/mm/mod.rs`](../../crates/kernel/src/mm/mod.rs),
  [`crates/uabi/src/wire.rs`](../../crates/uabi/src/wire.rs),
  [`crates/kernel/src/ipc/gateways/sysinfo.rs`](../../crates/kernel/src/ipc/gateways/sysinfo.rs),
  [`crates/coreutils/src/main.rs`](../../crates/coreutils/src/main.rs),
  [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs).
- **Arbeitspakete:**
  - `scan_ap_stack_watermark` über `kpi_snapshot()` / `build_mem_detail_wire()` in `MemDetailWire` einbinden,
    in `coreutils::applet_mem` anzeigen und `#[allow(dead_code)]` in `mm/stack_probe.rs` entfernen.
  - In `build_renderer_boxed` (`main.rs` Z. `180`, aktuell genau `2.048 / 2.048 B`) das
    `BootScreenRenderer`-Struct
    direkt in vorallozierte Heap-Box schreiben, um auch dort `>= 512 B` Sicherheitsabstand unter `2.048 B`
    herzustellen.

### Phase 3 (Hardware-Abnahme gekoppelt mit `[TD-36]`): `mem`- & `bootchart`-Gegenprüfung auf `A1181`–`A1502`
- **Umfang:** Boot vom `FERRUMOS`-USB-Stick auf allen 4 Ziel-MacBooks, Ablesen von
  `[STACK] BSP=... | IST1=... | AP1..AP3=...`
  via `mem` sowie `[SMP] AP1 online – online_cpus=...` via `dmesg`/`bootchart`.

---

## 5. Verifikations- & Abnahmekriterien zum Schließen von `#56`

1. **Host-Unit-Tests (`make test`):**
   - `ap_stack_guard_and_parallel_init_plan_handles_oom_rollback` (`arch/smp.rs`): prüft Guard-Unmap für
     Kernel- und `IST1`-Stack, OOM-Rollback und 3-Ziel-`INIT`-Plan bei `2C/4T`.
   - `watermark_scanner_computes_exact_used_and_free_headroom` (`mm/stack_probe.rs`) sowie Roundtrip-Test für
     das erweiterte `MemDetailWire` (`uabi/src/wire.rs`).
2. **Statisches Stack- & ISA-Gate:**
   - `python3 scripts/check-stack-sizes.py`:
     - `__stack_top - __stack_bottom == 16384` und `__stack_bottom - __stack_guard_page == 4096`,
     - `init_acpi_and_runtime <= 1.100 B` (aktuell `936–968 B`),
     - `kernel_main <= 1.536 B` (aktuell `232–248 B`),
     - **alle** Funktionen über alle Plattform-Kernel hinweg strikt `<= 2.048 B` (inkl.
       `build_renderer_boxed < 1.600 B`).
3. **QEMU-SMP-Smoke-Matrix (`make test-qemu-smoke`):**
   - `-smp 1`, `-smp 2` (`core2`) und `-smp 4,cores=2,threads=2` (`ivy`/`broadwell`): `online_cpus=4/4`,
     Trampolin `0x8000` nach Boot wieder `RW+NX` (`PagingStats::rwx_pages == 0`), und `mem` meldet gültige
     High-Watermarks mit `> 8 KiB` freiem Headroom auf `BSP` und allen Online-APs.
4. **Echte MacBook-Hardware (`A1181`–`A1502`, ausschließlich vom `FERRUMOS`-USB-Stick):**
   - `A1181` (`2C/2T`): `online_cpus=2/2`, `AP1` Stack-Headroom `> 8 KiB`.
   - `A1278`, `A1425`, `A1502` (`2C/4T`): `online_cpus=4/4`, keine zusätzlichen `10-ms`-AP-Stalls in
     `ACPI/APIC/IRQ`, `BSP`- und `AP1..AP3`-Stack-Watermarks in `mem` dokumentiert.
