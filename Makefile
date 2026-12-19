# Build & Entwicklungs-Workflows für FerrumOS (vgl. docs/roadmap.md, Sprint 1)

UEFI_TARGET := x86_64-unknown-uefi
TARGET_NAME ?= a1278
PROFILE     ?= debug
CARGO_FLAGS := $(if $(filter release,$(PROFILE)),--release,)
ESP_DIR     := target/esp
EFI_BIN     := target/$(UEFI_TARGET)/$(PROFILE)/ferrum-boot.efi
EFI_DEST    := $(ESP_DIR)/EFI/BOOT/BOOTX64.EFI
IMG_OUT     := target/ferrumos-$(TARGET_NAME).img

.PHONY: help build release esp esp-release image image-release run test check fmt clippy clean

help:
	@echo "FerrumOS Build-Ziele:"
	@echo "  make build         - Baut ferrum-boot ($(PROFILE)) für $(UEFI_TARGET)"
	@echo "  make release       - Baut ferrum-boot im Release-Profil"
	@echo "  make esp           - Erstellt target/esp/EFI/BOOT/BOOTX64.EFI ($(PROFILE))"
	@echo "  make esp-release   - Erstellt target/esp/EFI/BOOT/BOOTX64.EFI (release)"
	@echo "  make image         - Erstellt bootfähiges GPT/FAT32-Image ($(IMG_OUT))"
	@echo "  make image-release - Erstellt bootfähiges GPT/FAT32-Image (release)"
	@echo "  make run           - Baut und startet FerrumOS in QEMU mit OVMF"
	@echo "  make test          - Führt Host-Unit-Tests aus"
	@echo "  make check         - Prüft Formatierung und Workspace-Builds"
	@echo "  make fmt           - Formatiert den Code mit rustfmt"
	@echo "  make clippy        - Startet Clippy für Host- und UEFI-Crates"
	@echo "  make clean         - Entfernt Build-Artefakte"

build:
	cargo build -p ferrum-boot --target $(UEFI_TARGET) $(CARGO_FLAGS)

release:
	$(MAKE) PROFILE=release build

esp: build
	mkdir -p $(ESP_DIR)/EFI/BOOT
	cp $(EFI_BIN) $(EFI_DEST)

esp-release:
	$(MAKE) PROFILE=release esp

image: build
	./scripts/make-usb-img.sh $(EFI_BIN) $(IMG_OUT) $(TARGET_NAME)

image-release:
	$(MAKE) PROFILE=release image

run: esp
	./scripts/run-qemu.sh $(ESP_DIR)

test:
	cargo test -p ferrum-common -p ferrum-kernel

check:
	cargo fmt --all -- --check
	cargo check -p ferrum-common -p ferrum-kernel
	cargo check -p ferrum-boot --target $(UEFI_TARGET)

fmt:
	cargo fmt --all

clippy:
	cargo clippy -p ferrum-common -p ferrum-kernel -- -D warnings
	cargo clippy -p ferrum-boot --target $(UEFI_TARGET) -- -D warnings

clean:
	cargo clean
