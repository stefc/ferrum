# Plan: Streaming-fähige `SharedMem`-/`Lease`-Pipes ohne `64-KiB`-Stdin-Limit

**Tracking:** Backlog-Ticket `[TD-28]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#51](https://github.com/stefc/ferrum/issues/51)

---

## 1. Kontext & Problemstellung

In ϜerrumΩΣ laufen reguläre Shell-Befehle und Pipe-Filter (`grep`, `head`, `tail`, `wc`, `xxd`) strikt
isoliert in den Ed25519-signierten Ring-3-Utilities unter `/boot/efi/EFI/FERRUM/*.elf` (insbesondere
[`crates/shellutils/src/main.rs`](../../crates/shellutils/src/main.rs) und
[`crates/fsutils/src/main.rs`](../../crates/fsutils/src/main.rs)) über den gemeinsamen ABI-Vertrag in
[`crates/uabi/src/lib.rs`](../../crates/uabi/src/lib.rs) und das Laufzeit-SDK
[`crates/user-rt/`](../../crates/user-rt).

Shell-Pipelines der Form `cmd1 | cmd2 | cmd3 [>|>> /mnt/data/out]` zeigen im aktuellen Stand jedoch drei
strukturelle Einschränkungen:

1. **Sequentielle Store-and-Forward-Ausführung statt echtem Streaming:** Jede Stufe einer Pipeline muss
   vollständig terminieren (`run_process_sync`), ihre gesamte Ausgabe als String im Kernel-Heap ansammeln
   und diese erst nach `sys_exit` als statisches Byte-Array an die nächste Stufe übergeben.
2. **Stille Zeilen-/Größenkappung & RAM-Spitzen:** Die erste Stufe (`exec_shell_cmd_into_session`) leitet
   ihre Ausgabe durch einen temporären `TtySessionServer` und liest am Ende nur `iter_recent_lines(512)`
   aus (effektiv ca. `32–64 KiB` Scrollback-Fenster), während Ring-3-Stufen ihre komplette Ausgabe in den
   globalen Singleton-Puffer `USER_TTY_CAPTURE` (`MAX_TTY_CAPTURE_BYTES = 4 MiB`, früher `64 KiB` /
   `256 KiB`) kopieren und die Folgestufe dasselbe Volumen nochmals in `ACTIVE_EXEC_STATE.stdin` klont.
3. **Fehlendes Backpressure & fehlendes `EPIPE` (Early-Reader-Close):** Bei einer Pipeline wie
   `cat /mnt/data/big.bin | xxd | head -n 5` liest `cat` die gesamte Datei bis zum Ende ein, statt sofort
   abzubrechen, sobald `head` nach 5 Zeilen sein Lese-Ende schließt. Ebenso nutzt `xxd` im Pipe-Modus noch
   ein hartes `16-KiB`-Abbruchlimit, und `tail` verlässt sich auf wahlfreien Rückwärts-Offset-Zugriff
   (`read_stdin_chunk(total - 1, ...)`) statt auf einen echten Streaming-Zeilenring.

Ziel von `[TD-28]` ([#51](https://github.com/stefc/ferrum/issues/51)) ist die Umstellung von
Multi-Stage-Pipelines auf **echte, seitenbasierte `SharedMem`-SPSC-Ringpuffer** (`16 KiB` = `4 × 4 KiB` pro
Kante) mit atomarem `head`/`tail`-Fortschritt, `Endpoint`-/`Pulse`-gestützter Blockierung (Backpressure bei
vollem bzw. leerem Ring), sauberem `EOF` beim Producer-Exit, sofortigem `BrokenPipe` (`Errno::PeerDead` /
`EPIPE`) beim frühen Consumer-Exit sowie gleichzeitiger Ausführung von Producer- und Consumer-Prozessen über
die `PerCpuRunQueue` (`BSP + AP1..AP3`).

---

## 2. Code-IST-Analyse (`dev` nach Milestone M13 vs. `research`)

Ein exakter Abgleich des aktuellen Hauptentwicklungszweigs (`dev`, Stand M13) zeigt, welche Vorarbeiten in
M13 bereits gelandet sind und warum die eigentliche Streaming-Integration im Laufzeitpfad noch offen ist:

### 2.1 Bereits auf `dev` vorhandene Bausteine (M13 Phase 5 & 6)

- **Isolierter Ringpuffer-Prototyp
  ([`crates/kernel/src/ipc/pipe_stream.rs`](../../crates/kernel/src/ipc/pipe_stream.rs), `201 LOC`):**
  - M13 Phase 5 hat `PipeStreamRing` (`DEFAULT_PIPE_RING_BYTES = 16 * 1024`) mit `PipeErr::WouldBlock`,
    `PipeErr::BrokenPipe`, `close_writer()`, `close_reader()` und einem `1-MiB`-Host-Unit-Test eingeführt.
  - **Ehrlicher IST-Befund:** Die Datei trägt `#![allow(dead_code)]` und wird im gesamten Kernel-Laufzeitpfad
    noch nirgends aufgerufen (`0` Aufrufer außerhalb ihres eigenen `#[cfg(test)]`-Moduls). Zudem nutzt sie
    einen Kernel-Heap-`Vec<u8>` statt physischer `SharedMemObject`-Frames (`sys_mem_map`).
- **Vollwertiger Shell-AST-Parser
  ([`crates/kernel/src/shell/parser.rs`](../../crates/kernel/src/shell/parser.rs), `384 LOC`):**
  - Unterstützt Single-/Double-Quotes, Backslash-Escapes, `$?`/`$PWD`/`$MODEL`/`$TERM`/`$LAYOUT`,
    Befehlsverkettung (`;`, `&&`, `||`), beliebig lange `ParsedPipeline`-Stufen und Redirects (`>`, `>>`).
  - **Ehrlicher IST-Befund:** Auch `shell/parser.rs` trägt noch `#![allow(dead_code)]`; der aktive
    HUD-Dispatcher ([`crates/kernel/src/hud/dispatch.rs`](../../crates/kernel/src/hud/dispatch.rs) Z. `1607`)
    ruft weiterhin den älteren String-Splitter `crate::shell::pipe::parse_pipeline`
    ([`crates/kernel/src/shell/pipe.rs`](../../crates/kernel/src/shell/pipe.rs)) auf.
- **Ausgelagertes Userspace-ABI-Crate ([`crates/uabi/`](../../crates/uabi)):**
  - In Commit `dcac9a6` wurden `uabi.rs` und `uabi_wire.rs` als eigenständiges `#![forbid(unsafe_code)]`-Crate
    `ferrum-uabi` extrahiert (`CAP_STDIO = 0`, `OP_TTY_WRITE = 0x0001`, `OP_EXEC_GET_ARGS = 0x0002`,
    `OP_EXEC_READ_STDIN = 0x0003`).

### 2.2 Engpässe im aktuellen Ausführungs- und Userspace-Pfad

1. **Sequentielles Capture in [`crates/kernel/src/hud/dispatch.rs`](../../crates/kernel/src/hud/dispatch.rs)
   (`Z. 1216–1650`):**
   - `dispatch_shell_line` führt `trimmed_base` über `exec_shell_cmd_into_session` aus. Bei gesetztem
     `use_capture` wird ein kompletter `TtySessionServer` per `alloc_zeroed` auf dem Heap angelegt und
     anschließend über `cap.iter_recent_lines(512)` in `captured_buf: String` serialisiert — alles oberhalb
     von `512` Zeilen geht bereits vor der ersten Pipe-Stufe verloren, und Binärdaten werden durch Zeilen-
     und UTF-8-Konvertierung verfälscht.
   - Danach iteriert `apply_pipe_and_redirect` streng seriell (`for raw_stage in &parsed_pipe.stages`) über
     `exec_ring3_pipe_stage`, wobei jede Stufe erst startet, wenn die vorherige beendet ist.
   - Auch `>>`-Append-Redirects in `apply_pipe_and_redirect` (`Z. 1376`) lesen bestehende Zieldateien derzeit
     nur in einen starren `64-KiB`-Puffer (`alloc::vec![0u8; 64 * 1024]`) ein und überschreiben die Datei
     komplett.
2. **Globale Singletons in [`crates/kernel/src/ipc/services.rs`](../../crates/kernel/src/ipc/services.rs) &
   [`crates/kernel/src/shell/proc_cmds.rs`](../../crates/kernel/src/shell/proc_cmds.rs):**
   - `run_elf_applet_with_stdin` (`proc_cmds.rs` Z. `573–660`) legt `verb`, `args`, `cwd` und den gesamten
     `stdin_bytes`-Slice im globalen `ACTIVE_EXEC_STATE` ab und fängt `OP_TTY_WRITE` im globalen
     `USER_TTY_CAPTURE` ab.
   - Weil `ACTIVE_EXEC_STATE` und `USER_TTY_CAPTURE` globale Singletons (statt pro-Prozess im `Process`-PCB
     verankert) sind, können zwei Ring-3-Applets einer Pipeline aktuell **nicht gleichzeitig** auf `BSP` und
     `AP1..AP3` laufen, ohne sich gegenseitig Argumente, `stdin` und `stdout` zu überschreiben.
3. **Offset-basiertes `read_stdin_chunk` in
   [`crates/user-rt/src/syscall.rs`](../../crates/user-rt/src/syscall.rs) &
   [`crates/shellutils/src/main.rs`](../../crates/shellutils/src/main.rs):**
   - `read_stdin_chunk(byte_offset, buf)` übergibt bei jedem Syscall einen absoluten `byte_offset` und
     erwartet `(got, total)` zurück (`if off >= total { break; }`). Bei einem echten Stream ist `total` vor
     `EOF` unbekannt!
   - `applet_tail` (`shellutils/src/main.rs` Z. `578–638`) springt per `read_stdin_chunk(total - 1, ...)` ans
     Stream-Ende und scannt rückwärts — das funktioniert nur auf fertig gepufferten Dateien, nicht auf
     Live-Streams.
   - `applet_xxd` (`shellutils/src/main.rs` Z. `769–782`) bricht im Pipe-Modus hart bei `off >= 16 * 1024` ab.
   - `applet_cat` (`fsutils/src/main.rs` Z. `657–668`) verweigert Binärdateien mit `[FS] binary file ...`
     und konvertiert Nicht-ASCII-Bytes zu `'?'`, sodass `cat big.bin | xxd` derzeit keine rohen Binärströme
     transportieren kann.
4. **Kapazität von `SHMEM_TABLE` ([`crates/kernel/src/ipc/shmem.rs`](../../crates/kernel/src/ipc/shmem.rs)):**
   - `MAX_SHMEM_OBJECTS = 24` besitzt derzeit noch kein `destroy`/`release_ref`-Lifecycle-Management für
     kurzlebige Pipe-Segmente (bislang nur langlebige `64-KiB`-Treiber-Transferfenster).

---

## 3. Zielarchitektur & Technische Spezifikation

### 3.1 Überblick & Datenfluss (`SharedMem`-SPSC-Ring + Wakeup-Pulses)

Jede Pipe-Kante $k \in \{0, \dots, M-2\}$ einer $M$-stufigen Pipeline
(`stage_0 | stage_1 | ... | stage_{M-1}`)
wird durch ein kernelverwaltetes **`SharedPipeChannel`**-Objekt repräsentiert, das aus **5 physischen
4-KiB-Frames** (`20 KiB` gesamt: `1` Control-Header-Page + `4` Daten-Pages = `16 KiB` Ringkapazität) in einem
refcount-verwalteten `SharedMemObject` besteht.

```mermaid
flowchart LR
    subgraph P0["Ring-3 Producer (z. B. cat / coreutils)"]
        W["PipeWriter (user-rt)\nsys_mem_map(CAP_PIPE_OUT, RW)\nAtomic tail / head"]
    end

    subgraph SHM["SharedMemObject (5 x 4 KiB = 20 KiB, NX)"]
        HDR["Page 0: PipeShmControl (128 B)\nmagic, capacity=16384\nhead (Cacheline 0)\ntail, flags (Cacheline 1)"]
        DATA["Pages 1..4: 16-KiB Ringdaten\nbuf[0..16384]"]
    end

    subgraph P1["Ring-3 Consumer (z. B. grep / xxd / head)"]
        R["PipeReader (user-rt)\nsys_mem_map(CAP_PIPE_IN, RW)\nAtomic head / tail"]
    end

    subgraph KRN["Ring-0 Microkernel (ipc/pipe_stream.rs)"]
        WAIT["OP_PIPE_WAIT / OP_PIPE_CLOSE\nBlockiert bei voll/leer\nWakeup via Pulse + VEC_IPI_RESCHED"]
    end

    W -- "Zero-Syscall memcpy\nsolange writable > 0" --> DATA
    W -- "Release-Store tail" --> HDR
    DATA -- "Zero-Syscall memcpy\nsolange readable > 0" --> R
    R -- "Release-Store head" --> HDR
    W <-- "Ring voll / Wake Consumer" --> WAIT
    R <-- "Ring leer / EOF / EPIPE" --> WAIT
```

**Kernprinzip (Fastpath vs. Slowpath):**
- **Zero-Syscall-Fastpath in Ring 3:** Producer (`CAP_PIPE_OUT`) und Consumer (`CAP_PIPE_IN`) blenden das
  `SharedMem`-Handle einmalig beim Start via `sys_mem_map` (`PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX`)
  in ihr `USER_DYN_MAP`-Fenster ein. Solange Platz im `16-KiB`-Ring frei ist (bzw. ungelesene Bytes
  vorliegen),
  kopieren beide Prozesse Chunks direkt im Userspace ohne einen einzigen Syscall!
- **Backpressure-Slowpath über Kernel-Channel:** Nur wenn der Ring beim Schreiben **voll**
  (`tail - head == cap`)
  oder beim Lesen **leer** (`tail == head` bei noch offenem Writer) ist — oder wenn ein Übergang von
  *leer → nicht-leer* bzw. *voll → nicht-voll* einen wartenden Peer aufwecken muss (`waiters_mask != 0`) —
  ruft `ferrum-user-rt` den schlanken `KernelServiceKind::PipeChannel`-Opcode `OP_PIPE_WAIT` /
  `OP_PIPE_NOTIFY`
  auf.
- **Abwärtskompatibler Fallback (`OP_TTY_WRITE` / `OP_EXEC_READ_STDIN`):** Bestehende Applets, die einfach
  `BufWriter::flush_stdout()` (`OP_TTY_WRITE` auf `CAP_STDIO`) oder `read_stdin_stream(buf)`
  (`OP_EXEC_READ_STDIN` auf `CAP_STDIO`) aufrufen, profitieren **automatisch** ohne Code-Umbau: Besitzt der
  aufrufende Prozess im PCB eine gebundene `stdout_pipe` bzw. `stdin_pipe`, leitet der Kernel `OP_TTY_WRITE`
  bzw. `OP_EXEC_READ_STDIN` direkt in denselben `16-KiB`-`SharedPipeChannel` (inkl. echtem Scheduler-Blocking
  bei Backpressure und `Errno::PeerDead` bei `EPIPE`) um!

### 3.2 `#[repr(C)]` Shared-Memory-Layout (`ferrum-uabi`)

In [`crates/uabi/src/wire.rs`](../../crates/uabi/src/wire.rs) wird der Cross-Process-Header Cacheline-getrennt
(`64 B` Alignment zwischen Reader- und Writer-Atomics gegen False Sharing auf `BSP`/`AP1..AP3`) definiert:

```rust
/// Magic-Kennung einer gemappten SharedMem-Pipe (`"FRPIPE01"`).
pub const PIPE_SHM_MAGIC: u64 = 0x3130_4550_4950_5246;
/// Standard-Datenkapazität pro Pipe-Ring (`4` Seiten = `16.384 B`, Zweierpotenz!).
pub const PIPE_RING_DATA_BYTES: u32 = 16 * 1024;

pub const PIPE_FLAG_WRITER_CLOSED: u32 = 1 << 0;
pub const PIPE_FLAG_READER_CLOSED: u32 = 1 << 1;
pub const PIPE_WAIT_READER_SLEEPING: u32 = 1 << 0;
pub const PIPE_WAIT_WRITER_SLEEPING: u32 = 1 << 1;

/// Cacheline-isolierter SPSC-Steuerblock auf Seite 0 eines Pipe-`SharedMem`-Objekts (`128 B`).
/// Die Ringdaten folgen ab Byte-Offset `4096` (`Pages 1..=4`).
#[repr(C)]
pub struct PipeShmControl {
    // --- Cacheline 0 (0..64): Statische Metadaten + Consumer-eigener `head` ---
    pub magic: u64,
    pub capacity: u32,      // 16384 (Zweierpotenz, Index = pos & (capacity - 1))
    pub version: u32,       // 1
    pub head: AtomicU64,    // Monoton wachsender Lese-Zähler (nur Consumer schreibt)
    pub reader_wait: AtomicU32,
    pub _pad0: [u8; 36],

    // --- Cacheline 1 (64..128): Producer-eigener `tail` + Status-Flags ---
    pub tail: AtomicU64,    // Monoton wachsender Schreib-Zähler (nur Producer schreibt)
    pub state_flags: AtomicU32, // PIPE_FLAG_WRITER_CLOSED | PIPE_FLAG_READER_CLOSED
    pub writer_wait: AtomicU32,
    pub total_streamed: AtomicU64,
    pub _pad1: [u8; 40],
}
```

**Sicherheits-Invarianten gegen korrupte Ring-3-Peers (Untrusted Peer Safety):**
- Weil sowohl Producer als auch Consumer den Steuerblock schreibbar mappen müssen, validiert jede Seite
  beim Lesen `capacity == PIPE_RING_DATA_BYTES` (aus der vertrauenswürdigen lokalen Konstante, niemals blind
  als Teiler für `% 0`!) und klemmt `used = tail.wrapping_sub(head)` strikt auf `0..=PIPE_RING_DATA_BYTES`.
  Ein fehlerhafter Peer kann dadurch **niemals** einen Out-of-Bounds-Speicherzugriff oder Kernel-Fault im
  Nachbarprozess auslösen.
- Auf allen Zielplattformen (`A1181` Core 2 Duo bis `A1502` Broadwell) sind 64-Bit-`AtomicU64`-Loads/Stores
  (`mov` + `Acquire`/`Release`, bzw. `lock or` für `state_flags`) reines Baseline-x86_64 ohne `LZCNT`/`TZCNT`
  oder SSE4.1.

### 3.3 Neue Handle-Slots, Op-Codes & Pro-Prozess-Exec-Kontext

1. **ABI-Konstanten in [`crates/uabi/src/lib.rs`](../../crates/uabi/src/lib.rs):**
   - `pub const CAP_PIPE_IN: u32 = 15;` (`SharedMem` + `PipeChannel` oder kombiniertes Gateway-Paar: Slot `15`
     =
     `SharedMem` für `stdin`, Slot `16` = `SharedMem` für `stdout`, Slot `17` =
     `KernelServiceKind::PipeChannel`
     für Wait/Wake/Close).
   - Neue Op-Codes auf `CAP_STDIO` / `PipeChannel`:
     - `OP_EXEC_READ_STDIN_STREAM: u16 = 0x0004` (sequenzielles Lesen ohne Offset; liefert `words[0] = got`,
       `words[1] = eof_flag (0|1)`, blockiert den Aufrufer in `ProcessState::RecvBlocked` falls Ring leer &
       Writer aktiv).
     - `OP_PIPE_WAIT_READABLE: u16 = 0x0010`, `OP_PIPE_WAIT_WRITABLE: u16 = 0x0011`,
       `OP_PIPE_WAKE_PEER: u16 = 0x0012`, `OP_PIPE_CLOSE_END: u16 = 0x0013`.
   - Neuer negativer Fehlercode `Errno::BrokenPipe = -11` in
     [`crates/kernel/src/proc/handle.rs`](../../crates/kernel/src/proc/handle.rs) (wird bei geschlossener
     Consumer-Seite sofort an `OP_TTY_WRITE` / `PipeWriter::write` geliefert, damit Producer wie `cat` sich
     regulär mit Exit-Code `0` bzw. `EPIPE`-Status beenden).
2. **Pro-Prozess-Exec-Kontext im PCB
   ([`crates/kernel/src/proc/table.rs`](../../crates/kernel/src/proc/table.rs)):**
   - Statt des globalen `ACTIVE_EXEC_STATE`-Singletons erhält `Process` einen schlanken, optionalen
     `Box<ProcessExecEnv>`-Zeiger (`verb`, `args`, `cwd`, `stdin_pipe_id: Option<PipeId>`,
     `stdout_pipe_id: Option<PipeId>`, `pending_action: PendingShellAction`), der in `Process::init_in_place`
     explizit per `ptr::write(None)` initialisiert wird (`alloc_zeroed`-Niche-Schutz!).
   - Damit können $M$ Stufen einer Pipeline **gleichzeitig** als eigenständige Prozesse in `PROCESS_TABLE`
     existieren und parallel von `BSP` und `AP1..AP3` über `PerCpuRunQueue` ausgeführt werden.
3. **Refcount & Freigabe in `SharedMemTable`
   ([`crates/kernel/src/ipc/shmem.rs`](../../crates/kernel/src/ipc/shmem.rs)):**
   - `MAX_SHMEM_OBJECTS` wird von `24` auf `40` erhöht (`8` Treiber-Fenster + bis zu `16` parallele
     Pipe-Segmente + Reserve).
   - `SharedMemObject` erhält `ref_count: u32`; beim Schließen beider Pipe-Enden sowie beim Prozess-Teardown
     (`reap.rs`) dekrementiert `SHMEM_TABLE.release(mem_id, &mut backend)` den Zähler und gibt bei `0` alle
     `5` physischen 4-KiB-Frames leakfrei an den Buddy-Allokator zurück.

### 3.4 Parallele Multi-Stage-Pipeline-Orchestrierung & Scheduler-Integration

Für eine Pipeline `S_0 | S_1 | ... | S_{M-1} [>|>> path]` mit $M \ge 2$ (`MAX_PIPE_STAGES = 8`):

1. **Kanal-Aufbau:** Der Kernel legt $M - 1$ `SharedPipeChannel`-Instanzen (`PipeId(0..M-2)`) mit je einem
   `20-KiB`-`SharedMemObject` an.
2. **Prozess-Spawn aller Ring-3-Stufen:** Jede Stufe $S_i$ wird aus `COMMAND_REGISTRY` aufgelöst, über
   `PROCESS_TABLE.spawn(...)` erzeugt, erhält ihr eigenes `ProcessExecEnv` (`verb`, `args`, `cwd`), ihre
   regulären `install_caps_from_mask`-Capabilities sowie:
   - für $i > 0$: Lese-Ende von Kanal $i - 1$ (`stdin_pipe_id`, `CAP_PIPE_IN`),
   - für $i < M - 1$: Schreib-Ende von Kanal $i$ (`stdout_pipe_id`, `CAP_PIPE_OUT`),
   - für $i = M - 1$: Ausgabe entweder direkt in den Session-Streaming-Sink (live ins Terminal + `COM1` ohne
     `4-MiB`-Vollpufferung!) oder gestreamt in die Redirect-Zieldatei (`>`/`>>` auf `/mnt/data` in
     `16-KiB`-Blöcken, unter strikter Wahrung des `/boot/efi`- und `WPROT`-Schreibschutzes).
3. **Gleichzeitige Ausführung über `PerCpuRunQueue`:**
   - Alle $M$ Pipeline-Prozesse werden mit `PROCESS_FLAG_PIPELINE_TASK` markiert und via
     `enqueue_ready_process(pid_i, prio, None)` auf die Online-Kerne (`BSP`, `AP1..AP3`) verteilt
     (`VEC_IPI_RESCHED` weckt schlafende APs sofort aus `sti; hlt`).
   - Der `BSP`-Pipeline-Coordinator treibt in einer gedrosselten Warteschleife eigene `Ready`-Slices an,
     hält nebenbei Audio/HUD reaktionsfähig und wartet, bis alle $M$ Prozesse `Exited` oder `Faulted`
     erreicht haben.
   - **Automatischer Close bei Exit/Fault (`reap.rs`):** Beendet sich $S_i$ (z. B. `head -n 5` nach den ersten
     5 Zeilen!) oder tritt ein isolierter Ring-3-Fault auf, ruft `exit_process` / `mark_faulted` sofort
     `pipe_stream::close_process_pipes(pid)` auf:
     - Das Schließen von `stdout_pipe_id` setzt `PIPE_FLAG_WRITER_CLOSED` und weckt $S_{i+1}$ für sauberes
       `EOF` (`Ok(0)`).
     - Das Schließen von `stdin_pipe_id` setzt `PIPE_FLAG_READER_CLOSED` und weckt $S_{i-1}$ sofort mit
       `Errno::BrokenPipe`, sodass der vorgelagerte Producer (`cat`, `xxd`, …) augenblicklich ohne weiteren
       I/O-Durchlauf stoppt!

### 3.5 Anpassung der Streaming-Applets (`user-rt`, `shellutils`, `fsutils`)

- **`ferrum-user-rt` (`crates/user-rt/src/pipe.rs` neu):**
  - Bietet `StdinReader` und `StdoutWriter` (`<= 512 B` Stack-Footprint), die beim ersten Aufruf prüfen, ob
    `CAP_PIPE_IN`/`CAP_PIPE_OUT` belegt ist, das `SharedMem` einmalig via `sys_mem_map` einblenden und sonst
    transparent auf `OP_EXEC_READ_STDIN_STREAM` / `OP_TTY_WRITE` zurückfallen.
  - `read_stream(&mut self, dst: &mut [u8]) -> Result<usize, i64>` (`Ok(0)` = `EOF`).
  - `write_all(&mut self, src: &[u8]) -> Result<(), i64>` (liefert `Err(ERRNO_BROKEN_PIPE)` bei `EPIPE`).
- **`shellutils.elf` ([`crates/shellutils/src/main.rs`](../../crates/shellutils/src/main.rs)):**
  - `grep`, `head`, `wc`: Umstellung von `read_stdin_chunk(off, ...)` (`off >= total`) auf echtes
    EOF-getriebenes `StdinReader::read_stream(&mut chunk)` (`while let Ok(got) = reader.read_stream(...)`,
    Abbruch bei `got == 0` oder `BrokenPipe` beim `out.flush_stdout()`).
  - `tail`: Umstellung vom wahlfreien Rückwärts-Seek auf einen kompakten Ringpuffer der letzten `N` Zeilen
    im Userspace (über einen kleinen anonymen `HeapPool`-Puffer bzw. festen `32-KiB`-BSS-Ring für
    `tail -n N`),
    damit `tail` beliebig lange Streams (`> 10 MiB`) in konstantem $O(N)$ Speicher verarbeitet.
  - `xxd`: Entfernen des harten `off >= 16 * 1024`-Pipe-Deckels; `xxd` streamt sowohl aus `StdinReader` als
    auch aus VFS-Dateien beliebig große Datenmengen in `256-B`-Blöcken und beendet sich bei `BrokenPipe`
    (z. B. `xxd big.bin | head -n 8`) sofort sauber mit Exit-Code `0`.
- **`fsutils.elf` ([`crates/fsutils/src/main.rs`](../../crates/fsutils/src/main.rs)):**
  - `cat`: Schreibt bei aktivem Pipe-Stdout (`CAP_PIPE_OUT` vorhanden oder Flag `EXEC_FLAG_STDOUT_IS_PIPE` im
    `ExecArgsHeader.flags`) unverfälschte Rohbytes ohne `[FS] binary file`-Sperre und ohne
    ASCII-`'?'`-Ersetzung,
    während die interaktive Terminal-Schutzlogik (Binär-Warnung bei direkter Ausgabe ins TTY) erhalten bleibt!

---

## 4. Phased Implementation Plan

### Phase 1: ABI-Erweiterung (`ferrum-uabi`) & Refcount-fähiges `SharedMem`
- **Dateien:** [`crates/uabi/src/lib.rs`](../../crates/uabi/src/lib.rs),
  [`crates/uabi/src/wire.rs`](../../crates/uabi/src/wire.rs),
  [`crates/kernel/src/proc/handle.rs`](../../crates/kernel/src/proc/handle.rs),
  [`crates/kernel/src/ipc/shmem.rs`](../../crates/kernel/src/ipc/shmem.rs).
- **Arbeitspakete:**
  - `PipeShmControl` (`128 B`, Cacheline-getrennt, `#![forbid(unsafe_code)]`-Layouttests), `CAP_PIPE_IN`,
    `CAP_PIPE_OUT`, `CAP_PIPE_CTL`, `EXEC_FLAG_STDOUT_IS_PIPE`, `EXEC_FLAG_STDIN_IS_PIPE` und
    `Errno::BrokenPipe = -11` ergänzen.
  - `SharedMemTable` auf `MAX_SHMEM_OBJECTS = 40` erweitern und `retain(id)` / `release(id, backend)` für
    deterministische Frame-Freigabe nach Pipe-Teardown implementieren.

### Phase 2: Kernel-`SharedPipeChannel`, Blockierung/Wakeup & Pro-Prozess-`ProcessExecEnv`
- **Dateien:** [`crates/kernel/src/ipc/pipe_stream.rs`](../../crates/kernel/src/ipc/pipe_stream.rs),
  [`crates/kernel/src/ipc/services.rs`](../../crates/kernel/src/ipc/services.rs),
  [`crates/kernel/src/proc/table.rs`](../../crates/kernel/src/proc/table.rs),
  [`crates/kernel/src/proc/reap.rs`](../../crates/kernel/src/proc/reap.rs).
- **Arbeitspakete:**
  - `#![allow(dead_code)]` aus `pipe_stream.rs` entfernen und `PipeTable` (`MAX_ACTIVE_PIPES = 16`) auf Basis
    echter `SharedMemObject`-Frames (`1` Control-Page + `4` Daten-Pages) aufbauen.
  - Blocking-/Wakeup-Zustandsmaschine (`wait_readable`, `wait_writable`, `close_writer`, `close_reader`) mit
    `PerCpuRunQueue::enqueue_ready_process` + `VEC_IPI_RESCHED` verdrahten.
  - `ProcessExecEnv` in `Process` (inkl. `init_in_place`-Niche-Sicherheit) verankern und `OP_EXEC_GET_ARGS`,
    `OP_EXEC_READ_STDIN` / `OP_EXEC_READ_STDIN_STREAM` sowie `OP_TTY_WRITE` prozesslokal statt über das
    globale `ACTIVE_EXEC_STATE`-Singleton auflösen; automatischen Pipe-Close in `exit_process` und
    `mark_faulted` einhängen.

### Phase 3: Paralleler Multi-Stage-Pipeline-Runner & Streaming-Redirects (`>` / `>>`)
- **Dateien:** [`crates/kernel/src/shell/proc_cmds.rs`](../../crates/kernel/src/shell/proc_cmds.rs),
  [`crates/kernel/src/shell/parser.rs`](../../crates/kernel/src/shell/parser.rs),
  [`crates/kernel/src/hud/dispatch.rs`](../../crates/kernel/src/hud/dispatch.rs).
- **Arbeitspakete:**
  - Den neuen Quoting-/Chaining-Parser `shell::parser::parse_command_line` aktiv in `hud/dispatch.rs`
    einbinden (`#![allow(dead_code)]` entfernen).
  - `run_pipeline_streaming` in `shell/proc_cmds.rs` (`#[inline(never)]`, Stack-Frame `<= 1.024 B`)
    implementieren: spawnt alle Stufen einer Pipeline gleichzeitig, verbindet sie mit `SharedPipeChannel`s,
    lässt sie parallel auf `PerCpuRunQueue` laufen und streamt die Endausgabe direkt ins aktive TTY bzw. per
    Chunk-Write/Append nach `/mnt/data/...` (ohne `64-KiB`-Append-Puffer und ohne `/boot/efi`-Schreibzugriff).

### Phase 4: Userspace-Streaming-SDK (`ferrum-user-rt`) & Filter-Applets (`shellutils`, `fsutils`)
- **Dateien:** [`crates/user-rt/src/pipe.rs`](../../crates/user-rt/src/pipe.rs),
  [`crates/user-rt/src/lib.rs`](../../crates/user-rt/src/lib.rs),
  [`crates/user-rt/src/io.rs`](../../crates/user-rt/src/io.rs),
  [`crates/shellutils/src/main.rs`](../../crates/shellutils/src/main.rs),
  [`crates/fsutils/src/main.rs`](../../crates/fsutils/src/main.rs).
- **Arbeitspakete:**
  - Zero-Syscall-`StdinReader`/`StdoutWriter` über `sys_mem_map` + Slowpath-Wait in `ferrum-user-rt` bauen.
  - `grep`, `head`, `tail`, `wc`, `xxd` und `cat` auf unbegrenztes Streaming und sauberen `BrokenPipe`-Abbruch
    umstellen (Core-2-Duo-SSE2-ISA ohne `lzcnt`/`tzcnt` strikt wahren).

---

## 5. Verifikations- & Abnahmekriterien

1. **Host-Unit-Tests (`make test`):**
   - `cargo test -p ferrum-uabi -p ferrum-common -p ferrum-kernel --lib`:
     - `size_of::<PipeShmControl>() == 128` und Cacheline-Offset `offset_of!(PipeShmControl, tail) == 64`.
     - SPSC-Streaming-Test über `>= 4 MiB` Testdaten durch einen `16-KiB`-Ring mit wechselnden Chunk-Größen
       (Primzahl-Chunks wie `509 B` / `4093 B` über Ring-Wrap-Around-Grenzen), `0` Byte-Abweichungen und `0`
       geleakten `SharedMem`-Frames nach Teardown.
     - Untrusted-Peer-Fuzz-Test: manipulierte `head`/`tail`-Werte (`u64::MAX`, `tail - head > capacity`) im
       Shared-Memory führen weder zu Panics noch zu Out-of-Bounds-Slices.
     - Early-Reader-Close-Test (`head -n 5`): `close_reader()` weckt einen blockierten Writer sofort mit
       `Errno::BrokenPipe`, und ein Fault (`mark_faulted`) mitten in Stufe 2 einer 3-stufigen Pipeline
       beendet Stufe 1 per `BrokenPipe` und Stufe 3 per `EOF` ohne Zombie-Prozesse oder Deadlocks.
2. **Stack-, Clippy-, Treiber-Isolations- & ISA-Gates:**
   - `cargo clippy -p ferrum-kernel --lib -- -D warnings` und `make clippy` fehlerfrei (`0` Warnungen,
     `#![allow(dead_code)]` in `ipc/pipe_stream.rs` und `shell/parser.rs` entfernt).
   - `python3 scripts/check-stack-sizes.py`: alle Funktionen `<= 2.048 B`, `kernel_main <= 1.536 B`,
     `dispatch_shell_line <= 1.536 B`.
   - `python3 scripts/check-driver-isolation.py --strict` (`0` HAL-Treiber-Symbole in `ferrum-kernel`) sowie
     `python3 scripts/check-isa-gates.py` (`0` AVX/SSE4.1/`lzcnt`/`tzcnt` in `shellutils.elf` und
     `fsutils.elf`).
3. **QEMU-Smoke-Matrix (`make test-qemu-smoke`):**
   - Besteht auf `-smp 1`, `-smp 2` (`core2` / `A1181`) und `-smp 4,cores=2,threads=2` (`ivy` / `broadwell`).
   - Dedizierter Streaming-Testfall auf der Dual-Partition-Testdisk (`/mnt/data` `exFAT`):
     - Erzeugen bzw. Lesen einer `> 256 KiB` großen Datei: `cat /boot/efi/EFI/BOOT/BOOTX64.EFI | wc` liefert
       die exakte Byte-Größe (`> 64 KiB`) ohne Binär-Abbruch und ohne Kappung.
     - Multi-Stage-Early-Exit: `cat /boot/efi/EFI/BOOT/BOOTX64.EFI | xxd | head -n 4` liefert deterministisch
       4 Hex-Zeilen in wenigen Millisekunden (`EPIPE`-Kurzschluss statt Voll-Dump), und `mem` bestätigt danach
       `0` geleakte `SharedMem`-/Buddy-Seiten.
4. **Echte MacBook-Hardware (`A1181`–`A1502`, ausschließlich auf dem `FERRUMOS`-USB-Stick):**
   - Ausführung von `cat /boot/efi/EFI/FERRUM/DRV/storage-drv.elf | xxd | head -n 8` und
     `cat /boot/efi/EFI/BOOT/BOOTX64.EFI | wc > /mnt/data/pipe-wc.txt` auf `A1181` (`2C/2T` Core 2 Duo) und
     `A1278`/`A1425`/`A1502` (`2C/4T`), ohne das interne macOS-Volume zu berühren.
