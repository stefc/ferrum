# Plan: Breite `#[allow(dead_code)]`- & `clippy::too_many_arguments`-Attribute in `tty/`, `fs/` & `hud/` abbauen

**Tracking:** Backlog-Ticket `[TD-14]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#41](https://github.com/stefc/ferrum/issues/41)

---

## 1. Motivation, Architekturwandel seit M12/M13 & Wurzel der Lint-Divergenz

Als `[TD-14]` ([#41](https://github.com/stefc/ferrum/issues/41)) ursprünglich erfasst wurde, lagen
FAT32-/exFAT-Mounts,
Scrollback-Helfer und frühe HUD-Transitions noch monolithisch im Ring-0-Kernel. Durch **Milestone M12
(`Phase B`, `0`-Symbol-Microkernel)** und **Milestone M13 (`FeTerm`, FGF-Font-Pipeline & Teil-Cleanup aus
`[TD-34]`)** hat sich die Codebasis stark weiterentwickelt — die pauschalen `allow(...)`-Attribute wurden
dabei
jedoch vielerorts unverändert mitgeschleppt:

1. **`fs/` nach dem M12-Umzug in `vfs-server.elf`:**
   [`crates/kernel/src/fs/mod.rs`](../../crates/kernel/src/fs/mod.rs)
   ist heute ein reiner `0`-HAL-IPC-Proxy (`VfsState`, `649 LOC`) zu
   [`crates/vfs-server/src/main.rs`](../../crates/vfs-server/src/main.rs) und enthält bereits `0`
   `allow(...)`-Attribute. Allerdings schleppt die Ring-0-Fassade noch **10 verwaiste
   `(_storage, _usb, _plat)`-Dummy-Parameter-Tripel** aus der Vor-Microkernel-Zeit mit, die ungenutzte
   Parameter-Warnungen per führendem `_` stummschalten und Aufrufer bis in `shell/` und `ipc/gateways/`
   aufblähen. Zudem liegen in [`crates/kernel/src/fs/automount.rs`](../../crates/kernel/src/fs/automount.rs)
   und [`crates/kernel/src/fs/path.rs`](../../crates/kernel/src/fs/path.rs) **3 per
   `#[cfg_attr(not(test), allow(dead_code))]` stummgeschaltete Helfer** (`EspMatchTier`,
   `classify_esp_candidate`, `immediate_virtual_child`), deren echte Produktivkopien in M12 nach
   [`crates/vfs-server/src/main.rs`](../../crates/vfs-server/src/main.rs) dupliziert wurden.
2. **`tty/` & `hud/` zwischen Host-`--lib` und Bare-Metal-`--bin`:**
   [`crates/kernel/src/lib.rs`](../../crates/kernel/src/lib.rs) exportiert `pub mod tty;`, `pub mod fs;` und
   `pub mod hud;` für Host-Tests (`cargo test -p ferrum-kernel --lib`) und den featurelosen Host-Clippy-Lauf
   (`cargo clippy -p ferrum-kernel --lib -- -D warnings`), während
   [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs) dieselben Module als **private** `mod` in
   die Bare-Metal-ELF64-Binaries einbindet. Weil `hud::{cursor, dispatch, loop_tick, transition}` und
   `runtime.rs` nur auf Bare-Metal (`all(target_arch = "x86_64", target_os = "none")`) aktiv sind, wurden
   während M7–M12 defensiv **26 unbedingte `#[allow(dead_code)]`** und **4 `#[allow(unused_imports)]`** in
   `tty/` sowie ein modulweites `allow(dead_code)` auf `pub mod hud;` in `lib.rs` gesetzt — obwohl **19 der
   22 annotierten `TtySessionServer`-Elemente** und `hud::geometry::compute_vsplit_panes` längst aktiv
   produktiv genutzt werden.
3. **Bereits erreichte Teilerfolge in `hud/` würdigen:** `SwitchSpec` in
   [`crates/kernel/src/hud/transition.rs`](../../crates/kernel/src/hud/transition.rs), `GlassRestoreSpec` in
   [`crates/kernel/src/hud/glass.rs`](../../crates/kernel/src/hud/glass.rs) und `ShellDispatchArgs<'a>` in
   [`crates/kernel/src/hud/dispatch.rs`](../../crates/kernel/src/hud/dispatch.rs) sind bereits produktiv im
   Einsatz; in `hud/` verbleibt damit nur noch **eine einzige** `#[allow(clippy::too_many_arguments)]`-Stelle
   (`exec_shell_cmd_into_session`), flankiert von zwei direkt angrenzenden Zell-Render-Funktionen in
   [`crates/kernel/src/feterm/render.rs`](../../crates/kernel/src/feterm/render.rs).

