# OS NVRAM Configuration Specification

**Specification version:** 1.2  
**Status:** Proposed implementation specification  
**Target:** Rust-based operating system and EFI bootloader for Intel Apple MacBook hardware, including A1181,
A1278, A1425 and A1502.

## 1. Scope

This specification defines a compact, persistent configuration format for:

- Estimated boot duration.
- Startup chime selection, volume and mute state.
- Approximate geographic location for solar-event calculations and automatic time-zone selection.
- Internal display backlight brightness level.
- Persistent keyboard layout selection (`AutoDe`, `AutoUs`, or fixed ISO/ANSI layout).

The format uses **seven bytes of application payload** across five independent EFI variables. It intentionally
minimizes NVRAM writes and does not store audio files, time-zone databases, boot history, or calculated
sunrise/sunset timestamps in NVRAM.

This is an OS-specific format, not a replacement for Apple's firmware variables or an official H3 storage
format. The terms MUST, MUST NOT, SHOULD and MAY describe implementation requirements and recommendations.

## 2. EFI Variable Namespace and Persistence

All five variables MUST be stored under the following private vendor GUID:

```text
a4197816-64ad-4d16-b3aa-c177894e8021
```

| Variable name | Payload | Size | Default if missing |
|---|---|---:|---|
| `BootConfig` | Chime selection and boot-duration code | 1 byte | `0x40` |
| `ChimeVolume` | Mute and volume | 1 byte | `0x40` |
| `GeoPosition` | Compressed H3 resolution-6 cell | 3 bytes | `00 00 00` |
| `DisplayBrightness` | Internal display backlight level | 1 byte | `0x80` |
| `KeyboardLayout` | Persistent keyboard layout ID | 1 byte | `0x00` (`AutoDe`) |
| **Total** | | **7 bytes** | |

The variable names are case-sensitive and passed to EFI as null-terminated UTF-16 strings. The variables MUST
use the following EFI variable attributes:

| Attribute | Value |
|---|---:|
| `EFI_VARIABLE_NON_VOLATILE` | `0x00000001` |
| `EFI_VARIABLE_BOOTSERVICE_ACCESS` | `0x00000002` |
| `EFI_VARIABLE_RUNTIME_ACCESS` | `0x00000004` |
| **Combined** | **`0x00000007`** |

The four variables are intentionally independent so that updating the location or display brightness does not
require rewriting boot or audio settings and vice versa.

The six-byte total counts payload only. Physical firmware storage also includes variable names, GUIDs,
attributes, headers, alignment, obsolete entries and possibly redundant stores. NVRAM capacity MUST NOT be
inferred from this payload size or from the total SPI flash chip capacity.

### 2.1 Read and write contract

1. Read each variable by its exact name and vendor GUID with EFI `GetVariable()`.
2. Verify its exact payload length and validate the content before using it.
3. If the variable is missing, use its default in memory; do not immediately write a default back.
4. Distinguish missing variables, malformed data, and EFI read/write failures. Malformed or unavailable data
   MUST NOT prevent booting. Use safe in-memory defaults and report a diagnosable error.
5. Before an actual update, compare with the persisted value and write only when required by the relevant
   policy.
6. Write the entire changed variable using EFI `SetVariable()`. Never use an empty payload for a normal
   update: in EFI this requests deletion.
7. Update the cached persisted value only after a successful write. On failure, keep the current in-memory
   setting if appropriate, record the error, and do not enter a retry loop.
8. Serialize read-modify-write operations on the same variable so one change cannot overwrite another field.
9. Treat the namespace and these layouts as stable for version 1. A future incompatible layout MUST use a new
   name, explicit migration, or a separately versioned format. Do not silently reinterpret the current
   payload.

## 3. BootConfig — One Byte

```text
Bit:        7  6 | 5  4  3  2  1  0
Field:       C C | T  T  T  T  T  T
Mask:       0xC0 |       0x3F
```

| Bits | Field | Description |
|---|---|---|
| 7–6 | `ChimeSelect` | Chime selection, 2 bits |
| 5–0 | `BootTimeCode` | Logarithmic boot-duration code, 6 bits |

### 3.1 Chime selection

| Selector | Bit pattern | Masked byte value | Meaning |
|---:|---|---:|---|
| 0 | `00` | `0x00` | No startup chime |
| 1 | `01` | `0x40` | Chime 1 |
| 2 | `10` | `0x80` | Chime 2 |
| 3 | `11` | `0xC0` | Chime 3 |

