#!/usr/bin/env bash
set -euo pipefail

# Erzeugt aus einem quadratischen PNG (z. B. assets/ferrum.png) ein
# Apple-Iconset (inkl. @2x-Dateien) sowie eine Apple-EFI-kompatible
# .icns-Datei (Legacy-RGB+Alpha it32/t8mk + moderne PNG-Chunks ic07..ic10).
#
# Aufruf: ./scripts/make-volume-icon.sh <input.png> <output.icns> [iconset-dir]

INPUT_PNG="${1:-}"
OUT_ICNS="${2:-}"
ICONSET_DIR="${3:-}"

if [[ -z "${INPUT_PNG}" || -z "${OUT_ICNS}" ]]; then
  echo "Verwendung: $0 <input.png> <output.icns> [iconset-dir]" >&2
  exit 1
fi

if [[ ! -f "${INPUT_PNG}" ]]; then
  echo "Fehler: Quellbild '${INPUT_PNG}' nicht gefunden." >&2
  exit 1
fi

# ImageMagick 7 (magick) oder ImageMagick 6 (convert) wählen
if command -v magick >/dev/null 2>&1; then
  IM_CMD="magick"
elif command -v convert >/dev/null 2>&1; then
  IM_CMD="convert"
else
  echo "Fehler: ImageMagick ('magick' oder 'convert') nicht gefunden." >&2
  exit 1
fi

if ! command -v python3 >/dev/null 2>&1; then
  echo "Fehler: 'python3' nicht gefunden." >&2
  exit 1
fi

TMP_ICONSET=""
if [[ -z "${ICONSET_DIR}" ]]; then
  TMP_ICONSET="$(mktemp -d --tmpdir ferrum-iconset-XXXXXX)"
  ICONSET_DIR="${TMP_ICONSET}"
  trap 'rm -rf "${TMP_ICONSET}"' EXIT
fi

mkdir -p "${ICONSET_DIR}" "$(dirname "${OUT_ICNS}")"

# Offizielles Apple-.iconset-Format (10 Dateien inkl. @2x)
for size in 16 32 128 256 512; do
  "${IM_CMD}" "${INPUT_PNG}" \
    -trim +repage \
    -resize "$((size * 90 / 100))x$((size * 90 / 100))" \
    -gravity center -background none -extent "${size}x${size}" \
    -strip -depth 8 \
    "${ICONSET_DIR}/icon_${size}x${size}.png"

  double=$((size * 2))
  "${IM_CMD}" "${INPUT_PNG}" \
    -trim +repage \
    -resize "$((double * 90 / 100))x$((double * 90 / 100))" \
    -gravity center -background none -extent "${double}x${double}" \
    -strip -depth 8 \
    "${ICONSET_DIR}/icon_${size}x${size}@2x.png"
done

# Apple-EFI-kompatibles .icns erzeugen:
# - Legacy PackBits-RLE RGB + 8-Bit-Alpha (is32/s8mk, il32/l8mk, it32/t8mk)
#   für ältere Intel-Mac-Startup-Manager (z. B. MacBook Pro A1278 2011/2012)
# - PNG-Chunks (ic07, ic08, ic09, ic10) für Retina-Macs und macOS Finder
python3 - "${IM_CMD}" "${ICONSET_DIR}" "${OUT_ICNS}" <<'PY'
import os
import struct
import subprocess
import sys

im_cmd, iconset_dir, out_icns = sys.argv[1], sys.argv[2], sys.argv[3]


def icns_rle_encode(data: bytes) -> bytes:
    """PackBits-ähnliche RLE-Codierung nach Apple-ICNS-Spezifikation."""
    out = bytearray()
    n = len(data)
    i = 0
    while i < n:
        run_len = 1
        while i + run_len < n and run_len < 130 and data[i + run_len] == data[i]:
            run_len += 1
        if run_len >= 3:
            out.append(0x80 + (run_len - 3))
            out.append(data[i])
            i += run_len
        else:
            lit_start = i
            lit_len = 0
            while i < n and lit_len < 128:
                r = 1
                while i + r < n and r < 3 and data[i + r] == data[i]:
                    r += 1
                if r >= 3 and lit_len > 0:
                    break
                i += 1
                lit_len += 1
                if r >= 3:
                    break
            out.append(lit_len - 1)
            out.extend(data[lit_start:lit_start + lit_len])
    return bytes(out)


