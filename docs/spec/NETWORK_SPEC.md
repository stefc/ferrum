# ϜerrumΩΣ Netzwerkstack-Spezifikation: IPv6-Only & Lokale MacBook-Vernetzung

**Version:** 0.2.0-draft (an FerrumOS angepasst; übernommene Basis: `0.1.0-draft`)  
**Status:** Entwurf – **Post-`v1.0`-Architektur** *(nicht Teil von `M9`–`M14` / `v1.0`; vgl.
[`roadmap.md`](../roadmap.md))*  
**Zielplattform:** ϜerrumΩΣ (`#![no_std]` Rust, aktuell Single-Core Ring-0-Unikernel) auf
Legacy-Intel-MacBooks (**A1181**, **A1278**, **A1425**, **A1502**, später **A1708**)  
**Fokus:** Reiner IPv6-Stack (kein IPv4-Legacy), Zero-Copy-`PacketLease`-Pools, kabellose lokale
P2P-/Mesh-Vernetzung über Bluetooth und WLAN (IEEE 802.11) mit pragmatischem Bring-up über `virtio-net` und
Ethernet.

---

## 0. Einordnung & Anpassungen gegenüber dem Ursprungsentwurf

Gemäß [`roadmap.md`](../roadmap.md) liegt Netzwerk/WLAN ausdrücklich **außerhalb von `v1.0`** (Ausblick nach
`v1.0`, Punkt 3: *„USB-WLAN oder Ethernet, danach interner WLAN-Chip“*). Aktueller Entwicklungsstand ist
`v0.8.0` abgeschlossen (M1–M8) mit M9 (`FAT32 Read-Only` + `exFAT Read/Write` + `/boot/efi`) in Arbeit.

Diese Spezifikation passt den ursprünglichen plattformunabhängigen Entwurf (`0.1.0-draft`) verbindlich an die
realen Architektur-, Hardware- und Sicherheitsinvarianten von ϜerrumΩΣ an:

| Thema | Ursprungsentwurf (`0.1.0-draft`) | Anpassung an ϜerrumΩΣ (`0.2.0-draft`) |
|---|---|---|
| **Zielhardware** | Apple Silicon (`DART`, `BCM4387`, PCIe/UART-BT) & Intel | **Nur Intel-x86_64-MacBooks:** `A1181`, `A1278`, `A1425`, `A1502` (später `A1708`). Kein Apple Silicon, kein `DART`, kein `BCM4387`, kein 6-GHz-Band. |
| **Privilege- & Isolationsmodell** | Ring-3-Actors mit Register-IPC & signierten App-Manifesten | **Heute:** Single-Core **Ring-0-`#![no_std]`-Architektur** mit zyklusfreien HAL-Crates, Cargo-Feature-Gating & `#![forbid(unsafe_code)]` für Parser/Krypto. **Später (`N6`):** klarer Migrationspfad zu Ring-3-Actors. |
| **IOMMU / DMA-Schutz** | Strikte IOMMU-Isolierung vorausgesetzt (`DART`/`VT-d`) | **Ehrlicher Ist-Stand:** Nur `DMAR`-Basis-Audit vorhanden ([`acpi.rs`](../../crates/kernel/src/arch/acpi.rs)), noch **keine** eigene VT-d-Domain-Programmierung. `A1181` hat kein `DMAR`; auf `A1502` ist Apple-EFI-VT-d aktiv (`[TD-07]`). DMA-Pools liegen in `ZoneDma32` (`< 4 GiB`). |
| **Bluetooth-Generation & Bus** | BLE 5.0+, L2CAP CoC (`0x0023`), PCIe/UART/USB | Auf Intel-MacBooks hängt BT am **internen USB-Bus** (z. B. `BRCM20702`-Hub `0A5C:4500 [FS]`). **Kein BLE 5.0+:** `A1181` = BT 2.1+EDR (kein BLE), `A1278`/`A1425`/`A1502` = BT 4.0 (Core-Spec-4.0-Risiko für L2CAP CoC!), `A1708` = BT 4.2. |
| **WLAN-Architektur** | Einheitlicher Broadcom-FullMAC (`BCM43xx`/`BCM4387`), P2P/802.11s, 5/6 GHz, WPA3-SAE | **2,4/5 GHz (802.11n/ac)**, heterogene Chips: `BCM4331` (`14E4:4331`, SoftMAC `b43`), `BCM4360` (`14E4:43A0`, proprietäres `wl`/D11), FullMAC (`brcmfmac`) erst bei neueren Chips (z. B. `A1708`/USB). WPA3-SAE langfristig; Vertraulichkeit bereits über L4-Noise. |
| **Speicher & Concurrency** | Multi-Core-SMP/RSS, lock-freie SPSC-Ringe, 2-KiB-Slots | **`16-KiB`-Kernel-Stack** (`<= 2.048 B`/Funktion), `ZoneDma32`/`ZoneNormal` (`MAX_ORDER = 12`), `SLUB` (`8..=2048 B`), `alloc_zeroed`-Niche-Schutz, `IrqSpinLock`, Zero-SIMD-IRQs (`0x40..=0x4F`) + `CoopScheduler`-Drain (`[PERF-04]`). `4-KiB`-Slots für rohe 802.11-MSDUs prüfen. |
| **Rust-Vertrag & Parsing** | `NetCap` mit `Copy`, `#[repr(u64)]`-Enum-IPC, `#[repr(C)]`-IPv6-Cast | **`NetCap` ohne `Copy`** (nicht versehentlich duplizierbar), **`#[repr(C)]`-IPC-Frames** ohne Enum-Niche-Fallen, bounds-geprüftes Byte-Slice-Parsing (`from_be_bytes`) statt `unsafe`-Pointer-Cast. |
| **Kryptografie & Entropie** | Eigener `crypto-actor` (Ed25519 + Noise + SHA-256) | Wiederverwendung von [`ferrum_common::ed25519`](../../crates/common/src/ed25519.rs) (`#![forbid(unsafe_code)]`, `Sha512`, Verify). Ergänzen: Sign, `X25519`, `ChaCha20-Poly1305`, `SHA-256`/`BLAKE2s` & CSPRNG **ohne** bedingungsloses `RDRAND` (`A1181`!). |
| **Bring-up-Pfad** | Direkt `virtio-net` → BLE → Broadcom-WLAN | Ergänzt um **Stufe `N2`: Kabel-Ethernet** (`BCM57765` `14E4:16B4` auf `A1278` bzw. USB-Ethernet) für echte MacBook-zu-MacBook-IPv6-Tests vor dem hochkomplexen WLAN-Bring-up. |