The IDs refer to stable, OS-defined audio assets. The audio files MUST reside on the system storage or be
embedded in the bootloader, not in EFI NVRAM.

The default byte `0x40` selects Chime 1 and marks the boot duration as unknown. Changing only the selection
MUST preserve the six timing bits.

### 3.2 Logarithmic boot-duration encoding

| Property | Value |
|---|---|
| Code width | 6 bits |
| Code 0 | Unknown / not measured |
| Valid measured codes | 1–63 inclusive |
| Minimum duration | 100 ms |
| Maximum duration | 60,000 ms (60 s) |
| Measured intervals | 62 |
| Adjacent decoded-value ratio | `600^(1/62) ≈ 1.1086868364` |
| Update threshold | 2 encoded steps |

A valid positive duration below 100 ms is saturated to code 1. A duration at or above 60,000 ms is saturated
to code 63. Unknown measurements use code 0; a zero millisecond input is treated as unknown, not as a valid
elapsed time.

Let `t` denote a positive measured duration in milliseconds, `t_c = clamp(t, 100, 60000)` and `q` denote the
stored timing code.

**Encoding:**

```text
q = 1 + round(62 * ln(t_c / 100) / ln(600))
```

**Decoding**, for codes 1 through 63:

```text
t_est_ms = 100 * 600^((q - 1) / 62)
```

Code 0 decodes to an unknown duration, not zero seconds. Rounding is to the nearest integer; positive half-way
values round upward. The decoded duration is an estimate, not the exact original measurement. Within the
unsaturated range the maximum relative quantization error from nearest-code rounding is approximately 5.3%.

#### Reference values

| Input | Encoded code | Hex code | Decoded estimate |
|---:|---:|---:|---:|
| Unknown | 0 | `0x00` | Unknown |
| 100 ms | 1 | `0x01` | 100 ms |
| 250 ms | 10 | `0x0A` | 253.093 ms |
| 500 ms | 17 | `0x11` | 521.125 ms |
| 1 s | 23 | `0x17` | 967.822 ms |
| 2 s | 30 | `0x1E` | 1.993 s |
| 5 s | 39 | `0x27` | 5.044 s |
| 10 s | 46 | `0x2E` | 10.385 s |
| 15 s | 50 | `0x32` | 15.690 s |
| 20 s | 52 | `0x34` | 19.287 s |
| 30 s | 56 | `0x38` | 29.140 s |
| 45 s | 60 | `0x3C` | 44.028 s |
| 60 s or more | 63 | `0x3F` | 60.000 s |

#### Measurement definition

A measurement SHOULD start at the OS-owned EFI bootloader entry point and finish at the OS's consistently
defined ready-for-use milestone (for example, readiness of the initial user interface or login service). Use a
monotonic elapsed-time source that remains interpretable across the bootloader-to-kernel transition; do not
subtract wall-clock readings that may be adjusted.

This measures the OS-controlled startup path, not necessarily the full power-button-to-ready time, because
firmware initialization occurs before the OS bootloader runs. Keep the start/end definition stable so
successive estimates remain comparable. Failed or interrupted boots MUST NOT update the estimate. The boot
estimate is available on the following startup.

### 3.3 Boot-duration update policy

Extract the existing timing code from the persisted byte. Let `old_q` denote that code and `new_q` the newly
encoded valid measurement.

Persist the new timing code **only if**:

```text
new_q != 0 AND (old_q == 0 OR abs(old_q - new_q) >= 2)
```

Compare against the persisted code, not the preceding uncommitted measurement. This allows gradual drift to
eventually reach the threshold. Invalid/unknown measurements never overwrite a valid estimate.

Two encoded steps represent a decoded-time ratio of approximately `1.2291865013` (about +22.92% or −18.65%).
The threshold is defined in codes, so the exact difference in measured durations at the quantization
boundaries can vary.

When timing is updated, the upper two chime bits MUST remain unchanged; when chime selection is updated, the
lower six timing bits MUST remain unchanged. A deliberate chime-selection change is independent of the timing
threshold.

The estimated time SHOULD be committed after the ready milestone and at most once per successfully completed
boot, outside the critical startup path where practical.

### 3.4 Rust reference implementation

The following encoding functions are suitable for a `no_std` build with the `libm` dependency. EFI integration
is separate.