```mermaid
flowchart LR
    subgraph HOST["Host-Pfade (CI & make test / make clippy)"]
        LIB["crates/kernel/src/lib.rs\npub mod tty / fs / hud\n(kein pub-mod-allow auf hud!)"]
        VFSLIB["crates/vfs-server/src/lib.rs\nEspMatchTier + classify_esp_candidate\n+ immediate_virtual_child"]
    end
    subgraph BARE["Bare-Metal-ELF64 (make kernels / make clippy)"]
        MAIN["crates/kernel/src/main.rs\nmod tty / fs / hud / feterm\n(-D warnings auf allen Profilen)"]
        VFSSRV["crates/vfs-server/src/main.rs\nnutzt ferrum_vfs_server::*\nohne Ring-0-Code-Duplikat"]
    end
    LIB -->|"nur echte Test-Getter:\n#[cfg_attr(not(test), allow(dead_code))]"| GATE["0 pauschale #[allow(dead_code)]\n0 #[allow(unused_imports)]\n0 #[allow(clippy::too_many_arguments)]"]
    MAIN -->|"Referenz-Structs (&Req, 8 B):\n<= 2.048 B Stack-Frame-Limit"| GATE
    VFSLIB --> VFSSRV
```

---

## 2. Vollständige Code-IST-Inventur (Stand nach M12 & M13)

| Bereich | Dateien (`LOC`) | Unbedingte `#[allow(dead_code)]` | `#[allow(unused_imports)]` | `#[allow(clippy::too_many_arguments)]` | Gezielte `#[cfg_attr(..., allow(dead_code))]` | Ziel nach `[TD-14]` |
|---|---|---:|---:|---:|---:|---|
| **`tty/`** | 6 Dateien (`3.814 LOC`) | **26** (`22` `mod.rs`, `3` `manager.rs`, `1` `vt.rs`) | **4** (`mod.rs`) | **0** | **2** (`serial_client.rs`) | **`0` unbedingte `allow`**, `1` Bare-Metal-`cfg_attr` (`try_read_com1_byte`), `2` `#[cfg(test)]`-Helfer |
| **`fs/`** | 3 Dateien (`868 LOC`) | **0** *(aber `10×` tote `_storage/_usb/_plat`-Tripel)* | **0** | **0** | **3** (`2` `automount.rs`, `1` `path.rs`) | **`0` `allow`/`cfg_attr`**, `0` Dummy-Tripel, `&MountRequest<'_>`, Deduplizierung nach `ferrum-vfs-server` |
| **`hud/` + `lib.rs::hud`** | 9 Dateien (`5.510 LOC`) + `lib.rs` | **1** (`geometry.rs:86`) | **0** | **1** (`dispatch.rs:1424`) | **4** (`1` `lib.rs:22`, `1` `hud/mod.rs:18`, `2` `scroll.rs:119,126`) | **`0` unbedingte `allow`**, `0` `too_many_arguments`, `lib.rs`-Modul-Gate entfernt, `3` präzise Einzel-`cfg_attr` |
| **Angrenzend: `feterm/`** | `feterm/{mod,render}.rs` (`352 LOC`) | **0** | **0** | **2** (`render.rs:53,131`) | **1** Crate-/Modul-Gate (`feterm/mod.rs:11`) | **`0` `too_many_arguments`** via `&mut FeTermSurface<'_>`, gezieltes Item-Gating statt `#![cfg_attr(...)]` |

### 2.1 Detailinventar `crates/kernel/src/tty/` (`33` Attribute → `1` präzises `cfg_attr`)

