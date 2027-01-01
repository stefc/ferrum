#!/usr/bin/env bash
set -euo pipefail

# Erzeugt ein einzelnes GPT-USB-Image mit ALLEN bisher veröffentlichten
# FerrumOS-Releases als parallele FAT32-ESP-Partitionen.
# Im Apple-EFI-Startup-Manager (Option/Alt beim Einschalten) erscheinen
# dadurch alle Releases nebeneinander mit eigenem Volume-Icon und Label.
#
# Aufruf:
#   ./scripts/make-multi-usb-img.sh [Optionen]
#
# Optionen:
#   -o, --output <pfad>      Ausgabe-Image (Standard: target/ferrumos-multi.img)
#   -a, --asset <name>       Release-Asset-Name (Standard: ferrumos.img, Fallback: ferrumos-a1278.img)
#   -c, --cache-dir <pfad>   Cache-Verzeichnis für heruntergeladene Releases
#                            (Standard: target/release-cache)
#   --from-dir <pfad>        Lokales Verzeichnis statt GitHub Releases nutzen
#                            (erwartet <dir>/<tag>/<asset> oder <dir>/*.img)
#   --no-prerelease          Prereleases (z. B. v0.1.0-dev.1-*) überspringen
#   --all                    Alle Releases einschließen (Standard: nur ungerade
#                            Minor-Versionen + neueste Version, jeweils höchster Patch)
#   --exfat-size <MiB>       Größe der gemeinsamen exFAT-Datenpartition in MiB
#                            (Standard: 512; 0 = nur ESP-Partitionen ohne exFAT)
#   --exfat-label <NAME>     Volume-Label der exFAT-Partition (Standard: FERRUM-DATA, max. 11 Zeichen)
#   --write <geraet>         Fertiges Image sicher auf einen USB-Stick schreiben
#                            (z. B. /dev/sda; prüft TRAN=usb und nicht gemountet)
#   --yes                    Bestätigungsabfrage bei --write überspringen
#   -h, --help               Diese Hilfe anzeigen
#
# Umgebungsvariablen:
#   EXFAT_PARTLABEL          GPT-Partitionsname der exFAT-Partition (Standard: FERRUM-TEST)

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
LABEL_SCRIPT="${SCRIPT_DIR}/make-disk-label.sh"

OUT_IMG="${REPO_ROOT}/target/ferrumos-multi.img"
ASSET_NAME="ferrumos.img"
LEGACY_ASSET_NAME="ferrumos-a1278.img"
CUSTOM_ASSET=0
CACHE_DIR="${REPO_ROOT}/target/release-cache"
FROM_DIR=""
INCLUDE_PRERELEASE=1
ODD_PLUS_LATEST=1
EXFAT_SIZE_MIB="${EXFAT_SIZE_MIB:-512}"
EXFAT_LABEL="${EXFAT_LABEL:-FERRUM-DATA}"
EXFAT_PARTLABEL="${EXFAT_PARTLABEL:-FERRUM-TEST}"
WRITE_DEV=""
ASSUME_YES=0

usage() {
  sed -n '3,31p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    -o|--output)
      OUT_IMG="${2:-}"
      shift 2
      ;;
    -a|--asset)
      ASSET_NAME="${2:-}"
      CUSTOM_ASSET=1
      shift 2
      ;;
    -c|--cache-dir)
      CACHE_DIR="${2:-}"
      shift 2
      ;;
    --from-dir)
      FROM_DIR="${2:-}"
      shift 2
      ;;
    --no-prerelease)
      INCLUDE_PRERELEASE=0
      shift
      ;;
    --all)
      ODD_PLUS_LATEST=0
      shift
      ;;
    --exfat-size)
      EXFAT_SIZE_MIB="${2:-}"
      shift 2
      ;;
    --exfat-label)
      EXFAT_LABEL="${2:-}"
      shift 2
      ;;
    --write)
      WRITE_DEV="${2:-}"
      shift 2
      ;;
    --yes)
      ASSUME_YES=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Fehler: Unbekannte Option '$1'." >&2
      usage >&2
      exit 1
      ;;
  esac
done

