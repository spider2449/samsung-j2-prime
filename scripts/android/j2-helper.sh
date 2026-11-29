#!/system/bin/sh
# Placed in /data/adb/service.d by prepare-data.sh, so that Magisk runs it as root
# late in stock Android's boot. It lets adb's shell user (uid 2000) use `su`
# without the Magisk app, which a fresh /data does not have, and logs what it did.
# Only for the hardware capture session; prepare-data.sh --remove takes it away.
log=/data/local/tmp/j2-helper.log
mkdir -p /data/local/tmp
{
    echo "started $(date)"
    for try in 1 2 3 4 5 6 7 8 9 10; do
        if magisk --sqlite "REPLACE INTO policies (uid,policy,until,logging,notification) VALUES(2000,2,0,1,0)"; then
            echo "shell allowed on try $try"
            break
        fi
        sleep 3
    done
    magisk --sqlite "SELECT * FROM policies"
} >> $log 2>&1
