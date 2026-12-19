#!/usr/bin/env bash
set -euo pipefail

# Mountet die FerrumOS-FAT32-ESP-Partition eines USB-Sticks ausschließlich
# im Nur-Lese-Modus (ro), z. B. zum sicheren Auslesen von *-boot.log-Dateien.
#
# Aufruf:
#   ./scripts/mount-usb-ro.sh [partition] [mountpunkt]
# Beispiele:
#   ./scripts/mount-usb-ro.sh
#   ./scripts/mount-usb-ro.sh /dev/sda1
#   ./scripts/mount-usb-ro.sh /dev/sda1 /mnt/ferrum-efi

PART="${1:-/dev/sda1}"
MOUNT_DIR="${2:-}"

if [[ ! -b "${PART}" ]]; then
  echo "Fehler: Blockgerät '${PART}' existiert nicht." >&2
  exit 1
fi

# Sicherheitsprüfungen: niemals versehentlich ein internes Volume mounten
PARENT_NAME="$(lsblk -no PKNAME "${PART}" | head -n1 | tr -d '[:space:]')"
if [[ -z "${PARENT_NAME}" ]]; then
  echo "Abbruch: Konnte übergeordnetes Gerät für '${PART}' nicht ermitteln (bitte Partition angeben, z. B. /dev/sda1)." >&2
  exit 1
fi

TRAN="$(lsblk -no TRAN "/dev/${PARENT_NAME}" | head -n1 | tr -d '[:space:]')"
FSTYPE="$(lsblk -no FSTYPE "${PART}" | head -n1 | tr -d '[:space:]')"
LABEL="$(lsblk -no LABEL "${PART}" | head -n1 | tr -d '[:space:]')"

if [[ "${TRAN}" != "usb" ]]; then
  echo "Abbruch (Sicherheit): '/dev/${PARENT_NAME}' ist kein USB-Gerät (TRAN='${TRAN:-unbekannt}')." >&2
  exit 1
fi

if [[ "${FSTYPE}" != "vfat" ]]; then
  echo "Abbruch (Sicherheit): '${PART}' ist kein FAT32-Dateisystem (FSTYPE='${FSTYPE:-unbekannt}')." >&2
  exit 1
fi

if [[ "${LABEL}" != "FERRUMOS" ]]; then
  echo "Abbruch (Sicherheit): Label von '${PART}' ist '${LABEL:-leer}', erwartet wird 'FERRUMOS'." >&2
  exit 1
fi

EXISTING_MOUNT="$(lsblk -no MOUNTPOINT "${PART}" | head -n1)"
if [[ -n "${EXISTING_MOUNT}" ]]; then
  MOUNT_DIR="${EXISTING_MOUNT}"
  MOUNT_OPTS="$(findmnt -no OPTIONS "${PART}" 2>/dev/null || true)"
  echo "Partition ist bereits gemountet: ${PART} -> ${MOUNT_DIR}"
  if [[ ",${MOUNT_OPTS}," != *",ro,"* ]]; then
    echo "Hinweis: Bestehender Mount ist nicht read-only (${MOUNT_OPTS:-unbekannt})." >&2
  fi
else
  if [[ -z "${MOUNT_DIR}" ]] && command -v udisksctl >/dev/null 2>&1; then
    echo "Mounte ${PART} read-only über udisksctl ..."
    udisksctl mount -b "${PART}" -o ro >/dev/null
    MOUNT_DIR="$(lsblk -no MOUNTPOINT "${PART}" | head -n1)"
    if [[ -z "${MOUNT_DIR}" ]]; then
      echo "Fehler: Konnte Mountpunkt für '${PART}' nach udisksctl mount nicht ermitteln." >&2
      exit 1
    fi
  else
    MOUNT_DIR="${MOUNT_DIR:-/mnt/ferrum-efi}"
    echo "Mounte ${PART} read-only nach ${MOUNT_DIR} ..."
    sudo mkdir -p "${MOUNT_DIR}"
    sudo mount -o ro "${PART}" "${MOUNT_DIR}"
  fi
  echo "OK: ${PART} read-only gemountet unter ${MOUNT_DIR}"
fi

if [[ ! -f "${MOUNT_DIR}/FERRUM.TXT" ]]; then
  echo "Hinweis: '${MOUNT_DIR}/FERRUM.TXT' fehlt." >&2
fi

shopt -s nullglob
LOGS=("${MOUNT_DIR}"/*-boot.log)
shopt -u nullglob

if [[ ${#LOGS[@]} -eq 0 ]]; then
  echo "Keine *-boot.log-Dateien in ${MOUNT_DIR} gefunden."
else
  echo "Gefundene Boot-Logs:"
  ls -lh "${LOGS[@]}"
fi
