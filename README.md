# samsung-j2-prime

Linux-based system for the Samsung Galaxy J2 Prime: the stock Linux kernel with a
Rust userspace. It follows [amazing-a32-os](../amazing-a32-os), which does the same
for an MT6737M phone.

## Device profile

| Item | Value |
|---|---|
| Model | SM-G532G (`grandpplte`), CSC THL |
| SoC | MediaTek MT6737T, 4 Cortex-A53 cores running a 32-bit kernel, at most 1443 MHz |
| ABI / Rust target | `armeabi-v7a` / `armv7-unknown-linux-musleabihf` |
| RAM / eMMC | 1.4 GB / 7.3 GiB (Hynix) |
| Display | 540x960 |
| OS on the phone | Android 6.0.1, firmware `G532GDXU1ASA5`, security patch 2018-08 |
| Kernel | Linux 3.18.19, no `/proc/config.gz`, no devtmpfs |
| Boot state | OEM unlock on, no accounts (no FRP lock). `warranty_bit` stayed 0 after flashing custom boot images |
| Boot partition | `mmcblk0p14`, 16 MiB |
| Recovery partition | `mmcblk0p13`, 16 MiB |

## Kernel facts

Read from the running phone.

| Item | Value |
|---|---|
| Filesystems | ext2, ext3, ext4, vfat, msdos, exfat, sdfat, iso9660, FUSE, tmpfs, ecryptfs, sdcardfs. No overlay, squashfs or f2fs |
| Namespaces | `mnt` only |
| Command line | `console=tty0 console=/dev/null,115200n1 printk.disable_uart=1 root=/dev/ram ...`. There is no working console, so the init starts with stdin, stdout and stderr closed. See Boot image |
| Built-in initramfs | `dev`, `dev/console`, `root`, unpacked before the boot image's ramdisk |
| Watchdog | The `wdtk-0` to `wdtk-3` kernel threads kick it every 20 s on their own (`kick Ex WDT` in the kernel log), so it only catches a hung kernel; the init watches its own loops (see Watchdog). `/proc/wdk` read `2 20 -1 1` under the Rust init; stock Android writes `0 20 30`. MediaTek's `hang_detect` logs `hang_detect disabled` without Android. The Rust init ran 218 s without a reset |
| USB gadget | `/sys/class/android_usb/android0`, with `acm`. `ttyGS0` is 229:0 |
| `kernel.panic` | 1, so the phone restarts 1 second after a kernel panic |
| Bluetooth | No kernel Bluetooth stack: no `/sys/class/bluetooth` and no `vhci`, so BlueZ cannot run. MediaTek's `/dev/stpbt` (192:0) takes HCI commands directly. See Bluetooth |

Partitions that cannot be restored from firmware and must never be written:
`nvram` (p2), `nvdata` (p11), `EFS` (p10), `proinfo` (p19), plus Samsung's `PARAM`,
`PERSISTENT` (FRP), `STEADY` and `efuse`.

## Tools

| Tool | Where | Notes |
|---|---|---|
| adb | `phone-tools/platform-tools/adb.exe` | Windows installed Samsung's USB driver (2.21.4.0) on its own. Before that, adb saw the phone only with `ADB_LIBUSB=1` |
| samloader-rs 2.2.0 | `phone-tools/downloads/samloader-rs/samloader.exe` | By the Magisk author. Downloads firmware from Samsung's servers and flashes in Download mode, in place of Odin. SHA-256 checked against the GitHub release |
| Stock firmware | `phone-tools/downloads/firmware/` | `G532GDXU1ASA5/G532GOLB1ASA5/G532GDXU1ARC3`, from Samsung FUS. All five `.tar.md5` checked |
| Magisk 30.7 | `phone-tools/downloads/magisk/` | The last release for Android 6; 31.1 needs Android 7 |

The older Python `samloader` no longer works: Samsung changed the FUS keys, so the
nonce decrypts to garbage.

## Root and backups

The phone runs Android with Magisk when the Magisk-patched stock boot image,
`phone-tools/downloads/firmware/magisk-boot.img`, is on the boot partition. The
Magisk app's "Select and patch a file" opens no file picker on this phone, so the
image was patched in `adb shell` with `boot_patch.sh` and the binaries from the APK.
Shell must be allowed in Magisk's Superuser list.

`scripts/backup-partitions.sh` copies every partition except `system`, `userdata` and
`cache`, plus `mmcblk0boot0` and `mmcblk0boot1`, to `phone-tools/backup/partitions`.
Each image is kept only if its MD5 matches one computed on the phone. `nvram`,
`nvdata`, `proinfo`, `EFS` and `PERSISTENT` were read a second time and matched.
Backups stay out of git.

## Storage

`userdata` was formatted as ext4 on 2026-11-28, which erased Android's encrypted
data, and is mounted on `/data`. Going back to Android would likely make it ask for
a reset, which would erase `/data` again.

The init reads the superblock and only runs `e2fsck -p` and mounts `/data` when it
finds the ext magic. It never formats, so a passing fault cannot erase `/data`; if
the mount fails, the system runs and saves nothing. Formatting is a manual step, on
the console, after checking that `/sys/class/block/mmcblk0p29/uevent` says
`PARTNAME=userdata`:

```text
sh mke2fs -t ext4 -L j2data /dev/userdata
```

That took a few seconds and gave 3.5 GB free. Log lines go to
`/data/j2/log/init.log` once `/data` is mounted, at 0.93 s of uptime, beginning
with the lines of the session so far. A log over 1 MiB is moved to `init.log.1`.
The clock comes from the RTC, which read 2016-01-01, so dates are wrong until
something sets the time.

## Build and test

```bash
cargo test-host               # host tests for the init and the image tool
scripts/build-image.sh        # target/j2-boot.img; never touches the phone
scripts/flash-boot.sh target/j2-boot.img
```

`scripts/flash-boot.sh IMAGE` reboots to Download mode if needed, through adb under
Android or `reboot download` on the Rust init's console, and
flashes IMAGE to `BOOT` with samloader-rs. To go back to Android with root:

```bash
scripts/flash-boot.sh phone-tools/downloads/firmware/magisk-boot.img
```

Never run `samloader detect` before flashing: the next handshake then fails until
the phone is restarted.

The binary only prints a read-only report when it is not PID 1, so it can be tried
under Android first with `adb push` and `adb shell`.

## Boot image

`target/j2-boot.img` is the stock image with its ramdisk replaced:

- The kernel and the device tree section (header offset 40, 485376 bytes) are kept.
- The ramdisk holds `/init`, the mount points, and `/dev/console` and `/dev/null`.
- Samsung's signature is dropped, but the `SEANDROIDENFORCE` marker is kept, padded
  to a page, as Magisk does.

`/dev/null` is required. The kernel has no working console, so opening
`/dev/console` fails and the init starts with fds 0 to 2 closed. Rust's startup then
opens `/dev/null` for them and calls `abort()` if it cannot. The first image had no
`/dev/null`: the init died before `main`, the kernel panicked and the phone restarted
in a loop, before USB came up and before the fail-safe could run.

## Own kernel

The phone can run a kernel built here from Samsung's 3.18.19 source instead of the
stock one. Built on 2026-12-05 and running since, with the same init: touch, screen,
`/data`, modem, SD card, battery and Wi-Fi came up as before. The camera, audio, FM,
GPS, Bluetooth and the GPU page are not yet re-checked on it.

```sh
wsl -d Ubuntu-24.04 -- bash /mnt/f/coding/otherPrj/samsung-j2-prime/scripts/build-kernel.sh
# then copy ~/.cache/j2-kernel/out/arch/arm/boot/zImage to target/j2-zImage
J2_KERNEL=target/j2-zImage scripts/build-image.sh
```

From Git Bash, put `MSYS_NO_PATHCONV=1` before `wsl`, or the path is rewritten.

- Source: `speck99/kernel_samsung_grandpplte` (3.18.19, `grandpplte_defconfig`,
  project `titan6737t_phone_m`), in `~/.cache/j2-kernel` in WSL because the tree
  needs a case-sensitive filesystem. Its global functions match the stock kernel's
  `kallsyms` but for 25 that only stock has (Wi-Fi TDLS, `tima_read`,
  `ion_handle_get_by_id`, `imx219_update_sysfs_information`,
  `take_dentry_name_snapshot`), so it is a little older than ASA5. Its source
  files are the same ones the stock image names.
- Compiler: AOSP `arm-eabi-4.8`, which the stock kernel names (`gcc version 4.8
  (GCC)`); the zImage comes out 6833608 bytes against stock's 6832712. **GCC 4.9
  does not work**: its kernel was 790 KB larger and hung at the Samsung logo before
  the RAM console started, so nothing was logged.
- Host fixes: `HOSTCFLAGS=-fcommon` for the old `dtc`; the touch firmware exists
  only as `.fw.ihex` and is converted before make; `-Wno-error=array-bounds` is
  kept for GCC 4.9.
- The stock device tree section (Samsung `DTBH`, five DTBs) is kept; the stock
  kernel has no `/proc/config.gz` or `IKCFG`.