| Datei & Zeile | Symbol & aktuelles Attribut | Reale Aufrufer im Codebestand (IST) | Geplante Maßnahme |
|---|---|---|---|
| [`tty/mod.rs`](../../crates/kernel/src/tty/mod.rs) Z. `18, 20, 23, 28` | `4× #[allow(unused_imports)]` auf `pub use {ldisc, manager, vim_cmd, vt}::*` | Unbenutzte Re-Exports (`LdiscMode`, `TtySession`, `MAX_SESSIONS`, `parse_vim_command`, `ansi_16_rgb`, `TtyCursorShape`) triggern in `main.rs` (`mod tty;` privat) `unused_imports` | Re-Exports in `tty/mod.rs` exakt auf über `crate::tty::*` genutzte Typen zuschneiden; Test-Imports direkt aus Submodulen (`vt::ansi_16_rgb`) beziehen → alle `4` `#[allow(unused_imports)]` entfernen |
| [`tty/mod.rs`](../../crates/kernel/src/tty/mod.rs) Z. `255` | `#[allow(dead_code)] pub ldisc: LineDiscipline` | Produktiv genutzt in `hud/dispatch.rs` (`Z. 2176` u. a.) und `hud/loop_tick.rs` (`Z. 441–443`) | Attribut **ersatzlos entfernen** |
| [`tty/mod.rs`](../../crates/kernel/src/tty/mod.rs) Z. `306, 320` | `transfer_from`, `append_from` (`2× #[allow(dead_code)]`) | Produktiv genutzt in `runtime.rs:791`, `main.rs:703`, `hud/dispatch.rs:767` | Beide Attribute **ersatzlos entfernen** |
| [`tty/mod.rs`](../../crates/kernel/src/tty/mod.rs) Z. `405, 411, 424, 430, 436` | `line_count`, `total_visual_rows`, `max_scrollback_lines`, `buffered_bytes`, `scroll_offset` (`5× #[allow(dead_code)]`) | Produktiv genutzt in `tty/manager.rs:504`, `ipc/gateways/sysinfo.rs:613–615`, `hud/dispatch.rs`, `hud/loop_tick.rs:426` | Alle `5` Attribute **ersatzlos entfernen** |
| [`tty/mod.rs`](../../crates/kernel/src/tty/mod.rs) Z. `442, 453` | `scroll_up`, `scroll_down` (`2× #[allow(dead_code)]`) | **Nur in `#[cfg(test)]`** (`tty/mod.rs:835–847`); Live-HUD nutzt `SmoothScrollPhysics` + `set_visual_scroll_offset` / `scroll_to_offset` | Präzise mit `#[cfg(test)]` kapseln (oder `#[cfg_attr(not(test), allow(dead_code))]` gemäß `AGENTS.md`) |
| [`tty/mod.rs`](../../crates/kernel/src/tty/mod.rs) Z. `463, 475, 481, 491, 531, 541` | `scroll_to_offset`, `set_visual_scroll_offset`, `last_non_empty_line`, `find_scrollback_match`, `reset_scroll`, `iter_window_styled_lines` (`6× #[allow(dead_code)]`) | Produktiv genutzt in `hud/dispatch.rs`, `hud/loop_tick.rs:432` und `tty/vim_cmd.rs:482` | Alle `6` Attribute **ersatzlos entfernen** |
| [`tty/mod.rs`](../../crates/kernel/src/tty/mod.rs) Z. `558` | `#[allow(dead_code)] pub fn collect_visual_rows` | **Veraltet:** Im Live-HUD vollständig durch `collect_visual_rows_window` abgelöst; einziger Aufruf in `tty/mod.rs:890` (`#[test]`) | Toten Legacy-Helfer **entfernen**; Wrapping-Unit-Test in `tty/mod.rs:890` auf `collect_visual_rows_window(0, 5, 4)` umstellen (`-37 LOC`) |
| [`tty/mod.rs`](../../crates/kernel/src/tty/mod.rs) Z. `596, 623, 630, 636, 647` | `collect_visual_rows_window`, `iter_window_lines`, `iter_recent_lines`, `clear_scrollback`, `session_state` (`5× #[allow(dead_code)]`) | Produktiv genutzt in `hud/dispatch.rs`, `hud/loop_tick.rs`, `hud/glass.rs`, `tty/manager.rs`, `ipc/gateways/sysinfo.rs` | Alle `5` Attribute **ersatzlos entfernen** |
| [`tty/manager.rs`](../../crates/kernel/src/tty/manager.rs) Z. `54, 330, 372` | `CompassDir::from_index`, `SessionManager::set_fullscreen`, `SessionManager::has_session` (`3× #[allow(dead_code)]`) | **`0` Aufrufer im gesamten Workspace** (Iteration nutzt `CompassDir::ALL`, HUD nutzt `toggle_fullscreen()`, Belegung nutzt `get().is_some()` / `occupied_mask()`) | Alle `3` toten Helfer **ersatzlos entfernen** |
| [`tty/vt.rs`](../../crates/kernel/src/tty/vt.rs) Z. `141` | `#[allow(dead_code)] pub enum TtyCursorShape` | Feld `VtParser::cursor_shape` setzt nur `Block`; `Beam` & `Underline` werden mangels `DECSCUSR`-Zweig nie konstruiert | `CSI Ps SP q` (`DECSCUSR`: `0..=2 -> Block`, `3..=4 -> Underline`, `5..=6 -> Beam`) mit `1`-Byte-Intermediate-Merker (`b' '`) in `VtParser` ergänzen + Unit-Test → `#[allow(dead_code)]` entfällt |
| [`tty/serial_client.rs`](../../crates/kernel/src/tty/serial_client.rs) Z. `7, 47` | `probe_com1_present`, `try_read_com1_byte` (`2× #[cfg_attr(not(bare_metal), allow(dead_code))]`) | `probe_com1_present` wird auf **allen** Targets von `SerialTtyClient::probe()` (`Z. 84`) aufgerufen; `try_read_com1_byte` nur Bare-Metal (`hud/dispatch.rs:2098`) | Redundantes `cfg_attr` auf `probe_com1_present` entfernen; `try_read_com1_byte` behält sein regelkonformes Bare-Metal-`cfg_attr` |
| [`tty/vim_cmd.rs`](../../crates/kernel/src/tty/vim_cmd.rs) Z. `411` | `#[allow(non_snake_case)]` auf Testfunktion `..._gg_G_jk_...` | Nur wegen Großbuchstabe `G` im Testnamen | Testfunktion in `..._gg_shift_g_jk_...` umbenennen → Attribut entfällt |

