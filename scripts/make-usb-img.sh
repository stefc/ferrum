#!/usr/bin/env bash
set -euo pipefail

# Erzeugt ein bootfähiges GPT + FAT32 (ESP) USB-Disk-Image ohne Root/Loop-Mount.
# Aufruf: ./scripts/make-usb-img.sh <ferrumOs.efi64> <ausgabe-img> [kernels-dir] [ferrumOs.efi32]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ICON_SRC="${SCRIPT_DIR}/../assets/ferrum.png"
VOLUME_ICON="${SCRIPT_DIR}/../assets/VolumeIcon.icns"
ICON_SCRIPT="${SCRIPT_DIR}/make-volume-icon.sh"
LABEL_SCRIPT="${SCRIPT_DIR}/make-disk-label.sh"
BOOT_LABEL="${BOOT_LABEL:-ϜerrumΩΣ (v0.13.1)}"
BOOT_LABEL_ASCII="${BOOT_LABEL_ASCII:-FerrumOS (v0.13.1)}"
EXFAT_SIZE_MIB="${EXFAT_SIZE_MIB:-0}"
EXFAT_PARTLABEL="${EXFAT_PARTLABEL:-FERRUM-TEST}"
EXFAT_LABEL="${EXFAT_LABEL:-FERRUM-DATA}"

EFI_BIN="${1:-}"
OUT_IMG="${2:-}"
KERNELS_DIR="${3:-${SCRIPT_DIR}/../target/kernels}"
EFI32_BIN="${4:-$(dirname "${EFI_BIN}")/ferrumOs.efi32}"
USERUTILS_PATH="${5:-${SCRIPT_DIR}/../target/userutils}"
DRIVERS_PATH="${6:-${SCRIPT_DIR}/../target/drivers}"
FONTS_PATH="${7:-${SCRIPT_DIR}/../target/fonts}"
ASSETS_CACHE_DIR="${SCRIPT_DIR}/../target/assets"

if [[ -z "${EFI_BIN}" || -z "${OUT_IMG}" ]]; then
  echo "Verwendung: $0 <ferrumOs.efi64> <output.img> [kernels-dir] [ferrumOs.efi32]" >&2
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

if [[ "${EXFAT_SIZE_MIB}" -gt 0 ]] && ! command -v mkfs.exfat >/dev/null 2>&1; then
  echo "Fehler: 'mkfs.exfat' (exfatprogs) wird für EXFAT_SIZE_MIB=${EXFAT_SIZE_MIB} benötigt." >&2
  exit 1
fi

# Standard (EXFAT_SIZE_MIB=0): 64 MiB GPT-Image (kompatibel mit CI release.yml):
#   Sektor 0..2047       (1 MiB):  Protective MBR + primärer GPT-Header
#   Sektor 2048..129023  (62 MiB): Partition 1 – EFI System Partition (FAT32, FERRUMOS)
#   Sektor 129024..131071 (1 MiB): Backup-GPT-Header
# Mit EXFAT_SIZE_MIB > 0 (z. B. 512): zusätzlich Partition 2 (exFAT, FERRUM-DATA / PARTLABEL=FERRUM-TEST).
PART_START_MIB=1
PART_END_MIB=63
PART_SIZE_MIB=$((PART_END_MIB - PART_START_MIB))
PART_START_SECTOR=2048
EXFAT_START_MIB=64
EXFAT_END_MIB=$((EXFAT_START_MIB + EXFAT_SIZE_MIB))
EXFAT_START_SECTOR=$((EXFAT_START_MIB * 2048))
if [[ "${EXFAT_SIZE_MIB}" -gt 0 ]]; then
  DISK_SIZE_MIB=$((EXFAT_END_MIB + 1))
else
  DISK_SIZE_MIB=64
fi

mkdir -p "$(dirname "${OUT_IMG}")"
PART_IMG="$(mktemp --tmpdir ferrum-esp-XXXXXX.img)"
trap 'rm -f "${PART_IMG}"' EXIT

