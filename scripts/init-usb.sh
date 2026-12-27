#!/usr/bin/env bash
set -euo pipefail

# Erzeugt ein bootfähiges GPT-USB-Layout über make-usb-img.sh (Partition 1: FAT32-ESP
# 'FERRUMOS' + Partition 2: 512 MiB exFAT 'FERRUM-DATA' / PARTLABEL='FERRUM-TEST')
# und schreibt es initial auf einen USB-Stick (gesamtes Blockgerät).
# Unterstützt Linux (z. B. Arch Linux: sda / /dev/sda) und macOS (z. B. disk2 / /dev/disk2).
#
# Aufruf:
#   ./scripts/init-usb.sh <disk> [efi64-datei] [kernels-dir] [efi32-datei]
#   (Optional: EXFAT_SIZE_MIB=512 EXFAT_LABEL=FERRUM-DATA EXFAT_PARTLABEL=FERRUM-TEST)
#
# Beispiele:
#   Linux: ./scripts/init-usb.sh sda
#   macOS: ./scripts/init-usb.sh disk2

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
MAKE_IMG_SCRIPT="${SCRIPT_DIR}/make-usb-img.sh"
OS_NAME="$(uname -s)"

RAW_DISK="${1:-}"
EFI_BIN="${2:-${REPO_ROOT}/target/ferrumOs.efi64}"
KERNELS_DIR="${3:-${REPO_ROOT}/target/kernels}"
EFI32_BIN="${4:-${REPO_ROOT}/target/ferrumOs.efi32}"
OUT_IMG="${REPO_ROOT}/target/ferrumos.img"
EXFAT_SIZE_MIB="${EXFAT_SIZE_MIB:-512}"
EXFAT_PARTLABEL="${EXFAT_PARTLABEL:-FERRUM-TEST}"
EXFAT_LABEL="${EXFAT_LABEL:-FERRUM-DATA}"

relocate_gpt_backup_to_disk_end() {
  local target_disk="$1"
  if command -v sgdisk >/dev/null 2>&1; then
    sudo sgdisk -e "${target_disk}" >/dev/null 2>&1 && return 0
  fi
  if command -v python3 >/dev/null 2>&1; then
    sudo python3 - "${target_disk}" <<'PY'
import os, struct, sys, zlib

path = sys.argv[1]
with open(path, "r+b", buffering=0) as f:
    f.seek(0, os.SEEK_END)
    total_bytes = f.tell()
    block_size = 512
    total_lbas = total_bytes // block_size
    f.seek(block_size)
    hdr = bytearray(f.read(block_size))
    if hdr[:8] != b"EFI PART":
        sys.exit(0)
    hdr_size = struct.unpack_from("<I", hdr, 12)[0]
    my_lba, old_alt, first_usable, _ = struct.unpack_from("<QQQQ", hdr, 24)
    part_lba, num_parts, part_size, parts_crc = struct.unpack_from("<QIII", hdr, 72)
    entries_bytes = num_parts * part_size
    entries_blocks = (entries_bytes + block_size - 1) // block_size
    new_alt = total_lbas - 1
    if old_alt == new_alt:
        sys.exit(0)
    new_backup_entries_lba = new_alt - entries_blocks
    new_last_usable = new_backup_entries_lba - 1

    f.seek(part_lba * block_size)
    entries = f.read(entries_bytes)

    # Primären GPT-Header aktualisieren
    struct.pack_into("<Q", hdr, 32, new_alt)
    struct.pack_into("<Q", hdr, 48, new_last_usable)
    struct.pack_into("<I", hdr, 16, 0)
    struct.pack_into("<I", hdr, 16, zlib.crc32(hdr[:hdr_size]) & 0xFFFFFFFF)
    f.seek(my_lba * block_size)
    f.write(hdr)

    # Backup-Entries + Backup-GPT-Header ans reale Medienende schreiben
    f.seek(new_backup_entries_lba * block_size)
    f.write(entries)
    bhdr = bytearray(hdr)
    struct.pack_into("<QQ", bhdr, 24, new_alt, my_lba)
    struct.pack_into("<Q", bhdr, 72, new_backup_entries_lba)
    struct.pack_into("<I", bhdr, 16, 0)
    struct.pack_into("<I", bhdr, 16, zlib.crc32(bhdr[:hdr_size]) & 0xFFFFFFFF)
    f.seek(new_alt * block_size)
    f.write(bhdr)

    # Protective MBR Größe auf tatsächliche Sektoranzahl aktualisieren
    f.seek(0)
    mbr = bytearray(f.read(block_size))
    if mbr[510:512] == b"\x55\xaa" and mbr[450] == 0xEE:
        struct.pack_into("<I", mbr, 458, min(0xFFFFFFFF, total_lbas - 1))
        f.seek(0)
        f.write(mbr)
PY
  fi
}

