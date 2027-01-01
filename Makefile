# Build & Entwicklungs-Workflows für FerrumOS

UEFI_TARGET       := targets/x86_64-unknown-uefi-sse2.json
UEFI_TARGET_NAME  := x86_64-unknown-uefi-sse2
UEFI32_TARGET     := targets/i686-unknown-uefi-sse2.json
UEFI32_TARGET_NAME := i686-unknown-uefi-sse2
KERNEL_CORE2_TARGET := targets/x86_64-unknown-none-core2.json
KERNEL_CORE2_NAME   := x86_64-unknown-none-core2
KERNEL_IVY_TARGET := targets/x86_64-unknown-none-ivy.json
KERNEL_IVY_NAME   := x86_64-unknown-none-ivy
KERNEL_BDW_TARGET := targets/x86_64-unknown-none-broadwell.json
KERNEL_BDW_NAME   := x86_64-unknown-none-broadwell
USER_SSE2_TARGET  := targets/x86_64-unknown-none-user-sse2.json
USER_SSE2_NAME    := x86_64-unknown-none-user-sse2
BUILD_STD         := -Z json-target-spec -Z build-std=core,alloc,compiler_builtins -Z build-std-features=compiler-builtins-mem
USER_BUILD_STD    := -Z json-target-spec -Z build-std=core,compiler_builtins -Z build-std-features=compiler-builtins-mem
DRIVER_BUILD_STD  := -Z json-target-spec -Z build-std=core,alloc,compiler_builtins -Z build-std-features=compiler-builtins-mem
PROFILE           ?= debug
REQUIRE_SIGNED    ?= 0
CARGO_FLAGS       := $(if $(filter release,$(PROFILE)),--release,)
BOOT_FEATURES     := $(if $(filter 1,$(REQUIRE_SIGNED)),--features require-signed-kernel,)
ESP_DIR           := target/esp
KERNELS_DIR       := target/kernels
USERUTILS_DIR     := target/userutils
DRIVERS_DIR       := target/drivers
FONTS_DIR         := target/fonts
USB_DRV_RAW       := target/$(USER_SSE2_NAME)/$(PROFILE)/usb-drv
USB_DRV_SIGNED    := $(DRIVERS_DIR)/usb-drv.elf
STORAGE_DRV_RAW   := target/$(USER_SSE2_NAME)/$(PROFILE)/storage-drv
STORAGE_DRV_SIGNED:= $(DRIVERS_DIR)/storage-drv.elf
VFS_SRV_RAW       := target/$(USER_SSE2_NAME)/$(PROFILE)/vfs-server
VFS_SRV_SIGNED    := $(DRIVERS_DIR)/vfs-server.elf
AUDIO_DRV_RAW     := target/$(USER_SSE2_NAME)/$(PROFILE)/audio-drv
AUDIO_DRV_SIGNED  := $(DRIVERS_DIR)/audio-drv.elf
COREUTILS_RAW     := target/$(USER_SSE2_NAME)/$(PROFILE)/coreutils
SHELLUTILS_RAW    := target/$(USER_SSE2_NAME)/$(PROFILE)/shellutils
PROCUTILS_RAW     := target/$(USER_SSE2_NAME)/$(PROFILE)/procutils
FSUTILS_RAW       := target/$(USER_SSE2_NAME)/$(PROFILE)/fsutils
HWUTILS_RAW       := target/$(USER_SSE2_NAME)/$(PROFILE)/hwutils
CPUUTILS_RAW      := target/$(USER_SSE2_NAME)/$(PROFILE)/cpuutils
KBDUTILS_RAW      := target/$(USER_SSE2_NAME)/$(PROFILE)/kbdutils
HUDUTILS_RAW      := target/$(USER_SSE2_NAME)/$(PROFILE)/hudutils
INSTALL_UTIL_RAW  := target/$(USER_SSE2_NAME)/$(PROFILE)/install-util
COREUTILS_SIGNED  := $(USERUTILS_DIR)/coreutils.elf
SHELLUTILS_SIGNED := $(USERUTILS_DIR)/shellutils.elf
PROCUTILS_SIGNED  := $(USERUTILS_DIR)/procutils.elf
FSUTILS_SIGNED    := $(USERUTILS_DIR)/fsutils.elf
HWUTILS_SIGNED    := $(USERUTILS_DIR)/hwutils.elf
CPUUTILS_SIGNED   := $(USERUTILS_DIR)/cpuutils.elf
KBDUTILS_SIGNED   := $(USERUTILS_DIR)/kbdutils.elf
HUDUTILS_SIGNED   := $(USERUTILS_DIR)/hudutils.elf
INSTALL_SIGNED    := $(USERUTILS_DIR)/install.elf
DEV_USER_KEY_PFX  := target/dev-keys/user-signing
USER_SIGN_KEY     := $(if $(FERRUM_SIGNING_KEY),$(FERRUM_SIGNING_KEY),$(DEV_USER_KEY_PFX).key)
USER_SIGN_PUB_ENV := $(if $(FERRUM_SIGNING_KEY),,FERRUM_USER_ELF_PUBKEY=$(CURDIR)/$(DEV_USER_KEY_PFX).pub)
EFI_BIN           := target/$(UEFI_TARGET_NAME)/$(PROFILE)/ferrum-boot.efi
EFI_NAMED         := target/ferrumOs.efi64
EFI_DEST          := $(ESP_DIR)/EFI/BOOT/BOOTX64.EFI
EFI32_BIN         := target/$(UEFI32_TARGET_NAME)/$(PROFILE)/ferrum-boot.efi
EFI32_NAMED       := target/ferrumOs.efi32
EFI32_DEST        := $(ESP_DIR)/EFI/BOOT/BOOTIA32.EFI
IMG_OUT           := target/ferrumos.img