# 1. FAT32-Partition erstellen & befüllen
truncate -s "${PART_SIZE_MIB}M" "${PART_IMG}"
mkfs.fat -F 32 -s 1 -n "FERRUMOS" "${PART_IMG}" >/dev/null
mmd -i "${PART_IMG}" ::/EFI
mmd -i "${PART_IMG}" ::/EFI/BOOT
mmd -i "${PART_IMG}" ::/System
mmd -i "${PART_IMG}" ::/System/Library
mmd -i "${PART_IMG}" ::/System/Library/CoreServices
mcopy -i "${PART_IMG}" "${EFI_BIN}" ::/EFI/BOOT/BOOTX64.EFI
# Klassischer Apple-EFI-Booter-Pfad: sorgt selbst auf älteren Apple-EFIs (A1181 MacBook5,2
# `MB52.0088`, EFI `0x0001000A`) auf FAT32 dafür, dass der Startup Manager den Stick als
# natives Apple-Boot-Volume erkennt und `.disk_label` statt `"EFI Boot"` anzeigt!
mcopy -i "${PART_IMG}" "${EFI_BIN}" ::/System/Library/CoreServices/boot.efi
HAS_EFI32="nein"
if [[ -f "${EFI32_BIN}" ]]; then
  mcopy -i "${PART_IMG}" "${EFI32_BIN}" ::/EFI/BOOT/BOOTIA32.EFI
  HAS_EFI32="ja"
fi

# Alle modellspezifischen Kernel-Images (kernel.<modell>) mit in ::/EFI/BOOT/ ablegen
KERNEL_COUNT=0
if [[ -d "${KERNELS_DIR}" ]]; then
  shopt -s nullglob
  for kimg in "${KERNELS_DIR}"/kernel.a*; do
    mcopy -i "${PART_IMG}" "${kimg}" "::/EFI/BOOT/$(basename "${kimg}")"
    KERNEL_COUNT=$((KERNEL_COUNT + 1))
  done
  shopt -u nullglob
fi
if [[ "${KERNEL_COUNT}" -eq 0 ]]; then
  echo "Fehler: Keine 'kernel.a*' in '${KERNELS_DIR}' gefunden." >&2
  exit 1
fi