### 2.2 Detailinventar `crates/kernel/src/fs/` & Deduplizierung mit `crates/vfs-server/`

Nach dem M12-Microkernel-Umbau gibt es in `crates/kernel/src/fs/` drei konkrete Aufräum-Hebel:

1. **Deduplizierung der 3 duplizierten ESP-/Pfad-Helfer nach
   [`crates/vfs-server/src/lib.rs`](../../crates/vfs-server/src/lib.rs):**
   - `EspMatchTier` und `classify_esp_candidate`
     ([`crates/kernel/src/fs/automount.rs`](../../crates/kernel/src/fs/automount.rs)
     Z. `12, 24`) sowie `immediate_virtual_child`
     ([`crates/kernel/src/fs/path.rs`](../../crates/kernel/src/fs/path.rs)
     Z. `92`) haben im Ring-0-Kernel **keinen einzigen Produktions-Aufrufer** mehr, existieren aber als
     private Kopien in [`crates/vfs-server/src/main.rs`](../../crates/vfs-server/src/main.rs) (`Z. 88–108`
     und `Z. 282`).
   - Alle drei reinen `#![no_std]`-Funktionen samt ihren Unit-Tests ziehen nach
     [`crates/vfs-server/src/lib.rs`](../../crates/vfs-server/src/lib.rs) um (bereits fester Bestandteil von
     `make test` via `cargo test -p ferrum-storage-drv -p ferrum-vfs-server -p ferrum-audio-drv --lib`), und
     `crates/vfs-server/src/main.rs` importiert sie direkt aus `ferrum_vfs_server`.
   - Effekt: `0` Code-Duplikat zwischen Ring 0 und Ring 3, **alle 3 `#[cfg_attr(not(test), allow(dead_code))]`
     in `crates/kernel/src/fs/` entfallen**, und `fs/automount.rs` kann direkt in
     `VfsState::auto_mount_boot_esp`
     aufgehen.