To test a kernel safely, a known-good image goes on recovery:
`scripts/flash-boot.sh target/j2-boot-stock-kernel.img recovery` (stock kernel and
our init; Samsung's own `recovery.img` is in the AP tar). If a test kernel on boot
hangs, Vol Down+Power restarts and Vol Up+Home+Power then starts recovery, with
ssh, and `/proc/last_kmsg` holds the last kernel's log, which Download mode does
not always keep.

## Behavior

As PID 1 the init mounts `/dev`, `/dev/pts`, `/proc`, `/sys` and `/run`, makes the
basic device nodes and read-only nodes for `boot`, `recovery`, `system` and
`userdata`, and logs to the kernel log and `/run/init.log`. It writes to no
partition.

`/system` is mounted read-only with `noload`, which skips the ext4 journal, because
replaying it would write even for a read-only mount; `/proc/mounts` shows
`ro,relatime,norecovery`. `sh LINE` runs a line with the stock `/system/bin/sh`, so
`toybox`, `ps` and `df` work. There is no property area yet, so `getprop` prints
nothing.

It starts a serial console on USB as 0e8d:2007, a CDC ACM device that Windows binds
to its own `usbser` driver. The stock `acm` ID, 04e8:685d, is also Download mode's.
The console appeared on the PC 19 seconds after flashing, and the init started at
0.84 seconds of uptime.

```powershell
scripts/console.ps1 -Lines 'info','log','dmesg 50'
```

Commands: `help`, `info`, `ls`, `cat`, `write PATH VALUE`, `dmesg [LINES]`, `log`,
`sh LINE`, `wifi`, `wifi join`, `wifi forget`, `dhcp`, `alpine LINE`,
`recv NEW_FILE PORT`, `screen on|off`, `display [brightness N|timeout S]`, `ui tap X Y`, `ui drag X1 Y1 X2 Y2`, `reboot [download|recovery]`,
`poweroff`.

## Touch panel

The screen is a touch panel drawn by the init, adapted from amazing-a32-os
(`src/ui.rs`) and laid out for 540x960.

Since 2026-12-05 the home page is laid out after the iPhone's (`src/home.rs`): a
gradient wallpaper; a status bar with the time, Wi-Fi (dim without an address), the
battery's level and a battery that is green while charging and red at 20% or less; a
clock widget with the date, the time in large stroke-drawn digits, the battery and the
address; app icons in four columns with their names (Photos, Files, Radio, GPS, Level,
Devices, GPU); and a translucent dock of Camera, Console, Status and Settings. Icons are drawn from
circles, boxes, lines, arcs and triangles on a 64-unit grid, worked out once per size
and kept as runs of pixels, and a pressed icon darkens. The time is UTC+8 (Taiwan,
`home::UTC_OFFSET_SECONDS`) from SNTP, and `--:--` until the clock is set. Status is
the former home page: uptime, battery, `/data`, USB, the address, the saved network,
SSH, Bluetooth and the newest log lines, read every 2 seconds. Settings is a list, as
on the iPhone, of Wi-Fi, Bluetooth, Display, Touch, Passcode and Power with their
current values; BACK from those pages returns to Settings. The pages:

- WI-FI scans and lists the 8 strongest WPA2 personal networks, without scrolling.
  Choosing one opens a keyboard for its passphrase, which shows only its last
  character unless SHOW is pressed. JOIN joins and saves the network, as
  `wifi join` does. FORGET does what `wifi forget` does.
- BLE shows the BLE scan's state, up to 4 sensors with their name,
  values, battery and age, and the 6 strongest devices by name or kind. ON and OFF
  do what `bluetooth on` and `bluetooth off` do, keeping the choice. From
  amazing-a32-os at d617ab7.
- CAMERA takes photos, with or without the flash, keeps them in Photos, and shows live
  video; see "Camera page on the panel".
- PHOTOS, FILES, DISPLAY and Control Center: see the sections after "Console page".
- CONSOLE is a terminal with Alpine's shell; see "Console page" below.
- LEVEL is a spirit level from the accelerometer; see "Level".
- POWER has RESTART and POWER OFF. With USB attached, power off ends in charger mode.
  Under them a button steps through the supply modes; see "Power supply modes".

Restarting, powering off and forgetting each ask first, with the confirming button
placed apart from the first one, so that a double tap cannot confirm by accident. A
button acts when the finger lifts over it, and only if the finger came down on it. Only
the first finger counts. Scans, joins and the rest run on their own thread, so the
panel keeps responding, and their results show as a message on the page.

The screen turns off 60 seconds after the last touch, or as set on the display page,
and drops anything typed. A touch or the power key turns it on, and the touch that
wakes it presses nothing. While
a finger moves, the page is redrawn at most 25 times a second. Charger mode keeps its
own page and does not read the touch screen.

`ui tap X Y` on the console acts like a finger at a position, `ui drag X1 Y1 X2 Y2`
moves one in ten steps, and

```powershell
scripts/screenshot.ps1 -OutFile screen.png
```

saves the screen, read over the console, compressed with the stock `gzip` and encoded
with `toybox base64`, which has no link of its own. The Wi-Fi pages show the names of
nearby networks, and the keyboard can show a passphrase, so delete such a screenshot
after use.

Tested on 2026-11-29 with `ui tap` and screenshots: the home page; WI-FI listed 8 of
11 networks found; a network opened the keyboard, and two letters showed as `*y`;
CANCEL, BACK and POWER led to RESTART?; YES, RESTART restarted the phone, which logged
`panel: restarting` and was back with Wi-Fi 25 s later. The screen was off at 77 s of
uptime, and a tap on the WI-FI button turned it on without starting a scan. The user
then tried the same pages by hand, and the timeout and waking, and all worked. Not
tested: joining from the panel, forgetting, and power off from the panel.

The Bluetooth page was tested the same way on 2026-11-29 from the flashed image: BT
opened it showing `off` and `None heard.`; ON logged `bluetooth: turned on` and
`scanning`, and within 2 minutes the page showed the MiBeacon sensor as `21.70 C
60.70%` with 6 strongest devices; OFF logged `scan stopped` and removed
`/data/j2/bluetooth`; BACK returned to the home page with the three buttons. With names
(30b6677), the page showed the sensor as `MJ_HT_V1 36:74:93  BAT 53%`, the end of the
address kept because two sensors of one model share a name, and the strongest list as
the signal and a name or kind, such as `-67  LYWSD03MMC` and `-78  Apple Find My`.

### Console page

The CONSOLE page is a terminal with Alpine's login shell (`/bin/sh -l` in the
chroot, as root, `TERM=vt100`) on a pseudo-terminal, 44 columns wide, ported from
amazing-a32-os 07fa8f1. The init's own commands stay on the USB serial console (and
`sh` and `alpine` there). A small terminal emulator (`src/terminal.rs`) handles what
a shell and line-based programs use: CR, LF, backspace, tab, cursor moves and erasing.
For full-screen programs (amazing-a32-os d4aa409) it also handles scrolling regions,
reverse index, inserting and deleting lines, reverse video (dark text on a light bar),
saving and hiding the cursor, application cursor keys (the arrows then send `ESC O`)
and the alternate screen, which has no scrollback and gives back the shell's screen on
exit. Other colors and attributes are dropped, line-drawing characters show as plain
letters, and characters other than ASCII show as `?`. There are no function keys: in
`htop`, `q` quits, `h` is help, `k` kills and `/` searches.

Checked on the PC before flashing: `htop` (installed in Alpine) was run on the phone
on a 44x32 pseudo-terminal with `TERM=vt100` by a python3 script over SSH, and its
output, fed to this emulator and drawn, showed the CPU and memory bars, the reverse
header bar and the process list within the 44 columns.
Then from flash on 2026-12-05: the user started `htop` on the panel by hand, and
screenshots showed it updating each second-and-a-half (uptime 21 s, then 33 s), with
its reverse header bar and its F1 to F6 key bar.

Dragging the text with a finger scrolls back through the last 3000 lines, a tag at
the top right says how far, and typing returns to the end. HIDE sits beside the
title. The keyboard is six rows of 48 px keys: CTRL (for the next key, so CTRL
then `c` is Ctrl-C), ESC, TAB and the four arrows; the digits; three rows of letters
with SHIFT and DEL; and 123, `/`, `-`, SPACE, `.` and ENTER. The up arrow brings back
earlier commands from the shell's history, in place of the old LAST key. HIDE shows
48 lines instead of 32 and tells the shell the new size.

Both keyboards are laid out like a phone keyboard (amazing-a32-os 08defcb): a row of
digits, three rows of letters with SHIFT and DEL beside the last, and 123 for one
layer holding every other printable character. SHIFT applies to the next key only.
The console's bottom row has `/`, `-` and `.` so that most commands and paths need
no layer switch. This came from the user testing the first console keyboard, which
needed a switch for every digit, `/` or `-`; the user also asked for compact keys.

The shell starts when the page first opens and keeps running when the page or the
screen closes, so earlier output stays for scrolling back. After `exit` the page says
so, and the next key starts a new shell. Output does not keep the screen on. Nothing
typed is logged. Anyone holding the phone can run commands as root, as the USB serial
console already allows.

Tested from flash on 2026-12-05 with `ui tap`, `ui drag` and screenshots: the shell
started as the page opened (`j2:/#` prompt), `dmesg` printed and wrapped at 44
columns, a 300 px drag scrolled back 16 lines, the up arrow brought back `dmesg`,
CTRL then `c` cancelled it (`^C`), and HIDE showed 48 lines with KEYS to return.

The first CONSOLE page (amazing-a32-os d7253a7, which ran the serial console's
commands) was tested from flash on 2026-12-05 by the user, with the smaller and then
the phone-style keyboard.

The framebuffer is `mtkfb`, 540x960 at 32 bits with red first in memory, three pages
in rows of 544 pixels (stride 2176). The backlight is 0 under this init, so the init
sets it to 80 of 255; without that the page is drawn but the screen stays dark. The
drawing code, `display.rs` and `fb.rs`, comes from amazing-a32-os.

### Control Center

After the iPhone's: a finger pulled down at least 90 px from the top right of any page
(starting above y 44, right of the middle) opens it over that page; the lock screen
and the passcode page do not have it. It closes with a swipe up, a tap outside its
panels, or BACK; HOME closes it and then goes home from the page under it, so that
page stops what it ran (live video, the level) as it would otherwise. It has:

- round buttons for Wi-Fi (opens the Wi-Fi page), Bluetooth (the BLE scan on or off),
  GPS and the FM radio (on or off), lit while on;
- tall sliders for brightness and volume, dragged up or down. Brightness is set as the
  finger moves and kept in `/data/j2/display` when it lifts; volume reaches the radio
  if it plays;
- square buttons for the rear torch, Camera, Photos and turning the screen off (which
  locks the phone);
- a wide panel with the battery and the network, which opens Settings.

Messages from its buttons, such as `Bluetooth: turned on`, show under them.

### Display

Settings > Display has a brightness slider (4 to 255; the slider follows the square
root of the level, so the dim end, where steps are easiest to see, gets more of it)
and the time the screen stays on after the last touch: 15 or 30 seconds, 1, 2, 5 or 10
minutes. Both are kept in `/data/j2/display` as `brightness N` and `timeout SECONDS`
lines and read once /data is mounted, a second or so after boot; until then the
backlight is 80 and the timeout 60 s. On the console, `display` shows them,
`display brightness N` and `display timeout SECONDS` set and keep them. The backlight
is written under one lock with the screen's on/off state, so a slider moving while the
screen turns off cannot light it again.

### Photos