```rust
pub const TIME_MASK: u8 = 0x3F;
pub const CHIME_MASK: u8 = 0xC0;
pub const BOOT_DEFAULT: u8 = 0x40;
pub const MIN_MS: f64 = 100.0;
pub const MAX_MS: f64 = 60_000.0;
pub const LOG_STEPS: f64 = 62.0;
pub const UPDATE_THRESHOLD: u8 = 2;

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chime {
    Off = 0,
    Chime1 = 1,
    Chime2 = 2,
    Chime3 = 3,
}

pub fn encode_boot_time(ms: u64) -> u8 {
    if ms == 0 {
        return 0;
    }
    let ms = (ms as f64).clamp(MIN_MS, MAX_MS);
    let scaled = LOG_STEPS * libm::log(ms / MIN_MS)
        / libm::log(MAX_MS / MIN_MS);
    1 + libm::round(scaled) as u8
}

pub fn decode_boot_time(byte: u8) -> Option<f64> {
    let code = byte & TIME_MASK;
    if code == 0 {
        return None;
    }
    Some(MIN_MS * libm::pow(
        MAX_MS / MIN_MS,
        (code - 1) as f64 / LOG_STEPS,
    ))
}

pub fn update_boot_time(old_byte: u8, new_code: u8) -> Option<u8> {
    let old = old_byte & TIME_MASK;
    let new = new_code & TIME_MASK;
    if new == 0 || (old != 0 && old.abs_diff(new) < UPDATE_THRESHOLD) {
        return None;
    }
    Some((old_byte & CHIME_MASK) | new)
}

pub const fn get_chime(byte: u8) -> Chime {
    match byte >> 6 {
        0 => Chime::Off,
        1 => Chime::Chime1,
        2 => Chime::Chime2,
        _ => Chime::Chime3,
    }
}

pub const fn with_chime(byte: u8, chime: Chime) -> u8 {
    (byte & TIME_MASK) | ((chime as u8) << 6)
}
```

The caller writes `BootConfig` only if a timing update returns `Some` or if a user-selected chime produces a
different byte.

## 4. ChimeVolume — One Byte

```text
Bit:        7 | 6  5  4  3  2  1  0
Field:      M | V  V  V  V  V  V  V
Mask:    0x80 |       0x7F
```

| Bits | Field | Meaning |
|---|---|---|
| 7 | `Muted` | 0 = unmuted; 1 = muted |
| 6–0 | `Volume` | Unsigned volume code, 0–127 inclusive |

The volume code is a normalized, OS-defined audio level, not a codec register or a decibel value. Code 0 is
silent. Code 127 is the maximum supported OS level, subject to a hardware-specific safe output limit. The
audio driver SHOULD map the normalized code to an appropriate perceptual gain curve and enforce its own
amplifier limits.

Setting or clearing mute MUST preserve the volume bits; changing the volume MUST preserve the mute bit. The
default `0x40` represents unmuted volume 64. The normalized default is approximately 50.4%, not necessarily
half the perceived loudness.

| Byte | Meaning |
|---|---|
| `0x00` | Unmuted, volume 0 (silent) |
| `0x20` | Unmuted, volume 32 |
| `0x40` | Unmuted, volume 64 (default) |
| `0x7F` | Unmuted, maximum volume code 127 |
| `0x80` | Muted, saved volume 0 |
| `0xC0` | Muted, saved volume 64 |
| `0xFF` | Muted, saved volume 127 |

### 4.1 Playback policy

Play a chime only when all of the following hold:

- `BootConfig.ChimeSelect` is not `Off`.
- `ChimeVolume.Muted` is clear.
- `ChimeVolume.Volume` is greater than zero.
- The configured audio asset and initialized output are available.

If any requirement is unmet, boot silently and continue. Choosing `Off` removes the previously selected chime
ID from the two-bit selector; muting via `ChimeVolume` preserves it. This difference is intentional.

This controls the **OS-owned** startup chime. Apple firmware can play its native chime before the OS
bootloader starts, and it does not understand these custom variables. Managing the Apple chime is an
independent, hardware/firmware-specific operation; do not use the private variable layouts as substitutes for
Apple's `SystemAudioVolume`, `SystemAudioVolumeDB` or `StartupMute` encodings.

### 4.2 Rust reference implementation

```rust
pub const MUTE_MASK: u8 = 0x80;
pub const VOLUME_MASK: u8 = 0x7F;
pub const VOLUME_DEFAULT: u8 = 0x40;

pub const fn chime_volume(byte: u8) -> u8 {
    byte & VOLUME_MASK
}

pub const fn chime_muted(byte: u8) -> bool {
    byte & MUTE_MASK != 0
}

pub fn with_volume(byte: u8, volume: u8) -> u8 {
    (byte & MUTE_MASK) | volume.min(127)
}

pub const fn with_mute(byte: u8, muted: bool) -> u8 {
    (byte & VOLUME_MASK) | ((muted as u8) << 7)
}

pub fn should_play(boot: u8, volume: u8) -> bool {
    get_chime(boot) != Chime::Off
        && !chime_muted(volume)
        && chime_volume(volume) != 0
}
```

