#!/usr/bin/env bash
# Copies the phone's partitions to the PC over adb, using Magisk root. Some of them,
# such as nvram, nvdata, EFS and proinfo, hold calibration and identity data that
# cannot be restored from firmware. Each image is read with dd, streamed through
# `adb exec-out`, and kept only if its MD5 matches one computed on the phone.
# Finished images are skipped on a rerun.
#
# Backups stay out of git, because they hold data unique to the device.
#
# Usage: scripts/backup-partitions.sh [OUT_DIR]
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
adb="$root/phone-tools/platform-tools/adb.exe"
out=${1:-"$root/phone-tools/backup/partitions"}
by_name=/dev/block/platform/mtk-msdc.0/11230000.msdc0/by-name
# Too large, restored from firmware, or user data that is not needed.
skip=" system userdata cache "

mkdir -p "$out"

if [ "$("$adb" shell 'su -c id -u' | tr -d '\r')" != 0 ]; then
    echo "no root over adb; allow Shell in Magisk's Superuser list" >&2
    exit 1
fi

# name=device pairs: every by-name link, plus the eMMC boot areas with the preloader.
list=$("$adb" shell "su -c 'cd $by_name && for n in *; do echo \$n=\$(readlink -f \$n); done'" | tr -d '\r')
list="$list
mmcblk0boot0=/dev/block/mmcblk0boot0
mmcblk0boot1=/dev/block/mmcblk0boot1"

"$adb" shell "su -c 'cat /proc/partitions'" | tr -d '\r' > "$out/proc-partitions.txt"
echo "$list" > "$out/by-name.txt"

failed=0
while IFS='=' read -r name dev; do
    [ -n "$name" ] || continue
    case "$skip" in *" $name "*) echo "skip   $name"; continue ;; esac
    file="$out/$name.img"
    if [ -f "$file.md5" ] && [ -f "$file" ]; then
        echo "done   $name"
        continue
    fi
    # adb reads stdin, which here is the partition list, so give it /dev/null.
    want=$("$adb" shell "su -c 'md5sum $dev'" </dev/null | tr -d '\r' | cut -d' ' -f1)
    "$adb" exec-out "su -c 'dd if=$dev bs=1048576 2>/dev/null'" </dev/null > "$file.part"
    got=$(md5sum "$file.part" | cut -d' ' -f1)
    size=$(stat -c %s "$file.part")
    if [ "$want" = "$got" ]; then
        mv "$file.part" "$file"
        echo "$got  $name.img" > "$file.md5"
        printf 'ok     %-14s %10d  %s\n' "$name" "$size" "$got"
    else
        printf 'FAIL   %-14s %10d  phone %s pc %s\n' "$name" "$size" "$want" "$got"
        failed=1
    fi
done <<< "$list"

exit $failed