Photos taken on the camera page are kept in `/data/j2/photos` (`src/gallery.rs`) as
`IMG_YYYYMMDD_HHMMSS.jpg` in local time (`IMG_0_UPTIME.jpg` before the clock is set),
with a 540x720 preview and a 133x133 square thumbnail of its middle as binary PPM in
`.previews/` and `.thumbs/`, so the panel shows them without a JPEG decoder. The
JPEG is written last, under a temporary name, then renamed, so a photo is listed only
once it is whole.

PHOTOS shows the thumbnails newest first, four to a row, scrolled by dragging. A tap
opens one in the viewer with its date and place (`4 of 22`); swiping left shows the
next, older one and right the newer one, as do `<` and `>`. DELETE asks first and
removes the JPEG, preview and thumbnail. BACK returns to the grid at the photo shown.
Thumbnails and previews are read on a thread of their own, and dropped when the screen
turns off. From the PC, `http://PHONE/photos/` lists them, each a link to its JPEG,
behind the web password, as the cameras are.

### Files

FILES browses the whole file system, starting at `/` (`src/files.rs`). Each row has a
folder, document or device symbol, the name and the size; `..` goes up, as does BACK.
ROOT, DATA (`/data/j2`), CARD (`/mnt/sdcard`) and PHOTOS along the bottom jump there.
A file opens as text, wrapped to the screen with tabs as spaces, or as a hex dump when
its start holds NUL or many control bytes; only its first 64 KB is read. Only regular
files are opened, with `O_NONBLOCK`, so devices are never read and a file like
`/proc/kmsg` cannot hang it; each listing and read runs on a thread of its own. DELETE
is offered only under `/data/` and `/mnt/sdcard/` (a file, a link or an empty folder)
and asks first; the rest of the system cannot be deleted from the panel.

## Touch screen

The device is Samsung's `sec_touchscreen` on I2C bus 3, `event4` at boot, which the
init opens as `/dev/touch`. The stock `getevent -lp` reports:

| Axis | Range |
|---|---|
| `ABS_MT_POSITION_X` | 0 to 539 |
| `ABS_MT_POSITION_Y` | 0 to 959 |
| `ABS_MT_SLOT` | 0 to 1, so two fingers |
| `ABS_MT_TRACKING_ID` | 0 to 65535 |

The positions are already screen pixels. Unlike the A32's panel, which uses protocol
A with `BTN_TOUCH`, this one reports multi-touch protocol B: one slot per finger, a
tracking ID of -1 when a finger lifts, only the values that changed, and no
`BTN_TOUCH`. A captured drag reported about 93 times a second. After `SYN_DROPPED`
the init counts every finger as lifted, because it does not ask the kernel for each
slot's state, so a finger that stayed down counts again only when it is put back.

Before the panel, a test page drew a cross under each finger (423f296). Tested by hand
on 2026-11-29: the corners read close to `0,0` and `539,959`, the cross followed a
dragged finger without visible lag, and two fingers showed two crosses. The CPU cost
of a long drag has not been measured.

### Waking by touch

A touch on the dark screen turns it on, unless the home page's TOUCH page (TAP TO
WAKE) or the console's `touch wake off` turned that off. Then the dark screen
ignores touches, and only the power key and HOME turn it on; touch works as usual
once it is on. The choice is kept in `/data/j2/touch-wake` and read once /data is
mounted.

### Touch keys

The two touch keys beside HOME come from `sec_touchscreen` as key events, which a
capture on the phone showed: the left one is 254 (Samsung's KEY_RECENT), the right
one 158 (KEY_BACK). The panel uses them as on Android, so its pages have no BACK
button. BACK does what that button or CANCEL did: home from a page, the power page
from a confirmation, the network list from the keyboard, which clears what was
typed. RECENT opens the page used before, so it goes back and forth between two;
confirmations do not count as pages, and from home it reopens the page left. Both
do nothing while the screen is dark. Tested from flash by the user.

## Power key

The key is on the keypad input device `mtk-kpd`, which also reports Home and both
volume keys. A short press turns the backlight off or on, and `screen on|off` on the
console does the same. The panel is not drawn while the backlight is off, and is
redrawn at once when it turns on. The panel itself stays powered, as on the A32.
Holding the key for 3 seconds powers the phone off. Tested by hand on 2026-11-29:
two short presses turned the screen off and on, and a long press powered off.

### Charger mode

With USB plugged in, the phone does not stay off: the bootloader starts the kernel
again at once with `androidboot.mode=charger` on the command line. `boot_mode`
then reads 10, not MediaTek's usual 8. Before the init knew this, a power off with
USB came straight back as a full system.

In charger mode the init only charges, as Android does. It draws a charging page
instead of the status page: a battery filled to the level, red below 15%, with the
percentage and the kernel's battery status. While charging, a dimmer band sweeps
from the level to full every 3 seconds, at 2 frames a second. The page turns off
after 15 seconds, and a short press shows it again. The bootloader's own static
battery picture shows only until the init starts. Wi-Fi, the firewall and SSH do
not start. `/data` is still mounted for the log, and the USB console still runs,
so `reboot download` still works. Holding the key
for 3 seconds restarts, and the bootloader then starts normally. Unplugging USB
powers off, after 3 readings 2 seconds apart without `usb` or `ac` online, so a
glitch does not end the charge.

Tested on 2026-11-29 from the console: `poweroff` with USB came back in charger
mode with no `sshd` and the battery `Charging`; `reboot` from there came back in
boot mode 0 with Wi-Fi and SSH. A screenshot showed the charging page at 93%
with the band partway up.

## Battery

The battery driver is Samsung's `sec_battery`, with an S2MU005 charger and fuel
gauge, not MediaTek's battery driver as on the A32, so the A32's file names do not
apply. `/sys/class/power_supply/battery/uevent` gives every value in one read:

| Key | Meaning | Read in charger mode on 2026-11-29 |
|---|---|---|
| `POWER_SUPPLY_STATUS` | `Charging`, `Full`, `Discharging`, `Not charging` | `Charging` |
| `POWER_SUPPLY_HEALTH` | `Good`, `Overheat`, ... | `Good` |
| `POWER_SUPPLY_CAPACITY` | Fuel gauge estimate, % | `96` |
| `POWER_SUPPLY_VOLTAGE_NOW` | µV | `4250000` |
| `POWER_SUPPLY_CURRENT_NOW` | mA | `61` |
| `POWER_SUPPLY_TEMP` | 0.1 °C | `275` |
| `POWER_SUPPLY_ONLINE` | Samsung's cable type, not 0 or 1 | `4` on USB |

Whether a charger is attached comes from `usb/online` and `ac/online` instead.

`POWER_SUPPLY_STATUS` stays `Charging` whenever a charger is attached, also while
the Power page's limit holds the battery and it slowly gives current (-48 to
-134 mA at 4100 mV on 2026-12-05). The status bar, lock screen, clock widget and
Control Center therefore say *charging* only while `current_now` is above 0,
*held at 4.10 V* with a charger and a limit, and *plugged in* otherwise; the bolt on
the battery shows whenever a charger is attached.

The init reads the battery once a minute, in charger mode too. It logs a `power:`
line at the first reading, whenever the charger, the status or the health
changes, and otherwise every 15 minutes, so the persistent log records battery
life and charging. Off the charger, two readings in a row at or below 3%, or
below 3400 mV, power the phone off cleanly, before the voltage falls far enough to
cut power in the middle of a write. The watchdog restarts the phone if this loop
stops.

```sh
J2_EMPTY_PERCENT=100 scripts/build-image.sh   # any battery counts as empty
```

Tested on 2026-11-29: the normal image logged
`power: 94% Charging, health Good, 4201 mV, -407 mA, 27.2 C, charger attached` at
5.9 s. The sign of the current is the battery's: +61 mA idle in charger mode at
96%, -260 mA on battery. During the Wi-Fi start on USB it read -407 mA with status
`Charging`, so the phone then draws more than USB gives.

| Test | Result |
|---|---|
| `J2_EMPTY_PERCENT=100`, USB attached | No power off, as intended |
| The same image, USB unplugged | Logged `94% Discharging ... charger removed` at 305.9 s, then `battery empty, powering off` at 365.9 s, and powered off. Both lines were in `/data/j2/log/init.log` afterwards |
| USB plugged in again, power key held | Charger mode, then `leaving charger mode, restarting`, then a normal boot |

### Power supply modes

For a phone left on USB or wired to a supply. `power` on the console, or the
button on the panel's POWER page, sets one; it is kept in `/data/j2/power-supply`
and the battery default stands until /data is mounted.

| Mode | What it does |
|---|---|
| `battery` | Stock: the charger fills the battery to the driver's 4340 mV |
| `limit [MV]` | The charger's float voltage becomes MV (4010 to 4340, default 4100), so the battery stays there and USB runs the phone. Power on USB starts the phone |
| `direct` | For a supply on the battery contacts or a dummy battery: only a voltage below 3400 mV powers off, the percentage is ignored. Power on USB starts the phone |

"Starts the phone" means charger mode restarts into a normal start 3 s after the
setting is read, as holding the power key does. A supply on the battery contacts
alone does not start the phone; that still takes the power key.

Why the float voltage: the S2MU005 here is revision 3 (`s2mu005_i2c_probe : ver=0x3`
in the kernel log), and Samsung's driver says revisions below 4 have no buck-only
mode. Every way the driver stops charging runs the phone from the battery, measured
on 2026-12-05 with USB attached:

| Setting | Battery current |
|---|---|
| `store_mode` 1 (stops at 70%, starts again at 60%) | -150 mA. Writing 0 does not clear it; only a restart does |
| `batt_slate_mode` 1 | -154 mA, `online` reads 1 (no cable) |
| `batt_tune_float_voltage` 4050, battery at 4.24 V | -185 mA until the battery falls to the float voltage |
| `batt_tune_float_voltage` 4200, battery at 4.15 V | Charged to 4.20 V, then -11 to +19 mA for minutes, status `Charging`, never `Full` |

So a limit below the battery's voltage first runs the phone from the battery, about
an hour per 0.1 V at the idle current, and then holds. Writing
`batt_tune_float_voltage` sets the charger and still answers EINVAL; reading it
shows the driver's own 4340 mV, not what was written. The driver sets 4340 mV again
on its own (each restart, and possibly a cable change), so the init writes the mode's
value whenever the charger comes or goes and every 10 minutes. Verified from flash
on 2026-12-05: `power limit 4100` logged `power: supply limit 4100, float 4100 mV`
and the kernel `s2mu005_set_regulation_voltage: float_voltage 4100`; the battery
then ran the phone at -238 mA from 4.156 V. Not yet tried: charger mode starting the
phone, and `direct` without a battery.

