#!/usr/bin/env bash
set -euo pipefail

# Aktualisiert EFI/BOOT/BOOTX64.EFI, EFI/BOOT/BOOTIA32.EFI sowie alle kernel.<modell>
# auf einer bereits eingerichteten FerrumOS-FAT32-ESP-Partition (Standard: /dev/sda1).
#
# Aufruf:
#   ./scripts/update-usb-efi.sh [partition] [efi64-datei] [kernels-dir] [efi32-datei]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
LABEL_SCRIPT="${SCRIPT_DIR}/make-disk-label.sh"
BOOT_LABEL="${BOOT_LABEL:-ϜerrumΩΣ (v0.13.1)}"
BOOT_LABEL_ASCII="${BOOT_LABEL_ASCII:-FerrumOS (v0.13.1)}"
ENSURE_EXFAT_PART="${ENSURE_EXFAT_PART:-1}"
EXFAT_SIZE_MIB="${EXFAT_SIZE_MIB:-512}"
EXFAT_PARTLABEL="${EXFAT_PARTLABEL:-FERRUM-TEST}"
EXFAT_LABEL="${EXFAT_LABEL:-FERRUM-DATA}"

PART="${1:-/dev/sda1}"
EFI_BIN="${2:-${REPO_ROOT}/target/ferrumOs.efi64}"
KERNELS_DIR="${3:-${REPO_ROOT}/target/kernels}"
EFI32_BIN="${4:-${REPO_ROOT}/target/ferrumOs.efi32}"
USERUTILS_PATH="${5:-${REPO_ROOT}/target/userutils}"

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

# Klassischer Apple-EFI-Booter-Pfad immer anlegen & synchron halten: ermöglicht auf A1181
# (`MB52.0088`, EFI `0x0001000A`) die Anzeige von `.disk_label` statt `"EFI Boot"` und verhindert
# veraltete `boot.efi`-Kopien.
sudo mkdir -p "${MOUNT_DIR}/System/Library/CoreServices"
sudo cp "${EFI_BIN}" "${MOUNT_DIR}/System/Library/CoreServices/boot.efi"
sudo cmp -s "${EFI_BIN}" "${MOUNT_DIR}/System/Library/CoreServices/boot.efi"
echo "OK: ${EFI_BIN} -> ${PART}:/System/Library/CoreServices/boot.efi aktualisiert und geprüft."

if [[ -f "${EFI32_BIN}" ]]; then
  sudo cp "${EFI32_BIN}" "${MOUNT_DIR}/EFI/BOOT/BOOTIA32.EFI"
  sudo cmp -s "${EFI32_BIN}" "${MOUNT_DIR}/EFI/BOOT/BOOTIA32.EFI"
  echo "OK: ${EFI32_BIN} -> ${PART}:/EFI/BOOT/BOOTIA32.EFI aktualisiert und geprüft."
fi

for kimg in "${KERNEL_FILES[@]}"; do
  base="$(basename "${kimg}")"
  sudo cp "${kimg}" "${MOUNT_DIR}/EFI/BOOT/${base}"
  sudo cmp -s "${kimg}" "${MOUNT_DIR}/EFI/BOOT/${base}"
  echo "OK: ${base} -> ${PART}:/EFI/BOOT/${base}"
done