if [[ -z "${RAW_DISK}" ]]; then
  echo "Verwendung: $0 <disk> [efi64-datei] [kernels-dir] [efi32-datei]" >&2
  echo "Beispiele:  $0 sda    (Linux)" >&2
  echo "            $0 disk2  (macOS)" >&2
  exit 1
fi

if [[ ! -x "${MAKE_IMG_SCRIPT}" ]]; then
  echo "Fehler: '${MAKE_IMG_SCRIPT}' nicht gefunden oder nicht ausführbar." >&2
  exit 1
fi

DISK_NAME="${RAW_DISK#/dev/}"
if [[ "${OS_NAME}" == "Darwin" ]]; then
  # rdiskN auf diskN normalisieren, damit diskutil sauber arbeitet
  DISK_NAME="${DISK_NAME#r}"
fi
DISK="/dev/${DISK_NAME}"

case "${OS_NAME}" in
  Linux)
    for cmd in lsblk dd sync umount; do
      if ! command -v "${cmd}" >/dev/null 2>&1; then
        echo "Fehler: Benötigtes Werkzeug '${cmd}' nicht gefunden." >&2
        exit 1
      fi
    done
    if [[ "${EXFAT_SIZE_MIB}" -gt 0 ]]; then
      for cmd in parted mkfs.exfat; do
        if ! command -v "${cmd}" >/dev/null 2>&1; then
          echo "Fehler: '${cmd}' wird für die zweite exFAT-Partition (${EXFAT_SIZE_MIB} MiB) benötigt (parted, exfatprogs)." >&2
          exit 1
        fi
      done
    fi

    if [[ ! -b "${DISK}" ]]; then
      echo "Fehler: Blockgerät '${DISK}' existiert nicht." >&2
      exit 1
    fi

    # Sicherheitsprüfungen: nur ganzes USB-Blockgerät erlauben
    DEV_TYPE="$(lsblk -dn -o TYPE "${DISK}" | head -n1 | tr -d '[:space:]')"
    if [[ "${DEV_TYPE}" != "disk" ]]; then
      echo "Abbruch (Sicherheit): '${DISK}' ist kein ganzes Blockgerät (TYPE='${DEV_TYPE:-unbekannt}'). Bitte z. B. 'sda' statt 'sda1' angeben." >&2
      exit 1
    fi

    TRAN="$(lsblk -dn -o TRAN "${DISK}" | head -n1 | tr -d '[:space:]')"
    if [[ "${TRAN}" != "usb" ]]; then
      echo "Abbruch (Sicherheit): '${DISK}' ist kein USB-Gerät (TRAN='${TRAN:-unbekannt}')." >&2
      exit 1
    fi

    # Prüfen, dass kein kritisches Systemverzeichnis auf diesem Gerät gemountet ist
    while IFS= read -r mp; do
      case "${mp}" in
        "/"|"/boot"|"/boot/efi"|"/efi"|"/home")
          echo "Abbruch (Sicherheit): '${DISK}' enthält das aktive System-Mount '${mp}'." >&2
          exit 1
          ;;
      esac
    done < <(lsblk -nr -o MOUNTPOINT "${DISK}" | sed '/^$/d')
    ;;

  Darwin)
    for cmd in diskutil dd sync; do
      if ! command -v "${cmd}" >/dev/null 2>&1; then
        echo "Fehler: Benötigtes Werkzeug '${cmd}' nicht gefunden." >&2
        exit 1
      fi
    done

    if [[ ! -e "${DISK}" ]]; then
      echo "Fehler: Gerät '${DISK}' existiert nicht." >&2
      exit 1
    fi

    DISK_INFO="$(diskutil info "${DISK}")"

    WHOLE="$(printf '%s\n' "${DISK_INFO}" | awk -F: '/^[[:space:]]*Whole:/ {gsub(/^[[:space:]]+|[[:space:]]+$/, "", $2); print $2; exit}')"
    if [[ "${WHOLE}" != "Yes" ]]; then
      echo "Abbruch (Sicherheit): '${DISK}' ist kein ganzes Laufwerk (Whole='${WHOLE:-unbekannt}'). Bitte z. B. 'disk2' statt 'disk2s1' angeben." >&2
      exit 1
    fi

    LOCATION="$(printf '%s\n' "${DISK_INFO}" | awk -F: '/^[[:space:]]*Device Location:/ {gsub(/^[[:space:]]+|[[:space:]]+$/, "", $2); print $2; exit}')"
    PROTOCOL="$(printf '%s\n' "${DISK_INFO}" | awk -F: '/^[[:space:]]*Protocol:/ {gsub(/^[[:space:]]+|[[:space:]]+$/, "", $2); print $2; exit}')"
    if [[ "${LOCATION}" != "External" || "${PROTOCOL}" != *USB* ]]; then
      echo "Abbruch (Sicherheit): '${DISK}' ist kein externes USB-Gerät (Location='${LOCATION:-unbekannt}', Protocol='${PROTOCOL:-unbekannt}')." >&2
      exit 1
    fi

    if diskutil list "${DISK}" | grep -Eq '([[:space:]]/[[:space:]]*$|[[:space:]]/System/Volumes/Data$)'; then
      echo "Abbruch (Sicherheit): '${DISK}' scheint ein aktives macOS-Systemlaufwerk zu sein." >&2
      exit 1
    fi
    ;;

  *)
    echo "Fehler: Nicht unterstütztes Betriebssystem '${OS_NAME}' (erwartet Linux oder Darwin/macOS)." >&2
    exit 1
    ;;
