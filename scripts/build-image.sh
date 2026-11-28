#!/usr/bin/env bash
# Builds target/j2-boot.img from the stock boot image's kernel and device tree and
# a ramdisk holding only the Rust init. This only creates local files. It never
# touches the phone.
set -euo pipefail

cd "$(dirname "$0")/.."

STOCK="phone-tools/downloads/firmware/boot.img"
OUT="target/image"

mkdir -p "$OUT"
cargo build --release
cargo bootimg mkinitramfs \
  target/armv7-unknown-linux-musleabihf/release/j2-init "$OUT/initramfs.cpio"
gzip -9nc "$OUT/initramfs.cpio" > "$OUT/initramfs.cpio.gz"
cargo bootimg repack "$STOCK" "$OUT/initramfs.cpio.gz" target/j2-boot.img

cargo bootimg info target/j2-boot.img