if ! [[ "${EXFAT_SIZE_MIB}" =~ ^[0-9]+$ ]]; then
  echo "Fehler: --exfat-size '${EXFAT_SIZE_MIB}' muss eine nicht-negative Ganzzahl sein." >&2
  exit 1
fi
if [[ "${EXFAT_SIZE_MIB}" -gt 0 ]]; then
  if [[ -z "${EXFAT_LABEL}" || "${#EXFAT_LABEL}" -gt 11 ]]; then
    echo "Fehler: --exfat-label '${EXFAT_LABEL}' muss 1..11 Zeichen lang sein." >&2
    exit 1
  fi
fi

for cmd in parted dd truncate mdir mcopy mlabel fsck.fat python3; do
  if ! command -v "${cmd}" >/dev/null 2>&1; then
    echo "Fehler: Benötigtes Werkzeug '${cmd}' nicht gefunden (parted, dosfstools, mtools, python3)." >&2
    exit 1
  fi
done

if [[ "${EXFAT_SIZE_MIB}" -gt 0 ]] && ! command -v mkfs.exfat >/dev/null 2>&1; then
  echo "Fehler: 'mkfs.exfat' (exfatprogs) wird für --exfat-size ${EXFAT_SIZE_MIB} benötigt." >&2
  exit 1
fi

if [[ -z "${FROM_DIR}" ]]; then
  for cmd in gh jq; do
    if ! command -v "${cmd}" >/dev/null 2>&1; then
      echo "Fehler: Für GitHub-Release-Abruf wird '${cmd}' benötigt (alternativ --from-dir verwenden)." >&2
      exit 1
    fi
  done
fi

CAN_MAKE_LABELS=0
if [[ -x "${LABEL_SCRIPT}" ]] && \
   (command -v magick >/dev/null 2>&1 || command -v convert >/dev/null 2>&1); then
  CAN_MAKE_LABELS=1
fi

TMP_DIR="$(mktemp -d --tmpdir ferrum-multi-XXXXXX)"
trap 'rm -rf "${TMP_DIR}"' EXIT

declare -a RELEASE_TAGS=()
declare -a RELEASE_IMGS=()

# ---------------------------------------------------------------------------
# 1. Releases ermitteln & Images bereitstellen
# ---------------------------------------------------------------------------
if [[ -n "${FROM_DIR}" ]]; then
  if [[ ! -d "${FROM_DIR}" ]]; then
    echo "Fehler: Verzeichnis '${FROM_DIR}' existiert nicht." >&2
    exit 1
  fi
  echo "Nutze lokales Verzeichnis: ${FROM_DIR}"
  # Unterstützt <dir>/<tag>/<asset> und flache <dir>/*.img
  mapfile -t FOUND_PATHS < <(
    {
      find "${FROM_DIR}" -mindepth 2 -maxdepth 2 -type f -name "${ASSET_NAME}" 2>/dev/null
      if [[ "${CUSTOM_ASSET}" -eq 0 && "${LEGACY_ASSET_NAME}" != "${ASSET_NAME}" ]]; then
        find "${FROM_DIR}" -mindepth 2 -maxdepth 2 -type f -name "${LEGACY_ASSET_NAME}" 2>/dev/null
      fi
      find "${FROM_DIR}" -mindepth 1 -maxdepth 1 -type f -name '*.img' 2>/dev/null
    } | sort -V
  )
  for p in "${FOUND_PATHS[@]}"; do
    base="$(basename "${p}")"
    if [[ "${base}" == "${ASSET_NAME}" || ( "${CUSTOM_ASSET}" -eq 0 && "${base}" == "${LEGACY_ASSET_NAME}" ) ]]; then
      tag="$(basename "$(dirname "${p}")")"
    else
      tag="${base%.img}"
    fi
    RELEASE_TAGS+=("${tag}")
    RELEASE_IMGS+=("${p}")
  done
