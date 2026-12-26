#!/usr/bin/env bash
set -euo pipefail

# Erzeugt ein bootfähiges GPT/FAT32-USB-Image über make-usb-img.sh und schreibt es
# initial auf einen USB-Stick (gesamtes Blockgerät).
# Unterstützt Linux (z. B. Arch Linux: sda / /dev/sda) und macOS (z. B. disk2 / /dev/disk2).
#
# Aufruf:
#   ./scripts/init-usb.sh <disk> [efi64-datei] [kernels-dir] [efi32-datei]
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
  if command -v sgdisk >/dev/null 2>&1; then
    sudo sgdisk -e "${DISK}" >/dev/null 2>&1 || true
  fi
  if command -v partprobe >/dev/null 2>&1; then
    sudo partprobe "${DISK}"
  elif command -v blockdev >/dev/null 2>&1; then
    sudo blockdev --rereadpt "${DISK}"
  fi
  if command -v udevadm >/dev/null 2>&1; then
    sudo udevadm settle
  fi

  echo ""
  echo "Aktuelles Partitionslayout auf '${DISK}':"
  lsblk -o NAME,SIZE,FSTYPE,LABEL,MOUNTPOINTS "${DISK}"
  echo ""
  echo "Fertig: '${DISK}' wurde erfolgreich mit '${OUT_IMG}' initial bespielt."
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
