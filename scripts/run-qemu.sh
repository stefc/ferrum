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
HOST_OS="$(uname -s)"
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
    # Linux-Pfade (CachyOS/Arch: /usr/share/edk2/x64, Debian/Ubuntu: /usr/share/OVMF, ...).
    OVMF_CANDIDATES=(
      /usr/share/edk2/x64/OVMF_CODE.4m.fd
      /usr/share/edk2-ovmf/x64/OVMF_CODE.fd
      /usr/share/edk2-ovmf/x64/OVMF_CODE.4m.fd
      /usr/share/OVMF/OVMF_CODE_4M.fd
      /usr/share/OVMF/OVMF_CODE.fd
      /usr/share/qemu/OVMF.fd
    )
    # Homebrew-Pfade nur unter macOS (Apple Silicon: /opt/homebrew, Intel: /usr/local).
    if [[ "${HOST_OS}" == "Darwin" ]]; then
      OVMF_CANDIDATES+=(
        /opt/homebrew/share/qemu/edk2-x86_64-code.fd
        /usr/local/share/qemu/edk2-x86_64-code.fd
      )
    fi
    for candidate in "${OVMF_CANDIDATES[@]}"; do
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
OVMF_VARS="${OVMF_VARS:-target/OVMF_VARS.4m.fd}"
if [[ -n "${OVMF_VARS_SRC}" ]]; then
  if [[ ! -f "${OVMF_VARS}" ]]; then
    mkdir -p "$(dirname "${OVMF_VARS}")"
    cp "${OVMF_VARS_SRC}" "${OVMF_VARS}"
  fi
elif [[ "${QEMU_NVRAM_BLANK:-0}" != "0" ]]; then
  # Opt-in (QEMU_NVRAM_BLANK=1): leerer 0xFF-Variablenspeicher, falls keine Vorlage existiert.
  # ACHTUNG: Mit Homebrew-QEMU 11.2 (macOS/ARM) hängt OVMF damit beim Start (Display bleibt
  # "not initialized"); daher Standard aus -> NVRAM nicht persistent.
  if [[ ! -f "${OVMF_VARS}" ]]; then
    mkdir -p "$(dirname "${OVMF_VARS}")"
    head -c "${QEMU_NVRAM_BLANK_BYTES:-540672}" /dev/zero | LC_ALL=C tr '\000' '\377' > "${OVMF_VARS}"
    echo "Leere OVMF_VARS angelegt: ${OVMF_VARS}"
  fi
fi
if [[ -f "${OVMF_VARS}" ]]; then
  OVMF_VARS_ARGS=(-drive "if=pflash,format=raw,file=${OVMF_VARS}")
  echo "NVRAM-Persistenz aktiv: ${OVMF_VARS}"
else
  echo "Hinweis: Keine OVMF_VARS-Vorlage gefunden – NVRAM ist nicht persistent." >&2
fi

# Anzeige: QEMU_FULLSCREEN=1 (Vollbild), QEMU_RES=BxH (z. B. 2560x1600, per EDID an OVMF),
# QEMU_EXTRA_ARGS (beliebige weitere QEMU-Argumente, durch Leerzeichen getrennt).
DISPLAY_ARGS=()
if [[ -n "${QEMU_RES:-}" ]]; then
  if [[ ! "${QEMU_RES}" =~ ^[0-9]+x[0-9]+$ ]]; then
    echo "Fehler: QEMU_RES muss das Format BREITExHOEHE haben (z. B. 2560x1600)." >&2
    exit 1
  fi
  DISPLAY_ARGS+=(-vga none -device "VGA,edid=on,xres=${QEMU_RES%x*},yres=${QEMU_RES#*x}")
fi
if [[ "${QEMU_FULLSCREEN:-0}" != "0" ]]; then
  if [[ "${HOST_OS}" == "Darwin" ]]; then
    DISPLAY_ARGS+=(-display "cocoa,full-screen=on,zoom-to-fit=on")
  else
    DISPLAY_ARGS+=(-display "gtk,full-screen=on,zoom-to-fit=on")
  fi
fi
if [[ -n "${QEMU_EXTRA_ARGS:-}" ]]; then
  # shellcheck disable=SC2206
  DISPLAY_ARGS+=(${QEMU_EXTRA_ARGS})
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

QEMU_TARGET="${QEMU_TARGET:-a1278}"
QEMU_STORAGE="${QEMU_STORAGE:-1}"
QEMU_NVME_BS="${QEMU_NVME_BS:-512}"
SMBIOS_ARGS=()
STORAGE_ARGS=()

