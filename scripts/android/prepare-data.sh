#!/usr/bin/env bash
# Prepares /data, from the running Rust init, for one session of stock Android
# with Magisk that captures hardware settings (see README, Hardware capture):
#
# - adb on at boot and this computer's key trusted, so no setup wizard taps are
#   needed: /data/property/persist.sys.usb.config and /data/misc/adb/adb_keys.
# - /data/adb/service.d/j2-helper.sh, which Magisk runs as root, to let adb's
#   shell use `su` without the Magisk app.
#
# With --remove it takes the helper away again. It works through `ssh j2` on
# /data bind-mounted at /mnt/hostdata in the Alpine chroot, which it sets up with
# the init's console. Owners and modes are Android's; SELinux labels cannot be set
# here, because no policy is loaded, so Android has to relabel them itself.
# Usage: scripts/android/prepare-data.sh [--remove]
set -euo pipefail
cd "$(dirname "$0")/../.."

key="${ANDROID_KEY:-$HOME/.android/adbkey.pub}"
mounted=$(ssh -o BatchMode=yes j2 'ls /mnt/hostdata/j2 >/dev/null 2>&1 && echo yes || echo no')
if [ "$mounted" != yes ]; then
    powershell -NoProfile -File scripts/console.ps1 -Lines \
        'sh mkdir -p /data/alpine/mnt/hostdata && mount -o bind /data /data/alpine/mnt/hostdata' >/dev/null
fi

if [ "${1:-}" = --remove ]; then
    ssh -o BatchMode=yes j2 'rm -f /mnt/hostdata/adb/service.d/j2-helper.sh && echo helper removed'
    exit 0
fi

[ -f "$key" ] || { echo "no adb public key at $key" >&2; exit 1; }
ssh -o BatchMode=yes j2 'set -e
d=/mnt/hostdata
mkdir -p $d/property $d/misc/adb $d/adb/service.d $d/local/tmp
chown 0:0 $d/property && chmod 0700 $d/property
printf "mtp,adb" > $d/property/persist.sys.usb.config
chown 0:0 $d/property/persist.sys.usb.config && chmod 0600 $d/property/persist.sys.usb.config
chown 1000:9998 $d/misc && chmod 01771 $d/misc
chown 1000:2000 $d/misc/adb && chmod 02750 $d/misc/adb
cat > $d/misc/adb/adb_keys
chown 1000:2000 $d/misc/adb/adb_keys && chmod 0640 $d/misc/adb/adb_keys
chown 0:0 $d/adb $d/adb/service.d && chmod 0700 $d/adb && chmod 0755 $d/adb/service.d
chown 2000:2000 $d/local/tmp && chmod 0771 $d/local/tmp
echo prepared' < "$key"
ssh -o BatchMode=yes j2 'cat > /mnt/hostdata/adb/service.d/j2-helper.sh && chmod 0755 /mnt/hostdata/adb/service.d/j2-helper.sh && ls -ln /mnt/hostdata/adb/service.d /mnt/hostdata/misc/adb /mnt/hostdata/property' \
    < scripts/android/j2-helper.sh