---

## 1. Übersicht & Architektur-Ziele

MacBooks unter ϜerrumΩΣ sollen sich lokal, ohne Router, ohne DHCP-Server und ohne IPv4-Altlasten direkt,
sicher und deterministisch miteinander vernetzen können.

### Kernprinzipien
- **IPv6-Only:** Kein IPv4, kein ARP, kein NAT. Jedes Interface und jeder Knoten nutzt ausschließlich
  128-Bit-IPv6-Adressen.
- **Zyklusfreie Crate- & Modul-Isolation (Ring-3-kompatibel):** Hardwarefreie Protokoll-Parser
  (`L2`/`L3`/`L4`, `6LoWPAN`, Krypto) sind strikt von Bus-/MMIO-/DMA-Treibern getrennt
  (`#![forbid(unsafe_code)]`, `#![no_std]`, ohne `alloc` im Parser-Kern). Das spiegelt die bestehende
  FerrumOS-HAL-Schichtung (`ferrum-hal-audio`, `ferrum-hal-usb`, `ferrum-hal-storage`, `ferrum-hal-fs`) wider
  und bereitet eine spätere Ring-3-Actor-Auslagerung sauber vor.
- **`0 Bytes` Netzwerkcode im Bootloader:** `ferrum-boot` (`BOOTX64.EFI` und `BOOTIA32.EFI`) bleibt
  vollständig frei von Netzwerk-, USB-, Storage- und FS-Code; `BootInfo` ABI v7 (`400 Bytes`,
  [`crates/common/src/lib.rs`](../../crates/common/src/lib.rs)) bleibt unverändert.
- **Zero-Copy über Memory-Leases:** Empfangene Pakete werden einmalig per DMA in einen vorallokierten, aus
  `ZoneDma32` stammenden Slab-Pool geschrieben. Danach wandern nur noch `PacketLease`-Handles über SPSC-Ringe
  (heute Ring-0-Producer/Consumer mit `IrqSpinLock`-Schutz bzw. lock-freiem SPSC-Pfad, später
  Cross-Core/Ring-3-fähig).
- **Dual-Radio-Synergie:** Bluetooth (BLE 4.x mit 6LoWPAN bzw. Classic-BT-Fallback) dient als stromsparende
  *Discovery- & Control-Plane*, während WLAN (2,4/5 GHz) – oder im Bring-up kabelgebundenes Ethernet – als
  *High-Throughput Data-Plane* zugeschaltet wird.
- **Handle-/Capability-basierte Schnittstelle:** Keine offenen POSIX-Sockets. Netzwerkzugriffe erfolgen
  ausschließlich über nicht kopierbare, von einer zentralen `NetSupervisor`-Registry vergebene und geprüfte
  `NetCap`-Handles.

---

## 2. Crate-Topologie & Komponenten-Trennung (inkl. Migrationspfad zu Ring-3)

Bis zur Einführung eines Ring-3-User-Space werden die logischen Dienste des Ursprungsentwurfs als schlanke,
feature-gegatete Module innerhalb der bestehenden Workspace-Schichtung umgesetzt:

```mermaid
flowchart TD
    KERN["ferrum-kernel (Ring-0, CoopScheduler + IrqSpinLock)\ndrivers/net/ · shell/ (net, ip6, ping6, ndp, bt, wifi)"]
    HAL["ferrum-hal (Umbrella-Crate)\nFeature-Gates: net-core | net-virtio | net-bcm5776x | net-bt-hci | net-wifi | net-cluster"]
    NET["ferrum-hal-net (#![no_std], #![forbid(unsafe_code)] im Kern)\nPacketPool · IPv6/ICMPv6/NDP/UDP/TCP · 6LoWPAN · Mesh-State-Machine · NetCap-Registry"]
    USB["ferrum-hal-usb (bestehend)\nxHCI -> EHCI -> OHCI (Interrupt-IN + Bulk-IN/OUT für BT-HCI & USB-LAN)"]
    CRYPTO["ferrum-common (#![forbid(unsafe_code)])\ned25519 (Verify + Sha512 vorhanden) · künftig X25519/ChaCha20-Poly1305/CSPRNG"]

    KERN --> HAL
    HAL --> NET
    HAL --> USB
    NET --> CRYPTO
    USB --> CRYPTO
```

### Abbildung der logischen Actors auf FerrumOS-Komponenten

