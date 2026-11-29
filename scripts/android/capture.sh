#!/system/bin/sh
# Records what stock Android does with the hardware, for the Rust init to copy.
# Runs as root on the phone under stock Android with Magisk; run-capture.sh pushes
# it and calls it. Alpine's tools (python3, amixer, strace) run from the chroot on
# /data/alpine, entered through musl's loader, because Android has no chroot or
# busybox of its own. Output goes to /data/local/tmp/j2cap/NAME/.
#
# Usage, as root:
#   capture.sh base                      everything that needs no special state
#   capture.sh snap NAME                 mixer, PCM, pins, clocks, logs, now
#   capture.sh cam NAME                  snap, plus ISP and sensor-interface registers
#   capture.sh trace-start NAME PROCESS  strace a process's device calls
#   capture.sh trace-stop NAME
set -u
A=/data/alpine
TOP=/data/local/tmp/j2cap
musl="$A/lib/ld-musl-armhf.so.1 $A/bin/busybox"

chroot_ready() {
    mkdir -p $TOP $A/mnt/j2cap
    for m in dev dev/pts proc sys mnt/j2cap; do
        if ! grep -q " $A/$m " /proc/mounts; then
            case $m in
                mnt/j2cap) mount -o bind $TOP $A/mnt/j2cap ;;
                *) mount -o bind /$m $A/$m ;;
            esac
        fi
    done
}

# Runs an Alpine command; paths under /mnt/j2cap are the output folder.
alp() {
    $musl chroot $A /usr/bin/env PATH=/usr/sbin:/usr/bin:/sbin:/bin HOME=/root "$@"
}

pid_of() {
    for p in /proc/[0-9]*; do
        if [ "$(tr '\0' ' ' < $p/cmdline 2>/dev/null | cut -d' ' -f1)" = "$1" ]; then
            basename $p
            return
        fi
    done
}

state() {
    echo "## pins"; cat /sys/devices/virtual/misc/mtgpio/pin
    for f in clk_stat mux_stat pll_stat; do echo "## clkmgr $f"; cat /proc/clkmgr/$f; done
    echo "## regulators"
    for r in /sys/class/regulator/regulator.*; do
        echo "$(cat $r/name) $(cat $r/state 2>&1) $(cat $r/microvolts 2>&1)"
    done
    echo "## switches"
    for s in /sys/class/switch/*; do echo "$(basename $s) $(cat $s/state 2>&1)"; done
}

processes() {
    for p in /proc/[0-9]*; do
        echo "$(basename $p) $(tr '\0' ' ' < $p/cmdline 2>/dev/null)"
    done
}

# Every open device file, by process.
device_fds() {
    for p in /proc/[0-9]*; do
        for fd in $p/fd/*; do
            target=$(readlink $fd 2>/dev/null) || continue
            case $target in /dev/*) echo "$(basename $p) $(cut -d' ' -f1 < $p/cmdline 2>/dev/null | tr '\0' ' ') $target" ;; esac
        done
    done | sort -u
}

snap() {
    out=$1
    alp amixer -c 0 contents > $out/mixer.txt 2>&1
    for f in /proc/asound/card0/pcm*/sub0/status /proc/asound/card0/pcm*/sub0/hw_params; do
        echo "## $f"; cat $f
    done > $out/pcm.txt 2>&1
    state > $out/state.txt 2>&1

    dmesg > $out/dmesg.txt 2>&1
    logcat -b all -d -t 2000 > $out/logcat.txt 2>&1
}

stage=${1:-}
name=${2:-$stage}
out=$TOP/$name
mkdir -p $out
chroot_ready
case $stage in
    base)
        getprop > $out/props.txt
        processes > $out/processes.txt
        ls -lZR /dev > $out/dev.txt 2>&1
        cat /proc/mounts > $out/mounts.txt
        cat /proc/interrupts > $out/interrupts.txt
        cat /proc/devices > $out/devices.txt
        cat /proc/bus/input/devices > $out/input.txt
        for s in sensorservice media.audio_flinger media.audio_policy location media.camera battery; do
            dumpsys $s > $out/dumpsys-$s.txt 2>&1
        done
        logcat -b all -d > $out/logcat-all.txt 2>&1
        device_fds > $out/device-fds.txt 2>&1
        snap $out
        ;;
    snap)
        snap $out
        ;;
    cam)
        # Registers first, while the preview surely runs; the logs take longer.
        cp /data/local/tmp/cam_dump.py $TOP/cam_dump.py
        alp python3 /mnt/j2cap/cam_dump.py /mnt/j2cap/$name/regs-1.txt > $out/cam-dump.log 2>&1
        sleep 1
        alp python3 /mnt/j2cap/cam_dump.py /mnt/j2cap/$name/regs-2.txt >> $out/cam-dump.log 2>&1
        date >> $out/cam-dump.log
        for f in camera_info; do cat /proc/driver/$f > $out/proc-$f.txt 2>&1; done
        snap $out
        ;;
    drivers)
        # The stock userspace drivers and their data, before leaving Android: HAL
        # modules, vendor files and configs, the libraries and daemons behind the
        # camera, audio, GPS, FM and sensors, and what Android made at run time
        # (calibration in /data/nvram, GPS files). /system is also readable from the
        # Rust init, but /data is encrypted under Android and lost when it leaves.
        cd /
        ls system/lib | grep -iE "cam|isp|imageio|featureio|3a|sensor|audio|tinyalsa|alsa|gps|mnl|agps|fm|nvram|ion|m4u|jpeg|dpframework|mtk|exif|drvb|blisrc|speech|bessound|vcodec|mhal" \
            | sed 's|^|system/lib/|' > $out/system-libs.txt
        for f in system/bin/mediaserver system/bin/ccci_fsd system/bin/ccci_mdinit system/bin/nvram_daemon \
                 system/bin/nvram_agent_binder system/bin/mtk_agpsd system/bin/wifi2agps system/xbin/mnld \
                 system/bin/audiocmdservice_atci; do
            [ -e $f ] && echo $f
        done >> $out/system-libs.txt
        /data/adb/magisk/busybox tar czf $out/system-drivers.tar.gz system/lib/hw system/vendor system/etc $(cat $out/system-libs.txt) 2> $out/system-tar.log
        /data/adb/magisk/busybox tar czf $out/data-runtime.tar.gz data/nvram data/misc/gps data/misc/sensor data/misc/audio nvdata 2> $out/data-tar.log
        echo 0 > /proc/sys/kernel/kptr_restrict
        cat /proc/kallsyms > $out/kallsyms.txt
        [ -e /proc/config.gz ] && cp /proc/config.gz $out/config.gz
        cat /proc/version > $out/version.txt
        ls -lR system/lib/hw system/vendor > $out/listing.txt 2>&1
        ls -l $out
        ;;
    trace-start)
        process=${3:?process}
        pid=$(pid_of $process)
        [ -n "$pid" ] || { echo "no process $process"; exit 1; }
        alp sh -c "strace -f -tt -x -s 128 -e trace=open,openat,close,ioctl,mmap2,munmap,write -p $pid -o /mnt/j2cap/$name/strace.txt > /dev/null 2>&1 & echo \$! > /mnt/j2cap/$name/strace.pid"
        echo "tracing $process ($pid) as strace $(cat $out/strace.pid)"
        ;;
    trace-stop)
        kill $(cat $out/strace.pid) 2>/dev/null
        sleep 1
        wc -l $out/strace.txt
        ;;
    *)
        echo "unknown stage: $stage" >&2
        exit 2
        ;;
esac
chmod -R a+rX $TOP
echo "done $stage $name: $(ls $out | tr '\n' ' ')"
