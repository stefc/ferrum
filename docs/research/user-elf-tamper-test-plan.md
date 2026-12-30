# Plan: Automatisierter QEMU-Tamper-Negativtest für Ed25519-signierte Ring-3-Utilities (`EFI/FERRUM/*.elf`)

**Tracking:** Backlog-Ticket `[TD-27]` ([`docs/backlog-plan.md`](../backlog-plan.md)) · GitHub-Issue
[#50](https://github.com/stefc/ferrum/issues/50)

---

## 1. Ziel & Sicherheits-Motivation

Seit Milestone M11/M12 (`0`-Symbol-Microkernel `Phase B`) führt FerrumOS sämtliche regulären Shell-Befehle in
`8` statischen, Ed25519-signierten Multi-Entry-Ring-3-Utilities unter `/boot/efi/EFI/FERRUM/*.elf`
(`coreutils.elf`, `cpuutils.elf`, `fsutils.elf`, `hudutils.elf`, `hwutils.elf`, `kbdutils.elf`,
`procutils.elf`, `shellutils.elf`) aus. Die FAT32-EFI-Systempartition (`ESP`) ist auf einem USB-Stick oder
einer Dual-Boot-SSD physisch unverschlüsselt und von jedem Fremdsystem ohne Root-Hürde beschreibbar. Ein
Angreifer mit kurzem Zugriff auf das Boot-Medium könnte daher versuchen:

1. **Code-/Payload-Manipulation (`PT_LOAD`):** Maschinencode in `.text` oder Konstanten/Initialdaten in
   `.rodata`/`.data` eines bestehenden Utility-ELFs zu patchen,
2. **Capability-Eskalation (`PT_NOTE` `APP1`):** Die `required_caps`-Bitmaske eines unprivilegierten Applets
   (z. B. um `CAP_BIT_POWER_CTRL` oder `CAP_BIT_HW_CTRL`) in der Multi-Entry-Tabelle anzuheben, oder
3. **Signatur-/Metadaten-Fälschung (`PT_NOTE` `SIG1`):** Ein fremdsigniertes oder mit manipulierter Signatur
   versehenes `.elf`-Binary unter `/EFI/FERRUM/` einzuschleusen.

Während die kryptografische Prüflogik in `ferrum-common` und `ferrum-kernel` bereits durch synthetische
Host-Unit-Tests abgedeckt ist, testet die automatisierte Headless-QEMU/OVMF-Matrix
([`scripts/smoke-test-qemu.py`](../../scripts/smoke-test-qemu.py)) bislang ausschließlich den **Gut-Fall**
(`8` gültig signierte Utilities). Es fehlt ein echter **Ende-zu-Ende-Negativtest über den realen Boot-Stack**
(GPT-Image → FAT32-ESP → Ring-3-`vfs-server.elf` → `VerifiedElfCache` → `CommandRegistry` → `COM1`/HUD), der
beweist, dass manipulierte User-ELFs vor dem ersten Ring-3-Befehl deterministisch abgelehnt werden und das
System trotzdem fehler- und panic-frei mit den verbleibenden intakten Utilities ins Forge-Glass-HUD startet.

---

## 2. Exakter Code-IST-Befund

*(Hinweis zur Modulstruktur: Im ursprünglichen Kurztext von `[TD-27]` war noch vorläufig
`crates/kernel/src/proc/elf_verify.rs` genannt; im realen Codebestand liegt die
`#![forbid(unsafe_code)]`-Logik
sauber getrennt in [`crates/common/src/uelf.rs`](../../crates/common/src/uelf.rs) und
[`crates/common/src/elf_verify.rs`](../../crates/common/src/elf_verify.rs), eingebunden über
[`crates/kernel/src/proc/elf_cache.rs`](../../crates/kernel/src/proc/elf_cache.rs).)*

### 2.1 Immer aktive Ed25519-Prüfung in `uelf.rs` & `elf_cache.rs` (unabhängig von `REQUIRE_SIGNED`)

Im Gegensatz zum äußeren `FRLZ4K`-Kernel-Container im Bootloader (der im Dev/CI-Profil `REQUIRE_SIGNED=0`
unsignierte `FRLZ4K\0\x01`-Header zulässt und erst mit `--features require-signed-kernel` `v2` erzwingt) ist
die Ed25519-Signaturprüfung für **alle Ring-3-ELFs immer zwingend aktiv**:

- **Schlüssel-Verankerung ([`crates/common/build.rs`](../../crates/common/build.rs), Z. `138–202`, &
  [`Makefile`](../../Makefile), Z. `52–54`, `85–160`):**
  In Dev- und CI-Builds erzeugt `make user-signing-key` über
  [`scripts/gen-dev-signing-key.py`](../../scripts/gen-dev-signing-key.py) ein lokales Ed25519-Schlüsselpaar
  (`target/dev-keys/user-signing.{key,pub}`), signiert alle `8` Utilities sowie `4` Treiber-ELFs via
  [`scripts/sign-user-elf.py`](../../scripts/sign-user-elf.py) (`key_id = 1`) und bettet den zugehörigen
  32-Byte-Public-Key per `FERRUM_USER_ELF_PUBKEY` als `ferrum_common::EMBEDDED_USER_ELF_SIGNING_PUBKEY` fest
  in den Kernel ein (im Release-Build wird stattdessen `config/kernel-signing.pub` eingebettet).
- **Kanonischer Runtime-Verifier ([`crates/common/src/uelf.rs`](../../crates/common/src/uelf.rs),
  `verify_user_elf64_into`, Z. `256–456`):**
  1. Prüft ELF64-Header (`ET_EXEC`/`ET_DYN`, `EM_X86_64`), Abwesenheit von `PT_INTERP`, Lower-Half-Grenzen
     (`0x0040_0000..=0x0000_3FFF_FFFF_FFFF`), `4-KiB`-Alignment, Seiten-Überlappungsfreiheit und striktes
     **`W^X`** (`(p_flags & (PF_W | PF_X)) != (PF_W | PF_X)`).
  2. Parst alle `PT_NOTE`-Einträge mit Owner `FERRUM\0\0`: `NOTE_TYPE_APPLETS1` (`"APP1"`, `0x4150_5031`,
     padding-freie `32-B`-`AppletEntry`s, jeder `entry_vaddr` zwingend in einem `PF_R | PF_X`-Segment) sowie
     `NOTE_TYPE_SIG1` (`"SIG1"`, `0x5349_4731`, `72-B`-`FerrumSigDesc` mit `version == 1`).
  3. **Kein Unsigned-Bypass:** Fehlt `SIG1`, bricht `verify_user_elf64_into` sofort mit
     `Err(UserElfError::MissingSignature)` ab (Z. `402`); weicht `desc.key_id` von
     `DEFAULT_USER_ELF_KEY_ID` (`1`) ab, folgt `Err(UserElfError::KeyIdMismatch)` (Z. `403–405`).
  4. **Kanonischer Ed25519-Hash (`Z. 408–436`, bit-identisch zu `build_canonical_message` in
     [`scripts/sign-user-elf.py`](../../scripts/sign-user-elf.py), Z. `162–184`):**
     `ed25519::verify_strict_with` (RFC 8032 / ZIP-215) hasht nacheinander:
     - `ELF_SIG_DOMAIN` (`b"ferrum-elf64-v1\0"`),
     - `(e_entry, desc.version, desc.flags, desc.key_id)` Little-Endian,
     - falls `APP1` existiert: `applet_count as u32` + alle `32-B`-`AppletEntry`-Blobs,
     - für jedes `PT_LOAD`-Segment: `(p_vaddr, p_memsz, p_filesz, p_flags, p_align)` **plus** die kompletten
       Segment-Rohbytes `elf_bytes[p_offset .. p_offset + p_filesz]`.
  5. Jede 1-Bit-Abweichung in einem `PT_LOAD`-Segment, in `APP1` (z. B. `required_caps`) oder im
     `64-B`-Signaturfeld von `SIG1` liefert `Err(UserElfError::InvalidSignature)`, dessen `.as_str()`
     (Z. `107`) exakt **`"Ed25519 signature verification failed"`** zurückgibt.
- **Heap-schonender Cache-Import
  ([`crates/kernel/src/proc/elf_cache.rs`](../../crates/kernel/src/proc/elf_cache.rs),
  `VerifiedElfCache::verify_and_insert`, Z. `402–434`):**
  Alloziert `VerifiedElfPlan` (`~1,5 KiB`) per `alloc_zeroed` + `reset()` auf dem Heap (wahrt das
  `<= 2.048 B`-Stack-Limit) und alloziert **keinen einzigen physischen RO/RW-Buddy-Frame**, wenn
  `verify_user_elf64_into` fehlschlägt (`?` vor `VerifiedElfObject::from_plan`).
- **Diagnose-Gegenpfad `elfinfo` ([`crates/common/src/elf_verify.rs`](../../crates/common/src/elf_verify.rs),
  Z. `449–475`, & [`crates/kernel/src/shell/inspect_cmds.rs`](../../crates/kernel/src/shell/inspect_cmds.rs),
  `format_elfinfo`, Z. `463–534`):**
  Obwohl `format_elfinfo` `require_sig = false` übergibt, prüft `verify_elf64_into` jede vorhandene
  `SIG1`-Note (`if let Some(desc) = sig1`) ebenfalls strikt per `verify_strict_with` und meldet bei einem
  1-Bit-Tamper `[ELF-ERR] <pfad>: Ed25519 signature verification failed (<us> us)`.

### 2.2 Exaktes Boot- & Laufzeitverhalten in `proc_cmds.rs` bei manipuliertem `coreutils.elf`

Nach `auto_mount_boot_esp` ruft [`crates/kernel/src/runtime.rs`](../../crates/kernel/src/runtime.rs) (Z.
`1135`)
`boot_discover_and_selftest_utilities` in
[`crates/kernel/src/shell/proc_cmds.rs`](../../crates/kernel/src/shell/proc_cmds.rs) (Z. `812–1048`) auf:

1. **Deterministischer Scan (`Z. 834–845`):** Liest alle regulären `*.elf`-Dateien aus `/boot/efi/EFI/FERRUM`
   (das Unterverzeichnis `DRV` wird durch `e.kind == VFS_KIND_FILE` ignoriert) und sortiert sie per
   `sort_unstable_by_key` (`coreutils.elf` an Position 0).
2. **Sofortige Ablehnung vor `__discover` (`Z. 930–953`):** Für ein um 1 Bit manipuliertes `coreutils.elf`
   liefert `verify_and_cache_elf` `Err(ElfCacheError::Verify(UserElfError::InvalidSignature))`. Der Kernel
   gibt exakt folgende Zeile auf `COM1` und ins TTY-Bootlog aus und springt per `continue` zum nächsten ELF:
   ```text
   [PROC-ERR] coreutils.elf Signatur-/W^X-Verifikation fehlgeschlagen: Ed25519 signature verification failed (<N> B)
   ```
   - `COREUTILS_ELF_ID` (Z. `52`, `955–957`) bleibt `0` (`coreutils_elf_id() == None`).
   - `discover_utility_elf` wird **nicht** aufgerufen: Das manipulierte Binary erhält niemals Ring-3-CPU-Zeit
     (auch kein `__discover`), und in `COMMAND_REGISTRY` werden `0` Befehle aus `coreutils.elf` (`mem`,
     `date`, `version`, `heap`, `sys`, `uptime`, `bootchart`, `sysinfo`, `dmesg`, `power`) eingetragen.
3. **Isoliertes Weiterladen der übrigen `7` Utilities (`Z. 959–1012`):** `cpuutils.elf`, `fsutils.elf`,
   `hudutils.elf`, `hwutils.elf`, `kbdutils.elf`, `procutils.elf` und `shellutils.elf` bestehen die Prüfung,
   registrieren ihre Applets über `__discover` und der Kernel bilanziert:
   ```text
   [PROC] discovered 7 utilities (<M> commands) from /boot/efi/EFI/FERRUM/
   ```
4. **Kontrollierter Skip des Boot-Selbsttests (`Z. 1014–1017`):** Da `coreutils_elf_id().is_none()` gilt,
   überspringt der Kernel den `mem`/`date`-Selbsttest ohne Panic oder Fault:
   ```text
   [PROC-ERR] coreutils.elf nicht geladen — Ring-3-Selbsttest uebersprungen
   ```
5. **Sauberer HUD-Start & Laufzeit-Isolation (`diag_cmds.rs` Z. `232–295`, `proc_cmds.rs` Z. `736–758`,
   `1060–1158`):**
   - Der Kernel schließt den Boot normal ab (`[SHELL] Ready on COM1`, HUD aktiv, Krabbe rostfarben = OK).
   - Direkte Eingabe eines `coreutils`-Befehls (z. B. `mem`) trifft keinen Eintrag in `COMMAND_REGISTRY` und
     liefert `[ERR] Unknown command: 'mem' (try 'help' or 'utils')`.
   - `run mem` bzw. `run coreutils mem` fällt auf `run_coreutils_applet` zurück und bricht kontrolliert mit
     `[PROC] run 'mem': coreutils.elf nicht verifiziert/geladen` ab (ebenso überspringt `ipcbench` in Z.
     `1213`
     sauber den Ring-3-Teil mit `Ring-3 Benchmarks : uebersprungen (coreutils.elf nicht geladen)`).
   - Befehle aus den `7` intakten Utilities (`utils`, `ls`, `ps`, `elfinfo`) laufen uneingeschränkt in Ring 3.

### 2.3 Abgrenzung zu `EFI/FERRUM/DRV/*.elf` & bestehenden Kernel-/Bootloader-Tests

| Artefakt-Klasse | Lade- & Prüfpfad | Aktueller Negativtest-Status |
|---|---|---|
| **Kernel-Container** (`EFI/BOOT/kernel.a*`, `FRLZ4K v2`) | `ferrum-boot` vor LZ4-Entpacken (`REQUIRE_SIGNED=1`) | Manuelles Runbook in `ferrum-qemu-testing` §6; `PT_NOTE` `.note.ferrum.sig` geplant in [#38](https://github.com/stefc/ferrum/issues/38) |
| **Bootloader-PE** (`BOOTX64.EFI`, `BOOTIA32.EFI`, `boot.efi`) | Host-Prüfung via [`scripts/verify-ferrum.py`](../../scripts/verify-ferrum.py) | Wechselseitige PE-Signatur `.fsig` + `WIN_CERTIFICATE` geplant in [#10](https://github.com/stefc/ferrum/issues/10) |
| **Ring-3-Treiber-Server** (`EFI/FERRUM/DRV/*.elf`) | UEFI-Preload (`fs_boot.rs`) → `BootInfo.boot_modules_addr` → `supervisor::ingest_boot_modules` (`verify_and_cache_elf`) | Gleicher `uelf`-Verifier! Manipuliertes `audio-drv.elf` fehlt in `[BOOTMOD] verified ...`; manipuliertes `usb-drv`/`storage-drv`/`vfs-server` verhindert erwartungsgemäß den `/boot/efi`-Mount |
| **Ring-3-Utilities** (`EFI/FERRUM/*.elf`) | Laufzeit-VFS-Read nach `/boot/efi`-Mount → `boot_discover_and_selftest_utilities` (`verify_and_cache_elf`) | **Fehlt in QEMU** → **Gegenstand dieses Plans (`[TD-27]` / [#50](https://github.com/stefc/ferrum/issues/50))** |

---

## 3. Design des automatisierten QEMU-Tamper-Negativtests

### 3.1 Isolierte In-Image-Manipulation ohne Berührung von `target/esp/` oder `target/ferrumos.img`

[`scripts/smoke-test-qemu.py`](../../scripts/smoke-test-qemu.py) legt bereits ein flüchtiges
Arbeitsverzeichnis
`tempfile.TemporaryDirectory(prefix="ferrum-smoke-")` (Z. `270`) an und kopiert `target/ferrumos.img` sowie
`OVMF_VARS.fd` pro Testfall separat. Der neue Negativtest-Case **`a1278_elf_tamper`** arbeitet ausschließlich
auf einer dedizierten Image-Kopie `tmp / "boot-a1278-tamper.img"` — weder `target/esp/` noch
`target/ferrumos.img` werden verändert:

```mermaid
flowchart TD
    IMG["target/ferrumos.img\n(unverändert, Read-Only-Quelle)"] -->|"shutil.copy2"| TMP["tmp/boot-a1278-tamper.img\n(isolierte Kopie in TemporaryDirectory)"]
    TMP -->|"GPT LBA 1 lesen -> esp_lba (2048)\nmcopy ::/EFI/FERRUM/coreutils.elf"| EXT["Extrahiertes coreutils.elf im RAM"]
    EXT -->|"1) PT_LOAD .text Mitte ^= 0x01"| T1["coreutils.elf (überschrieben)\nCode-Tamper"]
    EXT -->|"2) PT_NOTE SIG1 Signatur[31] ^= 0x01"| T2["zz_badsig.elf (zusätzlich)\nSignatur-Tamper"]
    EXT -->|"3) PT_NOTE APP1 required_caps ^= 0x2000"| T3["zz_badcap.elf (zusätzlich)\nCapability-Escalation-Tamper"]
    T1 & T2 & T3 -->|"mcopy -o -i boot-a1278-tamper.img@@offset"| PATCHED["Manipulierte FAT32-ESP\n(7 intakte + 3 manipulierte ELFs)"]
    PATCHED -->|"Headless QEMU/OVMF (a1278, -smp 2)"| BOOT["Kernel-Boot & VFS-Mount /boot/efi"]
    BOOT --> VERIFY["boot_discover_and_selftest_utilities\nverify_and_cache_elf (uelf::verify_user_elf64_into)"]
    VERIFY -->|"3x Err(InvalidSignature)"| REJ["COM1: 3x [PROC-ERR] ... Ed25519 signature verification failed\n0 Ring-3-Spawns für manipulierte ELFs"]
    VERIFY -->|"7x Ok(ElfObjectId)"| OK7["COM1: [PROC] discovered 7 utilities\nHUD + COM1-Shell bereit (ferrum>)"]
    REJ & OK7 --> REPL["Interaktive COM1-Gegenprobe:\nutils (7 ELFs) | mem (Unknown) | run mem (nicht geladen) | elfinfo (ELF-ERR)"]
```

### 3.2 Drei kombinierte Angriffsvektoren in einem einzigen QEMU-Bootlauf

Da `boot_discover_and_selftest_utilities` alle `*.elf`-Dateien in `/boot/efi/EFI/FERRUM/` alphabetisch prüft,
lassen sich **drei kryptografische Manipulationsarten in einem einzigen QEMU-Lauf (`~3 s` mit KVM)** ohne
Mehrkosten abdecken:

1. **Vektor A — `PT_LOAD`-Code-Tamper an `::/EFI/FERRUM/coreutils.elf` (Hauptforderung aus `#50`):**
   - Ein reiner Python-Stdlib-Helper `tamper_elf_pt_load_mid(data: bytes) -> tuple[bytes, int]` parst die
     ELF64-Program-Header (`e_phoff`, `e_phentsize`, `e_phnum`), wählt das erste ausführbare `PT_LOAD`-Segment
     (`p_type == 1` und `(p_flags & 0x5) == 0x5`, `p_filesz > 0`), berechnet deterministisch die Segmentmitte
     `off = p_offset + (p_filesz // 2)` und kippt genau 1 Bit (`buf[off] ^= 0x01`).
   - Weil `off` mitten in `.text` liegt, bleiben ELF64-Header, Program-Header-Tabelle, `W^X`-Flags, Alignment
     und Entry-Adressen zu `100 %` valide — der Fehler **muss** zwingend in der Ed25519-Prüfung
     (`UserElfError::InvalidSignature`) anschlagen und darf nicht schon im Struktur-Parser hängenbleiben.
2. **Vektor B — `SIG1`-Signatur-Tamper an `::/EFI/FERRUM/zz_badsig.elf`:**
   - Ein Helper `tamper_elf_sig1_byte(data: bytes) -> tuple[bytes, int]` lokalisiert in `PT_NOTE` den Eintrag
     `name == b"FERRUM\0\0"` mit `note_type == 0x5349_4731` (`SIG1`, `descsz == 72`) und kippt im
     64-Byte-Signaturfeld Byte `31` (`desc_off + 8 + 31`, also in der unteren Hälfte von `S` bzw. oberen
     Hälfte
     von `R`, garantiert ohne zufällige Header-Korruption) mit `^= 0x01`.
   - Wird als zusätzliche Datei `::/EFI/FERRUM/zz_badsig.elf` ins temporäre Image kopiert (sortiert nach
     `shellutils.elf`).
3. **Vektor C — `APP1`-Capability-Escalation-Tamper an `::/EFI/FERRUM/zz_badcap.elf`:**
   - Ein Helper `tamper_elf_app1_caps(data: bytes) -> tuple[bytes, int]` lokalisiert `NOTE_TYPE_APPLETS1`
     (`0x4150_5031`), sucht das erste Applet mit `name != "__discover"` (z. B. `mem` mit `caps = 0x0003`) und
     kippt in `required_caps` (Offset `+24` im `32-B`-`AppletEntry`) das `CAP_BIT_POWER_CTRL`-Bit
     (`^= 0x2000`), während `_pad == 0` und `entry_vaddr` gültig bleiben.
   - Beweist Ende-zu-Ende, dass die `APP1`-Capability-Tabelle kryptografisch unter der Ed25519-Signatur
     geschützt ist und jede nachträgliche Rechteausweitung auf der ESP mit `InvalidSignature` scheitert.

*(Optionaler Host-Precheck im selben Helper: Vor dem `mcopy -o` ins Image verifiziert `smoke-test-qemu.py`
mit `scripts/sign-user-elf.py::verify_signed_elf`, dass alle drei mutierten Puffer exakt mit
`"Ed25519-Signaturpruefung fehlgeschlagen"` statt einem Strukturfehler abgewiesen werden — falls
`user-signing.pub`
unter `target/dev-keys/user-signing.pub` bzw. `config/kernel-signing.pub` vorliegt.)*

### 3.3 Exakte `COM1`-Assertions (`required_markers`, `forbidden_markers` & Interaktive Befehle)

Im Gegensatz zu den bestehenden Gut-Fällen (die pauschal `forbidden_markers = ["[PROC-ERR]"]` setzen) prüft
der
Case `a1278_elf_tamper (Ed25519 1-Bit-Tamper PT_LOAD + SIG1 + APP1) -smp 2` präzise Positiv- und
Negativ-Marker:

- **Zwingend erwartete Boot-Marker (`required_markers`):**
  - `"[KERNEL]"`, `"[USB]"`, `"/boot/efi"`
  - `"[PROC-ERR] coreutils.elf Signatur-/W^X-Verifikation fehlgeschlagen: Ed25519 signature verification failed"`
  - `"[PROC-ERR] zz_badcap.elf Signatur-/W^X-Verifikation fehlgeschlagen: Ed25519 signature verification failed"`
  - `"[PROC-ERR] zz_badsig.elf Signatur-/W^X-Verifikation fehlgeschlagen: Ed25519 signature verification failed"`
  - `"[PROC] cpuutils.elf verified"`
  - `"[PROC] fsutils.elf verified"`
  - `"[PROC] hudutils.elf verified"`
  - `"[PROC] hwutils.elf verified"`
  - `"[PROC] kbdutils.elf verified"`
  - `"[PROC] procutils.elf verified"`
  - `"[PROC] shellutils.elf verified"`
  - `"[PROC] discovered 7 utilities"`
  - `"[PROC-ERR] coreutils.elf nicht geladen — Ring-3-Selbsttest uebersprungen"`
  - `"[SHELL] Ready on COM1"`
- **Streng verbotene Marker (`forbidden_markers`, zusätzlich zu `FATAL_MARKERS` `PANIC` / `PAGE FAULT` /
  `GENERAL PROTECTION` / `DOUBLE FAULT`):**
  - `"[PROC] coreutils.elf verified"`
  - `"[PROC] zz_badcap.elf verified"`
  - `"[PROC] zz_badsig.elf verified"`
  - `"[PROC] discovered 8 utilities"`
  - `"[PROC] discovered 9 utilities"`
  - `"[PROC] discovered 10 utilities"`
  - `"[RING3 mem]"`, `"[RING3 date]"`, `"[PROC] ring3 selftest OK"`
  - `"[PROC-ERR] cpuutils.elf"`, `"[PROC-ERR] fsutils.elf"`, `"[PROC-ERR] hudutils.elf"`,
    `"[PROC-ERR] hwutils.elf"`, `"[PROC-ERR] kbdutils.elf"`, `"[PROC-ERR] procutils.elf"`,
    `"[PROC-ERR] shellutils.elf"`
- **Interaktive `COM1`-Gegenproben nach HUD-Start (`interactive_commands`):**
  1. `("utils", ["[UTILS] 7 Ring-3 Utility-ELFs", "cpuutils", "fsutils", "shellutils"])` *(und zusätzlich
     sicherstellen, dass `coreutils`, `zz_badcap`, `zz_badsig` nicht als geladene Utilities auftauchen)*,
  2. `("mem", ["[ERR] Unknown command: 'mem'"])` *(beweist, dass `coreutils` keine Befehle in
     `COMMAND_REGISTRY` einschleusen konnte)*,
  3. `("run mem", ["[PROC] run 'mem': coreutils.elf nicht verifiziert/geladen"])` *(beweist, dass auch der
     direkte `run`-Fallback blockiert ist)*,
  4. `("elfinfo /boot/efi/EFI/FERRUM/coreutils.elf", ["[ELF-ERR] /boot/efi/EFI/FERRUM/coreutils.elf: Ed25519 signature verification failed"])`
     *(unabhängige Live-Gegenprobe durch `cpuutils.elf` über VFS + `elf_verify.rs`)*,
  5. `("ls /boot/efi/EFI/FERRUM | grep coreutils", ["coreutils.elf"])` *(beweist, dass `fsutils.elf` +
     Ring-3-Pipe zu `shellutils.elf` trotz abgelehntem `coreutils.elf` voll funktionsfähig sind)*.

---

## 4. Integration in `scripts/smoke-test-qemu.py`, `Makefile` & CI-Budget

1. **Gezielte Filterbarkeit in [`scripts/smoke-test-qemu.py`](../../scripts/smoke-test-qemu.py)
   (`--filter`):**
   - Ergänzung eines optionalen CLI-Arguments `--filter <substring>` (Default: `None` = alle Cases), sodass
     sowohl die gesamte Matrix (`make test-qemu-smoke`) als auch der isolierte Tamper-Lauf
     (`python3 scripts/smoke-test-qemu.py --image target/ferrumos.img --filter tamper`) jederzeit direkt
     aufrufbar sind.
   - `mcopy` (`mtools`) wird vor dem Aufbau des Tamper-Images per `shutil.which("mcopy")` geprüft. Da
     `make-usb-img.sh` `mcopy` bereits zwingend voraussetzt (Z. `35`), ist es in jeder Build-/QEMU-Umgebung
     vorhanden; fehlt es bei einem extern übergebenen `--image`, schlägt der Case explizit als `FAIL` fehl
     (kein stilles Überspringen eines Sicherheits-Gates!).
2. **`Makefile`-Integration ([`Makefile`](../../Makefile)):**
   - `make test-qemu-smoke` führt automatisch die erweiterte Smoke-Matrix inklusive `a1278_elf_tamper` aus.
   - Optionales Komfort-Target `test-qemu-tamper`
     (`python3 scripts/smoke-test-qemu.py --image $(IMG_OUT) --filter tamper`)
     ermöglicht schnelle lokale Security-Regressionstests in wenigen Sekunden.
3. **CI- & Laufzeit-Budget ([`.github/workflows/ci.yml`](../../.github/workflows/ci.yml)):**
   - **QEMU-Smoke-Matrix (`make test-qemu-smoke`):** Der einzelne `a1278_elf_tamper`-Lauf benötigt keine
     AHCI-/NVMe-Zusatzlaufwerke (nur GPT-Boot-Disk + `qemu-xhci` + `usb-kbd`, `-smp 2`) und kostet mit KVM
     lediglich **`~2,5–3,5 s`** (unter reinem TCG `~8–12 s`), erhöht die Gesamtzeit der 13-teiligen
     QEMU-Matrix also um `< 5 %`.
   - **Schneller Host-Artefakt-Tamper-Check für GitHub Actions (`ci.yml`):** Da `ci.yml` auf `ubuntu-latest`
     aktuell `make esp-release` ohne QEMU/OVMF baut, kann zusätzlich ein `< 100 ms` schneller Python-Check
     (z. B.
     `python3 scripts/sign-user-elf.py --self-test-tamper target/esp/EFI/FERRUM/coreutils.elf --pubkey ...`
     oder ein dedizierter Testmodus) die drei Bit-Flip-Mutationen direkt nach `make esp-release` auf den real
     kompilierten Release-ELFs gegen den eingebetteten Public Key prüfen.

---

## 5. Konkrete Umsetzungsschritte & Abnahmekriterien

### Umsetzungsschritte

1. **Tamper-Mutations- & GPT-ESP-Patch-Helfer in
   [`scripts/smoke-test-qemu.py`](../../scripts/smoke-test-qemu.py):**
   - `read_gpt_esp_offset(img_path: Path) -> int` (liest `first_lba` aus GPT-LBA 1, analog
     [`scripts/verify-ferrum.py`](../../scripts/verify-ferrum.py) Z. `390–397`),
   - `tamper_elf_pt_load_mid(data: bytes) -> bytes`, `tamper_elf_sig1_byte(data: bytes) -> bytes` und
     `tamper_elf_app1_caps(data: bytes) -> bytes`,
   - `prepare_tampered_boot_image(src_img: Path, dst_img: Path) -> None` (kopiert `src_img` nach `dst_img`,
     extrahiert `::/EFI/FERRUM/coreutils.elf` per `mcopy`, wendet alle drei 1-Bit-Flips im Speicher an und
     schreibt `coreutils.elf`, `zz_badsig.elf` sowie `zz_badcap.elf` per `mcopy -o` ausschließlich in
     `dst_img`).
2. **Neuen Testfall `a1278_elf_tamper` + `--filter`-Option registrieren:**
   - Case mit den exakten `required_markers`, `forbidden_markers` und den 5 interaktiven `COM1`-Befehlen in
     die
     `cases`-Liste von `scripts/smoke-test-qemu.py` aufnehmen.
   - Optionales Target `test-qemu-tamper` im [`Makefile`](../../Makefile) ergänzen (und Kompatibilität mit der
     geplanten Plattform-Kernel-Konsolidierung `[TD-41]` / [#67](https://github.com/stefc/ferrum/issues/67)
     beachten, indem im Tamper-Case keine modellspezifischen `kernel.a1278`-Strings abgefragt werden).
3. **Verifikation & Dokumentation:**
   - Sicherstellen, dass `sha256sum target/ferrumos.img` und `target/esp/EFI/FERRUM/coreutils.elf` vor und
     nach `make test-qemu-smoke` bit-identisch bleiben.
   - Runbook-Hinweis in `.agents/skills/ferrum-qemu-testing/SKILL.md` §6 ergänzen.

### Abnahmekriterien (Definition of Done)

- [ ] `python3 scripts/smoke-test-qemu.py --image target/ferrumos.img --filter tamper` besteht reproduzierbar
      und weist alle drei 1-Bit-Manipulationen (`PT_LOAD` in `coreutils.elf`, `SIG1` in `zz_badsig.elf`,
      `APP1` in `zz_badcap.elf`) mit `Ed25519 signature verification failed` nach.
- [ ] `0` Kernel-Panics, `0` Exceptions (`#PF`/`#GP`/`#DF`), `0` ausgeführte Instruktionen aus manipulierten
      ELFs; die übrigen `7` Ring-3-Utilities laden vollständig (`[PROC] discovered 7 utilities`), und die
      interaktiven `COM1`-Gegenproben (`utils`, `mem`, `run mem`, `elfinfo`, `ls | grep`) bestehen.
- [ ] `target/ferrumos.img` und `target/esp/` bleiben nach dem Testlauf bit-identisch
  (`scripts/verify-ferrum.py target/ferrumos.img --allow-unsigned-dev` grün).
- [ ] Die vollständige QEMU-Smoke-Matrix (`make test-qemu-smoke`) sowie `make test` und `make clippy` laufen
      ohne Regression grün durch.