### 4.3 Audio update policy

User-initiated changes MAY take effect in RAM immediately. Persist to NVRAM only when the final byte differs
from the persisted byte. Debounce continuous slider or keyboard adjustments; the recommended quiet period is 1
second after the last adjustment, with the final pending value flushed on a clean shutdown where possible. Do
not write during playback or for every intermediate slider step.

## 5. GeoPosition — Three Bytes

The geographic location is represented by a cell in Uber's open-source H3 discrete global grid, fixed at
**resolution 6**.

H3 resolution 6 has 14,117,882 valid cells globally, including twelve pentagons. Its average hexagonal cell
area is approximately 36.129 km² and its average edge length is approximately 3.725 km; actual geometry
varies. A cell identifies a coarse region, not an exact GPS position.

### 5.1 Wire format and compact index

| Property | Value |
|---|---|
| H3 mode | Cell index (mode 1) |
| H3 resolution | Fixed at 6 |
| Standard H3 representation | 64-bit index |
| OS representation | 24-bit unsigned integer |
| Byte order | Little-endian, exactly three bytes |
| Unknown location | `00 00 00` |

A standard cell index contains a base cell number (0–121) and one 3-bit child digit (0–6) for each active
resolution. Inactive digits are 7. At fixed resolution 6, only the base cell and six active child digits need
to be retained. Encoding them in radix 7 instead of separate bit fields makes them fit in 24 bits.

Let `b` be the H3 base cell, and `d1 ... d6` its child digits in H3 resolution order, from coarsest to finest.
The compact integer `p` is:

```text
n = ((((((b * 7 + d1) * 7 + d2) * 7 + d3)
             * 7 + d4) * 7 + d5) * 7 + d6)
p = n + 1
```

The added 1 reserves zero for an unknown location. There are at most `122 * 7^6 = 14,353,178` candidate digit
paths, fewer than the `2^24 = 16,777,216` representable values. Not all candidate paths are valid H3 cells
because of pentagon-specific constraints.

The serialized byte order is:

```text
byte[0] = p & 0xFF
byte[1] = (p >> 8) & 0xFF
byte[2] = (p >> 16) & 0xFF
```

### 5.2 Decoding

1. Read exactly three bytes as unsigned little-endian `p`.
2. If `p == 0`, return unknown.
3. Reject `p > 14,353,178`.
4. Compute `n = p - 1`.
5. Recover the six digits by repeated modulo and integer division by 7, starting with `d6`. The remaining
   quotient is the base cell.
6. Reconstruct the standard H3 index: set cell mode 1, resolution 6, reserved bits to zero, base and active
   digits to the recovered values, and all nine unused digits to 7.
7. Validate the reconstructed H3 index using an H3 library. Invalid pentagon digit patterns MUST be rejected.
8. Obtain the H3 cell center as latitude and longitude in degrees.

The representation is lossless with respect to the original valid H3 resolution-6 index. It does not preserve
the original coordinates within the cell. No global lookup table is needed for the radix conversion.

### 5.3 Rust reference implementation

The reference implementation uses `h3o` for standard H3 index validation and geometry. Select compatible crate
versions and features for the target Rust environment.

```rust
use h3o::{CellIndex, LatLng, Resolution};

pub const GEO_UNKNOWN: [u8; 3] = [0, 0, 0];
const GEO_MAX_PACKED: u32 = 14_353_178;

pub fn encode_geo(cell: CellIndex) -> Option<[u8; 3]> {
    if cell.resolution() != Resolution::Six {
        return None;
    }

    let raw = u64::from(cell);
    let mut packed = ((raw >> 45) & 0x7F) as u32;

    for i in 0..6 {
        let digit = ((raw >> (42 - i * 3)) & 0x07) as u32;
        packed = packed * 7 + digit;
    }

    packed += 1;
    let bytes = packed.to_le_bytes();
    Some([bytes[0], bytes[1], bytes[2]])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeoError {
    OutOfRange,
    InvalidH3Cell,
}

pub fn decode_geo(bytes: [u8; 3]) -> Result<Option<CellIndex>, GeoError> {
    let mut packed = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0]);

    if packed == 0 {
        return Ok(None);
    }
    if packed > GEO_MAX_PACKED {
        return Err(GeoError::OutOfRange);
    }
    packed -= 1;

    let mut raw = (1u64 << 59)           // Cell mode
        | (6u64 << 52)                   // Resolution 6
        | ((1u64 << 27) - 1);            // Nine unused digits = 7

    for i in 0..6 {
        raw |= ((packed % 7) as u64) << (27 + i * 3);
        packed /= 7;
    }
    raw |= (packed as u64) << 45;       // Base cell

    CellIndex::try_from(raw)
        .map(Some)
        .map_err(|_| GeoError::InvalidH3Cell)
}

pub fn cell_center(cell: CellIndex) -> (f64, f64) {
    let point = LatLng::from(cell);
    (point.lat(), point.lng())
}
```