| Logischer Actor (Entwurf) | Umsetzung in FerrumOS (heute, Ring-0) | Privilegien / Hardware | Verantwortung & Feature-Gate |
|---|---|---|---|
| `net-stack-v6` | `ferrum-hal-net` (`v6`, `ndp`, `udp`, `tcp`) | Keine Hardware (`#![forbid(unsafe_code)]`) | Deterministische L3/L4-Engine (IPv6, ICMPv6/NDP, UDP, TCP), Routing, Flow-Label-Dispatch (`net-core`) |
| `sixlowpan-actor` | `ferrum-hal-net::sixlowpan` | Keine Hardware (`#![forbid(unsafe_code)]`) | RFC-7668-Header-Kompression (IPHC/NHC) & Fragmentierung für IPv6 über BLE (`net-bt-hci`) |
| `bt-driver` | `ferrum-hal-usb::bt_hci` + `drivers/net/bt.rs` | USB (`0xE0/0x01/0x01`, `Interrupt-IN` + `Bulk-IN/OUT`) | HCI-Kommandos, BLE-Advertising/Scanning, L2CAP CoC (bzw. Fallback auf BT 2.1/4.0) (`net-bt-hci`) |
| `eth-driver` *(neu, Bring-up)* | `ferrum-hal-net::virtio` / `bcm5776x` + `drivers/net/` | PCIe/MMIO/DMA (`MSI-X`/`MSI`/`INTx`) | `virtio-net-pci` in QEMU (`net-virtio`), Broadcom `BCM57765`/`57766` GbE (`net-bcm5776x`) bzw. USB-Ethernet |
| `wifi-driver` | `ferrum-hal-net::wifi` + `drivers/net/wifi.rs` | PCIe/MMIO/IRQ (bzw. USB-WLAN) | Chip-spezifisches Firmware-Laden (nicht im Repo), 802.11-Frame-TX/RX, DMA-Ring-Verwaltung (`net-wifi`) |
| `mesh-orchestrator` | `ferrum-hal-net::mesh` (`CoopScheduler`-Task) | Control-API zu BT- & WLAN-/ETH-Treiber | Handover zwischen BT und WLAN, Peer-Discovery, Out-of-Band-Schlüsselaustausch (`net-cluster`) |
| `cluster-ipc-actor` | `ferrum-hal-net::cluster` | `NetCap` für Cluster-ULA | End-to-End-Verschlüsselung (`Noise` + `ChaCha20-Poly1305`) & getyptes MBP-zu-MBP-Messaging (`net-cluster`) |
| `crypto-actor` | `ferrum-common::ed25519` + `crypto`-Modul | Keine Hardware (`#![forbid(unsafe_code)]`) | Schlüsselableitung, Signieren/Prüfen, `X25519`, AEAD, `CSPRNG` (`RDRAND`-optional) |
| `net-supervisor` | `ferrum-kernel::drivers::net::registry` | Kernel-Policy (später Root-Actor) | Vergabe, Quota-Prüfung und Entzug von `NetCap`-Handles (später anhand signierter Manifeste) |

*Migrationspfad zu Ring-3 (`N6`):* Da `ferrum-hal-net` bereits keine direkten Kernel-Globals nutzt und über
`PacketLease` + `#[repr(C)]`-`NetControlMsg` kommuniziert, können die Komponenten später ohne Protokollbruch
in isolierte Ring-3-Adressräume überführt werden.

---

## 3. Hardware- & Plattform-Anbindung (Intel-MacBooks)

### 3.1 Unterstützte Zielgeräte & bekannte Hardware-Fakten

Gemäß [`hardware-targets.md`](../arch/hardware-targets.md),
[`milestone-8-abschlussbericht.md`](../report/milestone-8-abschlussbericht.md) und
[`crates/hal/src/bus/pci_ids.rs`](../../crates/hal/src/bus/pci_ids.rs) gelten folgende Rahmenbedingungen:

| Target | Modell / CPU / ISA | `MCFG` / `DMAR` (M8-Audit) | USB-Stack (`ferrum-hal-usb`) | Bekannte Netzwerk-IDs / Besonderheiten *(vor Code per `<MODELL>-hardware.yaml` prüfen!)* |
|---|---|---|---|---|
| **A1181** | `MacBook5,2`, Core 2 Duo P7350 (`SSE2`/`SSSE3`, **kein AVX/SSE4.1/RDRAND**) | `0x00..0xFF @ 0xF0000000`, **kein `DMAR`** | `ehci` + `ohci` (Companion-Handoff!) | BT/WLAN-PCI-/USB-IDs noch per `A1181-hardware.yaml` zu auditieren; `MacBook5,2` besitzt typischerweise **BT 2.1+EDR (kein BLE)** |
| **A1278** | `MacBookPro9,2`, Ivy Bridge i5-3210M (`AVX 1.0`, kein AVX2/FMA3) | `0x00..0x9A @ 0xE0000000`, `DMAR` (`36b`, `INTR_REMAP=1`) | `xhci` + `ehci` | Integriertes **`BCM57765` GbE** (`14E4:16B4`, ideal für Bring-up `N2`!), `BCM4331` Wi-Fi (`14E4:4331`, SoftMAC) & USB-BT (`BRCM20702`-Hub `0A5C:4500 [FS]`, BT 4.0) im Repo dokumentiert; exakte PIDs via `A1278-hardware.yaml` prüfen |
| **A1425** | `MacBookPro10,2`, Ivy Bridge i7-3540M (`AVX 1.0`, kein AVX2/FMA3) | `0x00..0x9A @ 0xE0000000`, `DMAR` (`36b`, `INTR_REMAP=1`) | `xhci` + `ehci` | Kein internes Ethernet (WLAN + USB-BT); exakte WLAN-/BT-IDs via `A1425-hardware.yaml` prüfen |
| **A1502** | `MacBookPro12,1`, Broadwell i5-5287U (`AVX2`/`FMA3`, `VT-d` aktiv!) | `0x00..0x9B @ 0xE0000000`, `DMAR` (`39b`, `INTR_REMAP=1`, `X2APIC_OPT_OUT=1`) | `xhci` | Kein internes Ethernet; `BCM4360` (`14E4:43A0`) in `pci_ids.rs`/M8 erwähnt; **VT-d aktiv** (`EfiBootServicesData`-Schutz beachten); exakte WLAN-/BT-IDs via `A1502-hardware.yaml` prüfen |
| **A1708** | MacBook Pro 13" Non-TB (2016/2017, Skylake/Kaby Lake, *geplant nach `v1.0`*) | Audit offen | `xhci` / USB-C | BT 4.2, neuere Broadcom-FullMAC-Familie möglich; exakte IDs via `A1708-hardware.yaml` nach Bring-up |

> **Verbindliche Hardware-Bring-up-Regel (`AGENTS.md` / `ferrum-hardware-bringup`):** Vor der Implementierung
> jedes realen PCI-/USB-Netzwerktreibers werden alle exakten `VID:DID`, `BAR`-Breiten (`32/64 Bit`),
> `MSI`/`MSI-X`-Fähigkeiten, `RW1C`-Statusregister und Firmware-Typen aus den jeweiligen
> `<MODELL>-hardware.yaml`-Dumps auditiert.