esac

# 1. Bootfähiges GPT/FAT32-Image erzeugen
echo "Erzeuge USB-Image über make-usb-img.sh ..."
"${MAKE_IMG_SCRIPT}" "${EFI_BIN}" "${OUT_IMG}" "${KERNELS_DIR}" "${EFI32_BIN}"

# 2. Sicherheitsabfrage vor dem destruktiven Schreiben
echo ""
echo "========================================================================"
echo "ACHTUNG: ALLE DATEN AUF '${DISK}' WERDEN UNWIDERRUFLICH ÜBERSCHRIEBEN!"
echo "========================================================================"
if [[ "${OS_NAME}" == "Linux" ]]; then
  lsblk -o NAME,SIZE,TRAN,VENDOR,MODEL,SERIAL,LABEL,MOUNTPOINTS "${DISK}"
else
  diskutil list "${DISK}"
  printf '%s\n' "${DISK_INFO}" | grep -E 'Device / Media Name:|Disk Size:|Protocol:|Device Location:' || true
fi
echo ""
echo "Image: ${OUT_IMG}"
read -r -p "Zum Fortfahren den Gerätenamen '${DISK_NAME}' eingeben: " CONFIRM
if [[ "${CONFIRM}" != "${DISK_NAME}" ]]; then
  echo "Abgebrochen – nichts geschrieben."
  exit 1
fi