## Heat

The stock thermal service does not run, so the kernel's MediaTek thermal zones stay
`disabled` and nothing else protects the phone from heat. Every 10 seconds the init
reads two zones from `/sys/class/thermal` (ported from amazing-a32-os):

| Zone type | What it is | Read on 2026-12-05 |
|---|---|---|
| `mtktscpu` | CPU | 38.6 C idle, 45.1 C after a few seconds under load |
| `battery` | `sec_battery`'s `POWER_SUPPLY_TEMP`; there is no `mtktsbattery` | 30.0 C |

`mtktspa` reads -127 C (no sensor) and is not used. At 80 C on the CPU it limits the
CPU to 819 MHz, and lifts the limit at 70 C. At 95 C on the CPU or 55 C on the
battery it powers off. It also runs in charger mode. The state is in
`/run/thermal-state` and changes are logged as `thermal:` lines. The watchdog
restarts the phone if this loop stops.

The limit is MediaTek's `/proc/cpufreq/cpufreq_limited_max_freq_by_user`, and 0
removes it. cpufreq's `scaling_max_freq` accepts a value, but the DVFS driver
ignores it: with 819000 written, two busy loops still ran at 1443000 kHz. With the
MediaTek limit they ran at 819000 (`cpufreq_oppidx = 4`), and at 1443000 again
after writing 0. The init clears the limit when it starts.

```sh
J2_CPU_CAP_C=40 scripts/build-image.sh   # caps at 40 C, to test; never leave it flashed
```

## Wi-Fi

The init starts Wi-Fi by itself once `/data` has been tried, with the stock programs
and firmware from the read-only `/system`, and joins the saved network if there is
one. `/run/wifi-state` reads `starting`, `ready` or `failed: REASON`. The status page
shows the address. On the console:

```text
wifi join SSID PASSPHRASE
wifi
wifi forget
dhcp
```

Use double quotes around a value with spaces. Hidden networks work, because every
network is set to `scan_ssid 1`. The details are saved only after joining and DHCP
work, so a mistyped passphrase does not replace a good one.

**The passphrase is stored unencrypted** in `/data/j2/wifi-network`, readable only by
root. It is not put in the image, not sent through a shell and not logged, but the
console echoes what is typed back to the computer.

The init runs these steps, found by hand on the console, in this order:

1. Mount `EFS` read-only with `noload` on `/efs`. The driver reads its MAC address
   from `/efs/wifi/.mac.info`; without it the address is all zeros.
2. Write `/system/etc/firmware` to `/sys/module/firmware_class/parameters/path`. The
   driver itself loads `/etc/firmware/WIFI_RAM_CODE_6735`, a fixed path, which is why
   the init makes `/etc` with links into `/system/etc`. Without it the power on fails
   with `kalFirmwareImageMapping fail!`.
3. Create `/dev/wmtdetect`, `/dev/btif` and `/dev/ttyMT2` from `/sys/dev/char`.
4. Run `wmt_loader`, which ends with status 255 every time, as on the A32, and then
   create `/dev/stpwmt`, `/dev/wmtWifi` and `/dev/stpbt`.
5. Start `6620_launcher -p /system/etc/firmware/`, wait 8 seconds, write `1` to
   `/dev/wmtWifi`. `wlan0` appears.
6. `ip link set wlan0 up`, then `wpa_supplicant` with its control directory owned by
   uid 1010, then the private command `USE_NETWORK ON`.

Samsung's `wpa_supplicant` skips every scan and connection, logging
`Skip scan - bUseNetwork false`, until it gets `USE_NETWORK ON`, which the Android
framework normally sends. It was found by disassembling the binary: the flag is a
field at offset 0x1f0 of `struct wpa_supplicant`, set to 1 by `USE_NETWORK ON` and 0 by
`USE_NETWORK OFF`.

The launcher waits for the property `service.wcn.driver.ready`, which the init
provides in a read-only `/dev/__properties__`. Android 6.0's stock `getprop` reads that
file, so its format matches Android 7.0's single-file layout.

The stock `dhcpcd` is a cut-down build that takes neither `-1` nor `-B`, so the DHCP
client is the Rust one from amazing-a32-os, as are the lease renewal and SNTP. The
clock is set after each connection and every 6 hours.

`/dev/log/*` are made at boot, so `sh logcat -d -s wpa_supplicant` shows what the
stock programs log.

Test results, with a saved WPA2 network and USB attached:

- 5 boots in a row joined at 25 to 26 seconds of uptime, got the same address and set
  the clock, and were still running at 87 seconds. Wi-Fi was `ready` at 12 seconds.
- `wifi join` worked while connected to the same network, leaving it first.
- 8.8.8.8 answered pings and names resolved.

Known problems:

- Once, a `wifi join` about 30 seconds after boot ended in a kernel panic: an oops in
  `kmem_cache_alloc` in a `wpa_cli` process, after a NULL pointer fault at 39.96 s
  whose task name was already garbled, so memory had been corrupted before. The
  phone restarted by itself. `/proc/last_kmsg`, read after the restart, kept the
  panic; it holds only 768 lines and is lost when the phone goes through Download
  mode. The same join, and joins at boot, have not failed since. The cause is not
  known; the Wi-Fi driver is the likely suspect.
- Saving the clock to the RTC fails: `hwclock` ends with status 1.

## Alpine Linux and SSH

Alpine runs in a chroot on `/data/alpine`, and the Rust init stays PID 1 outside it, so
the console and the fail-safe do not depend on Alpine. `alpine LINE` on the console runs
a line inside it. The init starts `sshd` once it is installed with a host key, and
restarts it within 5 seconds if it ends. Adapted from amazing-a32-os.

To install, with the phone on a network this computer can reach:

```powershell
ssh-keygen -t ed25519 -f "$env:USERPROFILE.sshj2"
scripts/install-alpine.ps1 -Archive alpine-minirootfs-VERSION-armv7.tar.gz
```

First check the archive's SHA-256 and its GPG signature from alpinelinux.org; the
3.24.4 archive verified against Natanael Copa's key
`0482 D840 22F5 2DF1 C4E7 CD43 293A CD09 07D9 495A`. The script unpacks it on the
computer, sends the `.tar` with `recv`, which has no authentication, then compares
the SHA-1 from the stock `sha1sum` before unpacking with the stock `tar`. It installs
`openssh-server` with `apk`, allows one public key for root and turns off passwords.
The whole install took about a minute.

Read the host key over the console, which is a trusted channel, and keep it under a
name rather than an address, because DHCP can change the address:

```text
alpine cat /etc/ssh/ssh_host_ed25519_key.pub
```

```
Host j2
    HostName PHONE_ADDRESS
    User root
    IdentityFile ~/.ssh/j2
    IdentitiesOnly yes
    HostKeyAlias j2
```

with a `j2 ssh-ed25519 ...` line in `known_hosts`. Test results:

- The listed key logged in with strict host key checking. Another key and a password
  attempt were refused.
- After `sshd` was killed, it was running again 5 seconds later and took a login at 8.
- After a restart `sshd` started at 5.9 seconds of uptime, before Wi-Fi joined at 26.
- `apk` installed packages over HTTPS, which needs the clock set by SNTP.
- `reboot -f` inside Alpine restarts the phone. The SSH session does not end cleanly,
  so a script should run `(sleep 1; reboot -f) >/dev/null 2>&1 &` instead.

### j2.local

Once Alpine has `avahi` (`apk add avahi`), the init keeps `avahi-daemon` running the
way it keeps `sshd`, so the phone answers for `j2.local` at whatever address DHCP gave
it, and `HostName j2.local` can replace the address above. The configuration is written
to `/run/avahi-daemon.conf` at each start and passed with `-f`: no D-Bus, IPv4 only.
With only `use-ipv6=no`, avahi still announced the IPv6 link-local address, Windows
pinged `j2.local` there and the firewall dropped it, so `publish-aaaa-on-ipv4=no` too.
The Android kernel lets only group 3003 open network sockets, and avahi drops to its
own user, so the init adds `avahi` to that group in Alpine's `/etc/group`. Its output
goes to `/run/avahi.log`. Ported from amazing-a32-os aa63eed.

The same commit there made half of RAM a zram swap device. That was left out here: the
J2's kernel has no zram (only Samsung's `vnswap`, which swaps to a file on the eMMC),
and the system uses about 50 MB of its 1.4 GB.

## Firewall

The init sets the firewall with the stock `iptables` before Wi-Fi starts. Incoming traffic
is dropped, except replies to connections from the phone, ping, DHCP replies, and SSH,
the web status page and mDNS (UDP 5353) from private addresses (`10.0.0.0/8`, `172.16.0.0/12`,
`192.168.0.0/16`). All incoming IPv6 is dropped. Neither `sshd` nor the web status page
starts unless all rules were applied. `recv` opens its port only while it runs. The
`state` match works. `sh /system/bin/iptables -S INPUT` on the console lists the rules
(`ssh j2` lands in Alpine, which has no `iptables`).

## Web status page

`http://PHONE_ADDRESS/` shows the rows of the panel's home page (uptime, battery, data,
USB, Wi-Fi, network, SSH, Bluetooth) and the last 40 lines of the persistent log. It
reloads itself every 15 seconds. `/status.json` has the same values for scripts, and
`/bluetooth.json` the devices the BLE scan heard (see Bluetooth). These only read: they
take nothing but the path, so they have no login. The cameras (`/camera/...`, see
Camera) and the photos kept (`/photos/`, see Photos) need the web password. The
firewall only lets private
addresses reach port 80. It is part of the init (`src/web.rs`, ported from amazing-a32-os
at 8073ff8), with no web server program, and does not run in charger mode.

Requests are served one at a time, so that no client can use up the phone's memory or
threads; only a live camera view gets its own thread, and a second view is refused
at once. A client that connects and sends nothing therefore delays the others by up to
5 seconds, its time limit. Requests over 4 KiB get `431`, other methods than `GET` get
`405`, a malformed request line `400`, and other paths `404`. The SSID and log lines are
escaped, so a network name cannot add HTML to the page.

Tested from the PC on 2026-11-29 with the flashed image: the page and the JSON (`200`,
values matching the panel), `404` for `/nope` and `/../etc/passwd`, `200` for
`/status.json?x=1`, `405` for `POST`, `431` for 6000 bytes of headers, `400` for
`GARBAGE`, and a request answered after 4.9 s while a silent connection was open. The
log shows `web: status page on port 80` right after `firewall: ready`, and
`iptables -S INPUT` lists the three port 80 rules after the SSH ones.