### 3.2 Kabelgebundenes Referenz-Medium (`virtio-net` & Ethernet)
Um IPv6, NDP, Zero-Copy-`PacketLease`, UDP/TCP und Noise **vor** der hohen Komplexität proprietärer WLAN-Chips
zu härten, ergänzt diese Spezifikation zwei einfache L2-Pfade:
- **QEMU (`N1`):** `virtio-net-pci` am bestehenden `-machine q35`-Setup in
  [`scripts/run-qemu.sh`](../../scripts/run-qemu.sh) (inkl. Verifikation von `feature`-, `status`- und
  Queue-Alignment-Registern).
- **Echte Hardware (`N2`):** Broadcom **`BCM57765`/`57766` Gigabit Ethernet** (`14E4:16B4` / `14E4:1686` auf
  `A1278`) oder ein USB-Ethernet-Adapter (`CDC-ECM`/`NCM` bzw. `RTL8152` über `ferrum-hal-usb`) für echte
  MacBook-zu-MacBook-IPv6-Verbindungen über Patchkabel (funktioniert direkt mit Link-Local `fe80::/10` ohne
  Switch/Router).

### 3.3 WLAN (IEEE 802.11 – 2,4 GHz / 5 GHz)
- **Hardware-Realität:** Die unterstützten Intel-MacBooks nutzen **2,4 GHz / 5 GHz (802.11n / 802.11ac)** —
  **kein 6 GHz** und kein Apple-Silicon-`BCM4387`.
- **SoftMAC vs. FullMAC genau trennen:**
  - `BCM4331` (`14E4:4331`, 802.11n) gehört zur **SoftMAC-Familie (`b43`/BCMA)** und erfordert eine eigene
    802.11-MAC-/PHY-Steuerung samt Mikrocode-Firmware.
  - `BCM4360` (`14E4:43A0`, 802.11ac) basiert auf Broadcoms proprietärer **`wl`/D11-Architektur** ohne
    einfaches Standard-FullMAC-Interface (`brcmfmac`).
  - Nur neuere Broadcom-Chips (z. B. `A1708`-Generation) oder bestimmte USB-WLAN-Dongles folgen einem
    **FullMAC-Modell** mit schlankem Firmware-Upload.
- **Firmware-Lizenzregel:** Proprietäre WLAN-/BT-Firmware-Blobs werden **niemals** in das Git-Repository
  eingecheckt. Sie können künftig (ab M9) von einem separaten lokalen Datenvolume (z. B. `exFAT` unter
  `/mnt/data/firmware/`) mit optionaler SHA-256-/Ed25519-Integritätsprüfung geladen werden.
- **Betriebsmodi:**
  - **Lokale Vernetzung:** `IBSS` (Ad-hoc), **Wi-Fi P2P (Wi-Fi Direct)** oder **802.11s Mesh** — je nach
    realer Firmware-/Chip-Unterstützung (auf älteren SoftMAC-/FullMAC-Firmwares vorab prüfen!).
  - **Infrastructure-Fallback:** Optionaler Beitritt zu einem bestehenden IPv6-WLAN, falls Internet-Uplink
    benötigt wird.
- **DMA-Alignment & Slot-Größe:**
  - Für Ethernet-II (`14 B`) garantieren **`2 Bytes` Headroom** vor dem L2-Header, dass der
    40-Byte-IPv6-Header (Offset `16`) und der L4-Header (Offset `56`) exakt auf **8-Byte-Grenzen** liegen.
  - Ein `2-KiB`-Slot (`2048 B`) reicht für Ethernet-II (`14 + 2 + 1500 = 1516 B`), `6LoWPAN` und
    IPv6-Mindest-MTU (`1280 B`). Für rohe 802.11-Frames mit maximaler MSDU (`2304 B`) + Header/Radiotap sind
    **optional `4-KiB`-Seiten-Slots** einzuplanen.

### 3.4 Bluetooth & Integration in `ferrum-hal-usb`
- **Bus-Anbindung:** Auf allen Intel-MacBooks (`A1181`..`A1502`) ist der Bluetooth-Controller über **USB**
  angebunden (USB-Class `0xE0`, Subclass `0x01`, Protocol `0x01` = BT-HCI). Die bestehende
  Initialisierungsreihenfolge **`xHCI -> EHCI -> OHCI`** ([`crates/hal-usb`](../../crates/hal-usb)) bleibt
  strikt erhalten, damit `EHCI` auf `A1181` FS/LS-Ports per `PortOwner=1` an `OHCI` übergibt.
- **Wiederverwendbare USB-Pipes:**
  - `EP0`-Control (HCI-Commands) — **bereits vorhanden**.
  - `Interrupt-IN` (HCI-Events) — **bereits vorhanden** (aus `hid.rs`).
  - `Bulk-IN` & `Bulk-OUT` (ACL-Daten für L2CAP/6LoWPAN) — Basis aus
    [`crates/hal-usb/src/bot.rs`](../../crates/hal-usb/src/bot.rs) abstrahierbar; `OHCI`-Bulk (`A1181`) wird
    über `[TD-06]` / M9 ergänzt.
  - **Kein Isochronous-USB (SCO-Audio)** für den IPv6-/6LoWPAN-Betrieb erforderlich.
- **Bluetooth-Versionen & L2CAP-CoC-Risiko:**
  - **Kein BLE 5.0+** auf `A1181`–`A1708` (kein 2M PHY, kein Coded PHY, kein Extended Advertising
    `> 31 Bytes`). Advertising-Frames müssen in das klassische **31-Byte-Legacy-ADV-Payload** passen!
  - **`A1181` (`MacBook5,2`):** BT 2.1+EDR besitzt **kein BLE** → lokale Discovery/Fallback über Classic-BT
    (BR/EDR L2CAP) oder WLAN/Ethernet bzw. optionalen externen USB-BLE-Dongle.
  - **`A1278`/`A1425`/`A1502` (BT 4.0):** **IPSP / RFC 7668 (`PSM 0x0023`)** setzt offiziell **Bluetooth 4.1+
    (LE Credit-Based Flow Control / L2CAP CoC)** voraus. Vor der Umsetzung ist am realen `BCM20702`-Chip
    (inkl. PatchRAM-Status) zu prüfen, ob L2CAP CoC bereitsteht; andernfalls dienen **Classic-BT L2CAP/BNEP**,
    **BLE-GATT-Framing** (bis `MTU 1280` segmentiert) oder ein günstiger USB-BLE-4.2/5.x-Dongle als
    definierter Fallback.
  - **`A1708` (BT 4.2):** Unterstützt BLE 4.2 inkl. L2CAP CoC und Data-Length-Extension.