To encode a fresh geographic position, construct a validated H3 latitude/longitude point using degrees and
convert it to a resolution-6 cell before calling `encode_geo()`.

### 5.4 Geographic reference vectors

The following three city-center positions were converted to standard H3 resolution-6 indexes and then packed
into the OS format. The examples are reference positions, not exact addresses.

| City | Input latitude | Input longitude | Standard H3 index | Compact integer | Bytes in NVRAM order |
|---|---:|---:|---|---|---|
| Hamburg | 53.55073 | 9.99302 | `0861F15AD7FFFFFF` | `0x1C0E9D` | `9D 0E 1C` |
| Berlin | 52.52437 | 13.41053 | `0861F1D48FFFFFFF` | `0x1C1763` | `63 17 1C` |
| Munich | 48.13743 | 11.57549 | `0861F8D44FFFFFFF` | `0x1C87E8` | `E8 87 1C` |

Standard H3 indexes above include a leading zero to show the full 16-character hexadecimal representation.

| City | Decoded cell latitude | Decoded cell longitude | IANA time zone |
|---|---:|---:|---|
| Hamburg | 53.565706 | 9.985890 | Europe/Berlin |
| Berlin | 52.523589 | 13.373676 | Europe/Berlin |
| Munich | 48.166440 | 11.578429 | Europe/Berlin |

```rust
const HAMBURG: [u8; 3] = [0x9D, 0x0E, 0x1C];
const BERLIN:  [u8; 3] = [0x63, 0x17, 0x1C];
const MUNICH:  [u8; 3] = [0xE8, 0x87, 0x1C];
```

### 5.5 Location update policy

- The location SHOULD be user-selected or supplied by an authorized location provider.
- Store only the resolution-6 cell, not a precise address or full GPS position.
- Repeated observations of the same cell MUST NOT trigger NVRAM writes.
- Avoid committing transient or noisy cell transitions. A location service MAY debounce changes or require a
  confirmed new cell before persistence.
- A user-requested location reset MAY write the all-zero unknown sentinel (or explicitly delete the variable).
- Do not persist location history in NVRAM.

The location remains approximate personal information despite the coarse grid; avoid unnecessarily exposing
its value in logs or network requests.

## 6. DisplayBrightness — One Byte

```text
Bit:        7  6  5  4  3  2  1  0
Field:      B  B  B  B  B  B  B  B
Mask:             0xFF
```

| Bits | Field | Meaning |
|---|---|---|
| 7–0 | `Brightness` | Unsigned normalized backlight level, 0–255 inclusive |

The brightness byte is a normalized, OS-defined backlight level, not a raw PWM register value or a nit
measurement. Code `0x00` requests the lowest level (or backlight off during runtime). Code `0xFF` requests the
maximum supported safe hardware level. Backlight drivers SHOULD map the normalized byte to a perceptual curve
and preserve firmware-configured PWM frequency limits.

The default `0x80` (128/255, approximately 50.2%) provides a readable startup brightness when the variable is
missing or malformed.

| Byte | Meaning |
|---|---|
| `0x00` | Minimum / runtime backlight off (restored as `0x10` on boot) |
| `0x10` | Safe boot-restore floor (`BRIGHTNESS_MIN_BOOT`, ~6.3%) |
| `0x40` | Low-medium brightness (64/255, ~25.1%) |
| `0x80` | Default brightness (128/255, ~50.2%) |
| `0xC0` | High brightness (192/255, ~75.3%) |
| `0xFF` | Maximum brightness (255/255, 100%) |

### 6.1 Safe boot-restore policy

