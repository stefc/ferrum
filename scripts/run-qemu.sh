#!/usr/bin/env bash
set -euo pipefail

ESP_DIR="${1:-target/esp}"

if [[ ! -f "${ESP_DIR}/EFI/BOOT/BOOTX64.EFI" ]]; then
  echo "Fehler: ${ESP_DIR}/EFI/BOOT/BOOTX64.EFI nicht gefunden. Bitte zuerst 'make esp' ausführen." >&2
  exit 1
fi

OVMF_CODE="${OVMF_CODE:-}"
if [[ -z "${OVMF_CODE}" ]]; then
  for candidate in \
    /usr/share/edk2/x64/OVMF_CODE.4m.fd \
    /usr/share/edk2-ovmf/x64/OVMF_CODE.fd \
    /usr/share/edk2-ovmf/x64/OVMF_CODE.4m.fd \
    /usr/share/OVMF/OVMF_CODE_4M.fd \
    /usr/share/OVMF/OVMF_CODE.fd \
    /usr/share/qemu/OVMF.fd; do
    if [[ -f "${candidate}" ]]; then
      OVMF_CODE="${candidate}"
      break
    fi
  done
fi

if [[ -z "${OVMF_CODE}" ]]; then
  echo "Fehler: Keine OVMF-Firmware gefunden. Installiere edk2-ovmf / ovmf oder setze OVMF_CODE=..." >&2
  exit 1
fi

echo "Starte FerrumOS in QEMU mit OVMF: ${OVMF_CODE}"
exec qemu-system-x86_64 \
  -machine q35 \
  -m 512M \
  -drive if=pflash,format=raw,readonly=on,file="${OVMF_CODE}" \
  -drive format=raw,file=fat:rw:"${ESP_DIR}" \
  -serial stdio \
  -no-reboot \
  -no-shutdown