if [[ -d "${USERUTILS_PATH}" ]]; then
  shopt -s nullglob
  UTIL_FILES=("${USERUTILS_PATH}"/*.elf)
  shopt -u nullglob
  if [[ "${#UTIL_FILES[@]}" -gt 0 ]]; then
    sudo mkdir -p "${MOUNT_DIR}/EFI/FERRUM"
    for uelf in "${UTIL_FILES[@]}"; do
      ubase="$(basename "${uelf}")"
      sudo cp "${uelf}" "${MOUNT_DIR}/EFI/FERRUM/${ubase}"
      sudo cmp -s "${uelf}" "${MOUNT_DIR}/EFI/FERRUM/${ubase}"
      echo "OK: ${ubase} -> ${PART}:/EFI/FERRUM/${ubase} aktualisiert und geprüft."
    done
  fi
elif [[ -f "${USERUTILS_PATH}" ]]; then
  ubase="$(basename "${USERUTILS_PATH}")"
  sudo mkdir -p "${MOUNT_DIR}/EFI/FERRUM"
  sudo cp "${USERUTILS_PATH}" "${MOUNT_DIR}/EFI/FERRUM/${ubase}"
  sudo cmp -s "${USERUTILS_PATH}" "${MOUNT_DIR}/EFI/FERRUM/${ubase}"
  echo "OK: ${ubase} -> ${PART}:/EFI/FERRUM/${ubase} aktualisiert und geprüft."
fi

DRIVERS_DIR="${REPO_ROOT}/target/drivers"
if [[ -d "${DRIVERS_DIR}" ]]; then
  shopt -s nullglob
  DRV_FILES=("${DRIVERS_DIR}"/*.elf)
  shopt -u nullglob
  if [[ "${#DRV_FILES[@]}" -gt 0 ]]; then
    sudo mkdir -p "${MOUNT_DIR}/EFI/FERRUM/DRV"
    for delf in "${DRV_FILES[@]}"; do
      dbase="$(basename "${delf}")"
      sudo cp "${delf}" "${MOUNT_DIR}/EFI/FERRUM/DRV/${dbase}"
      sudo cmp -s "${delf}" "${MOUNT_DIR}/EFI/FERRUM/DRV/${dbase}"
      echo "OK: ${dbase} -> ${PART}:/EFI/FERRUM/DRV/${dbase} aktualisiert und geprüft."
    done
  fi
fi

FONTS_DIR="${REPO_ROOT}/target/fonts"
if [[ -d "${FONTS_DIR}" ]]; then
  shopt -s nullglob
  FONT_FILES=("${FONTS_DIR}"/*.fgf)
  shopt -u nullglob
  if [[ "${#FONT_FILES[@]}" -gt 0 ]]; then
    sudo mkdir -p "${MOUNT_DIR}/EFI/FERRUM/FONTS"
    for ffile in "${FONT_FILES[@]}"; do
      fbase="$(basename "${ffile}")"
      sudo cp "${ffile}" "${MOUNT_DIR}/EFI/FERRUM/FONTS/${fbase}"
      sudo cmp -s "${ffile}" "${MOUNT_DIR}/EFI/FERRUM/FONTS/${fbase}"
      echo "OK: ${fbase} -> ${PART}:/EFI/FERRUM/FONTS/${fbase} aktualisiert und geprüft."
    done
  fi
fi

if [[ -x "${LABEL_SCRIPT}" ]] && \
   (command -v magick >/dev/null 2>&1 || command -v convert >/dev/null 2>&1) && \
   command -v python3 >/dev/null 2>&1; then
  TMP_LBL_DIR="$(mktemp -d --tmpdir ferrum-lbl-XXXXXX)"
  "${LABEL_SCRIPT}" "${BOOT_LABEL}" "${TMP_LBL_DIR}/.disk_label" 1
  "${LABEL_SCRIPT}" "${BOOT_LABEL}" "${TMP_LBL_DIR}/.disk_label_2x" 2
  printf "%s\n" "${BOOT_LABEL_ASCII}" > "${TMP_LBL_DIR}/.disk_label.contentDetails"
  LABEL_TARGETS=()
  for dst_dir in "${MOUNT_DIR}" "${MOUNT_DIR}/EFI/BOOT" "${MOUNT_DIR}/System/Library/CoreServices"; do
    for lbl in .disk_label .disk_label_2x .disk_label.contentDetails; do
      sudo cp "${TMP_LBL_DIR}/${lbl}" "${dst_dir}/${lbl}"
      sudo cmp -s "${TMP_LBL_DIR}/${lbl}" "${dst_dir}/${lbl}"
      LABEL_TARGETS+=("${dst_dir}/${lbl}")
    done
  done
  # FAT32-Hidden-Bit (+h / ATTR_HIDDEN=0x02) analog zu `mattrib +h` direkt über Linux-vfat-ioctl setzen.
  sudo python3 - "${LABEL_TARGETS[@]}" <<'PY'
import array, fcntl, os, sys

FAT_IOCTL_GET_ATTRIBUTES = 0x80047210
FAT_IOCTL_SET_ATTRIBUTES = 0x40047211
ATTR_HIDDEN = 0x02

for p in sys.argv[1:]:
    fd = os.open(p, os.O_RDONLY)
    try:
        buf = array.array("I", [0])
        fcntl.ioctl(fd, FAT_IOCTL_GET_ATTRIBUTES, buf, True)
        if (buf[0] & ATTR_HIDDEN) == 0:
            buf[0] |= ATTR_HIDDEN
            fcntl.ioctl(fd, FAT_IOCTL_SET_ATTRIBUTES, buf, False)
    finally:
        os.close(fd)
PY
  rm -rf "${TMP_LBL_DIR}"
  echo "OK: .disk_label / .disk_label_2x (+h, '${BOOT_LABEL}') in /, EFI/BOOT und System/Library/CoreServices aktualisiert und geprüft."
fi

sync
echo "OK: ${EFI_BIN} -> ${PART}:/EFI/BOOT/BOOTX64.EFI aktualisiert und geprüft."
ls -lh "${MOUNT_DIR}/EFI/BOOT/"

# Sicherstellen, dass auf dem Test-USB-Stick auch Partition 2 (512 MiB exFAT) existiert
PARENT_DEV="/dev/${PARENT_NAME}"
if [[ "${PARENT_DEV}" =~ [0-9]$ ]]; then
  PART2="${PARENT_DEV}p2"
else
  PART2="${PARENT_DEV}2"
fi

if [[ -b "${PART2}" ]]; then
  P2_FS="$(lsblk -no FSTYPE "${PART2}" | head -n1 | tr -d '[:space:]')"
  P2_LBL="$(lsblk -no LABEL "${PART2}" | head -n1 | tr -d '[:space:]')"
  P2_SZ="$(lsblk -no SIZE "${PART2}" | head -n1 | tr -d '[:space:]')"
  echo "OK: Zweite Partition vorhanden: ${PART2} (${P2_FS:-unbekannt}, LABEL='${P2_LBL:-}', ${P2_SZ}) — Daten bleiben erhalten."
elif [[ "${ENSURE_EXFAT_PART}" == "1" && "${EXFAT_SIZE_MIB}" -gt 0 ]] && \
     command -v parted >/dev/null 2>&1 && command -v mkfs.exfat >/dev/null 2>&1 && command -v python3 >/dev/null 2>&1; then
  echo "Partition 2 fehlt auf '${PARENT_DEV}' – lege ${EXFAT_SIZE_MIB} MiB exFAT-Partition ('${EXFAT_LABEL}', PARTLABEL='${EXFAT_PARTLABEL}') an ..."
  sudo python3 - "${PARENT_DEV}" <<'PY'
import os, struct, sys, zlib

path = sys.argv[1]
with open(path, "r+b", buffering=0) as f:
    f.seek(0, os.SEEK_END)
    total_lbas = f.tell() // 512
    f.seek(512)
    hdr = bytearray(f.read(512))
    if hdr[:8] != b"EFI PART":
        sys.exit(0)
    hdr_size = struct.unpack_from("<I", hdr, 12)[0]
    my_lba, old_alt, _, _ = struct.unpack_from("<QQQQ", hdr, 24)
    part_lba, num_parts, part_size, _ = struct.unpack_from("<QIII", hdr, 72)
    entries_bytes = num_parts * part_size
    entries_blocks = (entries_bytes + 511) // 512
    new_alt = total_lbas - 1
    if old_alt == new_alt:
        sys.exit(0)
    new_b_ent = new_alt - entries_blocks
    f.seek(part_lba * 512)
    entries = f.read(entries_bytes)
    struct.pack_into("<Q", hdr, 32, new_alt)
    struct.pack_into("<Q", hdr, 48, new_b_ent - 1)
    struct.pack_into("<I", hdr, 16, 0)
    struct.pack_into("<I", hdr, 16, zlib.crc32(hdr[:hdr_size]) & 0xFFFFFFFF)
    f.seek(my_lba * 512)
    f.write(hdr)
    f.seek(new_b_ent * 512)
    f.write(entries)
    bhdr = bytearray(hdr)
    struct.pack_into("<QQ", bhdr, 24, new_alt, my_lba)
    struct.pack_into("<Q", bhdr, 72, new_b_ent)
    struct.pack_into("<I", bhdr, 16, 0)
    struct.pack_into("<I", bhdr, 16, zlib.crc32(bhdr[:hdr_size]) & 0xFFFFFFFF)
    f.seek(new_alt * 512)
    f.write(bhdr)
    f.seek(0)
    mbr = bytearray(f.read(512))
    if mbr[510:512] == b"\x55\xaa" and mbr[450] == 0xEE:
        struct.pack_into("<I", mbr, 458, min(0xFFFFFFFF, total_lbas - 1))
        f.seek(0)
        f.write(mbr)
PY
  P1_START_SEC="$(cat "/sys/class/block/$(basename "${PART}")/start")"
  P1_SIZE_SEC="$(cat "/sys/class/block/$(basename "${PART}")/size")"
  P2_START_MIB=$(( ( (P1_START_SEC + P1_SIZE_SEC) * 512 + 1048575 ) / 1048576 ))
  P2_END_MIB=$(( P2_START_MIB + EXFAT_SIZE_MIB ))
  sudo parted -s "${PARENT_DEV}" mkpart "${EXFAT_PARTLABEL}" ntfs "${P2_START_MIB}MiB" "${P2_END_MIB}MiB"
  command -v partprobe >/dev/null 2>&1 && sudo partprobe "${PARENT_DEV}" || true
  command -v udevadm >/dev/null 2>&1 && sudo udevadm settle || true
  if [[ -b "${PART2}" ]]; then
    sudo mkfs.exfat -L "${EXFAT_LABEL}" "${PART2}" >/dev/null
    sync
    echo "OK: ${PART2} (${EXFAT_SIZE_MIB} MiB exFAT, LABEL='${EXFAT_LABEL}') erstellt."
  fi
fi