.PHONY: help build release user-signing-key fonts fonts-release coreutils coreutils-release userutils userutils-release drivers drivers-release kernels kernels-release stack-check driver-isolation-check isa-check esp esp-release image image-release run run-debug test-qemu-smoke test-qemu-tamper test check fmt clippy mcp-tools clean

help:
	@echo "FerrumOS Build-Ziele:"
	@echo "  make build           - Baut ferrumOs.efi64 + ferrumOs.efi32 ($(PROFILE))"
	@echo "  make release         - Baut ferrumOs.efi64 + ferrumOs.efi32 im Release-Profil"
	@echo "  make kernels         - Baut alle ELF64-Kernel (a1181/a1278/a1425/a1502, $(PROFILE)) nach $(KERNELS_DIR)/"
	@echo "  make kernels-release - Baut alle ELF64-Kernel im Release-Profil"
	@echo "  make esp             - Erstellt $(ESP_DIR)/EFI/BOOT/BOOTX64.EFI + BOOTIA32.EFI + kernel.<modell>"
	@echo "  make esp-release     - Wie esp, im Release-Profil"
	@echo "  make image           - Erstellt bootfähiges GPT/FAT32-Image ($(IMG_OUT))"
	@echo "  make image-release   - Erstellt bootfähiges GPT/FAT32-Image (release)"
	@echo "  make run             - Baut (release) und startet FerrumOS in QEMU mit OVMF & NVRAM"
	@echo "  make run-debug       - Baut (debug) und startet FerrumOS in QEMU mit OVMF & NVRAM"
	@echo "  make test-qemu-smoke  - Führt die automatisierte Multi-Target-QEMU-Smoke-Matrix aus (-smp 1 & -smp 2)"
	@echo "  make test-qemu-tamper - Führt isoliert den Ed25519-Ring-3-ELF-Tamper-Negativtest in QEMU aus"
	@echo "  make test            - Führt Host-Unit-Tests aus"
	@echo "  make check           - Prüft Formatierung und Workspace-Builds"
	@echo "  make fmt             - Formatiert den Code mit rustfmt"
	@echo "  make clippy          - Startet Clippy für Host-, Kernel- und UEFI-Crates"
	@echo "  make mcp-tools       - Baut den Standalone-MCP-Server ferrum-build-elf (release)"
	@echo "  make clean           - Entfernt Build-Artefakte"