## Bluetooth

As on the A32, the kernel has no Bluetooth stack, so BlueZ and `bluetoothctl` cannot run.
The radio is still usable through `/dev/stpbt` (major 192, `mtk_stp_BT_chrdev`),
MediaTek's character device, which takes HCI commands as H4 packets, the way Android's
Bluetooth library uses it. Opening it turns Bluetooth on through the WMT driver, and
closing it turns it off. The init already creates the device with the other WMT devices
for Wi-Fi (`src/network.rs`).

Tested on 2026-11-29 over `ssh j2` with the flashed image and Wi-Fi connected:

- HCI reset worked. The chip reports HCI version 8, which is Bluetooth 4.2, revision
  `0x1329`, from manufacturer `0x0046`, MediaTek. A vendor event (`0xff`) comes before
  the version reply.
- The Bluetooth address read `00:00:46:03:21:01`, which looks like a default, like the
  A32's `00:00:46:03:35:01`. Android sets the real one from NVRAM, and where this phone
  keeps it has not been checked.
- A passive BLE scan of 8 seconds received 287 and 334 advertisements from 27 and 24
  devices, in two runs, the strongest at -71 dBm.
- Wi-Fi stayed connected while Bluetooth was on (ping to the router 1.7 ms after).

Not tested: sending, such as advertising or connecting to a device, and classic
Bluetooth.

To repeat, with `python3` installed in Alpine (`apk add python3`). Only the first half
of each address is printed, to keep nearby devices private:

```sh
scripts/bt-test.sh
```

### BLE scan

The init can run a BLE scan itself (`src/bluetooth.rs`, ported from amazing-a32-os at
8d58c61, and made active at 30b6677). The scan is active, as a phone's is: it asks each
advertiser for its scan response, which is where most devices put their name. It never
advertises or connects. It keeps a list of the devices heard in the last 10 minutes,
at most 256, with address, signal strength, the name a device sends, if any, and what
kind of device it is. The kind comes from `src/identify.rs`, which reads the
manufacturer ID, Apple's message type, the services named and the declared appearance,
and only knows common values, such as `Apple Find My`, `Samsung` or `Google`. Anything
else stays unknown rather than guessed. Lists show the name, else the kind, else the
address.

Tested on 2026-11-29 from the flashed image, about a minute after `bluetooth on`: 31
devices heard. Of the 20 strongest, 5 sent a name (`LYWSD03MMC`, `MJ_HT_V1`, `32" Smart
Monitor M7` and two others), 15 had only a kind, mostly Apple devices, and none had
neither. The earlier passive scan had heard no names at all. Whether the active scan
costs Wi-Fi more than the passive one was not measured.

| Command | What it does |
|---|---|
| `bluetooth` | The state and the 20 strongest devices heard |
| `bluetooth on` | Starts the scan and keeps the choice in `/data/j2/bluetooth`, so it also runs after a restart |
| `bluetooth off` | Stops the scan, which turns Bluetooth off, and removes that file |

The panel's home page has a `BT` row, such as `scanning, 24 heard`, and so has the web
status page. `http://PHONE_ADDRESS/bluetooth.json` lists the devices, strongest first.
The scan is off unless chosen, and does not run in charger mode. It waits for the Wi-Fi
start, which makes `/dev/stpbt` and starts the chip both share, and retries every 30 s
after a failure. It listens 30 ms of every 300 ms.

It stays off by default because it slows Wi-Fi, as on the A32, where receiving lost 18
to 32%. Measured here on 2026-11-29 by copying 16 MiB over `ssh j2` each way, two runs
each, with the phone 2 minutes after a start:

| Scan | Phone receives | Phone sends |
|---|---|---|
| Off | 3.53, 3.78 MiB/s | 3.58, 3.59 MiB/s |
| On | 2.69, 2.64 MiB/s | 2.77, 2.82 MiB/s |

That is about 25% less either way. SSH's encryption on the phone's CPU may limit both
numbers, so the radio may be able to do more, but the comparison holds.

Tested on 2026-11-29 with the flashed image: `bluetooth on` started scanning within 1 s
and heard 10 devices at once and 16 after 12 s. The `BT` row showed on the panel (seen
by screenshot), and `/status.json` and `/bluetooth.json` matched the console. After a
restart with the scan on, it started 1 s after the Wi-Fi start (`[13.21] bluetooth:
scanning`), and Wi-Fi joined at 25.3 s, as without it. `bluetooth off` logged `scan
stopped` and removed the setting.

### BLE sensors

While the scan runs, temperature, humidity and battery are read from sensors that
broadcast them without a key, in `src/sensors.rs` (from amazing-a32-os at 8510074):

| Format | Service data | Used by |
|---|---|---|
| Xiaomi MiBeacon, unencrypted | `0xFE95` | Older Xiaomi sensors, such as the round LYWSDCGQ |
| BTHome v2, unencrypted | `0xFCD2` | Shelly BLU and sensors with open firmware |
| pvvx and ATC1441 | `0x181A` | Xiaomi LYWSD03MMC and similar with custom firmware |

Encrypted MiBeacon, which newer Xiaomi sensors such as the LYWSD03MMC send with stock
firmware, needs each sensor's key and is skipped. A MiBeacon advertisement carries
either the climate or the battery, so a sensor's values are merged as they arrive.

Sensors show under `bluetooth` on the console, in a Sensors table on the web status
page, and with a `sensor` object in `/bluetooth.json`. Every 5 minutes the latest
values of each sensor heard since the last write are appended to `/data/j2/sensors.csv`
(seen from the init's console, not from the Alpine chroot), which moves to
`sensors.csv.1` at 1 MiB. Any sensor in range is recorded, including a neighbor's,
because the advertisements are public.

Tested on 2026-11-29 with the flashed image: within 2 minutes of `bluetooth on` a
MiBeacon sensor at `58:2d:34:...` (a Xiaomi address prefix) read 21.60 C, and after
about 7 minutes the page showed `21.60 C, 60.70%, battery 53%` at -95 dBm, matching
`/bluetooth.json`. `sensors.csv` got its header and a row (`21.70,60.70,53`) at 5
minutes. Whether the values match the sensor's display was not checked. The other
formats are only unit tested, as on the A32. The scan was turned off again afterwards.

## Camera

`camera rear|front NEW_FILE` on the console takes a photo and saves it as a JPEG
(`src/camera.rs`, `src/photo.rs`, ported from amazing-a32-os 8594d69). The ISP is
MediaTek's MT6735 D1 layout (`camera_isp_D1.c`), which matches the MT6795 HAL's
`isp_reg.h`, not the A32's: IMGO at 0x7300, `FMT_SEL_P1` 0x4028, `SEL_P1` 0x4034,
M4U port 14 for IMGO. Pass 1 writes pure raw RAW10 from TG1. The seninf and MIPI
values match the A32 code and the registers stock Android had.

| Camera | Socket, list index | Sensor | Seninf, lanes | MCLK pad | Grab |
|---|---|---|---|---|---|
| Rear | 1, 0 | IMX219 (I2C 0x1a) | seninf1 / CSI0, 4 | GPIO 45 | 3264x2456 from pixel 8 |
| Front | 2, 1 | S5K5E3YX (I2C 0x10) | seninf2 / CSI1, 2 | GPIO 46 | 2576x1932 |

Both open through `kd_camera_hw` in the stock kernel's order: set driver, set
current, open. Samsung's power code turns on `vcama`, `vcamd` and `vcamio`, raises
the enable pin (GPIO 12 front, 44 rear) and sets the TG's clock enable. The camera
I2C bus is GPIO 47 and 48, pulled up to `vcamio`.

The sensors at first never answered on I2C (`I2C_ACKERR`). The pins, pad drive,
clock tree, seninf TG values and the power sequence all matched Android. Sampling
the MCLK pads' input level showed that no clock left the chip. A second session
under stock Android found why (`scripts/android/mclk_steps.py`, `sensor_open.py`):
**each TG's MCLK reaches its pad only while that seninf block is enabled**, bit 0 of
`SENINF1_CTRL` (0x15008100) for the rear and `SENINF2_CTRL` (0x15008500) for the
front. Android's HAL sets those at its init. `mclk()` now sets them first.

Under stock Android, clearing seninf 0x200 bit 29 or 31 stops the rear MCLK at
once, while the MIPI analog registers, the GPIO pad registers and the ISP's
`TG_SEN_MODE` and `CTL_CLK_EN` do not gate it. GPIO 79 and `vcn28`, high or on during
Android's preview, belong to the connectivity chip (GPS tagging), not the camera.

First photos (2026-11-29): front 966x1288, upright; rear 1228x1632, out of focus
because the autofocus driver (`MAINAF`) is not used yet. Both looked grey with a
green and magenta cast.

Two causes, from the J2's own kernel sources (Samsung `grandppltedx`,
`imgsensor/src/mt6735`): the front S5K5E3YX sends green first (`RAW_Gr`, so
Gr R / B Gb), while the rear IMX219 sends red first (`RAW_R`). Neither driver
changes the sensor's mirror or flip (IMX219 0x0172, S5K5E3YX 0x0101), so those
orders hold. Neither frame had its black level taken off either. `develop()` now
reads each camera's order and subtracts a pedestal of 64 (10-bit) before the gray
world balance. Tested from flash on 2026-12-04 in a dim room lit by a warm lamp:
both photos have black shadows and natural colors (a brown wardrobe, grey
clothes, a warm white lamp). The rear one is grainy at 8x gain and still out of focus.

### Rear autofocus and exposure

The rear lens has a voice-coil focus motor on I2C bus 0 (`/dev/MAINAF`, kernel
`main_lens.c`). `libcameracustom.so` lists both DW9714AF and DW9807AF for the
IMX219, and the motor driver is picked by name. Only **DW9807AF** moves this lens:
`j2-init lens-test` (run with `sh` while the init is not using the camera) tries
every motor driver the kernel has, at fixed positions, aimed at text 15-20 cm away.
DW9807AF scored 0.061 at position 0, 0.075 at 500 (twice), 0.108 at 700 and 0.13 at
600; DW9714AF, AD5820AF and LC898212AF stayed at 0.061 everywhere. Under DW9714AF
the lens never moved, which first looked like a slow or stuck lens.

