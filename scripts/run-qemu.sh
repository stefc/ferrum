#!/usr/bin/env bash
set -euo pipefail

BOOT_SRC="${1:-target/esp}"

if [[ -d "${BOOT_SRC}" ]]; then
  if [[ ! -f "${BOOT_SRC}/EFI/BOOT/BOOTX64.EFI" ]]; then
    echo "Fehler: ${BOOT_SRC}/EFI/BOOT/BOOTX64.EFI nicht gefunden. Bitte zuerst 'make esp-release' ausführen." >&2
    exit 1
  fi
  DISK_ARGS=(-drive "format=raw,file=fat:rw:${BOOT_SRC}")
elif [[ -f "${BOOT_SRC}" ]]; then
  DISK_ARGS=(-drive "format=raw,file=${BOOT_SRC}")
else
  echo "Fehler: Boot-Quelle '${BOOT_SRC}' nicht gefunden. Bitte zuerst 'make esp-release' oder 'make image-release' ausführen." >&2
  exit 1
fi

OVMF_ARCH="${OVMF_ARCH:-x64}"
OVMF_CODE="${OVMF_CODE:-}"
if [[ -z "${OVMF_CODE}" ]]; then
  if [[ "${OVMF_ARCH}" == "ia32" ]]; then
    for candidate in \
      "${OVMF_IA32_CODE:-}" \
      /usr/share/edk2/ia32/OVMF_CODE.4m.fd \
      /usr/share/edk2-ovmf/ia32/OVMF_CODE.fd \
      /usr/share/OVMF/OVMF32_CODE_4M.secboot.fd \
      target/OVMF32_CODE.fd; do
      if [[ -n "${candidate}" && -f "${candidate}" ]]; then
        OVMF_CODE="${candidate}"
        break
      fi
    done
  else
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
fi

if [[ -z "${OVMF_CODE}" ]]; then
  echo "Fehler: Keine OVMF-Firmware gefunden. Installiere edk2-ovmf / ovmf oder setze OVMF_CODE=..." >&2
  exit 1
fi

# Persistentes NVRAM (z. B. für ferrum_boot_duration) über lokale OVMF_VARS-Kopie.
OVMF_VARS_SRC="${OVMF_VARS_SRC:-}"
if [[ -z "${OVMF_VARS_SRC}" ]]; then
  for candidate in \
    /usr/share/edk2/x64/OVMF_VARS.4m.fd \
    /usr/share/edk2-ovmf/x64/OVMF_VARS.fd \
    /usr/share/edk2-ovmf/x64/OVMF_VARS.4m.fd \
    /usr/share/OVMF/OVMF_VARS_4M.fd \
    /usr/share/OVMF/OVMF_VARS.fd; do
    if [[ -f "${candidate}" ]]; then
      OVMF_VARS_SRC="${candidate}"
      break
    fi
  done
fi

OVMF_VARS_ARGS=()
if [[ -n "${OVMF_VARS_SRC}" ]]; then
  OVMF_VARS="${OVMF_VARS:-target/OVMF_VARS.4m.fd}"
  if [[ ! -f "${OVMF_VARS}" ]]; then
    mkdir -p "$(dirname "${OVMF_VARS}")"
    cp "${OVMF_VARS_SRC}" "${OVMF_VARS}"
  fi
  OVMF_VARS_ARGS=(-drive "if=pflash,format=raw,file=${OVMF_VARS}")
  echo "NVRAM-Persistenz aktiv: ${OVMF_VARS}"
else
  echo "Hinweis: Keine OVMF_VARS-Vorlage gefunden – NVRAM ist nicht persistent." >&2
fi

KVM_ARGS=()
if [[ "${QEMU_KVM:-auto}" != "0" && -r /dev/kvm && -w /dev/kvm ]]; then
  KVM_ARGS=(-enable-kvm -cpu "${QEMU_CPU:-host}")
  echo "KVM-Beschleunigung aktiv."
elif [[ -n "${QEMU_CPU:-}" ]]; then
  KVM_ARGS=(-cpu "${QEMU_CPU}")
  echo "TCG-Emulation mit CPU: ${QEMU_CPU}"
fi

USB_ARGS=()
if [[ "${QEMU_USB:-1}" != "0" ]]; then
  case "${QEMU_USB_KBD_BUS:-xhci}" in
    dual)
      USB_ARGS=(
        -device ich9-usb-ehci1,id=ehci,bus=pcie.0,addr=0x1d
        -device qemu-xhci,id=xhci
        -device usb-kbd,bus=xhci.0,port=1
        -device usb-tablet,bus=xhci.0,port=2
        -device usb-hub,bus=ehci.0,port=1
        -device usb-kbd,bus=ehci.0,port=1.1
      )
      ;;
    ehci-hub)
      USB_ARGS=(
        -device ich9-usb-ehci1,id=ehci,bus=pcie.0,addr=0x1d
        -device usb-hub,bus=ehci.0,port=1
        -device usb-kbd,bus=ehci.0,port=1.1
      )
      ;;
    *)
      USB_ARGS=(
        -device ich9-usb-ehci1,id=ehci,bus=pcie.0,addr=0x1d
        -device qemu-xhci,id=xhci
        -device usb-kbd,bus=xhci.0,port=1
        -device usb-tablet,bus=xhci.0,port=2
      )
      ;;
  esac
fi

echo "Starte FerrumOS in QEMU mit OVMF: ${OVMF_CODE}"
exec qemu-system-x86_64 \
  "${KVM_ARGS[@]}" \
  -machine q35 \
  -m 512M \
  "${USB_ARGS[@]}" \
  -drive "if=pflash,format=raw,readonly=on,file=${OVMF_CODE}" \
  "${OVMF_VARS_ARGS[@]}" \
  "${DISK_ARGS[@]}" \
  -serial stdio \
  -no-reboot \
  -no-shutdown
