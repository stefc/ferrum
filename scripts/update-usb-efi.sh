#!/usr/bin/env bash
set -euo pipefail

# Aktualisiert EFI/BOOT/BOOTX64.EFI (aus ferrumOs.efi64) sowie alle kernel.<modell>
# auf einer bereits eingerichteten FerrumOS-FAT32-ESP-Partition (Standard: /dev/sda1).
#
# Aufruf:
#   ./scripts/update-usb-efi.sh [partition] [efi-datei] [kernels-dir]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"

PART="${1:-/dev/sda1}"
EFI_BIN="${2:-${REPO_ROOT}/target/ferrumOs.efi64}"
KERNELS_DIR="${3:-${REPO_ROOT}/target/kernels}"

if [[ ! -b "${PART}" ]]; then
  echo "Fehler: Blockgerät '${PART}' existiert nicht." >&2
  exit 1
fi

if [[ ! -f "${EFI_BIN}" ]]; then
  echo "Fehler: EFI-Datei '${EFI_BIN}' nicht gefunden." >&2
  echo "Hinweis: Zuerst 'make release kernels-release' ausführen." >&2
  exit 1
fi

if [[ ! -d "${KERNELS_DIR}" ]]; then
  echo "Fehler: Kernel-Verzeichnis '${KERNELS_DIR}' nicht gefunden." >&2
  echo "Hinweis: Zuerst 'make kernels-release' ausführen." >&2
  exit 1
fi

shopt -s nullglob
KERNEL_FILES=("${KERNELS_DIR}"/kernel.a*)
shopt -u nullglob
if [[ "${#KERNEL_FILES[@]}" -eq 0 ]]; then
  echo "Fehler: Keine 'kernel.a*' in '${KERNELS_DIR}' gefunden." >&2
  echo "Hinweis: Zuerst 'make kernels-release' ausführen." >&2
  exit 1
fi

# Sicherheitsprüfungen: niemals versehentlich auf ein internes Volume schreiben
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
MOUNT_DIR=""
WE_MOUNTED=0

cleanup() {
  if [[ "${WE_MOUNTED}" -eq 1 && -n "${MOUNT_DIR}" ]]; then
    sudo umount "${MOUNT_DIR}" || true
    rmdir "${MOUNT_DIR}" || true
  fi
}
trap cleanup EXIT

if [[ -n "${EXISTING_MOUNT}" ]]; then
  MOUNT_DIR="${EXISTING_MOUNT}"
  echo "Nutze bereits gemountete Partition: ${PART} -> ${MOUNT_DIR}"
else
  MOUNT_DIR="$(mktemp -d --tmpdir ferrum-usb-XXXXXX)"
  echo "Mounte ${PART} nach ${MOUNT_DIR} ..."
  sudo mount "${PART}" "${MOUNT_DIR}"
  WE_MOUNTED=1
fi

if [[ ! -f "${MOUNT_DIR}/FERRUM.TXT" ]]; then
  echo "Abbruch (Sicherheit): '${MOUNT_DIR}/FERRUM.TXT' fehlt – ist dies wirklich ein FerrumOS-USB-Stick?" >&2
  exit 1
fi

sudo mkdir -p "${MOUNT_DIR}/EFI/BOOT"
sudo rm -f "${MOUNT_DIR}/EFI/BOOT/"*-kernel.img
sudo cp "${EFI_BIN}" "${MOUNT_DIR}/EFI/BOOT/BOOTX64.EFI"
sudo cmp -s "${EFI_BIN}" "${MOUNT_DIR}/EFI/BOOT/BOOTX64.EFI"

for kimg in "${KERNEL_FILES[@]}"; do
  base="$(basename "${kimg}")"
  sudo cp "${kimg}" "${MOUNT_DIR}/EFI/BOOT/${base}"
  sudo cmp -s "${kimg}" "${MOUNT_DIR}/EFI/BOOT/${base}"
  echo "OK: ${base} -> ${PART}:/EFI/BOOT/${base}"
done

sync
echo "OK: ${EFI_BIN} -> ${PART}:/EFI/BOOT/BOOTX64.EFI aktualisiert und geprüft."
ls -lh "${MOUNT_DIR}/EFI/BOOT/"