The module's calibration is in `/sys/class/camera/rear/rear_afcal`, "valid macro
infinity", `1 699 495` here; the kernel fills it in when the sensor is first opened
(before that it reads `1 4294967295 4294967295`). Autofocus searches from infinity
minus 60 to macro plus 60 (435 to 759) in steps of 24, three frames each, scoring
the middle third of the frame (`photo::sharpness`: squared differences between
neighboring quads' green, divided by the squared mean), then goes back to the
sharpest position and waits until the score returns to 90% of the peak. Photos
focus every time, after exposure settles; live video focuses once at its start.
Each search is logged with every position's score.

Photos may use a shutter up to 8000 lines (1/10 s; a line is 12.4 us) after
focusing; the sensor driver lengthens the frame to fit. In dim light this uses
less gain, so less noise. Live video keeps the 30 fps limit of 2500 lines.

Tested from flash on 2026-12-04, confirmed by the user by eye: a rear live view
focused at 627 (0.069 at 435, rising to 0.172 at 627, 0.088 at 747) and was back
at the peak in 3 frames.

### Web photos and live video

Ported from amazing-a32-os f0531e4 (with the photo addresses of 8594d69, which the
first port left out): `/camera/rear.jpg` and `/camera/front.jpg` take a photo, and
`/camera/rear.mjpg` and `/camera/front.mjpg` stream live video as MJPEG
(`multipart/x-mixed-replace`), which browsers show directly. A view ends when the
viewer leaves or after 10 minutes. Only one photo or view at a time: anything
else gets 503 "the camera is busy" at once.

They need a password, set on the console with `web password NEW` (10 to 64
printable characters, no spaces; `web password off` removes it, `web password`
says whether one is set). It is kept in `/data/j2/web-password`, readable by root
only. Without one the camera addresses answer 403. Browsers ask for it (HTTP Basic,
any user name); a wrong one is logged with the client's address and answered after
a second. Plain HTTP sends the password readably, so it only keeps out people on
the network who do not watch its traffic.

Live video keeps the sensor streaming in the same full-size mode as photos. After
each frame the camera thread copies the lines it needs out of the ION buffer
before the ISP overwrites them, develops every second quad across and down (rear
614x816, front 483x644), and hands the image to an encoding thread; a frame that
arrives while the encoder is busy is dropped, so the picture stays current. Auto
exposure keeps adjusting. Developing and JPEG encoding split their rows between
the four cores. The A32's faster `photo.rs` came with it, with the J2's Bayer
orders and black level added back.

Tested from flash on 2026-12-04 from the PC over Wi-Fi: 403 with no password set,
401 without and with a wrong password (the wrong one after 1.0 s and logged), a
front photo in 1.1 s, and 30 s of each live view, both upright with the same colors
as the photos. Rear: 10.7 fps, 123 KB frames at 8x gain in a dim room, per frame 30
ms copy, 56 ms develop, 44 ms encode, 2 ms send. Front: 17.6 fps, 26 KB frames, 18,
34, 26 and 0 ms. Developing on the camera thread is what limits the rate.

### Camera page on the panel

Ported from amazing-a32-os 8594d69 (the panel part) and 70e8a34. The home page has
a fourth button, CAMERA. On its page REAR and FRONT take a photo and show it shrunk
to 540x717, and keep it in Photos (see Photos; the image on this page is cleared when
the screen turns off),
and LIVE shows rear video, turning into a red STOP. During video REAR and FRONT
switch cameras. STOP, BACK, the screen turning off or 3 minutes end it; frames keep
the screen on until then. The video thread keeps only the newest frame for the
panel, so a slow panel skips frames instead of falling behind. Photos, panel video
and web video share the camera: whichever asks second gets "the camera is busy".

Tested from flash on 2026-12-05 by `ui tap` with screenshots and by hand: a rear
photo in 6.6 s (autofocus included), live rear, front, then rear again. At first
the panel drew fewer frames than the camera gave (rear 5.3 fps from the camera, 3.4
drawn; front 17.6 and 7.4): averaging each frame down to the page (`photo::fit`)
took 84 ms for a rear frame on the screen thread, and took CPU from the camera.

Timed on the phone with a throwaway subcommand run over `ssh j2` (no flashing
needed): fit 84 ms rear, 56 ms front (even with nothing to shrink), render 19 ms,
copying changed rows to the screen 8 ms, and the loop then slept a full 40 ms.
Now live frames are kept whole and shrunk as they are drawn, taking the nearest
pixel (`Canvas::draw_rgb_scaled`), so a rear frame costs about 22 ms plus 8 ms to
copy; photos are still averaged, by a `fit` twice as fast (row totals, with a test
that it matches the old one exactly). The loop's 40 ms pause now counts the time
spent drawing. `opt-level = 3` and NEON were tried and only took a third off `fit`,
so the size-optimized build stays. Retested from flash: rear 9.3 fps from the
camera and all 182 frames drawn in 20 s.

Debug commands: `camera probe rear|front [PIN]` sets each list index and opens it,
sampling the clocks, pins and supplies through the open; `camera mclk rear|front`
turns one MCLK on and counts changes on its pad; `camera peek` and `camera poke`
read and write the ISP, seninf, MIPI and GPIO registers through `/dev/camera-isp`.
The 0x10000000 mapping the driver allows does not show the clock generator: its
reads do not match the kernel's `/proc/clkmgr/mux_test`, and writes are ignored.
With debugfs mounted, `echo 'file kd_camera_hw.c +p' >
/sys/kernel/debug/dynamic_debug/control` logs the power sequence.

### Camera flash

FLASH at the top right of the camera page (`FLASH OFF` / `FLASH ON`, hidden during
live video) lights the LED beside the camera used from before the exposure is measured
until the photo is taken, about 6 s for the rear camera with autofocus, so the
exposure is set for the lit scene. There is no separate short pulse: Samsung's sysfs
node takes only torch values. Probed on 2026-12-05 by writing values to
`/sys/class/camera/flash/rear_flash` and reading the kernel log:

| Value | Driver log | Use |
|---|---|---|
| `1003`, `1010` | `led brightness = 2` (of 31) | the torch (`1003` is what Android's torch writes) |
| `100` | `led brightness = 9` | factory mode, about four times as bright: the rear flash |
| `200`, `2` | `Invalid value` | refused |
| `0` | `LED off` | off |

The front LED (`front_flash`) has one level, `1`. The flash turns any torch off first
and leaves both LEDs off afterwards, even when the photo fails.

## Level

The phone has no gyroscope: stock Android listed only the BMA254 accelerometer and
the proximity sensor (`dumpsys sensorservice` in the hardware capture), and the
`gyro` I2C entry has no chip. The LEVEL page (`src/level.rs`, not from the A32)
turns the accelerometer into a spirit level. Lying flat, nearer flat than upright,
it shows a round level with how far the right (X) and top (Y) edges are raised
and the tilt in all. Standing on an edge, it shows a tube along whichever screen
edge is nearest level, with that edge's angle and how far the screen leans back.
The bubble goes to the raised side, reaches the edge at 10 degrees and turns
green within 0.5. ZERO takes the angles shown as zero, for a surface or a case
that is not square, until CLEAR; the zero is of one kind, flat or upright.

Samsung's `bma2x2` driver (from the J2's kernel source, `drivers/sensors/bma2x2.c`)
sets the chip to +/-4 g, 512 counts a g, and turns its axes into Android's: x to
the screen's right, y to its top, z out of its face, each the part of gravity
pointing up. `/sys/class/sensors/accelerometer_sensor/raw_data` gives `x,y,z` less
the factory calibration (`calibration` reads `-2 0 0`). The page writes
`66000000` (nanoseconds, which also sets the chip's filter to 20 Hz) to
`poll_delay` and `1` to `enable` of the `accelerometer_sensor` input device, reads
`raw_data` every 66 ms on its own thread, and writes `enable` `0` when the page
closes or the screen turns off. With `enable` at 0, `raw_data` still works but wakes
the chip and waits 20 ms each time. Readings keep the screen on, as live video
does. Read on the phone propped on a desk, with `enable` on: `-24,439,247`, varying
by 1 or 2 counts (0.2 degree).

## Devices page

The DEVICES page (home, middle row) and console commands drive the small parts and
the sound hardware; `src/devices.rs` and `src/audio.rs`, not from the A32's code.
The page shows the proximity reading, the headset jack, the microSD card, the last
key and the volume, with VIBRATE, TORCH, CHIME (on the headset when one is in, else
the speaker), EARPIECE (a chime on the receiver) and RECORD (3 s from the
microphone, then played back). Console: `vibrate MS`, `torch [front] on|off`,
`proximity`, `sound [OUTPUT [VOLUME [FILE.wav]]]`, `record SECONDS NEW_FILE
[headset]`, `sdcard`.

Each was checked on the phone: from the console, and on the page by the user
(keys, proximity, earpiece, both LEDs, headset sound, microphone and button,
volume).

| Part | How |
|---|---|
| Vibrator | Writes milliseconds to `/sys/class/timed_output/vibrator/enable` |
| Torch | Samsung's `/sys/class/camera/flash/rear_flash` (1003 on, as Android's torch writes) and `front_flash` (1 on; 1003 is refused); 0 turns each off. Turning one on turns the other off. Writing 0 to the LED class's `brightness` does NOT turn an LED off: `S2MU005_TORCH_LED` is the front LED and stayed lit that way |
| Proximity | `enable` 1 on the `proximity_sensor` input device while the page shows, then `/sys/class/sensors/proximity_sensor/raw_data`; near from `thresh_high` (110; `thresh_low` 80). Read 1 to 8 with nothing near |
| Keys | `mtk-kpd` (power, volume down, home 102) and `gpio_keys` (volume up, home 172), plus `ACCDET` for the headset's button. Volume keys set the volume (0 to 10, 4 at start); home goes to the home page and wakes the screen. Each key is logged |
| Headset jack | `/sys/class/switch/h2w/state`: 0 none, 1 with a microphone, 2 without |
| microSD | A thread watches `/sys/block/mmcblk1`, mounts the first partition (or the whole card) on `/mnt/sdcard` as vfat (`utf8,flush`), else exFAT, sdfat or ext4, binds it to `/mnt/sdcard` in Alpine, and detaches both when the card goes. The 32 GB SanDisk mounted as vfat at boot |

### Sound

The init uses ALSA's kernel interface directly (no alsa-lib): mixer controls by
name through `SNDRV_CTL_IOCTL_ELEM_WRITE`, and PCM through `HW_PARAMS`,
`WRITEI_FRAMES`/`READI_FRAMES` and `DRAIN`, with request numbers and structure
sizes of the 32-bit ARM kernel checked in unit tests. Device nodes in `/dev/snd`
are made for each use and removed after, under names of their own.

- Playback: PCM 8 (`I2S0DL1_PLayback`, as stock Android), 48 kHz, stereo, S16_LE,
  periods of 1024 frames in a 4096-frame buffer. Android plays S32_LE, but 16-bit
  samples shifted into the top of 32-bit ones came out wrapped around: the
  microphone heard mostly harmonics (5940 Hz for a 660 Hz note), as loud at
  volume 1 as at 10, and the user heard no change with the volume.
- Capture: PCM 1, 48 kHz stereo S16_LE in a 16 KiB buffer, read calls only: the
  A32's driver panicked the kernel with a capture buffer over 32 KiB or a mapped
  one. The microphone is the left channel.
- Routes, from the Android capture: speaker `Speaker_Amp_Switch`, earpiece
  `Voice_Amp_Switch`, headset `Audio_Amp_L_Switch` and `Audio_Amp_R_Switch`.
  Microphone: `Audio_MicSource1_Setting` ADC1, `Audio_Preamp1_Switch` IN_ADC1,
  `Audio_ADC_1_Sel` Preamp, PGA 18 dB, `Audio_ADC_1_Switch` On. Headset
  microphone: source ADC2, both preamps IN_ADC2, both ADCs on, PGA 24 dB.
- An amplifier switched on before playback runs stays silent, so it is switched on
  after the first write. Switching it on also sets its gain back to the driver's,
  so the gain is set again after it.
- Volume: the hardware gains stay at Android's (speaker 14 dB, headset and
  earpiece 0 dB), because their steps span only 9 dB, too little to hear between
  volumes. The volume scales the samples instead, 3 dB a step, 27 dB from 10 to 1;
  0 mutes.