else
  echo "Lade Release-Liste von GitHub..."
  mkdir -p "${CACHE_DIR}"
  RELEASES_JSON="$(gh release list --limit 100 --json tagName,isDraft,isPrerelease,publishedAt)"
  if [[ "${INCLUDE_PRERELEASE}" -eq 1 ]]; then
    JQ_FILTER='map(select(.isDraft | not)) | sort_by(.publishedAt) | .[].tagName'
  else
    JQ_FILTER='map(select((.isDraft | not) and (.isPrerelease | not))) | sort_by(.publishedAt) | .[].tagName'
  fi
  mapfile -t ALL_TAGS < <(printf '%s\n' "${RELEASES_JSON}" | jq -r "${JQ_FILTER}")

  if [[ "${#ALL_TAGS[@]}" -eq 0 ]]; then
    echo "Fehler: Keine veröffentlichten GitHub Releases gefunden." >&2
    exit 1
  fi

  echo "Gefundene Releases (${#ALL_TAGS[@]}): ${ALL_TAGS[*]}"
  for tag in "${ALL_TAGS[@]}"; do
    dest_dir="${CACHE_DIR}/${tag}"
    candidates=("${ASSET_NAME}")
    if [[ "${CUSTOM_ASSET}" -eq 0 && "${LEGACY_ASSET_NAME}" != "${ASSET_NAME}" ]]; then
      candidates+=("${LEGACY_ASSET_NAME}")
    fi

    found_img=""
    for cand in "${candidates[@]}"; do
      if [[ -f "${dest_dir}/${cand}" ]]; then
        found_img="${dest_dir}/${cand}"
        echo "  [Cache] ${tag}: ${found_img}"
        break
      fi
    done

    if [[ -z "${found_img}" ]]; then
      mkdir -p "${dest_dir}"
      for cand in "${candidates[@]}"; do
        echo "  [Download] ${tag}: ${cand} ..."
        if gh release download "${tag}" --pattern "${cand}" --dir "${dest_dir}" --clobber >/dev/null 2>&1 && \
           [[ -f "${dest_dir}/${cand}" ]]; then
          found_img="${dest_dir}/${cand}"
          break
        fi
      done
    fi

    if [[ -n "${found_img}" ]]; then
      RELEASE_TAGS+=("${tag}")
      RELEASE_IMGS+=("${found_img}")
    else
      echo "  [Übersprungen] ${tag}: Asset '${ASSET_NAME}' nicht im Release vorhanden." >&2
      rmdir "${dest_dir}" 2>/dev/null || true
    fi
  done
fi

if [[ "${ODD_PLUS_LATEST}" -eq 1 && "${#RELEASE_TAGS[@]}" -gt 0 ]]; then
  mapfile -t FILTERED_IDX < <(
    python3 - "${RELEASE_TAGS[@]}" <<'PY'
import re, sys

tags = sys.argv[1:]
parsed = []
for idx, tag in enumerate(tags):
    m = re.match(r'^v?(\d+)\.(\d+)(?:\.(\d+))?', tag)
    if not m:
        continue
    maj, mino, pat = int(m.group(1)), int(m.group(2)), int(m.group(3) or 0)
    is_pre = '-' in tag
    parsed.append((maj, mino, pat, 0 if is_pre else 1, idx, tag))

# Pro (major, minor) jeweils das höchste Release behalten (stabile Version > Prerelease, höchster Patch).
best_by_minor = {}
for item in parsed:
    key = (item[0], item[1])
    if key not in best_by_minor or item[:4] > best_by_minor[key][:4]:
        best_by_minor[key] = item

ordered = sorted(best_by_minor.values(), key=lambda x: (x[0], x[1], x[2]))
latest_key = (ordered[-1][0], ordered[-1][1]) if ordered else None

for item in ordered:
    key = (item[0], item[1])
    if (item[1] % 2 == 1) or (key == latest_key):
        print(item[4])
PY
  )
  declare -a NEW_TAGS=()
  declare -a NEW_IMGS=()
  for fidx in "${FILTERED_IDX[@]}"; do
    NEW_TAGS+=("${RELEASE_TAGS[$fidx]}")
    NEW_IMGS+=("${RELEASE_IMGS[$fidx]}")
  done
  RELEASE_TAGS=("${NEW_TAGS[@]}")
  RELEASE_IMGS=("${NEW_IMGS[@]}")
fi