- **IPv6 über BLE (6LoWPAN – RFC 7668):**
  - `sixlowpan` komprimiert den 40-Byte-IPv6- und 8-Byte-UDP-Header im Optimalfall (Link-Local, elidierte
    Adressen) auf **~6–10 Bytes** (die 2-Byte-UDP-Checksumme bleibt i. d. R. erhalten; nur bei vollständig
    elidierbaren Feldern näher an 6 B).
  - Durch RFC-7668-Fragmentierung auf L2CAP-Ebene wird die IPv6-Mindest-MTU von **`1280 Bytes`** garantiert.

---

## 4. Speicher-, DMA-, Interrupt- & Stack-Invarianten

Diese Vorgaben ergeben sich direkt aus `crates/kernel/src/mm/` und `crates/kernel/src/arch/` (`AGENTS.md`):

- **Physischer Speicher & DMA-Zonen ([`mm/buddy.rs`](../../crates/kernel/src/mm/buddy.rs)):**
  - `PacketPool`-Arenen und TX/RX-Deskriptor-Ringe für PCIe/USB werden **per `alloc_zeroed` / Buddy-Allocator
    in `ZoneDma32` (`< 4 GiB`)** angelegt (bei nachgewiesenem 64-Bit-DMA + `VT-d`-Sicherheit später optional
    `ZoneNormal`).
  - Bei `alloc_zeroed` **jedes Enum-/Option-Feld explizit initialisieren** (`write(None)` / `reset()`), da
    `0x00` in Rust-Niches sonst fälschlich als `Some(Variante0)` dekodiert wird!
  - `SLUB` ([`mm/slub.rs`](../../crates/kernel/src/mm/slub.rs)) deckt `8..=2048 B` ab; große
    Connection-/Routing-/Pool-Tabellen (`> 2048 B`) gehen direkt an den Buddy-Allocator (`MAX_ORDER = 12`,
    niemals `Box::new(T::new())` auf dem Stack).
- **VT-d-/IOMMU-Ehrlichkeit:**
  - Solange keine eigene FerrumOS-VT-d-Domain-Programmierung existiert, wird DMA-Isolation **softwareseitig**
    über feste, bounds-geprüfte Deskriptor-/Ring-Längen und `ZoneDma32`-Arenen erzwungen.
  - Auf **`A1502`** (aktives Apple-EFI-VT-d, `39b`) bleibt der Schutz bestehender `EfiBootServicesData`-Puffer
    ([`mm/reclaim.rs`](../../crates/kernel/src/mm/reclaim.rs)) unverändert aktiv; neue DMA-Allokationen sind
    gegen VT-d-Verhalten zu testen (vgl. `[TD-07]`).
- **`16-KiB`-Kernel-Stack & Algorithmen
  ([`scripts/check-stack-sizes.py`](../../scripts/check-stack-sizes.py)):**
  - Hinter der ungemappten `4-KiB`-`__stack_guard_page` stehen **`16 KiB` Stack** (`<= 2.048 B` pro Funktion,
    `kernel_main <= 1.536 B`).
  - **Keine** Paket-, MTU- (`1280 B` / `1500 B`) oder Schlüssel-Arrays auf dem Stack; im Netzwerk-Code niemals
    `slice::sort_by_key` (`driftsort_main = 4.096 B` → stattdessen `sort_unstable_by_key`).
- **Interrupt-Handling & `CoopScheduler` ([`arch/irq.rs`](../../crates/kernel/src/arch/irq.rs),
  [`arch/pci_irq.rs`](../../crates/kernel/src/arch/pci_irq.rs),
  [`sched/mod.rs`](../../crates/kernel/src/sched/mod.rs)):**
  - IRQ-Zuweisung strikt über `route_device_irq`: **`MSI-X -> MSI -> Legacy INTx -> PolledFallback`**.
  - Alle schnellen Hardware-IRQ-Stubs (`0x40..=0x4F`) sind reine Integer-`global_asm!`-Fastpaths (**`0`
    berührte `XMM`/`YMM`-Register**), die nur `PCI_IRQ_PENDING` setzen (kein Paket-Parsing im ISR;
    `Level-INTx` wird vor EOI maskiert und erst nach `ack_interrupts()` demaskiert).
  - Der Paket-Drain (`KernelJob::NetRxPoll`, `KernelJob::BtHciPoll`, `KernelJob::MeshTick`) läuft im
    kooperativen Ring-0-Scheduler mit sofortigem `PCI_IRQ_PENDING`-Wakeup aus `pace_frame` (vgl. `[PERF-04]` /
    `[TD-04]`).
  - Lange Radio-/Firmware-Init-Schritte im Bootpfad führen (gedrosselt auf `~80 Hz`) `AudioOutput::pump` und
    `BootScreenRenderer::tick` weiter.
- **ISA- & Release-Härtung:**
  - `ferrum-hal-net` nutzt reine Integer-Arithmetik (kompatibel mit `A1181` Core 2 Duo ohne AVX/SSE4.1 und
    `A1278`/`A1425` ohne AVX2/FMA3).
  - `overflow-checks = true` bleibt im Release aktiv (`wrapping_*` explizit für Sequenznummern, Checksummen
    und Ring-Indizes).

---

## 5. IPv6-Only Protokoll-Stack (L2 bis L4)

### 5.1 Adressierungs-Konzept
Jeder ϜerrumΩΣ-Knoten erhält deterministisch zwei lokale Adressklassen:
1. **Link-Local (`fe80::/10`):** Automatisch pro Interface (Ethernet / WLAN / BLE) generiert; ermöglicht
   sofortige Kommunikation auf Link-Ebene ohne Konfiguration.