During runtime, user adjustments (for example via `Fn + F1` / `Fn + F2` on MacBook keyboards) MAY lower the
panel all the way to `0x00`. On startup, when restoring a persisted `DisplayBrightness` value from NVRAM,
implementations MUST clamp values below `0x10` up to `BRIGHTNESS_MIN_BOOT` (`0x10`) so a previously dimmed
panel cannot become unreadable across a reboot.

### 6.2 Display brightness update policy

- User-initiated changes (`Fn + F1` darker, `Fn + F2` brighter) SHOULD take effect in RAM and on the backlight
  hardware immediately.
- Persist to NVRAM only when the final byte differs from the persisted byte.
- Debounce continuous adjustments or key repeats; the recommended quiet period is **1 second** after the last
  adjustment, with any pending value flushed on a clean shutdown where possible.
- Never write on every intermediate key-repeat step.
- On targets without a controllable internal backlight (for example headless or QEMU environments), keep the
  in-memory setting without failing boot and avoid unsolicited writes.

### 6.3 Rust reference implementation

```rust
pub const BRIGHTNESS_MASK: u8 = 0xFF;
pub const BRIGHTNESS_DEFAULT: u8 = 0x80;
pub const BRIGHTNESS_MIN_BOOT: u8 = 0x10;

pub const fn restore_display_brightness(byte: u8) -> u8 {
    if byte < BRIGHTNESS_MIN_BOOT {
        BRIGHTNESS_MIN_BOOT
    } else {
        byte
    }
}

pub const fn brightness_changed(persisted: u8, current: u8) -> bool {
    persisted != current
}
```

## 7. Solar Events and Time Zones

### 7.1 Sunrise and sunset

The decoded H3 cell center is the geographic input for solar calculations. The OS SHOULD compute sunrise and
sunset for the appropriate local civil date using a documented astronomical algorithm. A commonly used
sunrise/sunset convention is the apparent horizon at a solar altitude of −0.833 degrees, accounting
approximately for refraction and the solar disk.

At high latitudes some dates have no sunrise or no sunset. The solar calculator MUST support these states
rather than returning invalid timestamps. Actual observed events can vary due to terrain, elevation and
atmospheric conditions, and are not guaranteed by the H3 resolution alone.

Calculate or cache solar events in RAM or system storage. Do not write sunrise/sunset timestamps to NVRAM each
day.

### 7.2 Time-zone resolution

H3 stores position, not time-zone rules. Use the cell center and an offline geographic time-zone boundary
dataset to obtain an IANA zone identifier (e.g. `Europe/Berlin`). Use the IANA time-zone database (tzdb) to
resolve UTC offsets, daylight-saving transitions, and changes in civil time.

A longitude-derived fixed offset is not a correct substitute for a civil time zone. A single H3 cell can cross
a time-zone boundary. The OS SHOULD allow manual zone selection or an explicit override in these cases. No
separate time-zone ID is included in the six-byte format; any manual override belongs in normal persistent OS
settings or a separately specified EFI variable if it must be available before disk access.

Maintain UTC as the internal time basis. Convert to local civil time for presentation and local-date
solar-event calculation. If the location is unknown or a lookup fails, do not invent a location; use a
configured time zone or an explicitly identified UTC fallback.

## 8. Integration and Write-Endurance Strategy

### 8.1 Typical startup flow

1. Start the monotonic boot-duration measurement at the defined OS-owned boot entry point.
2. Read and validate `BootConfig`, `ChimeVolume`, `GeoPosition`, and `DisplayBrightness` once.
3. Decode the previous boot estimate for startup presentation or progress estimation, if available.
4. Apply the restored display brightness (clamped to at least `BRIGHTNESS_MIN_BOOT`) when an internal
   backlight driver is available.
5. Play the selected OS chime only when the playback policy permits it.
6. Decode the geographic cell and resolve civil time and solar events when location and clock data are
   available.
7. Reach the defined ready milestone, encode the measured elapsed duration, and evaluate the two-step
   persistence threshold.
8. If required, persist the changed `BootConfig` once, preserving the chime bits.

In an implementation, capture the boot start timestamp as early as possible, before configuration reads if
those reads are intended to count toward the measured boot duration.

### 8.2 Writes and hardware compatibility

Intel Mac EFI NVRAM is normally held in flash-backed firmware storage. Flash sectors have finite program/erase
endurance. For example, Macronix specifies a typical 100,000 erase/program cycles for its MX25L6406E chip. A
logical EFI variable write is not necessarily a physical sector erase, so this figure must not be interpreted
as a guaranteed number of OS variable updates.