COUNT="${#RELEASE_TAGS[@]}"
if [[ "${COUNT}" -eq 0 ]]; then
  echo "Fehler: Keine nutzbaren Release-Images gefunden." >&2
  exit 1
fi

echo ""
echo "Bereite ${COUNT} Release-Partition(en) vor:"

# ---------------------------------------------------------------------------
# 2. FAT32-Partitionen aus jedem Release-Image extrahieren & prüfen
# ---------------------------------------------------------------------------
declare -a PART_FILES=()
declare -a PART_MIB_SIZES=()
declare -a PART_VOL_LABELS=()
declare -a PART_HAS_ICON=()
declare -a PART_HAS_LABEL=()
declare -A USED_LABELS=()

TOTAL_PART_MIB=0

for idx in "${!RELEASE_TAGS[@]}"; do
  tag="${RELEASE_TAGS[$idx]}"
  img="${RELEASE_IMGS[$idx]}"

  # Erste GPT-Partition ermitteln (Start-Sektor und Länge in 512-Byte-Sektoren)
  part_line="$(LC_ALL=C parted -ms "${img}" unit s print | awk -F: '$1 == "1" {print; exit}')"
  if [[ -z "${part_line}" ]]; then
    echo "Fehler: Konnte Partition 1 in '${img}' (${tag}) nicht lesen." >&2
    exit 1
  fi
  start_sec="$(printf '%s' "${part_line}" | cut -d: -f2 | tr -d 's')"
  size_sec="$(printf '%s' "${part_line}" | cut -d: -f4 | tr -d 's')"
  fs_type="$(printf '%s' "${part_line}" | cut -d: -f5)"

  if [[ "${fs_type}" != "fat32" ]]; then
    echo "Fehler: Partition 1 in '${img}' (${tag}) ist '${fs_type}', erwartet wird 'fat32'." >&2
    exit 1
  fi

  part_file="${TMP_DIR}/part-${idx}.img"
  dd if="${img}" of="${part_file}" bs=512 skip="${start_sec}" count="${size_sec}" status=none

  # Prüfen, ob BOOTX64.EFI vorhanden ist
  if ! mdir -i "${part_file}" ::/EFI/BOOT/BOOTX64.EFI >/dev/null 2>&1; then
    echo "Fehler: '${img}' (${tag}) enthält kein /EFI/BOOT/BOOTX64.EFI." >&2
    exit 1
  fi

  # Eindeutiges FAT32-Volume-Label (max. 11 Zeichen, A-Z0-9) setzen
  sanitized="$(printf '%s' "${tag}" | tr '[:lower:]' '[:upper:]' | sed 's/[^A-Z0-9]//g')"
  vol_label="$(printf 'F%s' "${sanitized}" | cut -c1-11)"
  if [[ -n "${USED_LABELS[${vol_label}]:-}" ]]; then
    suffix="$((idx + 1))"
    vol_label="$(printf 'F%s' "${sanitized}" | cut -c1-$((11 - ${#suffix})))${suffix}"
  fi
  USED_LABELS["${vol_label}"]=1
  mlabel -i "${part_file}" "::${vol_label}"

  # .VolumeIcon.icns prüfen
  has_icon="nein"
  if mdir -i "${part_file}" ::/.VolumeIcon.icns >/dev/null 2>&1; then
    has_icon="ja"
  fi

  # .disk_label prüfen und bei älteren Releases (z. B. v0.1.0) nachrüsten
  has_label="nein"
  if mdir -i "${part_file}" ::/EFI/BOOT/.disk_label >/dev/null 2>&1; then
    has_label="ja"
  elif [[ "${CAN_MAKE_LABELS}" -eq 1 ]]; then
    lbl_1x="${TMP_DIR}/label-${idx}-1x.bin"
    lbl_2x="${TMP_DIR}/label-${idx}-2x.bin"
    lbl_txt="${TMP_DIR}/label-${idx}.txt"
    "${LABEL_SCRIPT}" "${tag}" "${lbl_1x}" 1 >/dev/null
    "${LABEL_SCRIPT}" "${tag}" "${lbl_2x}" 2 >/dev/null
    printf "%s\n" "${tag}" > "${lbl_txt}"
    mcopy -o -i "${part_file}" "${lbl_1x}" ::/EFI/BOOT/.disk_label
    mcopy -o -i "${part_file}" "${lbl_2x}" ::/EFI/BOOT/.disk_label_2x
    mcopy -o -i "${part_file}" "${lbl_txt}" ::/EFI/BOOT/.disk_label.contentDetails
    has_label="generiert"
  fi

  # Dateisystemkonsistenz prüfen
  fsck.fat -n "${part_file}" >/dev/null

  # Größe auf volle MiB aufrunden (62 MiB = exakt 126976 * 512 B)
  size_mib="$(( (size_sec + 2047) / 2048 ))"
  TOTAL_PART_MIB=$((TOTAL_PART_MIB + size_mib))

  PART_FILES+=("${part_file}")
  PART_MIB_SIZES+=("${size_mib}")
  PART_VOL_LABELS+=("${vol_label}")
  PART_HAS_ICON+=("${has_icon}")
  PART_HAS_LABEL+=("${has_label}")
