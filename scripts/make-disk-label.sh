#!/usr/bin/env bash
set -euo pipefail

# Erzeugt Apple-EFI-.disk_label / .disk_label_2x Dateien für den Startup-Manager.
# Format: 1 Byte Version (0x01) + u16 BE Breite + u16 BE Höhe + Paletten-Indizes.
# Klassische Mac-Systempalette: 0x00 = Hintergrund/Weiß (transparent), 0xFF = Text/Schwarz.
# Höhe: exakt 12 px (.disk_label) bzw. 24 px (.disk_label_2x).
# Aufruf: ./scripts/make-disk-label.sh "<label>" <ausgabe-datei> [scale]

LABEL="${1:-}"
OUT_FILE="${2:-}"
SCALE="${3:-1}"

if [[ -z "${LABEL}" || -z "${OUT_FILE}" ]]; then
  echo "Verwendung: $0 <label> <output-file> [scale]" >&2
  exit 1
fi

if ! command -v magick >/dev/null 2>&1 && ! command -v convert >/dev/null 2>&1; then
  echo "Fehler: ImageMagick (magick/convert) nicht gefunden." >&2
  exit 1
fi

if ! command -v python3 >/dev/null 2>&1; then
  echo "Fehler: python3 nicht gefunden." >&2
  exit 1
fi

IM_CMD="magick"
if ! command -v magick >/dev/null 2>&1; then
  IM_CMD="convert"
fi

HEIGHT=$((12 * SCALE))
POINTSIZE=$((11 * SCALE))
TMP_GRAY="$(mktemp --tmpdir ferrum-label-XXXXXX.pgm)"
trap 'rm -f "${TMP_GRAY}"' EXIT

FONT_ARGS=()
for candidate in \
  /usr/share/fonts/truetype/dejavu/DejaVuSans.ttf \
  /usr/share/fonts/TTF/DejaVuSans.ttf \
  /usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf \
  /usr/share/fonts/liberation/LiberationSans-Regular.ttf; do
  if [[ -f "${candidate}" ]]; then
    FONT_ARGS=(-font "${candidate}")
    break
  fi
done

# Weißer Hintergrund (0x00) mit schwarzem Text (0xFF), auf exakte Höhe 12*SCALE zentriert
"${IM_CMD}" \
  -background white \
  -fill black \
  "${FONT_ARGS[@]}" \
  -pointsize "${POINTSIZE}" \
  "label:${LABEL}" \
  -trim +repage \
  -resize "x$((HEIGHT - 2 * SCALE))" \
  -bordercolor white \
  -border "$((2 * SCALE))x0" \
  -background white \
  -gravity center \
  -extent "x${HEIGHT}" \
  -colorspace Gray \
  -depth 8 \
  "${TMP_GRAY}"

python3 - "${TMP_GRAY}" "${OUT_FILE}" <<'PY'
import struct, sys

# 16 Graustufen-Indizes der klassischen Macintosh-256-Farben-Systempalette
# Index 0x00 = Weiß (Hintergrund/transparent), Index 0xFF = Schwarz (Text)
MAC_GRAY_PALETTE = [
    0x00, 0xF6, 0xF7, 0x2A,
    0xF8, 0xF9, 0x55, 0xFA,
    0xFB, 0x80, 0xFC, 0xFD,
    0xAB, 0xFE, 0xD5, 0xFF,
]

pgm_path, out_path = sys.argv[1], sys.argv[2]
data = open(pgm_path, "rb").read()

# Minimaler P5-PGM-Parser
i = 0
tokens = []
while len(tokens) < 4:
    while data[i:i+1] in (b' ', b'\t', b'\r', b'\n'):
        i += 1
    if data[i:i+1] == b'#':
        while data[i:i+1] != b'\n':
            i += 1
        continue
    j = i
    while data[j:j+1] not in (b' ', b'\t', b'\r', b'\n'):
        j += 1
    tokens.append(data[i:j])
    i = j

if tokens[0] != b'P5':
    raise SystemExit(f"Unerwartetes PGM-Format: {tokens[0]!r}")

w, h, maxval = int(tokens[1]), int(tokens[2]), int(tokens[3])
raw = data[i+1:i+1 + w*h]
if len(raw) != w * h:
    raise SystemExit(f"Pixeldaten unvollständig: {len(raw)} != {w*h}")

# PGM: 255 = Weiß -> Palette 0 (0x00), 0 = Schwarz -> Palette 15 (0xFF)
pixels = bytes(MAC_GRAY_PALETTE[((255 - b) * 15 + 127) // 255] for b in raw)

# Header: Version 0x01, Breite (u16 BE), Höhe (u16 BE), dann Paletten-Indizes
with open(out_path, "wb") as f:
    f.write(struct.pack(">BHH", 1, w, h))
    f.write(pixels)

print(f"disk_label erstellt: {out_path} ({w}x{h}, {5 + len(pixels)} Bytes)")
PY
