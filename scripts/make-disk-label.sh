#!/usr/bin/env bash
set -euo pipefail

# Erzeugt Apple-EFI-.disk_label / .disk_label_2x Dateien für den Startup-Manager.
# Format: 1 Byte Version (0x01) + u16 BE Breite + u16 BE Höhe + Paletten-Indizes.
# Reine Graustufen der klassischen Mac-256-Farben-CLUT: 0x00 = Weiß (transparent), 0xFF = Schwarz (Text).
# Höhe: exakt 12 px (.disk_label) bzw. 24 px (.disk_label_2x) – zweizeilig ist von Apple EFI nicht vorgesehen.
# Hinweis: Da es sich um eine Bitmap handelt, sind auch griechische Glyphen (z. B. ϜerrumΩΣ) möglich.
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

# Pango-Markup erzeugen:
# - Lateinisch/ASCII/Ziffern: JetBrains Mono Regular
# - Griechische Symbole (U+0370..=U+03FF, U+1F00..=U+1FFF): IMMER Bold
#   (JetBrains Mono besitzt Ω/Σ, aber kein Digamma Ϝ (U+03DC) -> Fallback auf DejaVu Sans Bold)
PANGO_MARKUP="$(python3 - "${LABEL}" "${SCALE}" <<'PY'
import html, sys

label = sys.argv[1]
scale = int(sys.argv[2])
# Bei 1x (12 px) wirkt Regular in JetBrains Mono schnell zu dünn -> Medium für normale Zeichen,
# Griechische Glyphen (Ϝ, Ω, Σ) bleiben immer sichtbar fetter (ExtraBold bzw. DejaVu Sans Mono Bold).
latin_weight = "medium" if scale == 1 else "normal"
greek_weight = "extrabold"

def is_greek(ch: str) -> bool:
    cp = ord(ch)
    return (0x0370 <= cp <= 0x03FF) or (0x1F00 <= cp <= 0x1FFF)

parts = []
for ch in label:
    esc = html.escape(ch)
    if ord(ch) == 0x03DC:
        # JetBrains Mono enthält kein Digamma Ϝ (U+03DC) -> DejaVu Sans Mono Bold
        parts.append(f'<span font_family="DejaVu Sans Mono" weight="bold">{esc}</span>')
    elif is_greek(ch):
        parts.append(f'<span font_family="JetBrains Mono" weight="{greek_weight}">{esc}</span>')
    else:
        parts.append(f'<span font_family="JetBrains Mono" weight="{latin_weight}">{esc}</span>')
print("".join(parts))
PY
)"

FONT_ARGS=()
for candidate in \
  /usr/share/fonts/TTF/DejaVuSans-Bold.ttf \
  /usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf \
  /usr/share/fonts/liberation/LiberationSans-Bold.ttf \
  /usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf; do
  if [[ -f "${candidate}" ]]; then
    FONT_ARGS=(-font "${candidate}")
    break
  fi
done

# Weißer Hintergrund (0x00) mit schwarzem Text (0xFF), auf exakte Höhe 12*SCALE zentriert.
# Bewusst `-filter Triangle` statt LanczosSharp, damit keine hellen Ringing-Halos (0xF6) entstehen.
if "${IM_CMD}" -list format 2>/dev/null | grep -qiE '^\s*PANGO'; then
  "${IM_CMD}" \
    -background white \
    -fill black \
    -pointsize "$((POINTSIZE * 2))" \
    "pango:${PANGO_MARKUP}" \
    -trim +repage \
    -filter Triangle \
    -resize "x$((HEIGHT - 2 * SCALE))" \
    -colorspace Gray \
    -bordercolor white \
    -border "$((2 * SCALE))x0" \
    -background white \
    -gravity center \
    -extent "x${HEIGHT}" \
    -depth 8 \
    "${TMP_GRAY}"
else
  "${IM_CMD}" \
    -background white \
    -fill black \
    "${FONT_ARGS[@]}" \
    -pointsize "$((POINTSIZE * 2))" \
    "label:${LABEL}" \
    -trim +repage \
    -filter Triangle \
    -resize "x$((HEIGHT - 2 * SCALE))" \
    -colorspace Gray \
    -bordercolor white \
    -border "$((2 * SCALE))x0" \
    -background white \
    -gravity center \
    -extent "x${HEIGHT}" \
    -depth 8 \
    "${TMP_GRAY}"
fi

python3 - "${TMP_GRAY}" "${OUT_FILE}" <<'PY'
import struct, sys

# 15 echte Graustufen-Indizes der klassischen Macintosh-256-Farben-CLUT
# (ohne 0xD5 = #000033 dunkelblau): 0x00 = Weiß (transparent), 0xFF = Schwarz (Text)
MAC_GRAY_PALETTE = [
    0x00, 0xF6, 0xF7, 0x2A,
    0xF8, 0xF9, 0x55, 0xFA,
    0xFB, 0x80, 0xFC, 0xFD,
    0xAB, 0xFE, 0xFF,
]
LAST_IDX = len(MAC_GRAY_PALETTE) - 1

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

# PGM: >= 238 = Weiß -> 0 (0x00 transparent, kein Halo), <= 68 = Schwarz -> 0xFF
def map_px(b: int) -> int:
    if b >= 238:
        return 0x00
    if b <= 68:
        return 0xFF
    norm = ((238 - b) / (238 - 68)) ** 0.8
    idx = int(norm * LAST_IDX + 0.5)
    return MAC_GRAY_PALETTE[min(max(idx, 1), LAST_IDX)]

pixels = bytes(map_px(b) for b in raw)

# Header: Version 0x01, Breite (u16 BE), Höhe (u16 BE), dann Paletten-Indizes
with open(out_path, "wb") as f:
    f.write(struct.pack(">BHH", 1, w, h))
    f.write(pixels)

print(f"disk_label erstellt: {out_path} ({w}x{h}, {5 + len(pixels)} Bytes)")
PY
