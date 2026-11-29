#!/bin/sh
# Tests the Bluetooth radio without the kernel's Bluetooth stack, which this kernel
# lacks: the Python scripts in scripts/bluetooth (from amazing-a32-os) send HCI
# commands straight to MediaTek's /dev/stpbt. Needs `ssh j2` and python3 in Alpine
# (apk add python3). The scripts are piped over SSH and never stored on the phone.
set -e
dir=$(dirname "$0")/bluetooth
for name in hci-probe.py ble-scan.py; do
    echo "== $name"
    ssh j2 python3 - < "$dir/$name"
done
