#!/usr/bin/env bash
# Runs one stage of capture.sh on the phone under stock Android, as root through
# adb and Magisk's su, and copies everything captured so far to
# phone-tools/backup/android-capture, which stays out of git because logs and
# properties hold device identifiers.
# Usage: scripts/android/run-capture.sh STAGE [NAME [PROCESS]]
set -euo pipefail
cd "$(dirname "$0")/../.."
adb=phone-tools/platform-tools/adb.exe
# Git Bash would otherwise turn the phone's paths into Windows paths.
export MSYS_NO_PATHCONV=1
dest=phone-tools/backup/android-capture

"$adb" push scripts/android/capture.sh scripts/android/cam_dump.py scripts/android/mclk_sample.py /data/local/tmp/ >/dev/null
"$adb" shell su -c "sh /data/local/tmp/capture.sh $*"
mkdir -p "$dest"
"$adb" pull /data/local/tmp/j2cap/. "$dest/" >/dev/null
echo "copied to $dest"