if [[ "${QEMU_STORAGE}" != "0" ]]; then
  DISK_DIR="${QEMU_DISK_DIR:-/tmp/ferrum-qemu-disks}"
  mkdir -p "${DISK_DIR}"
  python3 scripts/make-qemu-test-disks.py "${DISK_DIR}/usb-xhci.raw" --block-size 512 --label "USB3"
  python3 scripts/make-qemu-test-disks.py "${DISK_DIR}/usb-ehci.raw" --block-size 512 --label "USB2"
  python3 scripts/make-qemu-test-disks.py "${DISK_DIR}/sata.raw" --block-size 512 --label "SATA"
  python3 scripts/make-qemu-test-disks.py "${DISK_DIR}/nvme.raw" --block-size "${QEMU_NVME_BS}" --label "NVME"
fi

case "${QEMU_TARGET}" in
  a1502)
    SMBIOS_ARGS=(-smbios "type=1,manufacturer=Apple Inc.,product=MacBookPro12,,1")
    if [[ "${QEMU_STORAGE}" != "0" ]]; then
      STORAGE_ARGS=(
        -device "ioh3420,id=rp1,slot=1"
        -device "ioh3420,id=rp2,slot=2"
        -device "ioh3420,id=rp3,slot=3"
        -device "ioh3420,id=rp4,slot=4"
        -drive "if=none,id=nvme0,format=raw,file=${DISK_DIR}/nvme.raw"
        -device "nvme,bus=rp4,serial=FERRUMNVME01,drive=nvme0,logical_block_size=${QEMU_NVME_BS},physical_block_size=${QEMU_NVME_BS}"
        -drive "if=none,id=usb3disk,format=raw,file=${DISK_DIR}/usb-xhci.raw"
        -device "usb-storage,bus=xhci.0,port=3,drive=usb3disk"
      )
    fi
    ;;
  a1181)
    KVM_ARGS=(-cpu core2duo)
    SMBIOS_ARGS=(-smbios "type=1,manufacturer=Apple Inc.,product=MacBook5,,2")
    if [[ "${QEMU_STORAGE}" != "0" ]]; then
      STORAGE_ARGS=(
        -drive "if=none,id=satadisk,format=raw,file=${DISK_DIR}/sata.raw"
        -device "ide-hd,bus=ide.1,drive=satadisk"
        -drive "if=none,id=usb2disk,format=raw,file=${DISK_DIR}/usb-ehci.raw"
        -device "usb-storage,bus=ehci.0,port=2,drive=usb2disk"
      )
      if [[ "${QEMU_OHCI_USB:-1}" != "0" ]]; then
        STORAGE_ARGS+=(
          -device "pci-ohci,id=ohci"
          -drive "if=none,id=usb1disk,format=raw,file=${DISK_DIR}/usb-xhci.raw"
          -device "usb-storage,bus=ohci.0,port=1,drive=usb1disk"
        )
      fi
    fi
    ;;
  *)
    SMBIOS_ARGS=(-smbios "type=1,manufacturer=Apple Inc.,product=MacBookPro9,,2")
    if [[ "${QEMU_STORAGE}" != "0" ]]; then
      STORAGE_ARGS=(
        -drive "if=none,id=satadisk,format=raw,file=${DISK_DIR}/sata.raw"
        -device "ide-hd,bus=ide.1,drive=satadisk"
        -drive "if=none,id=usb3disk,format=raw,file=${DISK_DIR}/usb-xhci.raw"
        -device "usb-storage,bus=xhci.0,port=3,drive=usb3disk"
        -drive "if=none,id=usb2disk,format=raw,file=${DISK_DIR}/usb-ehci.raw"
        -device "usb-storage,bus=ehci.0,port=2,drive=usb2disk"
      )
    fi
    ;;
esac

echo "Starte FerrumOS (${QEMU_TARGET}) in QEMU mit OVMF: ${OVMF_CODE}"
# `${arr[@]+"${arr[@]}"}`: leere Arrays sind unter bash 3.2 (macOS) mit `set -u` sonst "unbound variable".
exec qemu-system-x86_64 \
  ${KVM_ARGS[@]+"${KVM_ARGS[@]}"} \
  ${SMBIOS_ARGS[@]+"${SMBIOS_ARGS[@]}"} \
  -machine q35 \
  -m 512M \
  ${USB_ARGS[@]+"${USB_ARGS[@]}"} \
  ${STORAGE_ARGS[@]+"${STORAGE_ARGS[@]}"} \
  -drive "if=pflash,format=raw,readonly=on,file=${OVMF_CODE}" \
  ${OVMF_VARS_ARGS[@]+"${OVMF_VARS_ARGS[@]}"} \
  ${DISPLAY_ARGS[@]+"${DISPLAY_ARGS[@]}"} \
  "${DISK_ARGS[@]}" \
  -serial stdio \
  -no-reboot \
  -no-shutdown