# Signierte Ring-3-Utilities (`coreutils.elf`, `fsutils.elf`, `kbdutils.elf`, `hudutils.elf`)
# unter ::/EFI/FERRUM/ ablegen (unterstützt Verzeichnis oder abwärtskompatible Einzel-ELF-Datei).
UTIL_COUNT=0
if [[ -d "${USERUTILS_PATH}" ]]; then
  shopt -s nullglob
  UTIL_FILES=("${USERUTILS_PATH}"/*.elf)
  shopt -u nullglob
  if [[ "${#UTIL_FILES[@]}" -gt 0 ]]; then
    mmd -i "${PART_IMG}" ::/EFI/FERRUM
    for uelf in "${UTIL_FILES[@]}"; do
      mcopy -i "${PART_IMG}" "${uelf}" "::/EFI/FERRUM/$(basename "${uelf}")"
      UTIL_COUNT=$((UTIL_COUNT + 1))
    done
  fi
elif [[ -f "${USERUTILS_PATH}" ]]; then
  mmd -i "${PART_IMG}" ::/EFI/FERRUM
  mcopy -i "${PART_IMG}" "${USERUTILS_PATH}" "::/EFI/FERRUM/$(basename "${USERUTILS_PATH}")"
  UTIL_COUNT=1
fi

# Signierte Ring-3-Treiber-Server (`usb-drv.elf`, `storage-drv.elf`, `vfs-server.elf`, `audio-drv.elf`)
# unter ::/EFI/FERRUM/DRV/ ablegen (werden vom Bootloader in BootModuleTable vorgeladen).
DRV_COUNT=0
if [[ -d "${DRIVERS_PATH}" ]]; then
  shopt -s nullglob
  DRV_FILES=("${DRIVERS_PATH}"/*.elf)
  shopt -u nullglob
  if [[ "${#DRV_FILES[@]}" -gt 0 ]]; then
    if [[ "${UTIL_COUNT}" -eq 0 ]]; then
      mmd -i "${PART_IMG}" ::/EFI/FERRUM
    fi
    mmd -i "${PART_IMG}" ::/EFI/FERRUM/DRV
    for delf in "${DRV_FILES[@]}"; do
      mcopy -i "${PART_IMG}" "${delf}" "::/EFI/FERRUM/DRV/$(basename "${delf}")"
      DRV_COUNT=$((DRV_COUNT + 1))
    done
  fi
fi

# FGF-v1.0-Fonts (`boot.fgf`, `jetbrains-mono.fgf`) unter ::/EFI/FERRUM/FONTS/ ablegen.
FONT_COUNT=0
if [[ -d "${FONTS_PATH}" ]]; then
  shopt -s nullglob
  FONT_FILES=("${FONTS_PATH}"/*.fgf)
  shopt -u nullglob
  if [[ "${#FONT_FILES[@]}" -gt 0 ]]; then
    if [[ "${UTIL_COUNT}" -eq 0 && "${DRV_COUNT}" -eq 0 ]]; then
      mmd -i "${PART_IMG}" ::/EFI/FERRUM
    fi
    mmd -i "${PART_IMG}" ::/EFI/FERRUM/FONTS
    for fgf_file in "${FONT_FILES[@]}"; do
      mcopy -i "${PART_IMG}" "${fgf_file}" "::/EFI/FERRUM/FONTS/$(basename "${fgf_file}")"
      FONT_COUNT=$((FONT_COUNT + 1))
    done
  fi
fi

# Optional kleine Kennungsdatei mit Version ablegen
VERSION="unbekannt"
if [[ -f "${SCRIPT_DIR}/../Cargo.toml" ]]; then
  VERSION="$(awk -F'"' '/^version = /{print $2; exit}' "${SCRIPT_DIR}/../Cargo.toml")"
fi
INFO_FILE="$(mktemp --tmpdir ferrum-info-XXXXXX.txt)"
trap 'rm -f "${PART_IMG}" "${INFO_FILE}"' EXIT
printf "FerrumOS Version: %s\nBootloader64: ferrumOs.efi64 (/EFI/BOOT/BOOTX64.EFI)\nBootloader32: %s\nKernels: %d\nUserUtils: %d\n" \
  "${VERSION}" \
  "$( [[ "${HAS_EFI32}" == "ja" ]] && echo "ferrumOs.efi32 (/EFI/BOOT/BOOTIA32.EFI)" || echo "nicht enthalten" )" \
  "${KERNEL_COUNT}" \
  "${UTIL_COUNT}" > "${INFO_FILE}"
mcopy -i "${PART_IMG}" "${INFO_FILE}" ::/FERRUM.TXT

# Apple-EFI-Startup-Manager-Icon (.VolumeIcon.icns) aus Cache (`target/assets/`) oder frisch generieren
mkdir -p "${ASSETS_CACHE_DIR}"
CACHED_ICON="${ASSETS_CACHE_DIR}/VolumeIcon.icns"

if [[ -f "${ICON_SRC}" && -x "${ICON_SCRIPT}" ]] && \
   (command -v magick >/dev/null 2>&1 || command -v convert >/dev/null 2>&1) && \
   command -v python3 >/dev/null 2>&1; then
  if [[ ! -f "${CACHED_ICON}" || "${ICON_SRC}" -nt "${CACHED_ICON}" || "${ICON_SCRIPT}" -nt "${CACHED_ICON}" ]]; then
    "${ICON_SCRIPT}" "${ICON_SRC}" "${CACHED_ICON}"
  fi
  mcopy -i "${PART_IMG}" "${CACHED_ICON}" ::/.VolumeIcon.icns
elif [[ -f "${VOLUME_ICON}" ]]; then
  mcopy -i "${PART_IMG}" "${VOLUME_ICON}" ::/.VolumeIcon.icns
else
  echo "Hinweis: Kein Volume-Icon eingebunden (benötigt assets/ferrum.png + ImageMagick + python3)." >&2
fi

# Apple-EFI-Boot-Label (.disk_label / .disk_label_2x) über `target/assets/`-Cache ablegen
LABEL_KEY="$(printf '%s|%s' "${BOOT_LABEL}" "${BOOT_LABEL_ASCII}" | sha256sum | cut -c1-12)"
CACHED_LBL_1X="${ASSETS_CACHE_DIR}/disk_label_${LABEL_KEY}.bin"
CACHED_LBL_2X="${ASSETS_CACHE_DIR}/disk_label_2x_${LABEL_KEY}.bin"
CACHED_LBL_TXT="${ASSETS_CACHE_DIR}/disk_label_${LABEL_KEY}.txt"

if [[ -x "${LABEL_SCRIPT}" ]] && \
   (command -v magick >/dev/null 2>&1 || command -v convert >/dev/null 2>&1) && \
   command -v python3 >/dev/null 2>&1; then
  if [[ ! -f "${CACHED_LBL_1X}" || "${LABEL_SCRIPT}" -nt "${CACHED_LBL_1X}" ]]; then
    "${LABEL_SCRIPT}" "${BOOT_LABEL}" "${CACHED_LBL_1X}" 1
  fi
  if [[ ! -f "${CACHED_LBL_2X}" || "${LABEL_SCRIPT}" -nt "${CACHED_LBL_2X}" ]]; then
    "${LABEL_SCRIPT}" "${BOOT_LABEL}" "${CACHED_LBL_2X}" 2
  fi
  if [[ ! -f "${CACHED_LBL_TXT}" ]]; then
    printf "%s\n" "${BOOT_LABEL_ASCII}" > "${CACHED_LBL_TXT}"
  fi
  for dir_prefix in "::" "::/EFI/BOOT" "::/System/Library/CoreServices"; do
    mcopy -i "${PART_IMG}" "${CACHED_LBL_1X}" "${dir_prefix}/.disk_label"
    mcopy -i "${PART_IMG}" "${CACHED_LBL_2X}" "${dir_prefix}/.disk_label_2x"
    mcopy -i "${PART_IMG}" "${CACHED_LBL_TXT}" "${dir_prefix}/.disk_label.contentDetails"
  done
  if command -v mattrib >/dev/null 2>&1; then
    mattrib +h -i "${PART_IMG}" \
      ::/.disk_label ::/.disk_label_2x ::/.disk_label.contentDetails \
      ::/EFI/BOOT/.disk_label ::/EFI/BOOT/.disk_label_2x ::/EFI/BOOT/.disk_label.contentDetails \
      ::/System/Library/CoreServices/.disk_label ::/System/Library/CoreServices/.disk_label_2x ::/System/Library/CoreServices/.disk_label.contentDetails
  fi
fi

# 2. GPT-Gesamtimage erzeugen und ESP-Partition (sowie optional Partition 2 exFAT) einfügen
rm -f "${OUT_IMG}"
truncate -s "${DISK_SIZE_MIB}M" "${OUT_IMG}"
if [[ "${EXFAT_SIZE_MIB}" -gt 0 ]]; then
  EXFAT_IMG="$(mktemp --tmpdir ferrum-exfat-XXXXXX.img)"
  trap 'rm -f "${PART_IMG}" "${INFO_FILE}" "${EXFAT_IMG}"' EXIT
  truncate -s "${EXFAT_SIZE_MIB}M" "${EXFAT_IMG}"
  mkfs.exfat -L "${EXFAT_LABEL}" "${EXFAT_IMG}" >/dev/null
  # 'ntfs' setzt in parted den GPT-Typ Microsoft Basic Data (EBD0A0A2-B9E5-4433-87C0-68B6B72699C7) für exFAT
  parted -s "${OUT_IMG}" \
    mklabel gpt \
    mkpart ESP fat32 "${PART_START_MIB}MiB" "${PART_END_MIB}MiB" \
    set 1 esp on \
    mkpart "${EXFAT_PARTLABEL}" ntfs "${EXFAT_START_MIB}MiB" "${EXFAT_END_MIB}MiB"
  dd if="${PART_IMG}" of="${OUT_IMG}" bs=512 seek="${PART_START_SECTOR}" conv=notrunc status=none
  dd if="${EXFAT_IMG}" of="${OUT_IMG}" bs=512 seek="${EXFAT_START_SECTOR}" conv=notrunc status=none
  echo "Bootfähiges Dual-Partition-Image (GPT: FAT32-ESP + ${EXFAT_SIZE_MIB} MiB exFAT '${EXFAT_LABEL}') erstellt: ${OUT_IMG} (Kernel-Images: ${KERNEL_COUNT})"
else
  parted -s "${OUT_IMG}" \
    mklabel gpt \
    mkpart ESP fat32 "${PART_START_MIB}MiB" "${PART_END_MIB}MiB" \
    set 1 esp on
  dd if="${PART_IMG}" of="${OUT_IMG}" bs=512 seek="${PART_START_SECTOR}" conv=notrunc status=none
  echo "Bootfähiges GPT/FAT32-Image erstellt: ${OUT_IMG} (Kernel-Images: ${KERNEL_COUNT})"
fi
