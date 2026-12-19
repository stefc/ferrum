#!/usr/bin/env bash
set -euo pipefail

# Erzeugt ein bootfähiges GPT + FAT32 (ESP) USB-Disk-Image ohne Root/Loop-Mount.
# Aufruf: ./scripts/make-usb-img.sh <pfad-zur-efi-datei> <ausgabe-img> [target]

EFI_BIN="${1:-}"
OUT_IMG="${2:-}"
TARGET="${3:-a1278}"

if [[ -z "${EFI_BIN}" || -z "${OUT_IMG}" ]]; then
  echo "Verwendung: $0 <ferrum-boot.efi> <output.img> [target]" >&2
  exit 1
fi

if [[ ! -f "${EFI_BIN}" ]]; then
  echo "Fehler: EFI-Datei '${EFI_BIN}' nicht gefunden." >&2
  exit 1
fi

for cmd in parted mkfs.fat mmd mcopy dd truncate; do
  if ! command -v "${cmd}" >/dev/null 2>&1; then
    echo "Fehler: Benötigtes Werkzeug '${cmd}' nicht gefunden (parted, dosfstools, mtools)." >&2
    exit 1
  fi
done

# 64 MiB GPT-Image:
#   Sektor 0..2047       (1 MiB):  Protective MBR + primärer GPT-Header
#   Sektor 2048..129023  (62 MiB): EFI System Partition (FAT32)
#   Sektor 129024..131071 (1 MiB): Backup-GPT-Header
DISK_SIZE_MIB=64
PART_START_MIB=1
PART_END_MIB=63
PART_SIZE_MIB=$((PART_END_MIB - PART_START_MIB))
PART_START_SECTOR=2048

mkdir -p "$(dirname "${OUT_IMG}")"
PART_IMG="$(mktemp --tmpdir ferrum-esp-XXXXXX.img)"
trap 'rm -f "${PART_IMG}"' EXIT

# 1. FAT32-Partition erstellen & befüllen
truncate -s "${PART_SIZE_MIB}M" "${PART_IMG}"
mkfs.fat -F 32 -s 1 -n "FERRUMOS" "${PART_IMG}" >/dev/null
mmd -i "${PART_IMG}" ::/EFI
mmd -i "${PART_IMG}" ::/EFI/BOOT
mcopy -i "${PART_IMG}" "${EFI_BIN}" ::/EFI/BOOT/BOOTX64.EFI

# Optional kleine Kennungsdatei mit Target-Namen ablegen
INFO_FILE="$(mktemp --tmpdir ferrum-info-XXXXXX.txt)"
trap 'rm -f "${PART_IMG}" "${INFO_FILE}"' EXIT
printf "FerrumOS Target: %s\nEFI: /EFI/BOOT/BOOTX64.EFI\n" "${TARGET}" > "${INFO_FILE}"
mcopy -i "${PART_IMG}" "${INFO_FILE}" ::/FERRUM.TXT

# 2. GPT-Gesamtimage erzeugen und ESP-Partition an Sektor 2048 einfügen
rm -f "${OUT_IMG}"
truncate -s "${DISK_SIZE_MIB}M" "${OUT_IMG}"
parted -s "${OUT_IMG}" \
  mklabel gpt \
  mkpart ESP fat32 "${PART_START_MIB}MiB" "${PART_END_MIB}MiB" \
  set 1 esp on

dd if="${PART_IMG}" of="${OUT_IMG}" bs=512 seek="${PART_START_SECTOR}" conv=notrunc status=none

echo "Bootfähiges GPT/FAT32-Image erstellt: ${OUT_IMG} (Target: ${TARGET})"