done

# ---------------------------------------------------------------------------
# 3. Multi-Partition-GPT-Image zusammensetzen
# ---------------------------------------------------------------------------
# Layout:
#   0..1 MiB:              Protective MBR + primärer GPT-Header
#   1 MiB..N MiB:          Eine FAT32-ESP-Partition je Release (1-MiB-aligned)
#   N MiB..(N+EXFAT) MiB:  Optionale gemeinsame exFAT-Datenpartition (FERRUM-DATA)
#   letztes 1 MiB:         Backup-GPT-Header
DISK_SIZE_MIB=$((1 + TOTAL_PART_MIB + EXFAT_SIZE_MIB + 1))

mkdir -p "$(dirname "${OUT_IMG}")"
rm -f "${OUT_IMG}"
truncate -s "${DISK_SIZE_MIB}M" "${OUT_IMG}"

PARTED_ARGS=(mklabel gpt)
CUR_MIB=1
declare -a PART_START_SECTORS=()
declare -a PART_START_MIBS=()
declare -a PART_END_MIBS=()

for idx in "${!RELEASE_TAGS[@]}"; do
  tag="${RELEASE_TAGS[$idx]}"
  size_mib="${PART_MIB_SIZES[$idx]}"
  end_mib=$((CUR_MIB + size_mib))
  part_num=$((idx + 1))
  part_name="$(printf 'Ferrum-%s' "${tag}" | sed 's/[^A-Za-z0-9._-]/_/g' | cut -c1-36)"

  PARTED_ARGS+=(mkpart "${part_name}" fat32 "${CUR_MIB}MiB" "${end_mib}MiB" set "${part_num}" esp on)
  PART_START_SECTORS+=("$((CUR_MIB * 2048))")
  PART_START_MIBS+=("${CUR_MIB}")
  PART_END_MIBS+=("${end_mib}")
  CUR_MIB="${end_mib}"
done

EXFAT_START_MIB=0
EXFAT_END_MIB=0
EXFAT_START_SECTOR=0
EXFAT_PART_NUM=0
EXFAT_PART_NAME=""
EXFAT_FSCK_STATUS="nein"

if [[ "${EXFAT_SIZE_MIB}" -gt 0 ]]; then
  EXFAT_START_MIB="${CUR_MIB}"
  EXFAT_END_MIB=$((CUR_MIB + EXFAT_SIZE_MIB))
  EXFAT_START_SECTOR=$((EXFAT_START_MIB * 2048))
  EXFAT_PART_NUM=$((COUNT + 1))
  EXFAT_PART_NAME="$(printf '%s' "${EXFAT_PARTLABEL}" | cut -c1-36)"
  PARTED_ARGS+=(mkpart "${EXFAT_PART_NAME}" ntfs "${EXFAT_START_MIB}MiB" "${EXFAT_END_MIB}MiB")

  EXFAT_IMG="${TMP_DIR}/exfat-data.img"
  truncate -s "${EXFAT_SIZE_MIB}M" "${EXFAT_IMG}"
  mkfs.exfat -L "${EXFAT_LABEL}" "${EXFAT_IMG}" >/dev/null
  if command -v fsck.exfat >/dev/null 2>&1; then
    fsck.exfat -n "${EXFAT_IMG}" >/dev/null
    EXFAT_FSCK_STATUS="ok"
  fi