build:
	cargo build -p ferrum-boot --target $(UEFI_TARGET) $(BUILD_STD) $(BOOT_FEATURES) $(CARGO_FLAGS)
	cp $(EFI_BIN) $(EFI_NAMED)
	cargo build -p ferrum-boot --target $(UEFI32_TARGET) $(BUILD_STD) $(BOOT_FEATURES) $(CARGO_FLAGS)
	cp $(EFI32_BIN) $(EFI32_NAMED)

release:
	$(MAKE) PROFILE=release REQUIRE_SIGNED=$(REQUIRE_SIGNED) build

user-signing-key:
	@if [ -z "$(FERRUM_SIGNING_KEY)" ]; then \
		python3 scripts/gen-dev-signing-key.py --ensure $(DEV_USER_KEY_PFX); \
	fi

fonts:
	python3 scripts/build-fgf-fonts.py --out-dir $(FONTS_DIR)

fonts-release: fonts

coreutils: user-signing-key
	mkdir -p $(USERUTILS_DIR)
	cargo build -p ferrum-coreutils --bin coreutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD) $(CARGO_FLAGS)
	python3 scripts/sign-user-elf.py $(COREUTILS_RAW) -o $(COREUTILS_SIGNED) \
		--key $(USER_SIGN_KEY) --key-id 1 \
		--manifest crates/coreutils/applets.txt

coreutils-release:
	$(MAKE) PROFILE=release coreutils

userutils: user-signing-key
	mkdir -p $(USERUTILS_DIR)
	cargo build \
		-p ferrum-coreutils -p ferrum-shellutils -p ferrum-procutils -p ferrum-fsutils \
		-p ferrum-hwutils -p ferrum-cpuutils -p ferrum-kbdutils -p ferrum-hudutils \
		--target $(USER_SSE2_TARGET) $(USER_BUILD_STD) $(CARGO_FLAGS)
	python3 scripts/sign-user-elf.py $(COREUTILS_RAW) -o $(COREUTILS_SIGNED) \
		--key $(USER_SIGN_KEY) --key-id 1 \
		--manifest crates/coreutils/applets.txt
	python3 scripts/sign-user-elf.py $(SHELLUTILS_RAW) -o $(SHELLUTILS_SIGNED) \
		--key $(USER_SIGN_KEY) --key-id 1 \
		--manifest crates/shellutils/applets.txt
	python3 scripts/sign-user-elf.py $(PROCUTILS_RAW) -o $(PROCUTILS_SIGNED) \
		--key $(USER_SIGN_KEY) --key-id 1 \
		--manifest crates/procutils/applets.txt
	python3 scripts/sign-user-elf.py $(FSUTILS_RAW) -o $(FSUTILS_SIGNED) \
		--key $(USER_SIGN_KEY) --key-id 1 \
		--manifest crates/fsutils/applets.txt
	python3 scripts/sign-user-elf.py $(HWUTILS_RAW) -o $(HWUTILS_SIGNED) \
		--key $(USER_SIGN_KEY) --key-id 1 \
		--manifest crates/hwutils/applets.txt
	python3 scripts/sign-user-elf.py $(CPUUTILS_RAW) -o $(CPUUTILS_SIGNED) \
		--key $(USER_SIGN_KEY) --key-id 1 \
		--manifest crates/cpuutils/applets.txt
	python3 scripts/sign-user-elf.py $(KBDUTILS_RAW) -o $(KBDUTILS_SIGNED) \
		--key $(USER_SIGN_KEY) --key-id 1 \
		--manifest crates/kbdutils/applets.txt
	python3 scripts/sign-user-elf.py $(HUDUTILS_RAW) -o $(HUDUTILS_SIGNED) \
		--key $(USER_SIGN_KEY) --key-id 1 \
		--manifest crates/hudutils/applets.txt
	cargo build -p ferrum-install-util --bin install-util \
		--target $(USER_SSE2_TARGET) $(DRIVER_BUILD_STD) $(CARGO_FLAGS)
	python3 scripts/sign-user-elf.py $(INSTALL_UTIL_RAW) -o $(INSTALL_SIGNED) \
		--key $(USER_SIGN_KEY) --key-id 1 \
		--manifest crates/install-util/applets.txt