2. **Cluster-ULA (`fd00:fe77:0500::/48`):** Unique Local Address für das private MacBook-Mesh. Die
   64-Bit-Interface-ID wird deterministisch aus dem öffentlichen Ed25519-Schlüssel des Knotens abgeleitet (z.
   B. `SHA-256(pubkey)[0..8]` — oder, falls `SHA-512` aus
   [`ferrum_common::ed25519::Sha512`](../../crates/common/src/ed25519.rs) ohne zweiten Hasher wiederverwendet
   wird, explizit versioniert festlegen).
   - *RFC-4193-/RFC-4291-Hinweis:* Das Präfix `fd00:fe77:0500::/48` nutzt das `L=1`-Lokalbit korrekt als
     deterministischen FerrumOS-Cluster-Default; optional sollte eine zufällige 40-Bit-Global-ID pro privatem
     Cluster erzeugbar sein (RFC 4193 §3.2.2). Das `u/l`-Bit (Bit 6 in Byte 0 der Interface-ID) ist konsistent
     zu dokumentieren (RFC 7136: `0` für nicht-globale/Hash-abgeleitete IIDs).

### 5.2 L3: IPv6-Engine & $O(1)$-Garantien
- **Fester 40-Byte-Base-Header:** **Kein** `unsafe`-Cast auf `#[repr(C)]`-DMA-Speicher, sondern sicheres,
  bounds-geprüftes Zero-Copy-View-Parsing (`#![forbid(unsafe_code)]`) mit expliziten `u16::from_be_bytes` /
  `u32::from_be_bytes`-Zugriffen (alignment- und endianness-sicher).
- **Extension-Header-Limit:** Maximal **1 Extension Header** pro Paket; tiefere Ketten oder unbekannte Header
  werden in $O(1)$ verworfen. *(Klarstellung: Reguläre Next-Header-Werte wie ICMPv6 `58`, UDP `17` und TCP `6`
  sind keine Extension Header.)*
- **MTU & Fragmentierung:** Garantierte Mindest-MTU von **`1280 Bytes`** auf allen Links (über BLE mittels
  RFC-7668-Fragmentierung). IPv6-Fragment-Header (`Next Header = 44`) werden im MVP abgelehnt;
  Cluster-Protokolle senden Path-MTU-gerecht.
- **Flow-Label (`20 Bit`):** Wird pro Stream/Verbindung vom Sender gesetzt und bereitet das spätere lock-freie
  Core-lokale Routing (`AP1`/SMP-RSS in `N6`) vor.

### 5.3 Neighbor Discovery & Zero-Conf
- **ICMPv6 / NDP (`Next Header = 58`):** Neighbor Solicitation (`NS`), Neighbor Advertisement (`NA`), Echo
  Request/Reply (`ping6`) und Duplicate Address Detection (`DAD`) über Solicited-Node-Multicast
  (`ff02::1:ffXX:XXXX`).
- **Peer-Discovery:** Primär über Legacy-BLE-Advertising (`<= 31 B`, siehe §3.4); im Ethernet-/WLAN-Segment
  ergänzend **mDNS** (`ff02::fb`, UDP Port `5353`).
- **Datenschutz (`GeoPosition`):** Gemäß [`NVRAM_SPEC.md`](NVRAM_SPEC.md) darf die lokale `GeoPosition` (`3 B`
  H3 Res 6) niemals in Discovery-Advertisements, mDNS-Einträgen oder Netzwerkpaketen übertragen werden.

### 5.4 L4: Transport-Schicht
- **UDP (RFC 768 / IPv6-Pflicht-Checksumme):** Primärer Transport für Cluster-IPC, Discovery und spätere
  Audio-/Datenströme.
- **TCP (RFC 9293):** Deterministische, heap-freie Zustandsmaschine mit fester `Connection-Table` (im
  Buddy-Heap per `alloc_zeroed` + expliziter Initialisierung) und **SYN-Cookies** (aus dem CSPRNG-Seed) für
  zuverlässige Übertragungen (z. B. Datei-Sync auf `exFAT`-Testpartitionen).

---

## 6. Dual-Radio-Orchestrierung (Bluetooth + WLAN / Ethernet)

1. **Phase 1 – Discovery (BLE Legacy-Advertising `<= 31 B`):**
   - Kompaktes Advertisement mit ϜerrumΩΣ-Magic-Header, gekürztem Ed25519-Fingerprint (64 Bit) und
     Radio-Verfügbarkeit (BLE / 2,4 GHz / 5 GHz / GbE).
   - Auf Geräten ohne BLE (`A1181` mit BT 2.1+EDR): direkter Einstieg über WLAN-Discovery/mDNS oder Ethernet.
2. **Phase 2 – Authentifizierung & Control (6LoWPAN over BLE bzw. Fallback):**
   - Bei erkanntem bekanntem MacBook baut `bt_hci` den L2CAP-CoC-Kanal (bzw. Fallback laut §3.4) auf.
   - Über Link-Local-IPv6 laufen der verschlüsselte Handshake (`Noise_XX`), Heartbeats und kleine
     Control-Nachrichten.
3. **Phase 3 – On-Demand High-Throughput-Boost (WLAN P2P / IBSS / Ethernet):**
   - Überschreitet die Datenlast einen Schwellenwert (z. B. `> 4 KiB/s` oder explizites `HighBandwidth`-Flag),
     handeln die `mesh`-Module über den gesicherten Control-Kanal einen freien **2,4-/5-GHz-Kanal** (kein 6
     GHz) sowie temporäre Sitzungsschlüssel aus.
   - Nach Link-Aufbau wird die Route für die Ziel-ULA atomar auf das High-Throughput-Interface umgestellt
     (`IrqSpinLock`-geschützt).
4. **Phase 4 – Idle-Teardown & Failover:**
   - Nach konfigurierbarer Inaktivität (z. B. `30 s`) wird der WLAN-Link abgebaut; der Datenpfad fällt ohne
     Verbindungsabbruch (stabile Cluster-ULA) auf den Control-Pfad zurück.

---

## 7. Rust `#![no_std]` Handle-, Lease- & Control-Vertrag

Angepasst an die FerrumOS-Invarianten (`#![no_std]`, keine Rust-`Option`/Enum-Niches in späteren
Cross-Domain-Nachrichten, `NetCap` nicht unkontrolliert kopierbar, explizites `headroom`-Feld):