# 3. Bestehende Mounts aushängen und Image schreiben
if [[ "${OS_NAME}" == "Linux" ]]; then
  while IFS= read -r part; do
    if [[ -n "${part}" ]]; then
      echo "Hänge aus: ${part}"
      sudo umount "${part}"
    fi
  done < <(lsblk -nrpo NAME,MOUNTPOINT "${DISK}" | awk 'NF >= 2 {print $1}')

  # Alte Partitionstabellen inkl. Backup-GPT am Stick-Ende sauber entfernen
  if command -v sgdisk >/dev/null 2>&1; then
    echo "Lösche alte GPT/MBR-Header auf '${DISK}' (sgdisk --zap-all) ..."
    sudo sgdisk --zap-all "${DISK}" >/dev/null 2>&1 || true
  fi
  if command -v wipefs >/dev/null 2>&1; then
    echo "Lösche alte Dateisystem-/Partitionssignaturen auf '${DISK}' (wipefs -a) ..."
    sudo wipefs -a "${DISK}" >/dev/null
  fi

  echo "Schreibe '${OUT_IMG}' auf '${DISK}' ..."
  sudo dd if="${OUT_IMG}" of="${DISK}" bs=4M status=progress conv=fsync
  sync

  # Backup-GPT ans tatsächliche Ende des USB-Sticks verschieben und Kernel-Partitionstabelle neu einlesen
  relocate_gpt_backup_to_disk_end "${DISK}"

  if [[ "${EXFAT_SIZE_MIB}" -gt 0 ]]; then
    DISK_BYTES="$(lsblk -bdno SIZE "${DISK}" | head -n1 | tr -d '[:space:]')"
    DISK_MIB=$((DISK_BYTES / 1024 / 1024))
    P2_START_MIB=64
    P2_END_MIB=$((P2_START_MIB + EXFAT_SIZE_MIB))
    if [[ "${DISK_MIB}" -le $((P2_END_MIB + 1)) ]]; then
      echo "Warnung: USB-Stick (${DISK_MIB} MiB) zu klein für ${EXFAT_SIZE_MIB} MiB exFAT-Partition – überspringe Partition 2." >&2
    else
      echo "Lege Partition 2 an (${EXFAT_SIZE_MIB} MiB exFAT, PARTLABEL='${EXFAT_PARTLABEL}', LABEL='${EXFAT_LABEL}') ..."
      sudo parted -s "${DISK}" mkpart "${EXFAT_PARTLABEL}" ntfs "${P2_START_MIB}MiB" "${P2_END_MIB}MiB"
    fi
  fi

  if command -v partprobe >/dev/null 2>&1; then
    sudo partprobe "${DISK}"
  elif command -v blockdev >/dev/null 2>&1; then
    sudo blockdev --rereadpt "${DISK}"
  fi
  if command -v udevadm >/dev/null 2>&1; then
    sudo udevadm settle
  fi

  if [[ "${EXFAT_SIZE_MIB}" -gt 0 ]]; then
    if [[ "${DISK}" =~ [0-9]$ ]]; then
      PART2="${DISK}p2"
    else
      PART2="${DISK}2"
    fi
    if [[ -b "${PART2}" ]]; then
      sudo mkfs.exfat -L "${EXFAT_LABEL}" "${PART2}" >/dev/null
      sync
    fi
  fi

  echo ""
  echo "Aktuelles Partitionslayout auf '${DISK}':"
  lsblk -o NAME,SIZE,FSTYPE,LABEL,PARTLABEL,MOUNTPOINTS "${DISK}"
  echo ""
  echo "Fertig: '${DISK}' wurde erfolgreich mit '${OUT_IMG}' + exFAT-Datenpartition initial bespielt."
  echo "Hinweis: Künftige Updates können direkt über './scripts/update-usb-efi.sh ${DISK}1' erfolgen."
else
  RAW_WRITE_DISK="/dev/r${DISK_NAME}"
  echo "Hänge alle Partitionen von '${DISK}' aus ..."
  diskutil unmountDisk "${DISK}"

  echo "Schreibe '${OUT_IMG}' auf '${RAW_WRITE_DISK}' ..."
  sudo dd if="${OUT_IMG}" of="${RAW_WRITE_DISK}" bs=4m
  sync

  echo "Fertig: '${DISK}' wurde erfolgreich mit '${OUT_IMG}' initial bespielt."
  echo "Hinweis: Zum sicheren Abziehen ggf. 'diskutil eject ${DISK}' ausführen."
fi