Checked on the phone through the microphone: the chime at volume 10 is heard as
its own notes (660, 880, 1320 Hz) at -39 to -53 dB, at volume 1 about 25 dB lower,
against -60 dB of quiet. `record 3` of the room: peak -6 dB. Earpiece, headset
output, headset microphone and its button were checked by ear and hand.

## FM radio

The RADIO page and the `fm` console commands (`src/fm.rs`) play FM through the
MT6627 tuner in the combo chip (WMT chip id 0x321), which is up once Wi-Fi has
started the combo chip. The headset cable is the antenna: without a headset the
signal read -109 to -114 dBm, with one -70 to -87 dBm, and stations were heard.

- `/dev/fm` (225:0) takes MediaTek's ioctls (`fm_ioctl.h`, `fm_main.h` in a public
  MT6735 3.18 kernel tree), type 0xF5, each with a pointer: GETCHIPID (10),
  POWERUP (0) and TUNE (2) with `struct fm_tune_parm` (band 1 = 87.5-108 MHz,
  spacing 1 = 100 kHz, frequency in 10 kHz units), MUTE (6), GETRSSI (7),
  POWERDOWN (1). These match the request numbers Android's FM service logged.
- Power-up loads `/etc/firmware/mt6627/mt6627_fm_v*_patch.bin`, resolved from the
  caller's root: run from the Alpine chroot it failed, and left the driver
  "already powered on" until its own recovery after a tune timeout.
- The old SEEK (3) is refused with EPERM. Seeking steps channel by channel with
  SOFT_MUTE_TUNE (63), as Android's FM app scans: `struct fm_softmute_tune_t` is
  12 bytes, because its `fm_bool` is an enum. A seek took 0.1 to 0.5 s between
  stations, 8 s around the whole band.
- Sound: as Android did, `Audio FM I2S Volume` (0x10000 is unity) is set, PCM 21
  (`FM_I2S_Playback`) is opened and prepared but never written, which routes the
  tuner's I2S input to the outputs, then the amplifiers go on. The volume keys set
  the I2S volume, 3 dB a step like other sounds. The radio plays on with the
  screen off.

## GPS

The GPS page and the `gps` console commands (`src/gps.rs`) run MediaTek's stock
daemon, which drives the receiver in the combo chip. It gets a fix outdoors once
the modem's radio is on, which GPS now turns on as it starts and off as it stops.

- `/system/xbin/mnld mnld factory` runs the closed position engine (`libmnl.so`)
  without the Android framework's HAL. It powers the receiver through
  `/dev/stpgps` and writes NMEA to `/dev/mtkgps`; SIGTERM powers it off.
- It needs two properties, in the init's property area: the chip id
  `persist.mtk.wcn.combo.chipid=0x0321`, without which it picks no settings, and
  `service.nvram_init=Ready`, without which it waits 10 s and then runs without the
  receiver's calibration (26 MHz TCXO, LNA mode 0) from `nvdata`, which the
  modem's start mounts as `/data/nvram`.
- `/dev/mtkgps` must only be read without blocking. A blocking read that waits when
  data arrives loops in the kernel (`mt3326_gps_read` keeps calling
  `wait_event_interruptible` while it returns 0), taking a whole CPU, and SIGKILL
  does not end it; only a restart does.
- The receiver's clock is shared with the modem (co-VCTCXO, whose frequency the
  modem corrects from the cells it hears). Without the modem, or with its radio
  off, the receiver heard no satellite in 12 minutes outdoors; with the radio on
  (`AT+CFUN=1`, no SIM needed) it got a fix. See Modem.

## Properties