def icns_rle_decode_plane(buf: bytes, start: int, pixels: int) -> tuple[bytes, int]:
    out = bytearray()
    i = start
    while len(out) < pixels:
        ctrl = buf[i]
        i += 1
        if ctrl < 0x80:
            count = ctrl + 1
            out.extend(buf[i:i + count])
            i += count
        else:
            count = ctrl - 125
            val = buf[i]
            i += 1
            out.extend([val] * count)
    if len(out) != pixels:
        raise ValueError(f"RLE-Ebenenfehler: {len(out)} != {pixels}")
    return bytes(out), i


def make_chunk(ostype: bytes, payload: bytes) -> bytes:
    if len(ostype) != 4:
        raise ValueError(f"Ungültiger OSType: {ostype!r}")
    return ostype + struct.pack(">I", 8 + len(payload)) + payload


def make_legacy_pair(png_path: str, size: int, rgb_type: bytes, mask_type: bytes, zero_header: bool) -> list[bytes]:
    rgba = subprocess.check_output([im_cmd, png_path, "-alpha", "set", "-depth", "8", "rgba:-"])
    pixels = size * size
    if len(rgba) != pixels * 4:
        raise ValueError(f"Unerwartete RGBA-Größe für {png_path}: {len(rgba)} != {pixels * 4}")
    a = bytes(rgba[4 * i + 3] for i in range(pixels))
    r = bytes(rgba[4 * i] if a[i] > 0 else 0 for i in range(pixels))
    g = bytes(rgba[4 * i + 1] if a[i] > 0 else 0 for i in range(pixels))
    b = bytes(rgba[4 * i + 2] if a[i] > 0 else 0 for i in range(pixels))
    encoded = icns_rle_encode(r) + icns_rle_encode(g) + icns_rle_encode(b)

    # Roundtrip-Prüfung je Kanal
    pos = 0
    dr, pos = icns_rle_decode_plane(encoded, pos, pixels)
    dg, pos = icns_rle_decode_plane(encoded, pos, pixels)
    db, pos = icns_rle_decode_plane(encoded, pos, pixels)
    if pos != len(encoded) or (dr, dg, db) != (r, g, b):
        raise ValueError(f"RLE-Roundtrip fehlgeschlagen für {rgb_type.decode('ascii')}")

    payload = (b"\x00\x00\x00\x00" + encoded) if zero_header else encoded
    return [make_chunk(rgb_type, payload), make_chunk(mask_type, a)]


chunks: list[bytes] = []
chunks.extend(make_legacy_pair(os.path.join(iconset_dir, "icon_16x16.png"), 16, b"is32", b"s8mk", False))
chunks.extend(make_legacy_pair(os.path.join(iconset_dir, "icon_32x32.png"), 32, b"il32", b"l8mk", False))
chunks.extend(make_legacy_pair(os.path.join(iconset_dir, "icon_128x128.png"), 128, b"it32", b"t8mk", True))

for ostype, filename in [
    (b"ic07", "icon_128x128.png"),
    (b"ic08", "icon_256x256.png"),
    (b"ic09", "icon_512x512.png"),
    (b"ic10", "icon_512x512@2x.png"),
]:
    with open(os.path.join(iconset_dir, filename), "rb") as f:
        chunks.append(make_chunk(ostype, f.read()))

body = b"".join(chunks)
icns = b"icns" + struct.pack(">I", 8 + len(body)) + body
with open(out_icns, "wb") as f:
    f.write(icns)

print(f"ICNS erstellt: {out_icns} ({len(icns)} Bytes)")
PY