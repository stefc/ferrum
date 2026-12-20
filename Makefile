# Build & Entwicklungs-Workflows für FerrumOS (vgl. docs/roadmap.md, Sprint 1)

UEFI_TARGET      := targets/x86_64-unknown-uefi-avx.json
UEFI_TARGET_NAME := x86_64-unknown-uefi-avx
RUST_SRC_VENDOR  := $(shell rustc --print sysroot)/lib/rustlib/src/rust/library/vendor
UEFI_BUILD_STD   := -Z json-target-spec -Z build-std=core,compiler_builtins -Z build-std-features=compiler-builtins-mem --offline --config 'source.crates-io.replace-with="vendored-sources"' --config 'source.vendored-sources.directory="$(RUST_SRC_VENDOR)"'
TARGET_NAME      ?= a1278
PROFILE          ?= debug
CARGO_FLAGS      := $(if $(filter release,$(PROFILE)),--release,)
ESP_DIR          := target/esp
EFI_BIN          := target/$(UEFI_TARGET_NAME)/$(PROFILE)/ferrum-boot.efi
EFI_DEST         := $(ESP_DIR)/EFI/BOOT/BOOTX64.EFI
IMG_OUT          := target/ferrumos-$(TARGET_NAME).img

.PHONY: help build release esp esp-release image image-release run run-debug test check fmt clippy clean

help:
	@echo "FerrumOS Build-Ziele:"
	@echo "  make build         - Baut ferrum-boot ($(PROFILE)) für $(UEFI_TARGET)"
	@echo "  make release       - Baut ferrum-boot im Release-Profil"
	@echo "  make esp           - Erstellt target/esp/EFI/BOOT/BOOTX64.EFI ($(PROFILE))"
	@echo "  make esp-release   - Erstellt target/esp/EFI/BOOT/BOOTX64.EFI (release)"
	@echo "  make image         - Erstellt bootfähiges GPT/FAT32-Image ($(IMG_OUT))"
	@echo "  make image-release - Erstellt bootfähiges GPT/FAT32-Image (release)"
	@echo "  make run           - Baut (release) und startet FerrumOS in QEMU mit OVMF & NVRAM"
	@echo "  make run-debug     - Baut (debug) und startet FerrumOS in QEMU mit OVMF & NVRAM"
	@echo "  make test          - Führt Host-Unit-Tests aus"
	@echo "  make check         - Prüft Formatierung und Workspace-Builds"
	@echo "  make fmt           - Formatiert den Code mit rustfmt"
	@echo "  make clippy        - Startet Clippy für Host- und UEFI-Crates"
	@echo "  make clean         - Entfernt Build-Artefakte"

build:
	cargo build -p ferrum-boot --target $(UEFI_TARGET) $(UEFI_BUILD_STD) $(CARGO_FLAGS)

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

run: esp-release
	./scripts/run-qemu.sh $(ESP_DIR)

run-debug: esp
	./scripts/run-qemu.sh $(ESP_DIR)

test:
	cargo test -p ferrum-common -p ferrum-hal -p ferrum-kernel
	cargo test -p ferrum-hal-audio --no-default-features --features intel-hda
	cargo test -p ferrum-hal-audio --no-default-features --features cirrus
	cargo test -p ferrum-hal-audio --no-default-features --features "intel-hda,cirrus"
	cargo test -p ferrum-kernel --no-default-features --features target-a1278
	cargo test -p ferrum-kernel --no-default-features --features target-a1425
	cargo test -p ferrum-kernel --no-default-features --features target-a1502

check:
	cargo fmt --all -- --check
	cargo check -p ferrum-common -p ferrum-hal -p ferrum-kernel
	cargo check -p ferrum-hal-audio --no-default-features --features intel-hda
	cargo check -p ferrum-hal-audio --no-default-features --features cirrus
	cargo check -p ferrum-hal-audio --no-default-features --features "intel-hda,cirrus"
	cargo check -p ferrum-kernel --no-default-features --features target-a1278
	cargo check -p ferrum-kernel --no-default-features --features target-a1425
	cargo check -p ferrum-kernel --no-default-features --features target-a1502
	cargo check -p ferrum-boot --target $(UEFI_TARGET) $(UEFI_BUILD_STD)

fmt:
	cargo fmt --all

clippy:
	cargo clippy -p ferrum-common -p ferrum-hal -p ferrum-kernel -- -D warnings
	cargo clippy -p ferrum-hal-audio --no-default-features --features intel-hda -- -D warnings
	cargo clippy -p ferrum-hal-audio --no-default-features --features cirrus -- -D warnings
	cargo clippy -p ferrum-hal-audio --no-default-features --features "intel-hda,cirrus" -- -D warnings
	cargo clippy -p ferrum-kernel --no-default-features --features target-a1278 -- -D warnings
	cargo clippy -p ferrum-kernel --no-default-features --features target-a1425 -- -D warnings
	cargo clippy -p ferrum-kernel --no-default-features --features target-a1502 -- -D warnings
	cargo clippy -p ferrum-boot --target $(UEFI_TARGET) $(UEFI_BUILD_STD) -- -D warnings

clean:
	cargo clean