```rust
#![no_std]

/// Opake Netzwerk-Capability, vergeben und geprüft durch die NetSupervisor-Registry.
/// Bewusst *nicht* `Copy`, um versehentliches Duplizieren im Ring-0-Code zu verhindern.
#[repr(transparent)]
#[derive(Debug, PartialEq, Eq)]
pub struct NetCap(u64);

impl NetCap {
    /// Nur für die `NetSupervisor`-Registry zum Konstruieren geprüfter Tokens.
    #[inline]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// Roher Token-Wert (z. B. für spätere Register-IPC / Diagnostics).
    #[inline]
    pub const fn raw(&self) -> u64 {
        self.0
    }
}

/// 128-Bit-IPv6-Adresse (kein IPv4-Variant).
#[repr(transparent)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Ipv6Addr(pub [u8; 16]);

/// Bevorzugter Transport für lokale MacBook-Verbindungen.
#[repr(u8)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RadioPreference {
    /// BT für Control, automatischer WLAN-/Ethernet-Boost bei Last.
    Auto = 0,
    /// Erzwingt BT/6LoWPAN (stromsparend).
    BleOnly = 1,
    /// Erzwingt High-Throughput-WLAN (oder Ethernet, falls verfügbar).
    WifiDirect = 2,
    /// Erzwingt kabelgebundenes Ethernet (z. B. Bring-up auf A1278 / QEMU).
    WiredOnly = 3,
}

/// Zero-Copy-Lease auf einen DMA-Slot im vorallokierten `ZoneDma32`-Pool.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct PacketLease {
    pub pool_id: u16,
    pub slot_idx: u16,
    /// Start der aktuellen Schicht-/Nutzdaten (inkl. Headroom-Tracking).
    pub offset: u16,
    /// Länge der aktuellen Nutzdaten in Bytes.
    pub len: u16,
    /// 20-Bit-IPv6-Flow-Label für deterministisches Routing (später SMP/RSS).
    pub flow_label: u32,
}

/// Opcodes für das ABI-feste `#[repr(C)]`-Control-Frame (Ring-0 & spätere Ring-3-IPC).
#[repr(u16)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NetControlOp {
    BindUdp = 1,
    SendUdp = 2,
    ConnectTcp = 3,
    ReleaseLease = 4,
    Close = 5,
}

/// Festes `#[repr(C)]`-Nachrichtenformat ohne Rust-Enum-Niche-Fallen
/// (sicher für `alloc_zeroed`, SPSC-Ringe und spätere Cross-Domain-IPC).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct NetControlFrame {
    pub op: u16,
    pub radio_pref: u8,
    pub reserved: u8,
    pub port: u16,
    pub _pad: u16,
    pub cap_token: u64,
    pub dst_ip: Ipv6Addr,
    pub lease: PacketLease,
}
```

*Vertragsregel:* Ein `PacketLease` muss nach Verarbeitung **exakt einmal** über `ReleaseLease` /
`PacketPool::release` zurückgegeben werden (doppelte Rückgabe wird per Slot-State-Bitmap erkannt — analog zur
512-Bit-Double-Free-Prüfung in [`mm/slub.rs`](../../crates/kernel/src/mm/slub.rs)).

---

## 8. Sicherheit, Kryptografie & Zero-Trust im lokalen Funknetz

- **Kein implizites Vertrauen auf L2:** Auch wenn Bluetooth (`LE Secure Connections` / `BR/EDR`) und WLAN
  (`WPA2` bzw. langfristig `WPA3-SAE` auf fähigen Chips) L2-Verschlüsselung bieten, gilt jedes Funkmedium als
  potenziell kompromittiert.
- **Kryptografische Identität & bestehende Repo-Basis:**
  - [`crates/common/src/ed25519.rs`](../../crates/common/src/ed25519.rs) liefert bereits
    **`#![forbid(unsafe_code)]`**, `#![no_std]`, **`Sha512`** und strikte RFC-8032-**Ed25519-Verifikation**
    (reine 64-/128-Bit-Integer-Arithmetik ohne AVX/SSE4.1, sofort `A1181`-tauglich).
  - **Noch zu ergänzen (ebenfalls `#![forbid(unsafe_code)]`, ohne AVX/SSE4.1-Zwang):** Ed25519-Signierung,
    **`X25519`** (ECDH), **`ChaCha20-Poly1305`** (AEAD) und **`BLAKE2s`** oder **`SHA-256`** (für Noise &
    IID).
- **CSPRNG & `RDRAND`-Schutzregel (`AGENTS.md`):**
  - `rdrand` darf **ausschließlich nach Prüfung von `CPUID.01H:ECX[30]`** ausgeführt werden (`A1181` Core 2
    Duo hat kein `RDRAND`!).
  - Ephemere Noise-Schlüssel, Nonces und TCP-SYN-Cookies stammen aus einem `no_std`-CSPRNG (z. B.
    `ChaCha20`-DRBG), gespeist aus `RDRAND` (falls vorhanden), `RDTSC`-Jitter, CMOS-RTC, HPET- &
    IRQ-/Tastatur-Timing sowie einem persistenten Seed vom Datenvolume.
- **Schlüsselablage (nicht im 6-Byte-NVRAM!):**
  - [`NVRAM_SPEC.md`](NVRAM_SPEC.md) (`v1.1`, `6 Bytes` gesamt) bleibt unverändert. Private
    Knoten-Identitätsschlüssel werden beim Bring-up **ephemer im RAM** erzeugt und später auf einer
    dedizierten, geschützten Partition (z. B. ab M9 `exFAT` `/mnt/data` – niemals ungeschützt auf der
    öffentlichen `FAT32`-Boot-ESP!) abgelegt.
- **End-to-End-Schutz:** Sämtlicher Cluster-IPC-Traffic zwischen MacBooks läuft auf L4 (UDP) verschlüsselt und
  authentifiziert über **`Noise_XX` / `Noise_IK`** mit `ChaCha20-Poly1305`.
- **Ressourcen-Schutz:** Feste Slab-Kontingente (*Per-Peer-Quota*) und expliziter Backpressure verhindern,
  dass ein fremder Knoten im Funkbereich den `ZoneDma32`-Pool oder die RX-Ringe erschöpft.