2. **Abbau der 10 verwaisten `(_storage, _usb, _plat)`-Dummy-Parameter-Tripel auf `VfsState`:**
   - In [`crates/kernel/src/fs/mod.rs`](../../crates/kernel/src/fs/mod.rs) nehmen `stat_path`, `read_dir`,
     `read_file_range`, `write_file`, `create_dir`, `remove_file`, `remove_dir`, `unmount` und `sync_all`
     (sowie `automount::auto_mount_boot_esp`) noch `(_storage: &mut BlockSubsystem, _usb: &mut UsbSubsystem,
     _plat: &mut dyn HalPlatform)` entgegen, ohne sie jemals anzufassen.
   - Das Entfernen dieser `30` toten Funktionsparameter verschlankt nicht nur `fs/mod.rs`, sondern auch die
     Aufrufer in [`crates/kernel/src/hud/dispatch.rs`](../../crates/kernel/src/hud/dispatch.rs),
     [`crates/kernel/src/runtime.rs`](../../crates/kernel/src/runtime.rs),
     [`crates/kernel/src/shell/proc_cmds.rs`](../../crates/kernel/src/shell/proc_cmds.rs),
     [`crates/kernel/src/shell/bootchart.rs`](../../crates/kernel/src/shell/bootchart.rs),
     [`crates/kernel/src/shell/completion.rs`](../../crates/kernel/src/shell/completion.rs) sowie
     [`crates/kernel/src/ipc/gateways/vfs.rs`](../../crates/kernel/src/ipc/gateways/vfs.rs) und
     [`crates/kernel/src/ipc/gateways/cpu.rs`](../../crates/kernel/src/ipc/gateways/cpu.rs) — und eliminiert
     in `fs/mod.rs` die letzten Imports auf `BlockSubsystem`, `UsbSubsystem` und `HalPlatform`.
3. **Explizites `&MountRequest<'_>` für Mount-Aufrufe:**
   - `VfsState::mount_by_dev(&mut self, dev_spec: &str, mountpoint: &str, mode: Option<MountMode>)` wird auf
     ein benanntes Parameter-Struct `VfsState::mount(&mut self, req: &MountRequest<'_>)` umgestellt
     (verhindert
     Vertauschungen der beiden `&str`-Parameter `dev_spec` und `mountpoint`).

### 2.3 Detailinventar `crates/kernel/src/hud/`, `lib.rs` & angrenzendes `feterm/render.rs`

| Datei & Zeile | Symbol & aktuelles Attribut | Befund | Geplante Maßnahme |
|---|---|---|---|
| [`crates/kernel/src/lib.rs`](../../crates/kernel/src/lib.rs) Z. `22–33` | Modulweites `#[cfg_attr(any(bare_metal, not(target-*)), allow(dead_code))]` auf `pub mod hud;` | Verdeckt Warnungen im gesamten `hud`-Teilbaum unter `--lib`, obwohl alle Bare-Metal-Helfer in `hud/{geometry,glass}.rs` und `hud/{cursor,dispatch,loop_tick,transition}` bereits sauber mit `#[cfg(...)]` gekapselt sind | Modulweites `cfg_attr` auf `pub mod hud;` in `lib.rs` **ersatzlos entfernen** |
| [`hud/geometry.rs`](../../crates/kernel/src/hud/geometry.rs) Z. `86` | `#[allow(dead_code)] pub fn compute_vsplit_panes` | Aktiv genutzt in `hud/dispatch.rs:504` (`:vsplit`) **und** im Host-Unit-Test (`hud/geometry.rs:252`) | `#[allow(dead_code)]` **ersatzlos entfernen** |
| [`hud/dispatch.rs`](../../crates/kernel/src/hud/dispatch.rs) Z. `1424` | `#[allow(clippy::too_many_arguments)] fn exec_shell_cmd_into_session` (`8` Parameter) | Einzige verbliebene `too_many_arguments`-Stelle in `hud/` (`SwitchSpec` in `hud/transition.rs:64` & `GlassRestoreSpec` in `hud/glass.rs:19` existieren bereits!) | Bündelung in `req: &mut ShellCmdExecReq<'_>` (`8 → 4` Parameter); `use_capture` + `captured_buf` verschmelzen typsicher zu `Option<&'a mut String>` |
| [`hud/mod.rs`](../../crates/kernel/src/hud/mod.rs) Z. `18` & [`hud/scroll.rs`](../../crates/kernel/src/hud/scroll.rs) Z. `119, 126` | `FADE_OUT_DURATION_MS` (`not(bare_metal)`), `SmoothScrollPhysics::{pos, velocity}` (`not(test)`) | Bereits exakt nach `AGENTS.md` minimal-invasiv gegatet | **Unverändert beibehalten** (Best-Practice-Referenz) |
| [`feterm/render.rs`](../../crates/kernel/src/feterm/render.rs) Z. `53, 131` & [`feterm/mod.rs`](../../crates/kernel/src/feterm/mod.rs) Z. `11–14` | `2× #[allow(clippy::too_many_arguments)]` auf `render_dirty_cells` (`12` Param.) / `render_single_cell` (`11` Param.) + modulweites `#![cfg_attr(bare_metal, allow(dead_code, unused_imports))]` | Direkt angrenzender `120-Hz`-HUD-Zellrenderer aus M13 | Zielpuffer-Parameter in `surface: &mut FeTermSurface<'_>` bündeln (`12 → 6` bzw. `11 → 6` Parameter); modulweites `#![cfg_attr(...)]` in `feterm/mod.rs` durch gezielte Item-Gates ersetzen |

