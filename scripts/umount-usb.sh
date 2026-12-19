#!/usr/bin/env bash
set -euo pipefail

# Hängt eine gemountete FerrumOS-FAT32-ESP-Partition eines USB-Sticks
# sicher wieder aus (unterstützt udisksctl- und sudo-mount-Ziele).
#
# Aufruf:
#   ./scripts/umount-usb.sh [partition]
# Beispiele:
#   ./scripts/umount-usb.sh
#   ./scripts/umount-usb.sh /dev/sda1

PART="${1:-/dev/sda1}"

if [[ ! -b "${PART}" ]]; then
  echo "Fehler: Blockgerät '${PART}' existiert nicht." >&2
  exit 1
fi

# Sicherheitsprüfungen: nur den FerrumOS-USB-Stick anfassen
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

MOUNT_DIR="$(lsblk -no MOUNTPOINT "${PART}" | head -n1)"
if [[ -z "${MOUNT_DIR}" ]]; then
  echo "Hinweis: ${PART} ist nicht gemountet."
  exit 0
fi

sync
if [[ "${MOUNT_DIR}" == /run/media/* || "${MOUNT_DIR}" == /media/* ]] && command -v udisksctl >/dev/null 2>&1; then
  echo "Hänge ${PART} (${MOUNT_DIR}) über udisksctl aus ..."
  udisksctl unmount -b "${PART}" >/dev/null
else
  echo "Hänge ${PART} (${MOUNT_DIR}) aus ..."
  sudo umount "${MOUNT_DIR}"
fi

REMAINING="$(lsblk -no MOUNTPOINT "${PART}" | head -n1)"
if [[ -n "${REMAINING}" ]]; then
  echo "Fehler: ${PART} ist weiterhin unter '${REMAINING}' gemountet." >&2
  exit 1
fi

echo "OK: ${PART} wurde ausgehängt."