Stock programs read properties from `/dev/__properties__`, which the init builds
(`src/properties.rs`), and set them through `/dev/socket/property_service`, which
the init serves as Android's init does: one request a connection, then the
connection closes. Changes are written into the live file in the order bionic's
readers expect (the record marked dirty, the value, the record clean, then the
area's serial), so every process sees them at once. `ro.` properties cannot
change. `ctl.start` and `ctl.stop` restart the modem's file server, and only
record `init.svc.*` for the Android services that do not exist here.

## Modem

The modem starts at boot, after `/data` is mounted (`src/modem.rs`), and is
ready about 3 s into the boot. The console's `modem` command shows its state. No
SIM is fitted, so it cannot register, but with its radio on it hears the cells
around it (`AT+COPS=?` lists the four Taiwanese operators on LTE).

- The bootloader loads the modem's image. The stock `ccci_mdinit` boots it and
  watches it, and `ccci_fsd` serves its files. The init makes the `/dev` nodes
  from `/sys/class/ccci_node`.
- `ccci_fsd` waits for `mtk.md1.status`, which `ccci_mdinit` sets through the
  property service. Without that service the modem's first file requests went
  unanswered and it asserted after 66 s (`cldmacore_ccci.c` line 443).
- The files: its NVRAM in `nvdata`, mounted read-write at `/nvdata` and linked as
  `/data/nvram`, and its protected records (`ST33A009` and others) in `protect1`
  and `protect2`, at `/protect_f` and `/protect_s`. Without them it raised an
  exception 13 s after becoming ready and asked to be reset. Both partitions are
  in `phone-tools/backup/partitions`.
- `ccci_mdinit` also needs `ro.crypto.state=unencrypted` and
  `vold.decrypt=trigger_restart_framework`, which it waits for as it would for
  Android's vold.
- `/dev/ttyC0` is its AT port, as Android's radio daemon uses it. It allows one
  open at a time. The radio starts off (`+CFUN: 4`); `AT+CFUN=1` turns it on, as GPS does.

## GPU

The GPU page and the console's `gpu [VIEW]` draw the Mandelbrot set at 512x512
with the Mali-T720 MP2, through the stock driver (`libGLES_mali.so`, reached
through `libEGL.so` and `libGLESv2.so`): it reports OpenGL ES 3.1, driver
r7p0, and draws 256 iterations a pixel in about 45 ms. DEEPER zooms in five
steps.

- The drawing runs in `tools/gpu-probe`, a small Rust program for bionic, since the
  stock driver needs Android's C library. It is `no_std`, built for
  `armv7-linux-androideabi` and linked by rust-lld against the phone's own
  libraries (no NDK): `tools/gpu-probe/fetch-sysroot.sh` copies them into its
  `sysroot`, out of git, then `cargo build --release` there. Its `_start` is ARM
  code that calls bionic's `__libc_init`.
- It draws into an EGL pbuffer with a GLES2 fragment shader, reads the pixels back
  and writes a PPM, then prints the renderer and the times.
- `build.rs` embeds the built probe in the init; without it the init builds without
  GPU drawing. The init writes it to `/run/gpu-probe`, makes `/dev/mali0` and
  `/dev/ion`, and runs it.

## Hardware not yet used

Found on 2026-11-29 from the running init, read-only (`/sys`, `/proc`, the device
tree, the I2C buses and the stock ramdisk's `fstab.mt6735`). Parts on an I2C bus
with no bound driver (`gyro`, `msensor`, `gsensor`, `alsps`, `stk3013`, `tc305k-grip`,
`strobe_main`) are alternatives the board does not fit, as on the A32.

| Part | Kernel side | Notes |
|---|---|---|
| Rear camera, Sony IMX219, 8 MP | `kd_camera_hw` (242), I2C 0-0034, autofocus `MAINAF` at 0-0018 | Sensor list in `libcameracustom.so`. Photos work, autofocus not used (see Camera) |
| Front camera, Samsung S5K5E3YX, 5 MP | `kd_camera_hw_bus2` (241), I2C 0-0020 | `/sys/class/camera/front/front_camfw`. Photos work (see Camera) |
| ISP, sensor interface, MIPI | `camera-isp` (244), ION (10:62), M4U, `MTK_SMI` (245) | Device tree `ispsys`: 0x15004000+0x9000, 0x1500d000, 0x15000000+0x10000, 0x10215000+0x3000, 0x10211000 |
| Flash and torch LED | S2MU005 (`S2MU005_FLASH_LED`, `S2MU005_TORCH_LED`), `kd_camera_flashlight` (238) | Rear and front LEDs work as torches (see Devices page) and as the camera's flash (see Camera flash) |
| Audio | ALSA card `mt-snd-card`, 23 PCM devices | Speaker, earpiece, microphone, headset and its microphone and button work (see Devices page) |
| Accelerometer, Bosch BMA254 | input `accelerometer_sensor`, I2C 22-0018 | Used by the level page (see Level) |
| Proximity, Sharp GP2AP070S | input `proximity_sensor`, I2C 22-0039 | Shown on the devices page. No light sensor was found |
| Vibrator | `timed_output/vibrator` (`sec_vib`) | Works (see Devices page) |
| Keys | `mtk-kpd`, `gpio_keys` | Volume and home work (see Devices page) |
| GPS | `mt3326-gps`, `/dev/stpgps`, stock `mnld` | Gets a fix with the modem's radio on (see GPS) |
| FM radio | `fm` driver | Works, with the headset cable as its antenna (see FM radio) |
| microSD slot | `mmc1` (`11240000.msdc1`), card detect on a GPIO | Mounted on /mnt/sdcard when inserted (see Devices page) |
| Modem | CCCI (`ccci_*`, `ttyC0`..`ttyC4`), stock `ccci_mdinit`, `ccci_fsd` | Runs and hears the cells; no SIM here, no radio daemon (see Modem) |
| GPU | `mali0`, Mali-T720 MP2 | Draws with the stock driver (see GPU) |

### Hardware capture

The camera's sensor interface and ISP are set up by MediaTek's closed camera HAL, as
on the A32, and audio routes, GPS and FM by other stock daemons. To copy their settings,
the phone runs stock Android with Magisk once more, and `scripts/android/` records what
Android does:

1. `scripts/android/prepare-data.sh`, under the Rust init, writes adb's settings and
   this computer's key into `/data`, and `/data/adb/service.d/j2-helper.sh`, which
   Magisk runs as root to let adb's shell use `su` without the Magisk app.
2. `scripts/flash-boot.sh phone-tools/downloads/firmware/magisk-boot.img`.
3. `scripts/android/run-capture.sh STAGE ...` runs `capture.sh` as root: `base`, then
   `snap NAME` or `cam NAME` in each state (camera preview, playback, recording,
   headset, FM, GPS, SD card), and `trace-start`/`trace-stop` to `strace` a daemon.
   Alpine's tools run from `/data/alpine` through musl's loader. Results go to
   `phone-tools/backup/android-capture`, out of git, because logs and properties
   hold device identifiers.
4. Flash `target/j2-boot.img` again, and `prepare-data.sh --remove`.

`cam_dump.py` reads the camera registers through `/dev/camera-isp` mappings. The ranges
and the interrupt status registers it skips come from MediaTek's MT6735 ISP driver
(`drivers/misc/mediatek/cameraisp/src/mt6735/camera_isp_D1.c`, which the MT6737T
builds; read in a public 3.18 MT6735/37 kernel tree, not Samsung's own). Its interrupt
handlers read those registers and never write them back, so a read from user space
may clear one and lose an interrupt. `/proc/driver/isp_reg` and `camio_reg` print
nothing: their handlers are stubs.

The session on 2026-11-29 went differently from the plan in two ways. Android
stayed on its boot animation with the init's ext4 `/data` (USB came up as MTP and
modem, no adb, no restarts, for over 10 minutes), so `/data` was wiped from stock
recovery. After the wipe Android encrypted `/data` (`dm-0`), so the preseeded adb
key and helper were gone: USB debugging was turned on by hand, the Magisk app
installed with adb (it restarted the phone once), and its `su` used from adb. Alpine
was unpacked from the backup into Android's `/data` for the capture tools.

Captured, in `phone-tools/backup/android-capture`:

| Stage | What |
|---|---|
| `base` | Properties, processes, `/dev` with labels, open device files, mixer, logs, dumpsys |
| `cam-rear`, `cam-front` | ISP, sensor interface, MIPI and GPIO registers twice during preview. Rear: TG grab 3272x2456 (IMX219 full size); front: S5K5E3YX |
| `cam-trace` | strace of `mediaserver` while both cameras and the torch ran |
| `torch-on` | Torch LED `S2MU005_TORCH_LED` 1 of 15, switched by `kd_camera_flashlight` ioctls |
| `audio-*` | Mixer and PCM state for speaker, microphone, headset ringtone, headset media and headset microphone |
| `fm-on`, `fm-trace2` | FM playing in the headset; `system_server` drives `/dev/fm` (ioctl type 0xF5) |
| `gps-on`, `gps-trace` | `mnld` using `/dev/stpgps`, `/data/nvram/APCFG/APRDEB/GPS` and `/data/misc/gps`; NMEA came out, no fix indoors |
| `sd-card` | vold mounting the card as vfat |
| `drivers` | Stock HALs, `/system/vendor`, `/system/etc`, the related libraries and daemons (811 files), `/data/nvram`, `/data/misc/gps`, `/nvdata`, kallsyms with addresses |

Audio routes from the mixer, compared with the idle state:

| Use | PCM | Controls |
|---|---|---|
| Speaker | 8 (`I2S0DL1_PLayback`) | `Speaker_Amp_Switch` On, `Audio_Speaker_PGA_gain` 14 dB |
| Headset, media | 8 | `Audio_Amp_L_Switch`, `Audio_Amp_R_Switch` On |
| Headset and speaker (ringtone) | 8 | `Headset_Speaker_Amp_Switch` On, speaker gain 10 dB |
| Microphone | 1 capture, 48 kHz, 2 channels, S32_LE | `Audio_Preamp1_Switch` IN_ADC1, `Audio_ADC_1_Switch` On, PGA 18 dB |
| Headset microphone | 1 capture | `Audio_Preamp1_Switch` IN_ADC2, `Audio_ADC_2_Switch` On, `Audio_MicSource1_Setting` ADC2, PGA 24 dB |

The first camera dumps came after the preview had stopped (the screen timed out),
and held reset values such as a TG grab range of `7fff0000`. So `capture.sh cam` now
reads the registers first, and the session used `svc power stayon usb`.

The SD card, a SanDisk 32 GB SDHC, failed once at boot with `mmc1: error -110 whilst
initialising SD card` (a timeout on CMD51) and worked after being reseated: SDR104 at
200 MHz, `mmcblk1p1` vfat.

Back on the init, `userdata` was not ext4, so it was formatted again with `mke2fs`,
and the backup, copied to the SD card with Magisk's static busybox while Android ran,
was unpacked from the card (`mknod /dev/mmcblk1p1 b 179 129`, mounted read-only). After
a restart, `/data` mounted, Wi-Fi joined in 18 s and SSH worked.

`/data` was backed up first to `phone-tools/backup/data-2026-11-29/data.tar.gz`
(31 MB, checked by MD5 against a second read on the phone), in case Android asks for
a reset.

A second session the same evening looked for the camera's missing MCLK (see
Camera). Android again stayed on its boot animation with the init's `/data` and was
wiped from recovery; USB debugging was turned on by hand, the Magisk app installed
with adb, and Alpine unpacked with the BusyBox inside the Magisk APK
(`lib/armeabi-v7a/libbusybox.so`), because Magisk's own was not set up yet. New
stages: `capture.sh dyndbg` before opening the camera (kernel camera debug messages
on, logs cleared) and `capture.sh camclk NAME` during preview (clock tree, pinctrl,
regulators, MCLK pad samples). Back on the init, `userdata` was formatted with
`mke2fs` and restored from `j2-restore/data.tar.gz` on the SD card, with the
BusyBox stored next to it.

## Watchdog

The kernel only watches itself: its `wdtk` threads kick the hardware watchdog (see
Kernel facts), there is no `/dev/watchdog`, and no hung task or soft lockup detector.
So the init restarts the phone normally, the only repair an unattended phone can make,
when:

- A loop stops reporting progress: 180 seconds for the reaper, the status page and the
  SSH supervisor, and 600 seconds for the network loop, whose start or round can include
  the chip start, a join, DHCP and three time servers. A loop that ends on purpose, such
  as the screen without a framebuffer or a Wi-Fi start that failed, is no longer watched.
  The console is not watched, because it waits on input for as long as it takes.
- A network is saved and has not worked, meaning no address or `wlan0` not up, for 30
  minutes. After each such restart in a row the wait doubles, up to 24 hours, so a
  router that is gone for days does not restart the phone every half hour. The count
  is kept in `/data/j2/network-restarts` and removed once the network works.
- The init panics after running for 10 minutes. Such an image booted and started its
  console, so the panic is treated as a passing fault and does not go to Download mode,
  where an unattended phone would wait forever.

A restart first waits at most 15 seconds for cached writes, so that a stuck eMMC cannot
stop the restart that may repair it, and falls back to `sysrq` if the restart call
fails. The reason is in `/data/j2/log/init.log` afterwards. At start the init logs the
first line of `/proc/aed/reboot-reason` as `previous reset`: it read `NO VALID DATA.`
after a pass through Download mode and `WDT status: 2 fiq step: 0  exception type: 0`
after every software restart, so 2 does not mean a watchdog reset.

Test results, each from a flashed image built for the test:

| Test | Result |
|---|---|
| `J2_FAULT=stall`: the status page stops after its first round | Restarted at 180.9 s of uptime: `screen made no progress for 180 s`, and again each session |
| `J2_FAULT=late-panic J2_STABLE_S=60`: a panic at 90 s | Restarted normally at 90.9 s, not to Download mode, and logged the panic |
| `J2_NETWORK_LIMIT_S=60`, then `wpa_cli disconnect` at about 70 s | Lost at 71.6 s, restarted at 130.9 s, count `1`. The next session joined at 26 s and removed the count at 30.9 s |
| The normal image | Ran 670 s with no restart, `ssh j2` worked, and the CPU was busy 0.3% of the time since boot |

The doubling of the network wait is only unit tested, because it needs the saved
network to stay unreachable across restarts. A stuck eMMC and a failed restart call
have not been tested.

```sh
J2_FAULT=stall scripts/build-image.sh                  # or late-panic, with J2_STABLE_S=60
J2_NETWORK_LIMIT_S=60 scripts/build-image.sh
```

These images log `test image with fault ...`. A stall image restarts every 3 minutes,
but its console works in between, so `scripts/flash-boot.sh` can replace it. Never
leave one flashed.

## Fail-safe

If the init panics in its first 10 minutes, the USB gadget fails, or the console is
not ready within 60 seconds, the init restarts the phone into Download mode, where the
boot partition can be flashed again. Later faults restart normally; see Watchdog.

If nothing else works, such as a boot loop that starts before the init: take out the
battery, put it back, and hold Volume Down + Home + Power until the warning screen,
then press Volume Up.

Samsung has no fastboot, so the A32's RAM boot is not possible: every test is a flash
of the boot partition.