fi

parted -s "${OUT_IMG}" "${PARTED_ARGS[@]}"

for idx in "${!RELEASE_TAGS[@]}"; do
  dd if="${PART_FILES[$idx]}" of="${OUT_IMG}" bs=512 seek="${PART_START_SECTORS[$idx]}" conv=notrunc status=none
done

if [[ "${EXFAT_SIZE_MIB}" -gt 0 ]]; then
  dd if="${EXFAT_IMG}" of="${OUT_IMG}" bs=512 seek="${EXFAT_START_SECTOR}" conv=notrunc status=none
  # Setzt GUID_FERRUM_TEST (A4197816-64AD-4D16-B3AA-F80000000001) und aktualisiert
  # Entries- & Header-CRC32 in Primary- sowie Backup-GPT.
  python3 - "${OUT_IMG}" "${COUNT}" <<'PY'
import struct
import sys
import zlib

img_path = sys.argv[1]
part_idx = int(sys.argv[2])
guid_ferrum_test = bytes.fromhex("167819a4ad64164db3aaf80000000001")

with open(img_path, "r+b") as f:
    f.seek(512)
    pri_hdr = bytearray(f.read(512))
    if pri_hdr[:8] != b"EFI PART":
        raise RuntimeError("Ungültiger Primary GPT Header")
    pri_hdr_sz = struct.unpack_from("<I", pri_hdr, 12)[0]
    alt_lba = struct.unpack_from("<Q", pri_hdr, 32)[0]
    pri_ent_lba, num_entries, entry_size = struct.unpack_from("<QII", pri_hdr, 72)
    if part_idx >= num_entries or entry_size < 128 or pri_hdr_sz < 92:
        raise RuntimeError("Ungültiges GPT-Tabellen-Layout")

    f.seek(alt_lba * 512)
    bak_hdr = bytearray(f.read(512))
    if bak_hdr[:8] != b"EFI PART":
        raise RuntimeError("Ungültiger Backup GPT Header")
    bak_hdr_sz = struct.unpack_from("<I", bak_hdr, 12)[0]
    bak_ent_lba = struct.unpack_from("<Q", bak_hdr, 72)[0]

    ent_bytes_len = num_entries * entry_size
    f.seek(pri_ent_lba * 512)
    entries = bytearray(f.read(ent_bytes_len))
    off = part_idx * entry_size
    first_lba, last_lba = struct.unpack_from("<QQ", entries, off + 32)
    if first_lba == 0 or last_lba < first_lba:
        raise RuntimeError(f"exFAT-Partitionseintrag #{part_idx + 1} leer")
    entries[off : off + 16] = guid_ferrum_test
    entries_crc = zlib.crc32(entries) & 0xFFFFFFFF

    f.seek(pri_ent_lba * 512)
    f.write(entries)
    f.seek(bak_ent_lba * 512)
    f.write(entries)

    for lba, hdr, hsz in ((1, pri_hdr, pri_hdr_sz), (alt_lba, bak_hdr, bak_hdr_sz)):
        struct.pack_into("<I", hdr, 88, entries_crc)
        struct.pack_into("<I", hdr, 16, 0)
        hcrc = zlib.crc32(hdr[:hsz]) & 0xFFFFFFFF
        struct.pack_into("<I", hdr, 16, hcrc)
        f.seek(lba * 512)
        f.write(hdr)
PY
fi

TOTAL_PART_COUNT="${COUNT}"
if [[ "${EXFAT_SIZE_MIB}" -gt 0 ]]; then
  TOTAL_PART_COUNT=$((COUNT + 1))
fi