userutils-release:
	$(MAKE) PROFILE=release userutils

drivers: user-signing-key
	mkdir -p $(DRIVERS_DIR)
	cargo build \
		-p ferrum-usb-drv -p ferrum-storage-drv -p ferrum-vfs-server -p ferrum-audio-drv \
		--target $(USER_SSE2_TARGET) $(DRIVER_BUILD_STD) $(CARGO_FLAGS)
	python3 scripts/sign-user-elf.py $(USB_DRV_RAW) -o $(USB_DRV_SIGNED) \
		--key $(USER_SIGN_KEY) --key-id 1 \
		--manifest crates/usb-drv/applets.txt
	python3 scripts/sign-user-elf.py $(STORAGE_DRV_RAW) -o $(STORAGE_DRV_SIGNED) \
		--key $(USER_SIGN_KEY) --key-id 1 \
		--manifest crates/storage-drv/applets.txt
	python3 scripts/sign-user-elf.py $(VFS_SRV_RAW) -o $(VFS_SRV_SIGNED) \
		--key $(USER_SIGN_KEY) --key-id 1 \
		--manifest crates/vfs-server/applets.txt
	python3 scripts/sign-user-elf.py $(AUDIO_DRV_RAW) -o $(AUDIO_DRV_SIGNED) \
		--key $(USER_SIGN_KEY) --key-id 1 \
		--manifest crates/audio-drv/applets.txt

drivers-release:
	$(MAKE) PROFILE=release drivers