---

## 9. Diagnose, HUD & Shell-Integration

Gemäß den FerrumOS-Diagnoseregeln (`AGENTS.md`, echte MacBooks ohne `COM1`-Konsole):
- **HUD-Anbindung:** Kompakte `NET`-Zeile / Status-Pill neben `PCI`/`USB`/`STR`/`FS` (Link-Status,
  IPv6-Link-Local/ULA, aktive RX/TX-Paket- & Drop-Zähler, `PacketPool`-Auslastung).
- **Shell-Befehle (unter `crates/kernel/src/shell/`):** `net` (Interfaces & Pool-KPIs), `ip6` (Adressen &
  Routen), `ping6 <addr>`, `ndp` (Neighbor-Cache), sowie bei aktivierten Radio-Features `bt` und `wifi`.
- **On-Screen-Fehlerzeile ohne Tastatur:** Kritische Bring-up-Fehler erscheinen ungekürzt als bis zu
  `120`-Zeichen-Konsolenzeile (`[NET-ERR] ...`, reines ASCII — kompatibel mit dem 106-Glyphen-`GlyphAtlas`)
  sowie über `COM1` in QEMU.

---

## 10. Angepasste Umsetzungs-Roadmap (Post-`v1.0`, Meilensteine `N0`–`N6`)

Voraussetzung: Abschluss der aktuellen `v1.0`-Kernmeilensteine gemäß [`roadmap.md`](../roadmap.md) (bzw.
expliziter Start durch den Nutzer).

| Phase | Titel | Schwerpunkt & Verifikationsziel |
|---|---|---|
| **`N0`** | **Hardware- & Firmware-Audit** | `<MODELL>-hardware.yaml`-Auswertung aller WLAN-/BT-/GbE-PCI- & USB-IDs auf `A1181`..`A1502` (später `A1708`); Klärung `BCM20702`-L2CAP-CoC-Fähigkeit und WLAN-Chip-Typ (SoftMAC vs. `wl` vs. FullMAC). |
| **`N1`** | **`ferrum-hal-net`-Kern & `virtio-net` (QEMU)** | Neues `#![no_std]`/`#![forbid(unsafe_code)]`-Crate, `ZoneDma32`-`PacketPool` + `PacketLease` (Double-Release-Schutz), bounds-geprüfter IPv6-/ICMPv6-/NDP-/DAD-/UDP-Parser, `virtio-net-pci` in QEMU (`q35`), Shell-Befehle `net`/`ip6`/`ping6`/`ndp`, `0 B` in `ferrum-boot`. |
| **`N2`** | **Kabelgebundenes MacBook-Netzwerk** | `BCM57765` GbE (`14E4:16B4` auf `A1278`) oder USB-Ethernet (`CDC-ECM`/`NCM`/`RTL8152` über `ferrum-hal-usb`). Erster echter `ping6` zwischen zwei MacBooks (oder MacBook ↔ Linux-Host) über Link-Local `fe80::/10`. |
| **`N3`** | **USB-Bluetooth-HCI & 6LoWPAN** | `Interrupt-IN` + `Bulk-IN/OUT` für USB-BT (`0xE0/0x01/0x01`) in `ferrum-hal-usb` (inkl. `OHCI`-Basis aus `[TD-06]`), `sixlowpan` (`RFC 7668`) + Fallback für BT 2.1/4.0 (`A1181`/`BCM20702`), Legacy-BLE-Advertising (`<= 31 B`). |
| **`N4`** | **WLAN-Bring-up & Dual-Radio-Handover** | Erst nach `N0`-Audit: USB-WLAN-Testdongle oder gezielter PCIe-Treiber (Firmware extern von `/mnt/data/firmware/`), 2,4/5-GHz-Link-Aufbau, `mesh`-Handover zwischen BT-Control & WLAN-/GbE-Data-Plane (stabile Cluster-ULA). |
| **`N5`** | **TCP, CSPRNG & Zero-Trust-Cluster-IPC** | `TCP` (`RFC 9293`, feste Tabelle + SYN-Cookies), `CSPRNG` (`RDRAND`-optional), `Ed25519`-Sign + `X25519` + `ChaCha20-Poly1305` + `Noise_XX`/`Noise_IK`, `NetSupervisor`-Quotas & verschlüsseltes MBP-zu-MBP-Messaging. |
| **`N6`** | **Langfrist-Isolation (Ring-3 & VT-d)** | Auslagerung von Treibern/Parsern in echte Ring-3-Actors mit `NetControlFrame`-SPSC-Ringen, eigene Intel-VT-d-IOMMU-Domains (`A1278`/`A1425`/`A1502`) und optionales `AP1`/SMP-RSS anhand des 20-Bit-`Flow Label` (aufbauend auf `[PERF-03]`). |

---

## 11. Offene Prüf- & Entscheidungspunkte vor `N1`

- [ ] **Hardware-IDs (`N0`):** Exakte WLAN- und Bluetooth-`VID:DID` aus `A1181-hardware.yaml`,
  `A1278-hardware.yaml`, `A1425-hardware.yaml` und `A1502-hardware.yaml` inventarisieren (inkl.
  `BCM20702`-Firmware-Revision & `L2CAP CoC`-Support).
- [ ] **Hash-Wahl für Cluster-ULA-IID:** `SHA-256` / `BLAKE2s` (ohnehin für Noise) vs. Wiederverwendung von
  `ferrum_common::ed25519::Sha512`.
- [ ] **Slot-Größe im `PacketPool`:** Getrennte `2-KiB`-Slots (Ethernet/6LoWPAN) vs. `4-KiB`-Seiten-Slots
  (rohe 802.11-Full-MSDUs) festlegen.
- [ ] **Firmware-Signierung:** Ed25519-Prüfmanifest für extern abgelegte WLAN-/BT-Firmware-Blobs auf
  `/mnt/data/firmware/` spezifizieren.
- [ ] **Cluster-ULA-Präfix:** Fester Default `fd00:fe77:0500::/48` vs. optional zufällige 40-Bit-Global-ID
  nach RFC 4193 §3.2.2 für mehrere getrennte FerrumOS-Cluster im selben Raum.