The OS MUST use EFI variable services rather than directly modifying flash regions or Apple's variable-store
internals. Do not fill the variable store to test its capacity. Do not repeatedly reset all NVRAM to clear
these four variables.

- Boot duration: write only on the two-step threshold.
- Chime selection: write only when the selection changes.
- Chime volume: debounce and write only the changed value.
- Geographic position: write only when the confirmed cell changes.
- Display brightness: debounce (`>= 1 s` quiet period) and write only when the final value changes; flush on
  clean shutdown where possible.
- Derived data and time-zone information: calculate or cache outside NVRAM.
- If writes fail, preserve system boot functionality; do not repeatedly retry.

Older Intel Mac firmware may implement EFI 1.10 or have incomplete runtime-variable support.
`QueryVariableInfo()` is not present in EFI 1.10, and some Apple x86 firmware has documented compatibility
problems even when reporting a newer EFI version. Do not call it unconditionally. Prefer the implemented,
tested EFI variable services for the specific model, use a small bounded configuration footprint, and
gracefully handle unsupported or failed operations.

Platform support for A1181, A1278, A1425 and A1502 MUST be verified separately, including bootloader
architecture compatibility, persistence across power cycles, EFI variable service behavior and audio
initialization.

## 9. Conformance Tests

An implementation SHOULD pass at least these deterministic tests before hardware integration:

### 9.1 Boot duration and selector

| Test | Expected result |
|---|---|
| `encode_boot_time(0)` | 0 |
| `encode_boot_time(1)` | 1 |
| `encode_boot_time(100)` | 1 |
| `encode_boot_time(10_000)` | 46 |
| `encode_boot_time(60_000)` | 63 |
| `encode_boot_time(90_000)` | 63 |
| `decode_boot_time(0x40)` | Unknown (selector bits ignored) |
| `decode_boot_time(0x6E)` | Approximately 10,384.847 ms |
| `update_boot_time(0x40, 0x2E)` | `Some(0x6E)` |
| `update_boot_time(0x6E, 0x2F)` | `None` — one step |
| `update_boot_time(0x6E, 0x30)` | `Some(0x70)` — two steps, selector retained |
| `update_boot_time(0x6E, 0x2C)` | `Some(0x6C)` — two steps down |
| `update_boot_time(0x6E, 0)` | `None` — unknown must not overwrite |
| `with_chime(0x6E, Chime3)` | `0xEE` — timing retained |
| `with_chime(0x6E, Off)` | `0x2E` — timing retained |

Encoding MUST be monotonic, produce values within 1–63 for valid positive measurements, and obey saturation at
both ends.

### 9.2 Audio

| Test | Expected result |
|---|---|
| `with_mute(0x40, true)` | `0xC0` |
| `with_mute(0xC0, false)` | `0x40` |
| `with_volume(0xC0, 32)` | `0xA0` (mute retained) |
| `should_play(0x40, 0x40)` | True |
| `should_play(0x40, 0xC0)` | False |
| `should_play(0x00, 0x40)` | False |
| `should_play(0x40, 0x00)` | False |

### 9.3 Geographic position

- Encode and decode all three city vectors in §5.4 and verify bit-identical standard H3 indexes.
- Decode `00 00 00` as unknown.
- Reject `FF FF FF` as outside the compact range.
- Reject H3-invalid digit combinations (including pentagon-specific invalid paths).
- Reject cells at any resolution other than 6 when encoding.
- Verify that repeated coordinates within the same valid cell produce identical persisted bytes, and never
  write a new location for an unchanged byte array.

### 9.4 Display brightness

| Test | Expected result |
|---|---|
| Missing `DisplayBrightness` | Default `0x80` in memory, no unsolicited write |
| `restore_display_brightness(0x00)` | `0x10` (safe boot floor) |
| `restore_display_brightness(0x0F)` | `0x10` (safe boot floor) |
| `restore_display_brightness(0x10)` | `0x10` |
| `restore_display_brightness(0x80)` | `0x80` |
| `restore_display_brightness(0xFF)` | `0xFF` |
| `brightness_changed(0x80, 0x80)` | False (no write) |
| `brightness_changed(0x80, 0x90)` | True (write after debounce) |

### 9.5 Persistence and hardware

- Boot with all four variables missing; verify defaults, no unsolicited initialization writes and successful
  startup.
- Boot with malformed variable lengths; verify error handling and no startup failure.
- Mock EFI to verify no timing write when codes differ by zero or one, and exactly one write for the first
  valid measurement or a difference of two or more.