### 2.4 Saubere Abgrenzung zu `[TD-34]` (`#57`), `[TD-12]` (`#39`) und `[TD-41]` (`#67`)

Damit sich parallele Backlog-Tickets ohne Merge-Konflikte ergänzen, gelten klare Modulgrenzen:

- **`[TD-14]` ([#41](https://github.com/stefc/ferrum/issues/41) — dieses Ticket):** Bereinigt `tty/`, `fs/`
  (inkl. Deduplizierung nach `crates/vfs-server/src/lib.rs`), `hud/`, `lib.rs` (`pub mod hud;`) und den
  unmittelbaren Zell-Render-Kontext in `feterm/{mod,render}.rs`.
- **`[TD-34]` ([#57](https://github.com/stefc/ferrum/issues/57)):** Nachdem M13 bereits `audio/`, `terminal/`
  und `jetbrains_mono_data.rs` entfernt hat, verbleiben für `#57` die Öffnung der reinen Daten-/Formatierlogik
  in `runtime.rs`/`panic.rs` für Host-`--lib`, die Kapselung globaler `static mut`-Puffer (`TTY_SERVER`,
  `ROW_SCRATCH_BUF`, `CURSOR_PLANE_BUF`) sowie der Abbau der pauschalen `#[allow(dead_code)]`-Attribute auf
  `mod ipc;` und `mod proc;` in [`crates/kernel/src/main.rs`](../../crates/kernel/src/main.rs) (`Z. 40, 46`).
- **`[TD-12]` ([#39](https://github.com/stefc/ferrum/issues/39)):** Beim geplanten Modul-Split von
  [`crates/kernel/src/graphics/atlas.rs`](../../crates/kernel/src/graphics/atlas.rs) (`1.277 LOC`, `7×`
  `too_many_arguments`) und
  [`crates/kernel/src/graphics/footer.rs`](../../crates/kernel/src/graphics/footer.rs)
  (`1.067 LOC`, `7×` `too_many_arguments`) wird dasselbe Referenz-Struct-Muster (`SpriteCanvas<'a>`) auf
  `graphics/` ausgerollt.
- **`[TD-41]` ([#67](https://github.com/stefc/ferrum/issues/67)):** Konsolidiert die viermaligen
  `any(feature = "target-a1181", ...)`-Gates auf drei Plattform-Features (`platform-core2`, `platform-ivy`,
  `platform-broadwell`); alle in `[TD-14]` gesetzten `cfg_attr`-Bedingungen bleiben orthogonal (`not(test)`
  bzw. `not(all(target_arch = "x86_64", target_os = "none"))`).

---

## 3. Stack-schonende Kontext- & Parameter-Structs (`16-KiB`-Kernel-Stack)

Gemäß `AGENTS.md` reserviert `crates/kernel/kernel.ld` exakt `16 KiB` Kernel-Stack hinter der ungemappten
`4-KiB`-`__stack_guard_page` (`scripts/check-stack-sizes.py`: **`<= 2.048 B`** pro Funktion,
`kernel_main <= 1.536 B`). Alle neuen Parameter-Bündel sind daher reine Borrow-Views ohne große Arrays und
werden **ausschließlich per Referenz (`&` / `&mut` = `8 B` Zeiger im System-V-AMD64-Register `rdi`..`r9`)**
übergeben:

```rust
// 1. crates/kernel/src/fs/mod.rs — Typsichere Mount-Anfrage (verhindert dev_spec/mountpoint-Vertauschung)
#[derive(Debug, Clone, Copy)]
pub struct MountRequest<'a> {
    pub dev_spec: &'a str,
    pub mountpoint: &'a str,
    pub mode: Option<MountMode>,
}

impl VfsState {
    pub fn mount(&mut self, req: &MountRequest<'_>) -> Result<VfsMountWire, VfsErr> { /* ... */ }
}

// 2. crates/kernel/src/hud/dispatch.rs — Reduziert exec_shell_cmd_into_session von 8 auf 4 Parameter
struct ShellCmdExecReq<'a> {
    dir: tty::CompassDir,
    trimmed_base: &'a str,
    now_ms: u64,
    /// `Some(buf)` aktiviert den heap-allozierten Capture-Server (`alloc_zeroed` + `init_in_place`);
    /// `None` schreibt direkt in `sess.server` und auf `COM1`.
    capture_into: Option<&'a mut alloc::string::String>,
}

#[inline(never)]
fn exec_shell_cmd_into_session(
    boot_info: &BootInfo,
    rt: &mut KernelRuntimeState,
    plat: &mut KernelHalPlatform,
    req: &mut ShellCmdExecReq<'_>,
) -> Option<crate::shell::ShellAction> { /* ... */ }

// 3. crates/kernel/src/feterm/render.rs — Ziel-RAM-Oberfläche (0 VRAM-Reads!) für 120-Hz-Dirty-Cells
pub struct FeTermSurface<'a> {
    pub dst_ram: &'a mut [u32],
    pub stride: usize,
    pub width: usize,
    pub height: usize,
    pub origin_x: usize,
    pub origin_y: usize,
    pub default_bg: u32,
}

pub fn render_dirty_cells(
    grid: &mut FeTermGrid,
    font_set: &FgfFontSet,
    cache: &mut FgfGlyphCache,
    hex_mask: Option<&HexCellMask>,
    surface: &mut FeTermSurface<'_>,
    sync_held_frames: u32,
) -> DirtyRenderStats { /* ... */ }
```

**Stack- & Niche-Sicherheitsgarantie:**
- Keines der drei Structs wird jemals über `alloc_zeroed` erzeugt (reine kurzlebige Borrow-Views); der
  heap-allozierte Capture-`TtySessionServer` innerhalb von `exec_shell_cmd_into_session` nutzt unverändert
  `alloc_zeroed` + `TtySessionServer::init_in_place(raw)` (explizites `ptr::write` aller
  Enum-/`Option`-Felder).
- Durch die Übergabe als `8-Byte`-Referenz und die Beibehaltung von `#[inline(never)]` auf
  `exec_shell_cmd_into_session` bleibt das Stack-Frame von `dispatch_shell_line` unverändert unter `1.400 B`
  (und gewinnt durch 4 eingesparte Register-/Stack-Argumente sogar leichten Headroom).

---

## 4. Umsetzungsphasen

- **Phase 1 — `tty/`-Cleanup & `DECSCUSR`-Vervollständigung (`crates/kernel/src/tty/`):**
  - `19` überflüssige `#[allow(dead_code)]`-Attribute auf aktiven `TtySessionServer`-Feldern und -Methoden
    in [`crates/kernel/src/tty/mod.rs`](../../crates/kernel/src/tty/mod.rs) entfernen.
  - Veraltetes `TtySessionServer::collect_visual_rows` sowie die unbenutzten Helfer `CompassDir::from_index`,
    `SessionManager::set_fullscreen` und `SessionManager::has_session` in
    [`crates/kernel/src/tty/manager.rs`](../../crates/kernel/src/tty/manager.rs) entfernen; Wrapping-Test in
    `tty/mod.rs` auf `collect_visual_rows_window` umstellen.
  - `scroll_up` und `scroll_down` mit `#[cfg(test)]` kapseln; `pub use`-Re-Exports in `tty/mod.rs` bereinigen
    (`0` `#[allow(unused_imports)]`); `DECSCUSR` (`CSI Ps SP q`) in
    [`crates/kernel/src/tty/vt.rs`](../../crates/kernel/src/tty/vt.rs) inkl. Unit-Test verdrahten;
    redundantes `cfg_attr` auf `probe_com1_present` in `tty/serial_client.rs` und `#[allow(non_snake_case)]`
    in `tty/vim_cmd.rs` entfernen.
- **Phase 2 — `fs/`-Proxy-Verschlankung, `&MountRequest<'_>` & `vfs-server`-Deduplizierung:**
  - `EspMatchTier`, `classify_esp_candidate` und `immediate_virtual_child` samt Unit-Tests nach
    [`crates/vfs-server/src/lib.rs`](../../crates/vfs-server/src/lib.rs) verschieben, in
    [`crates/vfs-server/src/main.rs`](../../crates/vfs-server/src/main.rs) wiederverwenden und die
    Ring-0-Duplikate
    aus `crates/kernel/src/fs/{automount,path}.rs` entfernen.
  - Alle `10` verwaisten `(_storage, _usb, _plat)`-Parameter-Tripel aus `VfsState`
    ([`crates/kernel/src/fs/mod.rs`](../../crates/kernel/src/fs/mod.rs)) und deren Aufrufern in `hud/`,
    `runtime.rs`, `shell/` und `ipc/gateways/` entfernen; `MountRequest<'a>` für `VfsState::mount` einführen.
- **Phase 3 — `hud/`- & `lib.rs`-Bereinigung (`crates/kernel/src/hud/`, `lib.rs`):**
  - Modulweites `allow(dead_code)`-`cfg_attr` auf `pub mod hud;` in
    [`crates/kernel/src/lib.rs`](../../crates/kernel/src/lib.rs) sowie `#[allow(dead_code)]` auf
    `compute_vsplit_panes` in [`crates/kernel/src/hud/geometry.rs`](../../crates/kernel/src/hud/geometry.rs)
    entfernen.
  - `ShellCmdExecReq<'a>` in [`crates/kernel/src/hud/dispatch.rs`](../../crates/kernel/src/hud/dispatch.rs)
    einführen und `#[allow(clippy::too_many_arguments)]` auf `exec_shell_cmd_into_session` entfernen.
- **Phase 4 — Angrenzender `FeTerm`-Surface-Kontext & Voll-Verifikation (`crates/kernel/src/feterm/`):**
  - `FeTermSurface<'a>` in [`crates/kernel/src/feterm/render.rs`](../../crates/kernel/src/feterm/render.rs)
    einführen (`0` `clippy::too_many_arguments`), Aufrufer nachziehen und das modulweite `#![cfg_attr(...)]`
    in [`crates/kernel/src/feterm/mod.rs`](../../crates/kernel/src/feterm/mod.rs) auf echte Bedarfsstellen
    einschränken.

---

## 5. Verifikations- & Abnahmekriterien

1. **Statisches Lint-Inventar-Gate (`rg`):**
   - `rg -n "#!?\[allow\(" crates/kernel/src/tty crates/kernel/src/fs crates/kernel/src/hud crates/kernel/src/feterm/render.rs`
     liefert **`0` Treffer**.
   - Alle verbleibenden `cfg_attr(..., allow(dead_code))` in `tty/`, `fs/` und `hud/` beschränken sich auf
     exakt **4 dokumentierte Einzelstellen**: `tty/serial_client.rs` (`try_read_com1_byte`, Bare-Metal-only),
     `hud/mod.rs` (`FADE_OUT_DURATION_MS`, Bare-Metal-only) und `hud/scroll.rs` (`pos`, `velocity`,
     `not(test)`).
2. **Host-Tests & Feature-Matrix (`make test`):**
   - `cargo test -p ferrum-kernel --lib` (featurelos + `--features heap-zero-on-free` + alle
     `target-*`-/Plattform-Features) sowie `cargo test -p ferrum-vfs-server --lib` laufen grün (inkl. der
     migrierten `EspMatchTier`-/Pfad-Tests und des neuen `DECSCUSR`-Cursor-Tests).
3. **Host- & Bare-Metal-Clippy (`make clippy` / `ci.yml`):**
   - `cargo clippy -p ferrum-kernel --lib -- -D warnings` (featureloser Host-Lauf gemäß `AGENTS.md`) sowie
     `make clippy` über alle Bare-Metal-Kernel-Targets und `ferrum-vfs-server` laufen mit **`0` Warnungen**.
4. **Stack-, Microkernel-Isolations-, ISA- & QEMU-Smoke-Gates:**
   - `make kernels-release` besteht `python3 scripts/check-stack-sizes.py` (jedes Frame `<= 2.048 B`,
     `kernel_main <= 1.536 B`), `python3 scripts/check-driver-isolation.py --strict` (`0` Symbole aus
     `ferrum_hal_{usb,storage,fs,audio}` in `ferrum-kernel`) und `python3 scripts/check-isa-gates.py`.
   - `make test-qemu-smoke` bootet im Single-Core- (`-smp 1`) und SMP-Modus (`-smp 2`) fehlerfrei ins HUD
     inkl. Auto-Mount (`/boot/efi` RO, `/mnt/data` RW) und Ring-3-Applet-Ausführung.
