#!/usr/bin/env bash
# Flashes IMAGE to the boot partition with samloader-rs, then the phone restarts.
# The phone must be running Android with adb, the Rust init with its console, or
# already be in Download mode.
#
# `samloader detect` is never used: after it, the next session's handshake fails
# until the phone is restarted.
#
# Usage: scripts/flash-boot.sh IMAGE
#   stock image:  phone-tools/downloads/firmware/boot.img
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
image=${1:?usage: scripts/flash-boot.sh IMAGE}
adb="$root/phone-tools/platform-tools/adb.exe"
samloader="$root/phone-tools/downloads/samloader-rs/samloader.exe"
work="$root/target/flash"
partition_bytes=$((16 * 1024 * 1024))

size=$(stat -c %s "$image")
if [ "$size" -gt "$partition_bytes" ]; then
    echo "$image is $size bytes, the boot partition holds $partition_bytes" >&2
    exit 1
fi
head -c 8 "$image" | grep -q 'ANDROID!' || { echo "$image is not a boot image" >&2; exit 1; }

# Odin packages name the file after the PIT entry, which maps it to BOOT.
rm -rf "$work"; mkdir -p "$work/tar"
cp "$image" "$work/tar/boot.img"
tar -C "$work/tar" -H ustar -cf "$work/boot.tar" boot.img
echo "flashing $image ($(md5sum < "$image" | cut -c1-32))"

download_mode() {
    powershell -NoProfile -Command \
        "@(Get-PnpDevice -PresentOnly | Where-Object { \$_.InstanceId -match 'VID_04E8&PID_685D' }).Count" | tr -d '\r'
}

console_present() {
    powershell -NoProfile -Command \
        "@(Get-PnpDevice -PresentOnly | Where-Object { \$_.InstanceId -match 'VID_0E8D&PID_2007' }).Count" | tr -d '\r'
}

if [ "$(download_mode)" = 0 ]; then
    if [ "$(console_present)" != 0 ]; then
        # The Rust init is running: it has no adb, but its console can restart.
        powershell -NoProfile -File "$(cygpath -w "$root/scripts/console.ps1")" \
            -Lines 'reboot download' -Seconds 3 >/dev/null 2>&1 || true
    else
        "$adb" reboot download
    fi
    for _ in $(seq 1 60); do
        [ "$(download_mode)" != 0 ] && break
        sleep 1
    done
fi
[ "$(download_mode)" != 0 ] || { echo "phone did not reach Download mode" >&2; exit 1; }
sleep 2

"$samloader" flash --skip-md5 -a "$work/boot.tar"