- Change an audio setting and verify timing bits are unchanged; change timing and verify chime selector bits
  are unchanged.
- Verify each variable persists across power cycles and that modifying one does not modify the other three.
- Simulate EFI write failure and confirm no infinite retry or boot failure.
- Independently verify native Apple firmware chime behavior and OS-owned playback on each supported
  hardware/firmware revision.

### 9.6 Keyboard layout (`KeyboardLayout` — 1 Byte)

`KeyboardLayout` stores a single-byte layout policy identifier under `FERRUM_CONFIG_GUID`:

| ID | Variant | Meaning |
|---:|---|---|
| `0x00` | `AutoDe` | Default: `MacDeIso` for Apple keyboards (`VID == 0x05AC`), `DeIso` otherwise |
| `0x01` | `AutoUs` | `MacUsAnsi` for Apple keyboards (`VID == 0x05AC`), `UsAnsi` otherwise |
| `0x02` | `DeIso` | Fixed German ISO layout |
| `0x03` | `MacDeIso` | Fixed Apple German ISO layout |
| `0x04` | `UsAnsi` | Fixed US ANSI layout |
| `0x05` | `MacUsAnsi` | Fixed Apple US ANSI layout |
| `0x06..=0xFF` | Reserved | Treated as malformed; fall back to `0x00` (`AutoDe`) in memory |

## 10. Design Decisions and Validation Status

The GUID above, default chime selection (Chime 1), default volume (64, unmuted), default display brightness
(`0x80`, boot floor `0x10`), one-second audio/brightness debounce, and recommended measurement milestone are
explicit design choices for this specification. They can be adjusted before the format is frozen. The six-bit
logarithmic timing scheme, two-code persistence threshold, two-bit chime selection, three-byte H3 encoding and
one-byte normalized display brightness follow the agreed configuration layout.

The reference formulas and city radix-7 round trips have been checked numerically. The Rust snippets are
reference implementations; they are not a claim of compilation or on-device validation. The complete
EFI/audio/location/backlight stack has not been tested on the target MacBook firmware revisions. Hardware
acceptance tests in §9.5 remain required.

## 11. Technical References

- [UEFI Specification 2.11 — Runtime Services and variable services](https://uefi.org/specs/UEFI/2.11/08_Services_Runtime_Services.html)
- [Rust uefi crate — runtime::get_variable](https://docs.rs/uefi/latest/uefi/runtime/fn.get_variable.html)
- [Rust uefi crate — runtime::set_variable](https://docs.rs/uefi/latest/uefi/runtime/fn.set_variable.html)
- [H3 — cell index bit layout](https://github.com/uber/h3/blob/master/website/docs/library/index/cell.md)
- [H3 — cell statistics across resolutions](https://h3geo.org/docs/core-library/restable/)
- [H3 — indexing functions](https://h3geo.org/docs/api/indexing/)
- [Rust h3o — LatLng and H3 cell-center conversion](https://docs.rs/h3o/latest/h3o/struct.LatLng.html)
- [Timezone Boundary Builder — geographic time-zone boundaries](https://github.com/evansiroky/timezone-boundary-builder)
- [IANA Time Zone Database](https://www.iana.org/time-zones)
- [Apple x86 EFI runtime compatibility — CVE-2022-48769](https://www.cve.org/CVERecord?id=CVE-2022-48769)
- [Macronix MX25L6406E datasheet](https://www.macronix.com/Lists/Datasheet/Attachments/8630/MX25L6406E%2C%25203V%2C%252064Mb%2C%2520v1.9.pdf)
- [City coordinate references](https://www.laengengrad-breitengrad.de/laender/deutschland)
- H3 city lookups: [Hamburg](https://latlng.tools/53.55073,9.99302/h3/6),
  [Berlin](https://latlng.tools/52.52437,13.41053/h3/6),
  [Munich](https://latlng.tools/48.13743,11.57549/h3/6).

## 12. Revision History

| Version | Summary |
|---|---|
| `1.0` | Initial specification: `BootConfig` (1 B), `ChimeVolume` (1 B), `GeoPosition` (3 B) — 5 bytes total. |
| `1.1` | Added `DisplayBrightness` (1 B, default `0x80`, boot floor `0x10`, `>= 1 s` debounce) — 6 bytes total across four independent EFI variables. |
| `1.2` | Added `KeyboardLayout` (1 B, default `0x00` = `AutoDe`, IDs `0x00..=0x05`, `0x06..=0xFF` reserved) — 7 bytes total across five independent EFI variables. |