echo ""
echo "Multi-Release-Image erstellt: ${OUT_IMG} (${DISK_SIZE_MIB} MiB, ${TOTAL_PART_COUNT} Partitionen)"
echo ""
printf "  %-3s  %-22s  %-13s  %-11s  %-6s  %-10s\n" "#" "Release" "Bereich" "FS-Label" "Icon" "Boot-Label"
printf "  %-3s  %-22s  %-13s  %-11s  %-6s  %-10s\n" "---" "----------------------" "-------------" "-----------" "------" "----------"
for idx in "${!RELEASE_TAGS[@]}"; do
  printf "  %-3d  %-22s  %4d-%-4d MiB  %-11s  %-6s  %-10s\n" \
    "$((idx + 1))" \
    "${RELEASE_TAGS[$idx]}" \
    "${PART_START_MIBS[$idx]}" \
    "${PART_END_MIBS[$idx]}" \
    "${PART_VOL_LABELS[$idx]}" \
    "${PART_HAS_ICON[$idx]}" \
    "${PART_HAS_LABEL[$idx]}"
done
if [[ "${EXFAT_SIZE_MIB}" -gt 0 ]]; then
  printf "  %-3d  %-22s  %4d-%-4d MiB  %-11s  %-6s  %-10s\n" \
    "${EXFAT_PART_NUM}" \
    "${EXFAT_PART_NAME} (exFAT)" \
    "${EXFAT_START_MIB}" \
    "${EXFAT_END_MIB}" \
    "${EXFAT_LABEL}" \
    "-" \
    "fsck:${EXFAT_FSCK_STATUS}"
fi

# ---------------------------------------------------------------------------
# 4. Optional direkt & sicher auf USB-Stick schreiben
# ---------------------------------------------------------------------------
if [[ -n "${WRITE_DEV}" ]]; then
  echo ""
  if [[ ! -b "${WRITE_DEV}" ]]; then
    echo "Abbruch: Blockgerät '${WRITE_DEV}' existiert nicht." >&2
    exit 1
  fi
  DEV_TYPE="$(lsblk -dno TYPE "${WRITE_DEV}" | head -n1 | tr -d '[:space:]')"
  if [[ "${DEV_TYPE}" != "disk" ]]; then
    echo "Abbruch (Sicherheit): '${WRITE_DEV}' ist keine komplette Disk (TYPE='${DEV_TYPE:-unbekannt}')." >&2
    exit 1
  fi
  DEV_TRAN="$(lsblk -dno TRAN "${WRITE_DEV}" | head -n1 | tr -d '[:space:]')"
  if [[ "${DEV_TRAN}" != "usb" ]]; then
    echo "Abbruch (Sicherheit): '${WRITE_DEV}' ist kein USB-Gerät (TRAN='${DEV_TRAN:-unbekannt}')." >&2
    exit 1
  fi
  MOUNTED="$(lsblk -rno MOUNTPOINT "${WRITE_DEV}" | grep -v '^$' || true)"
  if [[ -n "${MOUNTED}" ]]; then
    echo "Abbruch (Sicherheit): '${WRITE_DEV}' hat noch gemountete Partitionen:" >&2
    printf '%s\n' "${MOUNTED}" >&2
    exit 1
  fi

  DEV_INFO="$(lsblk -dno NAME,SIZE,MODEL,TRAN "${WRITE_DEV}")"
  echo "WARNUNG: Alle Daten auf '${WRITE_DEV}' (${DEV_INFO}) werden überschrieben!"
  if [[ "${ASSUME_YES}" -ne 1 ]]; then
    read -r -p "Zum Fortfahren exakt 'yes' eingeben: " confirm
    if [[ "${confirm}" != "yes" ]]; then
      echo "Abgebrochen. Das Image liegt weiterhin unter '${OUT_IMG}'."
      exit 0
    fi
  fi
  sudo dd if="${OUT_IMG}" of="${WRITE_DEV}" bs=4M status=progress conv=fsync
  sync
  echo "Fertig: '${OUT_IMG}' wurde auf '${WRITE_DEV}' geschrieben."
  echo "Den Stick ins MacBook einstecken und beim Einschalten die Option-Taste (Alt) gedrückt halten."
else
  echo ""
  echo "Auf USB-Stick schreiben (alle Daten auf /dev/sdX werden überschrieben!):"
  echo "  sudo dd if=${OUT_IMG} of=/dev/sdX bs=4M status=progress conv=fsync"
  echo "Oder direkt mit Sicherheitsprüfung:"
  echo "  $0 --write /dev/sdX"
fi
