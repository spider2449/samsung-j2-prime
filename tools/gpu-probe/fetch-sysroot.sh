#!/bin/sh
# Copies the stock libraries the probe links against from the phone (ssh host j2).
set -e
cd "$(dirname "$0")"
mkdir -p sysroot
for lib in libc.so libdl.so libEGL.so libGLESv2.so; do
  scp -q j2:/proc/1/root/system/lib/$lib sysroot/
done
ls sysroot