kernels: user-signing-key
	mkdir -p $(KERNELS_DIR)
	rm -f $(KERNELS_DIR)/*-kernel.img
	$(USER_SIGN_PUB_ENV) cargo build -p ferrum-kernel --bin ferrum-kernel --target $(KERNEL_CORE2_TARGET) $(BUILD_STD) --no-default-features --features target-a1181 $(CARGO_FLAGS)
	python3 scripts/pack-kernel.py target/$(KERNEL_CORE2_NAME)/$(PROFILE)/ferrum-kernel $(KERNELS_DIR)/kernel.a1181
	$(USER_SIGN_PUB_ENV) cargo build -p ferrum-kernel --bin ferrum-kernel --target $(KERNEL_IVY_TARGET) $(BUILD_STD) --no-default-features --features target-a1278 $(CARGO_FLAGS)
	python3 scripts/pack-kernel.py target/$(KERNEL_IVY_NAME)/$(PROFILE)/ferrum-kernel $(KERNELS_DIR)/kernel.a1278
	$(USER_SIGN_PUB_ENV) cargo build -p ferrum-kernel --bin ferrum-kernel --target $(KERNEL_IVY_TARGET) --target-dir target/kernel-a1425 $(BUILD_STD) --no-default-features --features target-a1425 $(CARGO_FLAGS)
	python3 scripts/pack-kernel.py target/kernel-a1425/$(KERNEL_IVY_NAME)/$(PROFILE)/ferrum-kernel $(KERNELS_DIR)/kernel.a1425
	$(USER_SIGN_PUB_ENV) cargo build -p ferrum-kernel --bin ferrum-kernel --target $(KERNEL_BDW_TARGET) $(BUILD_STD) --no-default-features --features target-a1502 $(CARGO_FLAGS)
	python3 scripts/pack-kernel.py target/$(KERNEL_BDW_NAME)/$(PROFILE)/ferrum-kernel $(KERNELS_DIR)/kernel.a1502

stack-check:
	python3 scripts/check-stack-sizes.py

driver-isolation-check:
	python3 scripts/check-driver-isolation.py --strict

isa-check:
	python3 scripts/check-isa-gates.py

kernels-release:
	$(MAKE) PROFILE=release kernels
	$(MAKE) stack-check
	$(MAKE) driver-isolation-check

esp: build kernels userutils drivers fonts
	mkdir -p $(ESP_DIR)/EFI/BOOT $(ESP_DIR)/EFI/FERRUM/DRV $(ESP_DIR)/EFI/FERRUM/FONTS $(ESP_DIR)/System/Library/CoreServices
	rm -f $(ESP_DIR)/EFI/BOOT/*-kernel.img
	cp $(EFI_NAMED) $(EFI_DEST)
	cp $(EFI_NAMED) $(ESP_DIR)/System/Library/CoreServices/boot.efi
	cp $(EFI32_NAMED) $(EFI32_DEST)
	cp $(KERNELS_DIR)/kernel.a* $(ESP_DIR)/EFI/BOOT/
	cp $(USERUTILS_DIR)/*.elf $(ESP_DIR)/EFI/FERRUM/
	cp $(DRIVERS_DIR)/*.elf $(ESP_DIR)/EFI/FERRUM/DRV/
	cp $(FONTS_DIR)/*.fgf $(ESP_DIR)/EFI/FERRUM/FONTS/

esp-release: release kernels-release userutils-release drivers-release fonts-release
	mkdir -p $(ESP_DIR)/EFI/BOOT $(ESP_DIR)/EFI/FERRUM/DRV $(ESP_DIR)/EFI/FERRUM/FONTS $(ESP_DIR)/System/Library/CoreServices
	rm -f $(ESP_DIR)/EFI/BOOT/*-kernel.img
	cp $(EFI_NAMED) $(EFI_DEST)
	cp $(EFI_NAMED) $(ESP_DIR)/System/Library/CoreServices/boot.efi
	cp $(EFI32_NAMED) $(EFI32_DEST)
	cp $(KERNELS_DIR)/kernel.a* $(ESP_DIR)/EFI/BOOT/
	cp $(USERUTILS_DIR)/*.elf $(ESP_DIR)/EFI/FERRUM/
	cp $(DRIVERS_DIR)/*.elf $(ESP_DIR)/EFI/FERRUM/DRV/
	cp $(FONTS_DIR)/*.fgf $(ESP_DIR)/EFI/FERRUM/FONTS/

image: build kernels userutils drivers fonts
	./scripts/make-usb-img.sh $(EFI_NAMED) $(IMG_OUT) $(KERNELS_DIR) $(EFI32_NAMED) $(USERUTILS_DIR) $(DRIVERS_DIR) $(FONTS_DIR)

image-release: release kernels-release userutils-release drivers-release fonts-release
	./scripts/make-usb-img.sh $(EFI_NAMED) $(IMG_OUT) $(KERNELS_DIR) $(EFI32_NAMED) $(USERUTILS_DIR) $(DRIVERS_DIR) $(FONTS_DIR)

run: esp-release
	./scripts/run-qemu.sh $(ESP_DIR)

run-debug: esp
	./scripts/run-qemu.sh $(ESP_DIR)

test-qemu-smoke: image-release
	python3 scripts/smoke-test-qemu.py --image $(IMG_OUT)

test-qemu-tamper: image-release
	python3 scripts/smoke-test-qemu.py --image $(IMG_OUT) --filter tamper

test:
	cargo test -p ferrum-font --no-default-features --features tier1
	cargo test -p ferrum-font --no-default-features --features tier2
	cargo test -p ferrum-font --no-default-features --features tier3
	cargo test -p ferrum-uabi
	cargo test -p ferrum-common -p ferrum-hal -p ferrum-hal-clock -p ferrum-hal-framebuf -p ferrum-user-rt
	cargo test -p ferrum-user-rt --features alloc
	cargo test -p ferrum-boot --lib
	cargo test -p ferrum-common --features splash
	cargo test -p ferrum-hal-nvram --no-default-features
	cargo test -p ferrum-hal-nvram --no-default-features --features "write,geo"
	cargo test -p ferrum-kernel --lib
	cargo test -p ferrum-kernel --lib --features heap-zero-on-free
	cargo test -p ferrum-hal-audio --no-default-features --features intel-hda
	cargo test -p ferrum-hal-audio --no-default-features --features cirrus
	cargo test -p ferrum-hal-audio --no-default-features --features realtek
	cargo test -p ferrum-hal-audio --no-default-features --features "intel-hda,cirrus,realtek"
	cargo test -p ferrum-hal-gpu --no-default-features --features softpipe
	cargo test -p ferrum-hal-gpu --no-default-features --features intel-gen7
	cargo test -p ferrum-hal-gpu --no-default-features --features "softpipe,intel-gen7"
	cargo test -p ferrum-hal-usb --no-default-features --features ehci
	cargo test -p ferrum-hal-usb --no-default-features --features xhci
	cargo test -p ferrum-hal-usb --no-default-features --features ohci
	cargo test -p ferrum-hal-usb --no-default-features --features "ehci,xhci,ohci"
	cargo test -p ferrum-hal-usb --no-default-features --features "ehci,xhci,ohci,storage"
	cargo test -p ferrum-hal-storage --no-default-features
	cargo test -p ferrum-hal-storage --no-default-features --features usb-scsi
	cargo test -p ferrum-hal-storage --no-default-features --features ahci
	cargo test -p ferrum-hal-storage --no-default-features --features nvme
	cargo test -p ferrum-hal-storage --no-default-features --features "usb-scsi,ahci,nvme"
	cargo test -p ferrum-hal-fs --no-default-features
	cargo test -p ferrum-hal-fs --no-default-features --features fat32
	cargo test -p ferrum-hal-fs --no-default-features --features exfat
	cargo test -p ferrum-hal-fs --no-default-features --features "fat32,exfat"
	cargo test -p ferrum-install-fs
	cargo test -p ferrum-kernel --lib --no-default-features --features target-a1181
	cargo test -p ferrum-kernel --lib --no-default-features --features target-a1278
	cargo test -p ferrum-kernel --lib --no-default-features --features target-a1425
	cargo test -p ferrum-kernel --lib --no-default-features --features target-a1502
	cargo test -p ferrum-usb-drv -p ferrum-storage-drv -p ferrum-vfs-server -p ferrum-audio-drv --lib
	cargo test -p ferrum-coreutils -p ferrum-shellutils -p ferrum-fsutils -p ferrum-hudutils -p ferrum-hwutils --lib
	python3 scripts/test_build_fgf_fonts.py

check:
	cargo fmt --all -- --check
	cargo check -p ferrum-font --no-default-features --features tier0
	cargo check -p ferrum-font --no-default-features --features tier1
	cargo check -p ferrum-font --no-default-features --features tier2
	cargo check -p ferrum-font --no-default-features --features tier3
	cargo check -p ferrum-uabi
	cargo check -p ferrum-common -p ferrum-hal -p ferrum-hal-clock -p ferrum-hal-framebuf -p ferrum-user-rt
	cargo check -p ferrum-common --features splash
	cargo check -p ferrum-hal-nvram --no-default-features
	cargo check -p ferrum-hal-nvram --no-default-features --features "write,geo"
	cargo check -p ferrum-kernel --lib
	cargo check -p ferrum-hal-audio --no-default-features --features intel-hda
	cargo check -p ferrum-hal-audio --no-default-features --features cirrus
	cargo check -p ferrum-hal-audio --no-default-features --features realtek
	cargo check -p ferrum-hal-audio --no-default-features --features "intel-hda,cirrus,realtek"
	cargo check -p ferrum-hal-gpu --no-default-features --features softpipe
	cargo check -p ferrum-hal-gpu --no-default-features --features intel-gen7
	cargo check -p ferrum-hal-gpu --no-default-features --features "softpipe,intel-gen7"
	cargo check -p ferrum-hal-usb --no-default-features --features ehci
	cargo check -p ferrum-hal-usb --no-default-features --features xhci
	cargo check -p ferrum-hal-usb --no-default-features --features ohci
	cargo check -p ferrum-hal-usb --no-default-features --features "ehci,xhci,ohci"
	cargo check -p ferrum-hal-usb --no-default-features --features "ehci,xhci,ohci,storage"
	cargo check -p ferrum-hal-storage --no-default-features
	cargo check -p ferrum-hal-storage --no-default-features --features usb-scsi
	cargo check -p ferrum-hal-storage --no-default-features --features ahci
	cargo check -p ferrum-hal-storage --no-default-features --features nvme
	cargo check -p ferrum-hal-storage --no-default-features --features "usb-scsi,ahci,nvme"
	cargo check -p ferrum-hal-fs --no-default-features
	cargo check -p ferrum-hal-fs --no-default-features --features fat32
	cargo check -p ferrum-hal-fs --no-default-features --features exfat
	cargo check -p ferrum-hal-fs --no-default-features --features "fat32,exfat"
	cargo check -p ferrum-kernel --bin ferrum-kernel --target $(KERNEL_CORE2_TARGET) $(BUILD_STD) --no-default-features --features target-a1181
	cargo check -p ferrum-kernel --bin ferrum-kernel --target $(KERNEL_IVY_TARGET) $(BUILD_STD) --no-default-features --features target-a1278
	cargo check -p ferrum-kernel --bin ferrum-kernel --target $(KERNEL_IVY_TARGET) $(BUILD_STD) --no-default-features --features target-a1425
	cargo check -p ferrum-kernel --bin ferrum-kernel --target $(KERNEL_BDW_TARGET) $(BUILD_STD) --no-default-features --features target-a1502
	cargo check -p ferrum-boot --target $(UEFI_TARGET) $(BUILD_STD)
	cargo check -p ferrum-boot --target $(UEFI32_TARGET) $(BUILD_STD)
	cargo check -p ferrum-coreutils --bin coreutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD)
	cargo check -p ferrum-shellutils --bin shellutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD)
	cargo check -p ferrum-procutils --bin procutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD)
	cargo check -p ferrum-fsutils --bin fsutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD)
	cargo check -p ferrum-hwutils --bin hwutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD)
	cargo check -p ferrum-cpuutils --bin cpuutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD)
	cargo check -p ferrum-kbdutils --bin kbdutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD)
	cargo check -p ferrum-hudutils --bin hudutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD)
	cargo check -p ferrum-usb-drv --bin usb-drv --target $(USER_SSE2_TARGET) $(DRIVER_BUILD_STD)
	cargo check -p ferrum-storage-drv --bin storage-drv --target $(USER_SSE2_TARGET) $(DRIVER_BUILD_STD)
	cargo check -p ferrum-vfs-server --bin vfs-server --target $(USER_SSE2_TARGET) $(DRIVER_BUILD_STD)
	cargo check -p ferrum-audio-drv --bin audio-drv --target $(USER_SSE2_TARGET) $(DRIVER_BUILD_STD)

fmt:
	cargo fmt --all

clippy:
	cargo clippy -p ferrum-font --no-default-features --features tier0 -- -D warnings
	cargo clippy -p ferrum-font --no-default-features --features tier1 -- -D warnings
	cargo clippy -p ferrum-font --no-default-features --features tier2 -- -D warnings
	cargo clippy -p ferrum-font --no-default-features --features tier3 -- -D warnings
	cargo clippy -p ferrum-uabi -- -D warnings
	cargo clippy -p ferrum-common -p ferrum-hal -p ferrum-hal-clock -p ferrum-hal-framebuf -p ferrum-user-rt -- -D warnings
	cargo clippy -p ferrum-user-rt --features alloc -- -D warnings
	cargo clippy -p ferrum-common --features splash -- -D warnings
	cargo clippy -p ferrum-hal-nvram --no-default-features -- -D warnings
	cargo clippy -p ferrum-hal-nvram --no-default-features --features "write,geo" -- -D warnings
	cargo clippy -p ferrum-kernel --lib -- -D warnings
	cargo clippy -p ferrum-kernel --lib --features heap-zero-on-free -- -D warnings
	cargo clippy -p ferrum-hal-audio --no-default-features --features intel-hda -- -D warnings
	cargo clippy -p ferrum-hal-audio --no-default-features --features cirrus -- -D warnings
	cargo clippy -p ferrum-hal-audio --no-default-features --features realtek -- -D warnings
	cargo clippy -p ferrum-hal-audio --no-default-features --features "intel-hda,cirrus,realtek" -- -D warnings
	cargo clippy -p ferrum-hal-gpu --no-default-features --features softpipe -- -D warnings
	cargo clippy -p ferrum-hal-gpu --no-default-features --features intel-gen7 -- -D warnings
	cargo clippy -p ferrum-hal-gpu --no-default-features --features "softpipe,intel-gen7" -- -D warnings
	cargo clippy -p ferrum-hal-usb --no-default-features --features ehci -- -D warnings
	cargo clippy -p ferrum-hal-usb --no-default-features --features xhci -- -D warnings
	cargo clippy -p ferrum-hal-usb --no-default-features --features ohci -- -D warnings
	cargo clippy -p ferrum-hal-usb --no-default-features --features "ehci,xhci,ohci" -- -D warnings
	cargo clippy -p ferrum-hal-usb --no-default-features --features "ehci,xhci,ohci,storage" -- -D warnings
	cargo clippy -p ferrum-hal-storage --no-default-features -- -D warnings
	cargo clippy -p ferrum-hal-storage --no-default-features --features usb-scsi -- -D warnings
	cargo clippy -p ferrum-hal-storage --no-default-features --features ahci -- -D warnings
	cargo clippy -p ferrum-hal-storage --no-default-features --features nvme -- -D warnings
	cargo clippy -p ferrum-hal-storage --no-default-features --features "usb-scsi,ahci,nvme" -- -D warnings
	cargo clippy -p ferrum-hal-fs --no-default-features -- -D warnings
	cargo clippy -p ferrum-hal-fs --no-default-features --features fat32 -- -D warnings
	cargo clippy -p ferrum-hal-fs --no-default-features --features exfat -- -D warnings
	cargo clippy -p ferrum-hal-fs --no-default-features --features "fat32,exfat" -- -D warnings
	cargo clippy -p ferrum-install-fs -- -D warnings
	cargo clippy -p ferrum-kernel --bin ferrum-kernel --target $(KERNEL_CORE2_TARGET) $(BUILD_STD) --no-default-features --features target-a1181 -- -D warnings
	cargo clippy -p ferrum-kernel --bin ferrum-kernel --target $(KERNEL_IVY_TARGET) $(BUILD_STD) --no-default-features --features target-a1278 -- -D warnings
	cargo clippy -p ferrum-kernel --bin ferrum-kernel --target $(KERNEL_IVY_TARGET) $(BUILD_STD) --no-default-features --features target-a1425 -- -D warnings
	cargo clippy -p ferrum-kernel --bin ferrum-kernel --target $(KERNEL_BDW_TARGET) $(BUILD_STD) --no-default-features --features target-a1502 -- -D warnings
	cargo clippy -p ferrum-boot --target $(UEFI_TARGET) $(BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-boot --target $(UEFI32_TARGET) $(BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-boot --target $(UEFI_TARGET) $(BUILD_STD) --features require-signed-kernel -- -D warnings
	cargo clippy -p ferrum-boot --target $(UEFI32_TARGET) $(BUILD_STD) --features require-signed-kernel -- -D warnings
	cargo clippy -p ferrum-coreutils --bin coreutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-shellutils --bin shellutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-procutils --bin procutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-fsutils --bin fsutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-hwutils --bin hwutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-cpuutils --bin cpuutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-kbdutils --bin kbdutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-hudutils --bin hudutils --target $(USER_SSE2_TARGET) $(USER_BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-install-util --bin install-util --target $(USER_SSE2_TARGET) $(DRIVER_BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-usb-drv --bin usb-drv --target $(USER_SSE2_TARGET) $(DRIVER_BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-storage-drv --bin storage-drv --target $(USER_SSE2_TARGET) $(DRIVER_BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-vfs-server --bin vfs-server --target $(USER_SSE2_TARGET) $(DRIVER_BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-audio-drv --bin audio-drv --target $(USER_SSE2_TARGET) $(DRIVER_BUILD_STD) -- -D warnings
	cargo clippy -p ferrum-usb-drv -p ferrum-storage-drv -p ferrum-vfs-server -p ferrum-audio-drv -p ferrum-coreutils -p ferrum-shellutils -p ferrum-fsutils -p ferrum-hudutils -p ferrum-hwutils --lib -- -D warnings

mcp-tools:
	cargo build --release --manifest-path tools/ferrum-build-elf/Cargo.toml

clean:
	cargo clean
