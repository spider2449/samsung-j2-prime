//! PID 1 duties: filesystems, device nodes, logging, the USB console and child
//! reaping.
//!
//! The stock 3.18 kernel has no devtmpfs, so `/dev` is a tmpfs populated by hand.
//! PID 1 must never exit, because that panics the kernel, which restarts the phone
//! 1 second later (`kernel.panic` is 1).
//!
//! Fail-safe: if this process panics early or the console cannot start, it restarts
//! the phone into Download mode, where the stock boot image can be flashed back. The
//! keys Volume Down + Home + Power reach Download mode too, so the phone stays
//! recoverable even if this code never runs. A panic after the system has run for a
//! while restarts it normally instead, and so does a service that stops making
//! progress or a saved network that stays lost, as decided in `watchdog`.

use crate::battery;
use crate::bluetooth;
use crate::camera;
use crate::charger;
use crate::supply;
use crate::thermal::{self, Action as ThermalAction};
use crate::display::Canvas;
use crate::fb::Framebuffer;
use crate::input::{self, Action, PowerKey, Touch, EVENT_LEN};
use crate::screen::{self, Status};
use crate::sensors;
use crate::ui::{Request, Ui};
use std::collections::VecDeque;
use crate::shell::{self, Platform};
use crate::storage;
use crate::usb;
use crate::watchdog::{self, NetworkWatch, Service};
use crate::web::{self, Route};
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::raw::{c_char, c_int, c_long, c_short, c_uint, c_ulong, c_void};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock, RwLock, TryLockError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

extern "C" {
    fn mount(
        source: *const c_char,
        target: *const c_char,
        fstype: *const c_char,
        flags: c_ulong,
        data: *const c_void,
    ) -> c_int;
    fn mknod(path: *const c_char, mode: c_uint, dev: u64) -> c_int;
    fn sethostname(name: *const c_char, length: usize) -> c_int;
    fn waitpid(pid: c_int, status: *mut c_int, options: c_int) -> c_int;
    fn klogctl(kind: c_int, buffer: *mut c_char, length: c_int) -> c_int;
    fn sync();
    fn syscall(number: c_long, ...) -> c_long;
    fn poll(fds: *mut PollFd, count: c_ulong, timeout_ms: c_int) -> c_int;
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: c_short,
    revents: c_short,
}

const POLLIN: c_short = 1;

const WNOHANG: c_int = 1;
const MS_RDONLY: c_ulong = 1;
const MS_NOATIME: c_ulong = 1024;
pub(crate) const S_IFCHR: c_uint = 0o020000;
pub(crate) const S_IFBLK: c_uint = 0o060000;

const SYSLOG_ACTION_READ_ALL: c_int = 3;
const SYSLOG_ACTION_CONSOLE_LEVEL: c_int = 8;
const SYSLOG_ACTION_SIZE_BUFFER: c_int = 10;
// Only emergencies reach the kernel console. The USB serial driver logs every
// transfer, and printing those to the console slows the transfers down.
const CONSOLE_LOG_LEVEL: c_int = 1;

// The reboot syscall number on 32-bit ARM EABI, the only supported target.
const SYS_REBOOT: c_long = 88;
const REBOOT_MAGIC1: c_ulong = 0xfee1_dead;
const REBOOT_MAGIC2: c_ulong = 0x2812_1969;
const REBOOT_CMD_RESTART: c_ulong = 0x0123_4567;
const REBOOT_CMD_RESTART2: c_ulong = 0xa1b2_c3d4;
const REBOOT_CMD_POWER_OFF: c_ulong = 0x4321_fedc;
/// The argument `adb reboot download` passes to the kernel on this phone.
const DOWNLOAD_MODE: &str = "download";

const HOSTNAME: &str = "j2";
const INIT_LOG: &str = "/run/init.log";
const SERIAL_DEVICE: &str = "/dev/ttyGS0";
const SERIAL_WAIT_SECONDS: u32 = 30;
// Must exceed SERIAL_WAIT_SECONDS, so that this only catches a stuck setup.
const CONSOLE_DEADLINE: Duration = Duration::from_secs(60);
// Time for the kernel log to settle before the fail-safe restart.
const FAIL_SAFE_DELAY: Duration = Duration::from_secs(3);
const CMDLINE: &str = "/proc/cmdline";
const USB_ONLINE: &str = "/sys/class/power_supply/usb/online";
const AC_ONLINE: &str = "/sys/class/power_supply/ac/online";
const CHARGER_CHECK: Duration = Duration::from_secs(2);

/// Filesystems as (fstype, mount point). `/dev` must come first for logging.
const MOUNTS: &[(&str, &str)] = &[
    ("tmpfs", "/dev"),
    ("devpts", "/dev/pts"),
    ("proc", "/proc"),
    ("sysfs", "/sys"),
    ("tmpfs", "/run"),
];

/// Character devices as (path, major, minor, permissions).
const DEVICES: &[(&str, u32, u32, c_uint)] = &[
    ("/dev/null", 1, 3, 0o666),
    ("/dev/zero", 1, 5, 0o666),
    ("/dev/random", 1, 8, 0o666),
    ("/dev/urandom", 1, 9, 0o666),
    ("/dev/kmsg", 1, 11, 0o600),
    ("/dev/tty", 5, 0, 0o666),
    ("/dev/console", 5, 1, 0o600),
    ("/dev/ptmx", 5, 2, 0o666),
];

/// The stock system partition, mounted read-only for its programs. `noload` skips
/// the ext4 journal, because replaying it would write to the partition even for a
/// read-only mount.
const SYSTEM_DEVICE: &str = "/dev/system";
const SYSTEM_DIR: &str = "/system";
const SYSTEM_MOUNT_OPTIONS: &str = "noload";
const STOCK_SHELL: &str = "/system/bin/sh";
const STOCK_SHELL_OUTPUT: &str = "/run/stock-shell-output";
const STOCK_PATH: &str = "/system/bin:/system/xbin:/system/vendor/bin";

/// The data partition. It is checked and mounted only when it holds ext4, which
/// it does only after being formatted by hand; see the README.
const DATA_DEVICE: &str = "/dev/userdata";
const DATA_DIR: &str = "/data";
const E2FSCK: &str = "/system/bin/e2fsck";
const E2FSCK_LOG: &str = "/run/e2fsck.log";
const SETTINGS_DIR: &str = "/data/j2";
/// The password for the cameras on the status page; without it they are off.
const WEB_PASSWORD: &str = "/data/j2/web-password";
/// After a wrong camera password the web service waits this long, which slows
/// guessing, since it serves one request at a time.
const WRONG_PASSWORD_DELAY: Duration = Duration::from_secs(1);
/// Live video ends after this long; reloading the page starts it again.
const LIVE_LIMIT: Duration = Duration::from_secs(10 * 60);
const LIVE_QUALITY: u32 = 70;
const RESOLV_CONF: &str = "/run/resolv.conf";
// The log kept across restarts, so that the reason for one can be read afterwards.
// One older file is kept, so this uses at most twice the limit.
const PERSISTENT_LOG_DIR: &str = "/data/j2/log";
const PERSISTENT_LOG: &str = "/data/j2/log/init.log";
const PERSISTENT_LOG_OLD: &str = "/data/j2/log/init.log.1";
const PERSISTENT_LOG_LIMIT: u64 = 1024 * 1024;

const WATCHDOG_CHECK: Duration = Duration::from_secs(10);
// How long a restart waits for the eMMC to take cached writes. A stuck eMMC must not
// stop the restart that may repair it.
const RESTART_SYNC_WAIT: Duration = Duration::from_secs(15);
const SYSRQ_TRIGGER: &str = "/proc/sysrq-trigger";
// Restarts in a row because the network was lost. The wait grows with each one.
const NETWORK_RESTARTS: &str = "/data/j2/network-restarts";
// How long the system must have run before a panic restarts it normally.
const STABLE_UPTIME: Duration = Duration::from_secs(600);
const AED_REBOOT_REASON: &str = "/proc/aed/reboot-reason";
// For images built to test the watchdog; see the README. Never leave one flashed.
const FAULT: Option<&str> = option_env!("J2_FAULT");
const STABLE_UPTIME_TEST: Option<&str> = option_env!("J2_STABLE_S");
const NETWORK_LIMIT_TEST: Option<&str> = option_env!("J2_NETWORK_LIMIT_S");
const THERMAL_ZONES: &str = "/sys/class/thermal";
const THERMAL_STATE: &str = "/run/thermal-state";
const THERMAL_CHECK: Duration = Duration::from_secs(10);
const CPU_ZONE: &str = "mtktscpu";
// The zone sec_battery registers, from POWER_SUPPLY_TEMP. There is no mtktsbattery.
const BATTERY_ZONE: &str = "battery";
// MediaTek's own limit. The kernel accepts cpufreq's scaling_max_freq but the DVFS
// driver ignores it: under load the CPU stayed at 1443000. Writing 0 removes it.
const CPU_FREQUENCY_LIMIT: &str = "/proc/cpufreq/cpufreq_limited_max_freq_by_user";
// One of the speeds this CPU lists, a little over half of the top speed of 1443000.
const CPU_CAPPED_KHZ: &str = "819000";
const CPU_CAP_DEGREES: i64 = 80;
// Replaces the limit in an image built to test the protection. Never leave one flashed.
const CPU_CAP_TEST_DEGREES: Option<&str> = option_env!("J2_CPU_CAP_C");

/// The file bionic maps for system properties. There is no property service, so
/// these values are fixed at boot. The Wi-Fi chip's launcher waits for
/// `service.wcn.driver.ready`, which a property service would normally get from
/// `wmt_loader`.
const PROPERTY_AREA: &str = "/dev/__properties__";
const STOCK_PROPERTIES: &[(&str, &str)] = &[
    ("ro.build.type", "user"),
    ("service.wcn.driver.ready", "yes"),
    // The GPS daemon picks its settings by this; Android's launcher sets it.
    ("persist.mtk.wcn.combo.chipid", "0x0321"),
    // Without it the GPS daemon waits 10 s, then runs without the receiver's
    // calibration from nvdata and hears no satellites.
    ("service.nvram_init", "Ready"),
    // The modem's starter waits for these before it boots the modem, as it would
    // for an unencrypted phone after Android's vold.
    ("ro.crypto.state", "unencrypted"),
    ("vold.decrypt", "trigger_restart_framework"),
];

/// The framebuffer, `mtkfb`: 540x960 at 32 bits, three pages in a 544-pixel stride.
const FB_SYSFS_DEV: &str = "/sys/class/graphics/fb0/dev";
const FB_DEVICE: &str = "/dev/graphics/fb0";
/// The backlight starts at 0 under this init, so the screen stays dark until it is set.
const BACKLIGHT: &str = "/sys/class/leds/lcd-backlight/brightness";
/// The backlight's level out of 255 and the screen's timeout, as set on the display
/// page or in Control Center, kept in DISPLAY_SETTING as `brightness N` and
/// `timeout SECONDS` lines.
static BRIGHTNESS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(crate::ui::DEFAULT_BRIGHTNESS);
static SCREEN_TIMEOUT_SECONDS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(crate::ui::DEFAULT_TIMEOUT);
const DISPLAY_SETTING: &str = "/data/j2/display";
/// Held while the backlight is written, by `set_screen` and `apply_display`.
static BACKLIGHT_WRITE: Mutex<()> = Mutex::new(());
const SCREEN_INTERVAL: Duration = Duration::from_secs(2);
/// In charger mode the charging page animates, and turns off by itself, as on Android.
const CHARGER_FRAME: Duration = Duration::from_millis(500);
const CHARGER_SCREEN_TIME: Duration = Duration::from_secs(15);
/// The keypad, which reports Home, Volume Up and Down, and Power.
const SYS_INPUT: &str = "/sys/class/input";
const KEYPAD_NAME: &str = "mtk-kpd";
const KEYPAD_DEVICE: &str = "/dev/keypad";
/// Samsung's driver on I2C bus 3, with coordinates already in screen pixels.
const TOUCH_NAME: &str = "sec_touchscreen";
const TOUCH_DEVICE: &str = "/dev/touch";
/// The A32's touch device was missing once early in a boot, so the search retries.
const TOUCH_SEARCH: Duration = Duration::from_secs(10);
/// The touch screen reports about 93 times a second. Redrawing that often would
/// only load the CPU, so a moving finger, or live video, redraws at most this often.
const TOUCH_FRAME: Duration = Duration::from_millis(40);
/// The accelerometer, for the level page. See src/level.rs.
const ACCEL_NAME: &str = "accelerometer_sensor";
const ACCEL_RAW: &str = "/sys/class/sensors/accelerometer_sensor/raw_data";
/// The driver takes its reading interval in nanoseconds, and at 66 ms also sets the
/// chip's filter to 20 Hz. Reading `raw_data` while enabled returns the last value.
const ACCEL_DELAY_NS: &str = "66000000";
const ACCEL_INTERVAL: Duration = Duration::from_millis(66);
/// The screen turns off this long after the last touch, 60 seconds unless set
/// otherwise, so that the backlight does not stay on for a whole session.
fn screen_timeout() -> Duration {
    Duration::from_secs(u64::from(SCREEN_TIMEOUT_SECONDS.load(Ordering::Acquire)))
}
const SCREEN_LOG_LINES: usize = 40;
const BATTERY_CAPACITY: &str = "/sys/class/power_supply/battery/capacity";
const BATTERY_STATUS: &str = "/sys/class/power_supply/battery/status";
/// In mA, negative while the battery gives current.
const BATTERY_CURRENT: &str = "/sys/class/power_supply/battery/current_now";
const BATTERY_UEVENT: &str = "/sys/class/power_supply/battery/uevent";
const POWER_CHECK: Duration = Duration::from_secs(60);
const POWER_CHECK_EARLY: Duration = Duration::from_secs(5);
// A battery line in the persistent log this often, which records battery life.
const POWER_LOG_INTERVAL: Duration = Duration::from_secs(15 * 60);
// A test image raises the empty threshold, to try the power off on a full battery.
const EMPTY_PERCENT_TEST: Option<&str> = option_env!("J2_EMPTY_PERCENT");
/// How the phone takes its power, as `supply::Mode::setting` writes it.
const SUPPLY_SETTING: &str = "/data/j2/power-supply";
/// Shows the driver's own float voltage; a write sets the charger's.
const FLOAT_VOLTAGE: &str = "/sys/class/power_supply/battery/batt_tune_float_voltage";
/// The driver can set its own float voltage again, such as when USB comes back, so
/// it is written this often as well as on each change.
const SUPPLY_REFRESH: Duration = Duration::from_secs(600);
/// Charger mode waits this long before starting the phone, so that the log shows
/// what happens.
const SUPPLY_START_DELAY: Duration = Duration::from_secs(3);
// A slow or silent client is dropped after this, because requests are served one at
// a time.
const WEB_TIMEOUT: Duration = Duration::from_secs(5);
const WEB_LOG_LINES: usize = 40;
// Enough for the lines above, so that a 1 MiB log is not read for each request.
const WEB_LOG_BYTES: u64 = 16 * 1024;
const WEB_RETRY: Duration = Duration::from_secs(1);
// MediaTek's raw Bluetooth device. Opening it powers Bluetooth on, closing it off.
const BLUETOOTH_DEVICE: &str = "/dev/stpbt";
// Holds `on` while the scan is wanted. Off unless chosen, because Bluetooth shares
// the radio with Wi-Fi.
const BLUETOOTH_SETTING: &str = "/data/j2/bluetooth";
/// `off` when a touch must not wake the screen; anything else, or none, lets it.
const TOUCH_WAKE_SETTING: &str = "/data/j2/touch-wake";
/// The lock screen's passcode, readable by root only; none when it opens on a swipe.
const PASSCODE_SETTING: &str = "/data/j2/passcode";
const BLUETOOTH_REPLY_WAIT: Duration = Duration::from_secs(2);
const BLUETOOTH_RETRY: Duration = Duration::from_secs(30);
const BLUETOOTH_IDLE_CHECK: Duration = Duration::from_secs(2);
const BLUETOOTH_POLL: Duration = Duration::from_secs(1);
const BLUETOOTH_LIST_LIMIT: usize = 20;
// As many as the panel's Bluetooth page has rows for.
const BLUETOOTH_PANEL_NEARBY: usize = 6;
// The latest values of each BLE sensor, appended this often while scanning.
const SENSOR_HISTORY: &str = "/data/j2/sensors.csv";
const SENSOR_HISTORY_OLD: &str = "/data/j2/sensors.csv.1";
const SENSOR_HISTORY_LIMIT: u64 = 1024 * 1024;
const SENSOR_HISTORY_INTERVAL: Duration = Duration::from_secs(300);

/// The BLE scan: whether it is wanted, what it is doing, and what it heard.
struct BluetoothState {
    wanted: bool,
    state: String,
    devices: bluetooth::Devices,
}

static BLUETOOTH: Mutex<BluetoothState> =
    Mutex::new(BluetoothState { wanted: false, state: String::new(), devices: bluetooth::Devices::new() });

fn bluetooth_state() -> MutexGuard<'static, BluetoothState> {
    BLUETOOTH.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whether a touch on the dark screen turns it on. The power key and HOME always do.
static TOUCH_WAKE: AtomicBool = AtomicBool::new(true);

/// Reads the kept choice, once /data is mounted.
fn load_touch_wake() {
    let on = fs::read_to_string(TOUCH_WAKE_SETTING).map_or(true, |text| text.trim() != "off");
    TOUCH_WAKE.store(on, Ordering::Release);
    send_to_panel(PanelInput::TouchWake(on));
    if !on {
        log("touch: does not wake the screen");
    }
}

/// Lets a touch wake the screen or not and keeps that choice, or with `None`
/// describes it.
fn set_touch_wake(on: Option<bool>) -> io::Result<String> {
    let describe = |on: bool| format!("touch wake: {}", if on { "on" } else { "off, only the power key and HOME wake the screen" });
    let Some(on) = on else {
        return Ok(describe(TOUCH_WAKE.load(Ordering::Acquire)));
    };
    if !crate::network::DATA_READY.load(Ordering::Acquire) {
        return Err(io::Error::other("/data is not mounted, so the choice could not be kept"));
    }
    fs::create_dir_all(SETTINGS_DIR)?;
    fs::write(TOUCH_WAKE_SETTING, if on { "on\n" } else { "off\n" })?;
    TOUCH_WAKE.store(on, Ordering::Release);
    send_to_panel(PanelInput::TouchWake(on));
    log(&describe(on));
    Ok(describe(on))
}

/// Reads the brightness and timeout, once /data is mounted.
fn load_display() {
    let text = fs::read_to_string(DISPLAY_SETTING).unwrap_or_default();
    let (brightness, timeout) = parse_display(&text);
    apply_display(brightness, timeout);
    send_to_panel(PanelInput::Display { brightness, timeout });
}

/// `brightness N` and `timeout SECONDS` lines, each falling back to its default.
fn parse_display(text: &str) -> (u8, u32) {
    let value = |key: &str| {
        text.lines().find_map(|line| line.strip_prefix(key).and_then(|rest| rest.trim().parse::<u32>().ok()))
    };
    let brightness = value("brightness ").map_or(crate::ui::DEFAULT_BRIGHTNESS, |level| {
        level.clamp(u32::from(crate::ui::MIN_BRIGHTNESS), 255) as u8
    });
    let timeout = value("timeout ").filter(|seconds| crate::ui::TIMEOUTS.contains(seconds)).unwrap_or(crate::ui::DEFAULT_TIMEOUT);
    (brightness, timeout)
}

/// Sets the backlight's level, at once if the screen is on, and the timeout.
fn apply_display(brightness: u8, timeout: u32) {
    BRIGHTNESS.store(brightness.max(crate::ui::MIN_BRIGHTNESS), Ordering::Release);
    SCREEN_TIMEOUT_SECONDS.store(timeout, Ordering::Release);
    let _writing = BACKLIGHT_WRITE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if SCREEN_ON.load(Ordering::Acquire) {
        if let Err(err) = fs::write(BACKLIGHT, BRIGHTNESS.load(Ordering::Acquire).to_string()) {
            log(&format!("screen: backlight: {err}"));
        }
    }
}

/// Sets and keeps the brightness and timeout, or with neither describes them.
fn set_display(brightness: Option<u8>, timeout: Option<u32>) -> io::Result<String> {
    let changes = brightness.is_some() || timeout.is_some();
    let brightness = brightness.unwrap_or_else(|| BRIGHTNESS.load(Ordering::Acquire));
    let timeout = timeout.unwrap_or_else(|| SCREEN_TIMEOUT_SECONDS.load(Ordering::Acquire));
    let describe = || {
        format!("display: brightness {brightness} of 255, screen off after {}", crate::ui::timeout_text(timeout))
    };
    if !changes {
        return Ok(describe());
    }
    if brightness < crate::ui::MIN_BRIGHTNESS {
        return Err(io::Error::other(format!("brightness is {} to 255", crate::ui::MIN_BRIGHTNESS)));
    }
    if !crate::ui::TIMEOUTS.contains(&timeout) {
        return Err(io::Error::other(format!("timeout is one of {:?} seconds", crate::ui::TIMEOUTS)));
    }
    apply_display(brightness, timeout);
    send_to_panel(PanelInput::Display { brightness, timeout });
    if !crate::network::DATA_READY.load(Ordering::Acquire) {
        return Err(io::Error::other("/data is not mounted, so the setting is not kept"));
    }
    fs::create_dir_all(SETTINGS_DIR)?;
    fs::write(DISPLAY_SETTING, format!("brightness {brightness}\ntimeout {timeout}\n"))?;
    Ok(describe())
}

/// Reads the passcode, once /data is mounted. Until then the lock screen opens on a
/// swipe; that is a few seconds after boot.
fn load_passcode() {
    let code = fs::read_to_string(PASSCODE_SETTING).ok().map(|text| text.trim().to_string());
    let code = code.filter(|code| crate::ui::valid_passcode(code));
    if code.is_some() {
        log("passcode: on");
    }
    send_to_panel(PanelInput::Passcode(code));
}

/// Sets the passcode, removes it with `Some("off")`, or with `None` says whether one
/// is set. Never shows or logs the passcode.
fn set_passcode(code: Option<&str>) -> io::Result<String> {
    let Some(code) = code else {
        let on = fs::read_to_string(PASSCODE_SETTING).is_ok_and(|text| crate::ui::valid_passcode(text.trim()));
        return Ok(format!("passcode: {}", if on { "on" } else { "off, a swipe opens the lock screen" }));
    };
    if !crate::network::DATA_READY.load(Ordering::Acquire) {
        return Err(io::Error::other("/data is not mounted, so the passcode could not be kept"));
    }
    if code == "off" {
        match fs::remove_file(PASSCODE_SETTING) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
        send_to_panel(PanelInput::Passcode(None));
        log("passcode: off");
        return Ok("passcode: off".to_string());
    }
    if !crate::ui::valid_passcode(code) {
        return Err(io::Error::other(format!("a passcode is {} digits", crate::ui::PASSCODE_LENGTH)));
    }
    fs::create_dir_all(SETTINGS_DIR)?;
    let mut file = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(PASSCODE_SETTING)?;
    file.write_all(format!("{code}
").as_bytes())?;
    file.sync_all()?;
    send_to_panel(PanelInput::Passcode(Some(code.to_string())));
    log("passcode: on");
    Ok("passcode: on".to_string())
}

/// How the phone takes its power. Battery until the setting is read from /data.
static SUPPLY: Mutex<supply::Mode> = Mutex::new(supply::Mode::Battery);

fn supply_mode() -> supply::Mode {
    *SUPPLY.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Reads the saved mode, once /data is mounted. A missing setting is battery.
fn load_supply() -> supply::Mode {
    let mode = fs::read_to_string(SUPPLY_SETTING).ok().and_then(|text| supply::Mode::parse(&text)).unwrap_or_default();
    *SUPPLY.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = mode;
    send_to_panel(PanelInput::Supply(mode));
    mode
}

/// Gives the charger the mode's float voltage.
fn apply_supply(mode: supply::Mode) -> io::Result<u32> {
    let stock = supply::parse_stock(&fs::read_to_string(FLOAT_VOLTAGE)?);
    let millivolts = mode.float_millivolts(stock);
    match fs::write(FLOAT_VOLTAGE, millivolts.to_string()) {
        // The driver sets the voltage and then still answers EINVAL.
        Err(err) if err.kind() != io::ErrorKind::InvalidInput => Err(err),
        _ => Ok(millivolts),
    }
}

/// Sets and keeps the mode, or with `None` describes it.
fn set_supply(mode: Option<supply::Mode>) -> io::Result<String> {
    let Some(mode) = mode else {
        return Ok(supply_mode().describe());
    };
    if !crate::network::DATA_READY.load(Ordering::Acquire) {
        return Err(io::Error::other("/data is not mounted, so the mode cannot be kept"));
    }
    fs::create_dir_all(SETTINGS_DIR)?;
    fs::write(SUPPLY_SETTING, format!("{}\n", mode.setting()))?;
    *SUPPLY.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = mode;
    send_to_panel(PanelInput::Supply(mode));
    let millivolts = apply_supply(mode)?;
    log(&format!("power: supply {}, float {millivolts} mV", mode.setting()));
    Ok(mode.describe())
}

/// Serves the web status page, one request at a time.
fn web_service() {
    let listener = match TcpListener::bind(("0.0.0.0", web::PORT)) {
        Ok(listener) => listener,
        Err(err) => {
            log(&format!("web: not started: {err}"));
            return;
        }
    };
    log(&format!("web: status page on port {}", web::PORT));
    for connection in listener.incoming() {
        match connection {
            // A client that leaves early or stays silent is normal, so not logged.
            Ok(stream) => {
                let _ = serve_web(stream);
            }
            Err(err) => {
                log(&format!("web: accept failed: {err}"));
                thread::sleep(WEB_RETRY);
            }
        }
    }
}

fn serve_web(mut stream: TcpStream) -> io::Result<()> {
    stream.set_read_timeout(Some(WEB_TIMEOUT))?;
    stream.set_write_timeout(Some(WEB_TIMEOUT))?;
    let mut request = Vec::new();
    let mut buffer = [0u8; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        if request.len() >= web::REQUEST_LIMIT {
            let reply = web::response("431 Request Header Fields Too Large", "text/plain; charset=utf-8", "too large\n");
            return stream.write_all(&reply);
        }
        let length = stream.read(&mut buffer)?;
        if length == 0 {
            break;
        }
        request.extend_from_slice(&buffer[..length]);
    }
    let plain = "text/plain; charset=utf-8";
    let request = String::from_utf8_lossy(&request);
    let route = web::route(&request);
    if let Route::Photo(_) | Route::Live(_) | Route::Photos | Route::SavedPhoto(_) = route {
        let Some(password) = web_password() else {
            let text = "the cameras are off until a web password is set on the console\n";
            return stream.write_all(&web::response("403 Forbidden", plain, text));
        };
        if !web::authorized(&request, &password) {
            if request.lines().any(|line| line.to_ascii_lowercase().starts_with("authorization:")) {
                log(&format!("web: wrong camera password from {}", peer_text(&stream)));
                thread::sleep(WRONG_PASSWORD_DELAY);
            }
            return stream.write_all(&web::unauthorized());
        }
    }
    let reply = match route {
        Route::Page => {
            let tail = web::last_lines(&log_tail(), WEB_LOG_LINES);
            let sensors = sensor_rows();
            let body = web::page(&read_status(), &wall_clock_text(), &sensors, &tail);
            web::response("200 OK", "text/html; charset=utf-8", &body)
        }
        Route::Json => web::response("200 OK", "application/json", &web::json(&read_status(), &wall_clock_text())),
        Route::Bluetooth => {
            let state = bluetooth_state();
            let body = web::bluetooth_json(&state.state, &state.devices.list(), since_start());
            drop(state);
            web::response("200 OK", "application/json", &body)
        }
        // Takes a few seconds, during which other requests wait.
        Route::Photo(camera) => match take_photo(camera, false) {
            Ok(photo) => web::response_bytes("200 OK", "image/jpeg", &photo.jpeg),
            Err(err) => web::response("503 Service Unavailable", plain, &format!("camera: {err}\n")),
        },
        // Lasts as long as the viewer watches, so it gets its own thread.
        Route::Live(camera) => {
            thread::spawn(move || serve_live(stream, camera));
            return Ok(());
        }
        Route::Photos => match crate::gallery::list() {
            Ok(names) => web::response("200 OK", "text/html; charset=utf-8", &web::photos_page(&names)),
            Err(err) => web::response("503 Service Unavailable", plain, &format!("photos: {err}\n")),
        },
        Route::SavedPhoto(name) => match crate::gallery::jpeg(&name) {
            Ok(jpeg) => web::response_bytes("200 OK", "image/jpeg", &jpeg),
            Err(err) if err.kind() == io::ErrorKind::NotFound => web::response("404 Not Found", plain, "not found\n"),
            Err(err) => web::response("503 Service Unavailable", plain, &format!("photos: {err}\n")),
        },
        Route::NotFound => web::response("404 Not Found", plain, "not found\n"),
        Route::MethodNotAllowed => web::response("405 Method Not Allowed", plain, "only GET\n"),
        Route::BadRequest => web::response("400 Bad Request", plain, "bad request\n"),
    };
    stream.write_all(&reply)
}

/// The camera password, if one is set.
fn web_password() -> Option<String> {
    let text = fs::read_to_string(WEB_PASSWORD).ok()?;
    let password = text.trim_end_matches('\n');
    web::password_problem(password).is_none().then(|| password.to_string())
}

fn peer_text(stream: &TcpStream) -> String {
    stream.peer_addr().map_or_else(|_| "an unknown address".to_string(), |address| address.ip().to_string())
}

/// What the encoding thread of a live view did.
#[derive(Default)]
struct LiveSending {
    frames: u32,
    bytes: usize,
    encoding: Duration,
    sending: Duration,
}

/// Sends live video as MJPEG until the viewer leaves or `LIVE_LIMIT` passes.
/// The camera thread develops frames while a second thread encodes and sends
/// the last one, so two cores work at once; a frame that arrives while the
/// encoder is busy is dropped rather than queued, which keeps the delay short.
fn serve_live(mut stream: TcpStream, name: &'static str) {
    let Some(camera) = camera::by_name(name) else { return };
    let peer = peer_text(&stream);
    if CHARGING_ONLY.load(Ordering::Acquire) {
        let reply = web::response("503 Service Unavailable", "text/plain; charset=utf-8", "not in charger mode\n");
        let _ = stream.write_all(&reply);
        return;
    }
    let _ = stream.set_nodelay(true);
    let mut output = match stream.try_clone() {
        Ok(output) => output,
        Err(err) => {
            log(&format!("camera: {name} live view failed: {err}"));
            return;
        }
    };
    log(&format!("camera: {name} live view for {peer}"));
    // A rendezvous channel: a frame is only handed over when the encoder waits.
    let (frames, received) = mpsc::sync_channel::<crate::photo::Rgb>(0);
    let encoder = thread::spawn(move || {
        let mut done = LiveSending::default();
        for image in received {
            let t = Instant::now();
            let jpeg = crate::photo::encode_jpeg(&image, LIVE_QUALITY);
            done.encoding += t.elapsed();
            let t = Instant::now();
            if done.frames == 0 && output.write_all(web::live_header()).is_err() {
                break;
            }
            if output.write_all(&web::live_part(&jpeg)).is_err() {
                break;
            }
            done.sending += t.elapsed();
            done.frames += 1;
            done.bytes += jpeg.len();
        }
        done
    });
    let mut dropped = 0u32;
    let result = camera::live(camera, LIVE_LIMIT, |image| match frames.try_send(image) {
        Ok(()) => Ok(()),
        Err(mpsc::TrySendError::Full(_)) => {
            dropped += 1;
            Ok(())
        }
        // The encoder stopped: the viewer left.
        Err(mpsc::TrySendError::Disconnected(_)) => Err(io::Error::from(io::ErrorKind::BrokenPipe)),
    });
    drop(frames);
    let sent = encoder.join().unwrap_or_default();
    match result {
        Ok(summary) => {
            let developed = summary.sent.max(1);
            let per_frame = |total: Duration, count: u32| total.as_millis() / u128::from(count.max(1));
            let seconds = summary.elapsed.as_secs_f32().max(0.001);
            log(&(format!(
                "camera: {name} live view ended: sent {} frames {}x{} in {:.0} s ({:.1} fps), {} KB each; \
                 developed {} ({} sensor frames passed over, {} dropped while encoding); per frame {} ms copy, \
                 {} ms develop, {} ms encode, {} ms send; shutter {} gain {:.2}x",
                sent.frames,
                summary.width,
                summary.height,
                seconds,
                sent.frames as f32 / seconds,
                sent.bytes / 1024 / sent.frames.max(1) as usize,
                summary.sent,
                summary.skipped,
                dropped,
                per_frame(summary.copying, developed),
                per_frame(summary.developing, developed),
                per_frame(sent.encoding, sent.frames),
                per_frame(sent.sending, sent.frames),
                summary.exposure.shutter,
                summary.exposure.gain as f32 / crate::photo::UNIT_GAIN as f32,
            ) + &describe_focus(summary.focus.as_ref())));
        }
        Err(err) => {
            log(&format!("camera: {name} live view failed: {err}"));
            if sent.frames == 0 {
                let reply = web::response("503 Service Unavailable", "text/plain; charset=utf-8", &format!("camera: {err}\n"));
                let _ = stream.write_all(&reply);
            }
        }
    }
}

/// Runs the BLE scan while it is wanted. It waits for the Wi-Fi start, which makes
/// the device and starts the chip both share, and a failure is retried, because the
/// chip may still be starting.
fn bluetooth_service() {
    let wanted = crate::network::DATA_READY.load(Ordering::Acquire)
        && fs::read_to_string(BLUETOOTH_SETTING).is_ok_and(|text| text.trim() == "on");
    {
        let mut state = bluetooth_state();
        state.wanted = wanted;
        state.state = "off".to_string();
    }
    loop {
        let wanted = {
            let mut state = bluetooth_state();
            if !state.wanted {
                // Also after being turned off while it waited for the chip.
                state.state = "off".to_string();
            }
            state.wanted
        };
        if !wanted {
            thread::sleep(BLUETOOTH_IDLE_CHECK);
            continue;
        }
        let chip_ready = fs::read_to_string(crate::network::STATE_FILE).is_ok_and(|state| state.trim() != "starting");
        if !chip_ready || !Path::new(BLUETOOTH_DEVICE).exists() {
            bluetooth_state().state = "waiting for the Wi-Fi start".to_string();
            thread::sleep(BLUETOOTH_IDLE_CHECK);
            continue;
        }
        let result = run_bluetooth_scan();
        let mut state = bluetooth_state();
        state.devices.clear();
        match result {
            Ok(()) => {
                log("bluetooth: scan stopped");
                state.state = "off".to_string();
            }
            Err(err) => {
                log(&format!("bluetooth: {err}"));
                state.state = format!("failed, retrying: {err}");
                drop(state);
                thread::sleep(BLUETOOTH_RETRY);
            }
        }
    }
}

/// Starts a passive scan and records what it hears until the scan is no longer
/// wanted. Closing the device on return turns Bluetooth off.
fn run_bluetooth_scan() -> io::Result<()> {
    let mut device = OpenOptions::new().read(true).write(true).open(BLUETOOTH_DEVICE)?;
    let mut parser = bluetooth::Parser::default();
    // The driver warns in the kernel log about any read over its 2048 byte buffer, and
    // an event is at most 258 bytes.
    let mut buffer = [0u8; 1024];
    for (opcode, parameters) in bluetooth::start_scan() {
        device.write_all(&bluetooth::command(opcode, &parameters))?;
        let deadline = Instant::now() + BLUETOOTH_REPLY_WAIT;
        let status = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || !wait_readable(&device, Some(left))? {
                return Err(io::Error::new(io::ErrorKind::TimedOut, format!("no reply to command {opcode:#06x}")));
            }
            let length = device.read(&mut buffer)?;
            let replied = parser.push(&buffer[..length]).into_iter().find_map(|event| match event {
                bluetooth::Event::Complete(done, status) if done == opcode => Some(status),
                _ => None,
            });
            if let Some(status) = replied {
                break status;
            }
        };
        if status != 0 {
            return Err(io::Error::other(format!("command {opcode:#06x} failed with status {status:#04x}")));
        }
    }
    log("bluetooth: scanning");
    bluetooth_state().state = "scanning".to_string();
    let mut next_cleanup = since_start() + bluetooth::FORGET_AFTER;
    let mut last_history = since_start();
    let mut next_history = last_history + SENSOR_HISTORY_INTERVAL;
    while bluetooth_state().wanted {
        if wait_readable(&device, Some(BLUETOOTH_POLL))? {
            let length = device.read(&mut buffer)?;
            if length == 0 {
                return Err(io::Error::other("the device closed"));
            }
            let now = since_start();
            let events = parser.push(&buffer[..length]);
            let mut state = bluetooth_state();
            for event in events {
                if let bluetooth::Event::Advertisements(heard) = event {
                    for advertisement in &heard {
                        state.devices.record(advertisement, now);
                    }
                }
            }
        }
        let now = since_start();
        if now >= next_cleanup {
            bluetooth_state().devices.forget_old(now);
            next_cleanup = now + bluetooth::FORGET_AFTER;
        }
        if now >= next_history {
            if let Err(err) = save_sensor_history(last_history) {
                log(&format!("bluetooth: sensor history not saved: {err}"));
            }
            last_history = now;
            next_history = now + SENSOR_HISTORY_INTERVAL;
        }
    }
    // Stopped politely, although closing the device turns the radio off anyway.
    device.write_all(&bluetooth::command(bluetooth::LE_SET_SCAN_ENABLE, &[0x00, 0x00]))?;
    Ok(())
}

/// Describes the scan and the strongest devices, for the console.
fn bluetooth_report() -> String {
    let state = bluetooth_state();
    let now = since_start();
    let devices = state.devices.list();
    let mut text = format!(
        "bluetooth: {}, {}\n{} devices heard in the last {} s",
        if state.wanted { "on" } else { "off" },
        state.state,
        devices.len(),
        bluetooth::FORGET_AFTER.as_secs()
    );
    for device in devices.iter().take(BLUETOOTH_LIST_LIMIT) {
        text.push_str(&format!(
            "\n{} {:>4} dBm {:>4} s ago {}{}",
            bluetooth::address_text(&device.address),
            device.rssi,
            now.saturating_sub(device.last_seen).as_secs(),
            if device.random { "random " } else { "" },
            device.label().unwrap_or(""),
        ));
    }
    let sensors = state.devices.sensors();
    if !sensors.is_empty() {
        text.push_str(&format!("\n{} sensors:", sensors.len()));
        for device in sensors {
            text.push_str(&format!(
                "\n{} {}",
                bluetooth::address_text(&device.address),
                web::sensor_summary(device, now)
            ));
        }
    }
    text
}

/// A label and a summary for each sensor, for the status page.
fn sensor_rows() -> Vec<(String, String)> {
    let state = bluetooth_state();
    let now = since_start();
    state
        .devices
        .sensors()
        .into_iter()
        .map(|device| {
            let address = bluetooth::address_text(&device.address);
            let label = match &device.name {
                Some(name) => format!("{name} {address}"),
                None => address,
            };
            (label, web::sensor_summary(device, now))
        })
        .collect()
}

/// Appends the latest values of each sensor heard since `since` to the history on
/// /data. One older file is kept, so this uses at most twice the limit.
fn save_sensor_history(since: Duration) -> io::Result<()> {
    if !crate::network::DATA_READY.load(Ordering::Acquire) {
        return Ok(());
    }
    let time = wall_clock_text();
    let lines: String = bluetooth_state()
        .devices
        .sensors()
        .into_iter()
        .filter_map(|device| {
            let (reading, updated) = device.sensor.as_ref()?;
            (*updated > since)
                .then(|| sensors::csv_line(&time, &bluetooth::address_text(&device.address), reading))
        })
        .collect();
    if lines.is_empty() {
        return Ok(());
    }
    if fs::metadata(SENSOR_HISTORY).is_ok_and(|meta| meta.len() >= SENSOR_HISTORY_LIMIT) {
        fs::rename(SENSOR_HISTORY, SENSOR_HISTORY_OLD)?;
    }
    let new = !Path::new(SENSOR_HISTORY).exists();
    let mut file = OpenOptions::new().create(true).append(true).mode(0o600).open(SENSOR_HISTORY)?;
    if new {
        file.write_all(sensors::CSV_HEADER.as_bytes())?;
    }
    file.write_all(lines.as_bytes())
}

/// The status line for the panel and the web page.
fn bluetooth_summary() -> String {
    let state = bluetooth_state();
    match state.state.as_str() {
        "scanning" => format!("scanning, {} heard", state.devices.list().len()),
        "" => "not started".to_string(),
        other => other.to_string(),
    }
}

/// The end of the persistent log, which has wall-clock times and earlier sessions, or
/// of this session's log if /data is not mounted.
fn log_tail() -> String {
    let path = if crate::network::DATA_READY.load(Ordering::Acquire) && Path::new(PERSISTENT_LOG).exists() {
        PERSISTENT_LOG
    } else {
        INIT_LOG
    };
    let read = || -> io::Result<String> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        let start = length.saturating_sub(WEB_LOG_BYTES);
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        // A read from the middle starts inside a line.
        Ok(match text.split_once('\n') {
            Some((_, rest)) if start > 0 => rest.to_string(),
            _ => text,
        })
    };
    read().unwrap_or_else(|err| format!("log not readable: {err}"))
}

/// Partitions made as /dev/NAME nodes, for the console and for mounting /system and
/// /data. Only `userdata` is written to, through the filesystem mounted on /data.
/// `EFS` holds the Wi-Fi MAC address and is mounted read-only. `nvdata` holds the
/// GPS calibration and the modem's NVRAM; `protect1` and `protect2` hold the modem's
/// protected records. The modem's start mounts all three read-write.
const EXPOSED_PARTITIONS: &[&str] = &["boot", "recovery", "system", "userdata", "EFS", "nvdata", "protect1", "protect2"];

static CONSOLE_READY: AtomicBool = AtomicBool::new(false);
/// Held for reading while a child is waited for, so that the reaper, which takes
/// it for writing, does not collect that child's exit status first.
static WAITED_CHILDREN: RwLock<()> = RwLock::new(());
/// Whether log lines are also appended to the persistent log on /data. Held while
/// writing a line, so that switching it on loses no line.
static PERSISTENT_LOG_ON: Mutex<bool> = Mutex::new(false);
/// When this process started. Watchdog times count from here, because the wall
/// clock jumps when SNTP sets it.
static STARTED: OnceLock<Instant> = OnceLock::new();
/// Each service's last heartbeat, as whole seconds since `STARTED` plus one, by
/// `Service::index`. Zero means not watched.
static HEARTBEATS: [AtomicU64; Service::COUNT] = [const { AtomicU64::new(0) }; Service::COUNT];
/// Started by the bootloader in charger mode, so only charging until the power key.
static CHARGING_ONLY: AtomicBool = AtomicBool::new(false);
/// Whether the backlight is on and the status page is drawn.
static SCREEN_ON: AtomicBool = AtomicBool::new(true);
/// When the screen last turned on, in milliseconds since `STARTED`.
static SCREEN_ON_AT: AtomicU64 = AtomicU64::new(0);
/// Whether the devices page has the proximity sensor on.
static PROXIMITY_ON: AtomicBool = AtomicBool::new(false);
/// The thread that draws the page, woken when the screen turns on.
static SCREEN_THREAD: OnceLock<thread::Thread> = OnceLock::new();
/// What the panel reacts to, taken by the screen thread, which is unparked for each.
static PANEL_INPUT: Mutex<VecDeque<PanelInput>> = Mutex::new(VecDeque::new());
/// Slow work for the panel, set once its worker runs.
static PANEL_REQUESTS: OnceLock<mpsc::Sender<Request>> = OnceLock::new();

enum PanelInput {
    /// The first finger's position, or `None` once no finger touches the screen.
    Touch(Option<(i32, i32)>),
    Networks(Vec<crate::wifi::Network>),
    Message(String),
    /// A photo for the camera page.
    Photo(crate::photo::Rgb),
    /// The live view with this number has a new frame waiting, or ended and why.
    LiveFrame(u32),
    LiveEnded(u32, String),
    /// What the console's shell wrote, and that it ended.
    TerminalOutput(Vec<u8>),
    TerminalEnded,
    /// An accelerometer reading for the level page, or that reading failed and why.
    Acceleration(crate::level::Reading),
    LevelEnded(String),
    /// A key besides power was pressed.
    Key(u16),
    /// Readings for the devices page.
    Devices(crate::devices::Snapshot),
    /// The radio's state after a command.
    Radio(crate::fm::Status),
    /// The GPS receiver's latest report.
    Gps(crate::gps::Status),
    /// A picture the GPU drew.
    GpuImage(crate::photo::Rgb),
    /// How the phone takes its power, once read or set.
    Supply(crate::supply::Mode),
    /// Whether a touch wakes the screen, once read or set.
    TouchWake(bool),
    /// The lock screen's passcode, once read or set.
    Passcode(Option<String>),
    /// The brightness and screen timeout, once read or set.
    Display { brightness: u8, timeout: u32 },
    /// The photos kept, newest first, with their thumbnails.
    Gallery(Vec<(String, Option<crate::photo::Rgb>)>),
    /// A kept photo's preview, or why it could not be read.
    Preview(String, Result<crate::photo::Rgb, String>),
    /// A folder's entries, or why it could not be listed.
    Folder(String, Result<Vec<crate::files::Entry>, String>),
    /// The start of a file as lines, with its size.
    FileText(String, Result<(Vec<String>, u64), String>),
}

/// The shell of the panel's console, on a pseudo-terminal. From amazing-a32-os 07fa8f1.
struct ConsoleShell {
    master: File,
    child: std::process::Child,
}

impl ConsoleShell {
    /// Starts Alpine's shell, with a thread passing its output to the panel.
    fn start(columns: usize, rows: usize) -> io::Result<Self> {
        let (master, child) = crate::alpine::start_shell(columns, rows)?;
        let mut output = master.try_clone()?;
        log(&format!("panel: console shell started as {}", child.id()));
        thread::Builder::new().name("console-shell".into()).spawn(move || {
            let mut buffer = [0u8; 4096];
            // Reading fails with EIO once the shell and everything it started end.
            while let Ok(length @ 1..) = output.read(&mut buffer) {
                send_to_panel(PanelInput::TerminalOutput(buffer[..length].to_vec()));
            }
            send_to_panel(PanelInput::TerminalEnded);
        })?;
        Ok(ConsoleShell { master, child })
    }
}

/// Acts on the console page's requests: they need the shell at once, so they are
/// not queued behind slow work. Nothing typed is logged.
fn console_request(shell: &mut Option<ConsoleShell>, panel: &mut Ui, request: Request) {
    if shell.is_none() {
        let (columns, rows) = panel.terminal_dimensions();
        match ConsoleShell::start(columns, rows) {
            Ok(started) => *shell = Some(started),
            Err(err) => {
                log(&format!("panel: console shell not started: {err}"));
                panel.terminal_note(&format!("[the shell did not start: {err}]"));
                return;
            }
        }
    }
    let Some(running) = shell else { return };
    let result = match request {
        Request::TerminalSize { columns, rows } => crate::alpine::set_terminal_size(&running.master, columns, rows),
        Request::TerminalInput(bytes) => running.master.write_all(&bytes),
        _ => Ok(()),
    };
    // A shell that just ended is reported by its output thread.
    if let Err(err) = result {
        log(&format!("panel: console write failed: {err}"));
    }
}

/// Live video on the panel ends after this long; LIVE starts it again. Frames keep
/// the screen on, so this is also how long it stays on without a touch.
const PANEL_LIVE_LIMIT: Duration = Duration::from_secs(3 * 60);

/// Reads the accelerometer for the level page. The sensor is on only while this runs.
struct LevelReader {
    stop: Arc<AtomicBool>,
    thread: thread::JoinHandle<()>,
}

impl LevelReader {
    fn start() -> io::Result<Self> {
        let input = find_input_dir(ACCEL_NAME)?;
        fs::write(input.join("poll_delay"), ACCEL_DELAY_NS)?;
        fs::write(input.join("enable"), "1")?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let spawned = thread::Builder::new().spawn(move || {
            while !stopping.load(Ordering::Acquire) {
                let reading = fs::read_to_string(ACCEL_RAW).and_then(|text| {
                    crate::level::Reading::parse(&text).ok_or_else(|| io::Error::other(format!("bad reading: {}", text.trim())))
                });
                match reading {
                    Ok(reading) => send_to_panel(PanelInput::Acceleration(reading)),
                    Err(err) => {
                        log(&format!("level: accelerometer failed: {err}"));
                        send_to_panel(PanelInput::LevelEnded(format!("Sensor failed: {err}")));
                        break;
                    }
                }
                thread::sleep(ACCEL_INTERVAL);
            }
            if let Err(err) = fs::write(input.join("enable"), "0") {
                log(&format!("level: accelerometer off failed: {err}"));
            }
        });
        match spawned {
            Ok(thread) => Ok(LevelReader { stop, thread }),
            Err(err) => {
                let _ = fs::write(find_input_dir(ACCEL_NAME)?.join("enable"), "0");
                Err(err)
            }
        }
    }

    /// Stops reading and waits for the sensor to be off, at most one interval.
    fn stop(self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.thread.join();
    }
}

/// Starts or stops the level's reader.
fn level_request(reader: &mut Option<LevelReader>, panel: &mut Ui, on: bool) {
    if let Some(running) = reader.take() {
        running.stop();
    }
    if on {
        match LevelReader::start() {
            Ok(running) => *reader = Some(running),
            Err(err) => {
                log(&format!("level: accelerometer failed: {err}"));
                panel.level_ended(format!("Sensor failed: {err}"));
            }
        }
    }
}

/// Reads the proximity sensor, the jack and the card for the devices page. The
/// sensor is on only while this runs.
struct DevicesReader {
    stop: Arc<AtomicBool>,
    thread: thread::JoinHandle<()>,
}

const DEVICES_INTERVAL: Duration = Duration::from_millis(250);

impl DevicesReader {
    fn start() -> Self {
        let proximity = crate::devices::set_proximity(true);
        if let Err(err) = &proximity {
            log(&format!("devices: proximity sensor failed: {err}"));
        }
        PROXIMITY_ON.store(proximity.is_ok(), Ordering::Release);
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let proximity_on = proximity.is_ok();
        let thread = thread::spawn(move || {
            while !stopping.load(Ordering::Acquire) {
                send_to_panel(PanelInput::Devices(crate::devices::snapshot(proximity_on)));
                thread::sleep(DEVICES_INTERVAL);
            }
        });
        DevicesReader { stop, thread }
    }

    fn stop(self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.thread.join();
        if PROXIMITY_ON.swap(false, Ordering::AcqRel) {
            if let Err(err) = crate::devices::set_proximity(false) {
                log(&format!("devices: proximity sensor off failed: {err}"));
            }
        }
    }
}

/// What the panel loop owns besides the panel: the things its pages start.
#[derive(Default)]
struct PanelWork {
    live: Option<LiveView>,
    live_count: u32,
    shell: Option<ConsoleShell>,
    level: Option<LevelReader>,
    devices: Option<DevicesReader>,
}

impl PanelWork {
    /// Acts on a request from the panel: at once for what the loop owns, else on
    /// the worker thread.
    fn route(&mut self, panel: &mut Ui, request: Request) {
        match request {
            Request::Live(_) | Request::StopLive => live_request(&mut self.live, &mut self.live_count, panel, request),
            Request::Level(on) => level_request(&mut self.level, panel, on),
            Request::Devices(on) => self.set_devices(on),
            Request::TerminalSize { .. } | Request::TerminalInput(_) => console_request(&mut self.shell, panel, request),
            // A slider sends these as it moves, so they are applied here at once;
            // only keeping them, when it is let go, waits for the worker.
            Request::Display { brightness, timeout, save: false } => apply_display(brightness, timeout),
            Request::ScreenOff => set_screen(false),
            // Reading files and photos must not wait behind a photo or a scan, and
            // a slow file must not hold up the worker, so each gets a thread.
            request @ (Request::Gallery | Request::ShowPhoto(_) | Request::ListFolder(_) | Request::ReadFile(_)) => {
                if let Err(err) = thread::Builder::new().name("panel-files".into()).spawn(move || files_request(request)) {
                    panel.set_message(format!("Failed: {err}"));
                }
            }
            request => match PANEL_REQUESTS.get() {
                Some(requests) => {
                    let _ = requests.send(request);
                }
                None => panel.set_message("Not available".to_string()),
            },
        }
    }

    fn set_devices(&mut self, on: bool) {
        if let Some(running) = self.devices.take() {
            running.stop();
        }
        if on {
            self.devices = Some(DevicesReader::start());
        }
    }
}

/// Live video on the camera page. Its thread leaves only the newest frame in
/// `frame`, so a slow panel skips frames instead of falling behind.
struct LiveView {
    number: u32,
    stop: Arc<AtomicBool>,
    frame: Arc<Mutex<Option<crate::photo::Rgb>>>,
    thread: thread::JoinHandle<()>,
    started: Instant,
    /// Frames the panel took from `frame` and drew.
    shown: u32,
}

impl LiveView {
    fn start(name: &'static str, number: u32) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let frame = Arc::new(Mutex::new(None));
        let (stopping, slot) = (stop.clone(), frame.clone());
        let thread = thread::Builder::new().spawn(move || {
            let Some(camera) = camera::by_name(name) else { return };
            log(&format!("camera: {name} live view on the panel"));
            let result = camera::live(camera, PANEL_LIVE_LIMIT, |image| {
                if stopping.load(Ordering::Acquire) {
                    return Err(io::Error::from(io::ErrorKind::Interrupted));
                }
                let mut waiting = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                // Only an empty slot needs telling the panel; otherwise it is told already.
                if waiting.replace(image).is_none() {
                    drop(waiting);
                    send_to_panel(PanelInput::LiveFrame(number));
                }
                Ok(())
            });
            let message = match result {
                Ok(summary) => {
                    let seconds = summary.elapsed.as_secs_f32().max(0.001);
                    log(&format!(
                        "camera: {name} panel live view ended: {} frames {}x{} in {:.0} s ({:.1} fps), \
                         {} sensor frames passed over; shutter {} gain {:.2}x",
                        summary.sent,
                        summary.width,
                        summary.height,
                        seconds,
                        summary.sent as f32 / seconds,
                        summary.skipped,
                        summary.exposure.shutter,
                        summary.exposure.gain as f32 / crate::photo::UNIT_GAIN as f32,
                    ));
                    format!("Live video ended after {} min", PANEL_LIVE_LIMIT.as_secs() / 60)
                }
                Err(err) => {
                    log(&format!("camera: {name} panel live view failed: {err}"));
                    format!("Live video failed: {err}")
                }
            };
            // Ignored by the panel once this view was stopped or replaced.
            send_to_panel(PanelInput::LiveEnded(number, message));
        })?;
        Ok(LiveView { number, stop, frame, thread, started: Instant::now(), shown: 0 })
    }

    /// Stops the view and waits for the camera to be free, which takes up to a
    /// frame and closing the camera, so that another view can start at once.
    fn stop(self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.thread.join();
        let seconds = self.started.elapsed().as_secs_f32().max(0.001);
        log(&format!("panel: live view showed {} frames ({:.1} fps)", self.shown, self.shown as f32 / seconds));
    }
}

/// Acts on the camera page's live video requests, which the panel loop handles
/// itself because the view runs until stopped.
fn live_request(live: &mut Option<LiveView>, count: &mut u32, panel: &mut Ui, request: Request) {
    if let Some(view) = live.take() {
        view.stop();
    }
    if let Request::Live(name) = request {
        if CHARGING_ONLY.load(Ordering::Acquire) {
            panel.live_ended("Live video failed: not available in charger mode".to_string());
            return;
        }
        *count = count.wrapping_add(1);
        match LiveView::start(name, *count) {
            Ok(view) => *live = Some(view),
            Err(err) => panel.live_ended(format!("Live video failed: {err}")),
        }
    }
}

/// Hands input to the panel and wakes it.
fn send_to_panel(input: PanelInput) {
    PANEL_INPUT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push_back(input);
    if let Some(screen) = SCREEN_THREAD.get() {
        screen.unpark();
    }
}

/// Boots userspace. Never returns.
pub fn run() -> ! {
    STARTED.get_or_init(Instant::now);
    // The hook never returns, which stops panic=abort from killing PID 1.
    std::panic::set_hook(Box::new(|info| {
        let stable = STABLE_UPTIME_TEST.and_then(|text| text.parse().ok()).map_or(STABLE_UPTIME, Duration::from_secs);
        if watchdog::panic_restarts_normally(since_start(), stable) {
            restart(&format!("panic: {info}"))
        } else {
            fail_safe(&format!("panic: {info}"))
        }
    }));

    // Failures are collected because `/dev/kmsg` does not exist until the device
    // nodes below have been created.
    let mut errors = Vec::new();
    for &(fstype, target) in MOUNTS {
        if let Err(err) = mount_fs(fstype, target) {
            errors.push(format!("mount {target} failed: {err}"));
        }
    }
    for &(path, major, minor, perm) in DEVICES {
        if let Err(err) = make_device(path, S_IFCHR | perm, major, minor) {
            errors.push(format!("mknod {path} failed: {err}"));
        }
    }
    // SAFETY: the pointer and length describe a valid byte string.
    if unsafe { sethostname(HOSTNAME.as_ptr().cast(), HOSTNAME.len()) } != 0 {
        errors.push(format!("hostname failed: {}", io::Error::last_os_error()));
    }
    // SAFETY: this klogctl action does not use the buffer argument.
    if unsafe { klogctl(SYSLOG_ACTION_CONSOLE_LEVEL, ptr::null_mut(), CONSOLE_LOG_LEVEL) } < 0 {
        errors.push(format!("console log level failed: {}", io::Error::last_os_error()));
    }
    if let Err(err) = make_partition_devices() {
        errors.push(format!("partition devices failed: {err}"));
    }
    if let Err(err) = mount_system() {
        errors.push(format!("mount {SYSTEM_DIR} failed: {err}"));
    }
    match write_property_area() {
        Ok(()) => {
            thread::spawn(property_service);
        }
        Err(err) => errors.push(format!("property area failed: {err}")),
    }
    if let Err(err) = prepare_etc() {
        errors.push(format!("/etc failed: {err}"));
    }
    if let Err(err) = make_logger_devices() {
        errors.push(format!("logger devices failed: {err}"));
    }

    log("starting");
    for error in &errors {
        log(error);
    }
    log(&crate::probe::report());
    match fs::read_to_string(AED_REBOOT_REASON) {
        Ok(text) => log(&format!("previous reset: {}", watchdog::previous_reset(&text))),
        Err(err) => log(&format!("previous reset: {err}")),
    }
    if let Some(fault) = FAULT {
        log(&format!("watchdog: test image with fault {fault}, do not leave it flashed"));
    }
    let charging_only = fs::read_to_string(CMDLINE).is_ok_and(|text| charger::is_charger_boot(&text));
    if charging_only {
        // Looks off and only charges. The console stays, as the way back to Download mode.
        log("charger mode: charging page, no Wi-Fi or SSH; hold the power key to start");
        CHARGING_ONLY.store(true, Ordering::Release);
    }

    if let Err(err) = thread::Builder::new().spawn(serial_console) {
        fail_safe(&format!("console thread failed: {err}"));
    }
    if let Err(err) = thread::Builder::new().spawn(console_deadline) {
        log(&format!("console deadline thread failed: {err}"));
    }
    if charging_only {
        if let Err(err) = thread::Builder::new().spawn(charger_service) {
            log(&format!("charger thread failed: {err}"));
        }
    } else {
        if let Err(err) = thread::Builder::new().spawn(crate::alpine::ssh_service) {
            log(&format!("ssh thread failed: {err}"));
        }
        if let Err(err) = thread::Builder::new().spawn(crate::alpine::mdns_service) {
            log(&format!("mdns thread failed: {err}"));
        }
    }
    // A display failure leaves the console usable.
    if let Err(err) = thread::Builder::new().spawn(status_screen) {
        log(&format!("screen thread failed: {err}"));
    }
    if let Err(err) = thread::Builder::new().spawn(power_service) {
        log(&format!("power thread failed: {err}"));
    }
    // In charger mode too, because charging warms the battery.
    if let Err(err) = thread::Builder::new().spawn(thermal_service) {
        log(&format!("thermal thread failed: {err}"));
    }
    if let Err(err) = thread::Builder::new().spawn(power_key) {
        log(&format!("power key thread failed: {err}"));
    }
    // Charger mode shows no status page, so it does not read touches.
    if !charging_only {
        for (name, node) in [("gpio_keys", "/dev/input-gpio-keys"), ("ACCDET", "/dev/input-accdet")] {
            if let Err(err) = thread::Builder::new().spawn(move || key_service(name, node)) {
                log(&format!("keys: {name} thread failed: {err}"));
            }
        }
        if let Err(err) = thread::Builder::new().spawn(crate::devices::card_service) {
            log(&format!("sdcard thread failed: {err}"));
        }
        if let Err(err) = thread::Builder::new().spawn(touch_service) {
            log(&format!("touch thread failed: {err}"));
        }
    }
    // On its own thread, because e2fsck and the Wi-Fi start take long and must not
    // hold up the rest.
    if let Err(err) = thread::Builder::new().spawn(storage_and_network) {
        log(&format!("storage thread failed: {err}"));
    }
    if let Err(err) = thread::Builder::new().spawn(watchdog_service) {
        log(&format!("watchdog thread failed: {err}"));
    }
    log("boot complete");
    match FAULT {
        Some("panic") => panic!("injected fault"),
        Some("late-panic") => {
            let _ = thread::Builder::new().spawn(|| {
                thread::sleep(Duration::from_secs(90));
                panic!("injected late fault");
            });
        }
        _ => {}
    }
    reap_forever()
}

fn since_start() -> Duration {
    STARTED.get_or_init(Instant::now).elapsed()
}

/// Tells the watchdog that a service's loop went round.
pub(crate) fn heartbeat(service: Service) {
    HEARTBEATS[service.index()].store(since_start().as_secs() + 1, Ordering::Release);
}

/// Stops watching a service that ended on purpose, such as a missing display.
pub(crate) fn retire(service: Service) {
    HEARTBEATS[service.index()].store(0, Ordering::Release);
}

/// Restarts the phone when a service stops or the saved network stays lost. This
/// must not wait on anything a stuck service may hold.
fn watchdog_service() {
    let first_limit =
        NETWORK_LIMIT_TEST.and_then(|text| text.parse().ok()).map_or(watchdog::NETWORK_LOST_LIMIT, Duration::from_secs);
    let mut network = NetworkWatch::default();
    // Read once /data is mounted. Before that no network can be saved.
    let mut network_restarts: Option<u32> = None;
    loop {
        thread::sleep(WATCHDOG_CHECK);
        let now = since_start();
        let beats = std::array::from_fn(|index| match HEARTBEATS[index].load(Ordering::Acquire) {
            0 => None,
            seconds => Some(Duration::from_secs(seconds - 1)),
        });
        if let Some((service, silent)) = watchdog::stalled(&beats, now) {
            restart(&format!("{} made no progress for {} s", service.name(), silent.as_secs()));
        }

        // In charger mode there is no network to lose.
        if !crate::network::DATA_READY.load(Ordering::Acquire) || CHARGING_ONLY.load(Ordering::Acquire) {
            continue;
        }
        let restarts = *network_restarts.get_or_insert_with(|| {
            fs::read_to_string(NETWORK_RESTARTS).ok().and_then(|text| text.trim().parse().ok()).unwrap_or(0)
        });
        let saved = crate::network::has_saved_network();
        // Busy, such as during a DHCP exchange: try again next round.
        let Some(working) = crate::network::working() else {
            continue;
        };
        if working && restarts > 0 {
            match fs::remove_file(NETWORK_RESTARTS) {
                Ok(()) => log("watchdog: the network works again"),
                Err(err) => log(&format!("watchdog: restart count not cleared: {err}")),
            }
            network_restarts = Some(0);
        }
        let limit = watchdog::network_lost_limit(first_limit, restarts);
        if network.update(now, saved, working, limit) {
            let count = format!("{}\n", restarts + 1);
            let finished = within(RESTART_SYNC_WAIT, move || {
                if let Err(err) = write_private_file(NETWORK_RESTARTS, &count) {
                    log(&format!("watchdog: restart count not saved: {err}"));
                }
            });
            if !finished {
                log_without_waiting("watchdog: saving the restart count did not finish");
            }
            restart(&format!(
                "the saved network did not work for {} s, restart {} in a row for this",
                limit.as_secs(),
                restarts + 1
            ));
        }
    }
}

/// Restarts normally, for a fault a restart may repair. Never returns.
fn restart(reason: &str) -> ! {
    log_without_waiting(&format!("watchdog: restarting: {reason}"));
    let synced = within(RESTART_SYNC_WAIT, || {
        // SAFETY: `sync` takes no arguments and has no memory safety requirements.
        unsafe { sync() }
    });
    if !synced {
        log_without_waiting("watchdog: cached writes did not finish, restarting anyway");
    }
    // SAFETY: this reboot command takes no pointer arguments.
    unsafe { syscall(SYS_REBOOT, REBOOT_MAGIC1, REBOOT_MAGIC2, REBOOT_CMD_RESTART, 0) };
    log_without_waiting(&format!("watchdog: restart failed: {}, trying sysrq", io::Error::last_os_error()));
    if let Err(err) = fs::write(SYSRQ_TRIGGER, "b") {
        log_without_waiting(&format!("watchdog: sysrq failed: {err}"));
    }
    park()
}

/// Runs `work` on its own thread and waits for it at most `limit`, for work that a
/// stuck eMMC can hold up. Returns whether it finished. Unfinished work goes on in
/// the background.
fn within(limit: Duration, work: impl FnOnce() + Send + 'static) -> bool {
    let (done, finished) = mpsc::channel();
    let started = thread::Builder::new().spawn(move || {
        work();
        let _ = done.send(());
    });
    started.is_ok() && finished.recv_timeout(limit).is_ok()
}

fn serial_console() {
    if let Err(err) = usb::enable_serial(Path::new(usb::ANDROID_USB)) {
        fail_safe(&format!("usb gadget failed: {err}"));
    }
    let Some((major, minor)) = wait_for_serial_device() else {
        fail_safe("usb serial device did not appear");
    };
    if let Err(err) = make_device(SERIAL_DEVICE, S_IFCHR | 0o600, major, minor) {
        fail_safe(&format!("mknod {SERIAL_DEVICE} failed: {err}"));
    }
    CONSOLE_READY.store(true, Ordering::Release);
    let state = fs::read_to_string(usb::STATE).unwrap_or_default();
    log(&format!("usb serial console ready, usb state {}", state.trim()));

    // Open and read fail while no host is attached, and input ends on
    // disconnect, so keep retrying for the lifetime of the system.
    loop {
        if let Err(err) = serve_shell() {
            log(&format!("console session ended: {err}"));
        }
        thread::sleep(Duration::from_secs(1));
    }
}

fn wait_for_serial_device() -> Option<(u32, u32)> {
    for _ in 0..SERIAL_WAIT_SECONDS {
        if let Ok(text) = fs::read_to_string(usb::SERIAL_SYSFS_DEV) {
            return usb::parse_dev(&text);
        }
        thread::sleep(Duration::from_secs(1));
    }
    None
}

fn serve_shell() -> io::Result<()> {
    let port = OpenOptions::new().read(true).write(true).open(SERIAL_DEVICE)?;
    let reader = BufReader::new(File::try_clone(&port)?);
    shell::run(reader, port, &KernelPlatform)
}

fn status_screen() {
    let result = run_status_screen();
    retire(Service::Screen);
    if let Err(err) = result {
        log(&format!("screen: stopped: {err}"));
    }
}

fn run_status_screen() -> io::Result<()> {
    let dev = fs::read_to_string(FB_SYSFS_DEV)?;
    let (major, minor) = usb::parse_dev(&dev).ok_or_else(|| io::Error::other(format!("bad device number: {dev}")))?;
    fs::create_dir_all("/dev/graphics")?;
    make_device(FB_DEVICE, S_IFCHR | 0o600, major, minor)?;
    let mut framebuffer = Framebuffer::open(FB_DEVICE)?;
    if let Err(err) = framebuffer.unblank() {
        log(&format!("screen: unblank: {err}"));
    }
    if let Err(err) = fs::write(BACKLIGHT, BRIGHTNESS.load(Ordering::Acquire).to_string()) {
        log(&format!("screen: backlight: {err}"));
    }
    let format = framebuffer.format();
    log(&format!("screen: {}x{}, stride {}", format.width, format.height, format.stride));
    let mut canvas = Canvas::new(format);
    let _ = SCREEN_THREAD.set(thread::current());
    if !CHARGING_ONLY.load(Ordering::Acquire) {
        let (requests, pending) = mpsc::channel();
        match thread::Builder::new().spawn(move || panel_requests(pending)) {
            Ok(_) => {
                let _ = PANEL_REQUESTS.set(requests);
            }
            Err(err) => log(&format!("panel thread failed: {err}")),
        }
    }
    let mut frame = 0u32;
    let mut panel = Ui::default();
    // The phone starts on the lock screen, as after the screen turns off.
    panel.reset();
    let mut work = PanelWork::default();
    // Read every interval, not on each redraw for a touch, because it reads the log.
    let mut status: Option<(Instant, Status)> = None;
    let mut last_use = Instant::now();
    let mut was_on = SCREEN_ON.load(Ordering::Acquire);
    // A touch that wakes the screen must not also press a button under the finger.
    let mut waking = false;
    loop {
        let pass_started = Instant::now();
        heartbeat(Service::Screen);
        if FAULT == Some("stall") {
            log("screen: injected stall");
            park();
        }
        let charging_only = CHARGING_ONLY.load(Ordering::Acquire);
        if charging_only {
            let lit_for = since_start().saturating_sub(Duration::from_millis(SCREEN_ON_AT.load(Ordering::Acquire)));
            if SCREEN_ON.load(Ordering::Acquire) && lit_for > CHARGER_SCREEN_TIME {
                set_screen(false);
            }
        } else {
            let inputs: Vec<PanelInput> = PANEL_INPUT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).drain(..).collect();
            for input in inputs {
                match input {
                    // With waking by touch off, the dark screen ignores touches.
                    PanelInput::Touch(_) if !SCREEN_ON.load(Ordering::Acquire) && !TOUCH_WAKE.load(Ordering::Acquire) => {}
                    PanelInput::Touch(position) => {
                        last_use = Instant::now();
                        if !SCREEN_ON.load(Ordering::Acquire) {
                            set_screen(true);
                            was_on = true;
                            waking = true;
                        }
                        if waking {
                            waking = position.is_some();
                            continue;
                        }
                        if let Some(request) = panel.touch(position) {
                            work.route(&mut panel, request);
                        }
                        // Control Center's slider sets it too.
                        VOLUME.store(panel.volume(), Ordering::Release);
                    }
                    // Keys work with the screen off too, but only home wakes it. The
                    // touch keys are brushed by accident, so they do nothing in the dark.
                    PanelInput::Key(code)
                        if !SCREEN_ON.load(Ordering::Acquire)
                            && matches!(crate::devices::key_action(code), crate::devices::KeyAction::Back | crate::devices::KeyAction::Recent) => {}
                    PanelInput::Key(code) => {
                        let home = crate::devices::key_action(code) == crate::devices::KeyAction::Home;
                        if SCREEN_ON.load(Ordering::Acquire) || home {
                            last_use = Instant::now();
                        }
                        // HOME on the dark screen only wakes it, to the lock screen.
                        if home && !SCREEN_ON.load(Ordering::Acquire) {
                            set_screen(true);
                            was_on = true;
                            continue;
                        }
                        if let Some(request) = panel.key(code) {
                            work.route(&mut panel, request);
                        }
                        VOLUME.store(panel.volume(), Ordering::Release);
                    }
                    PanelInput::Radio(status) => panel.set_radio(status),
                    PanelInput::Gps(status) => panel.set_gps(status),
                    PanelInput::Supply(mode) => panel.set_supply(mode),
                    PanelInput::TouchWake(on) => panel.set_touch_wake(on),
                    PanelInput::Passcode(code) => panel.set_passcode(code),
                    PanelInput::Display { brightness, timeout } => panel.set_display(brightness, timeout),
                    PanelInput::Gallery(photos) => panel.set_gallery(photos),
                    PanelInput::Preview(name, preview) => panel.set_preview(&name, preview),
                    PanelInput::Folder(folder, entries) => panel.set_folder(&folder, entries),
                    PanelInput::FileText(path, lines) => panel.set_file(&path, lines),
                    PanelInput::GpuImage(image) => {
                        last_use = Instant::now();
                        panel.set_gpu_image(image);
                    }
                    PanelInput::Devices(snapshot) => {
                        if work.devices.is_some() {
                            panel.set_devices(snapshot);
                        }
                    }
                    PanelInput::Networks(networks) => panel.set_networks(networks),
                    PanelInput::Message(message) => {
                        last_use = Instant::now();
                        panel.set_message(message);
                    }
                    PanelInput::Photo(image) => {
                        last_use = Instant::now();
                        panel.set_photo(&image);
                    }
                    // Output does not keep the screen on: a program like `top` would
                    // never let it turn off.
                    PanelInput::TerminalOutput(bytes) => panel.terminal_output(&bytes),
                    PanelInput::TerminalEnded => {
                        if let Some(mut ended) = work.shell.take() {
                            // The reaper may have collected it first.
                            let status = with_child_waited(|| ended.child.wait())
                                .map_or_else(|_| "exited".to_string(), |status| status.to_string());
                            log(&format!("panel: console shell ended: {status}"));
                            panel.terminal_note(&format!("[the shell ended: {status}; type to start a new one]"));
                        }
                    }
                    // Watching the level, like watching live video, keeps the screen on.
                    PanelInput::Acceleration(reading) => {
                        if work.level.is_some() {
                            last_use = Instant::now();
                            panel.set_reading(reading);
                        }
                    }
                    PanelInput::LevelEnded(message) => {
                        if let Some(ended) = work.level.take() {
                            ended.stop();
                            panel.level_ended(message);
                        }
                    }
                    // Frames from a view already stopped or replaced are dropped.
                    PanelInput::LiveFrame(number) => {
                        let Some(view) = work.live.as_mut().filter(|view| view.number == number) else { continue };
                        let image = view.frame.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
                        if let Some(image) = image {
                            last_use = Instant::now();
                            panel.show_live(image);
                            view.shown += 1;
                        }
                    }
                    PanelInput::LiveEnded(number, message) => {
                        if work.live.as_ref().is_some_and(|view| view.number == number) {
                            work.route(&mut panel, Request::StopLive);
                            last_use = Instant::now();
                            panel.live_ended(message);
                        }
                    }
                }
            }
            let on = SCREEN_ON.load(Ordering::Acquire);
            if on && !was_on {
                // Turned on by the power key or the console.
                last_use = Instant::now();
            }
            if panel.keeps_screen_on() {
                last_use = Instant::now();
            }
            if on && last_use.elapsed() >= screen_timeout() {
                set_screen(false);
            }
            if !SCREEN_ON.load(Ordering::Acquire) && was_on {
                // Nothing typed stays on the panel, and live video stops.
                panel.reset();
                work.route(&mut panel, Request::StopLive);
                work.route(&mut panel, Request::Level(false));
                work.route(&mut panel, Request::Devices(false));
            }
            was_on = SCREEN_ON.load(Ordering::Acquire);
        }
        // Nothing is drawn while the backlight is off. Turning it on wakes this
        // thread, so the page is fresh at once.
        if SCREEN_ON.load(Ordering::Acquire) {
            if charging_only {
                frame = frame.wrapping_add(1);
                screen::draw_charging(&mut canvas, format.width, format.height, &read_charging(frame));
            } else {
                if status.as_ref().is_none_or(|(read_at, _)| read_at.elapsed() >= SCREEN_INTERVAL) {
                    let read = read_status();
                    panel.note_status(&read);
                    status = Some((Instant::now(), read));
                }
                if let Some((_, status)) = &status {
                    panel.render(&mut canvas, status);
                }
            }
            framebuffer.present(canvas.pixels())?;
        }
        if charging_only {
            thread::park_timeout(CHARGER_FRAME);
        } else {
            // Input during this pause wakes the next park at once, so none is left
            // waiting, and a moving finger or live video redraws at most once per
            // TOUCH_FRAME. The time spent drawing counts toward it.
            thread::sleep(TOUCH_FRAME.saturating_sub(pass_started.elapsed()));
            let next = match &status {
                Some((read_at, _)) if SCREEN_ON.load(Ordering::Acquire) => SCREEN_INTERVAL
                    .saturating_sub(read_at.elapsed())
                    .min(screen_timeout().saturating_sub(last_use.elapsed())),
                // Off, or nothing read yet: turning the screen on wakes this thread.
                _ => SCREEN_INTERVAL,
            };
            thread::park_timeout(next);
        }
    }
}

/// Reads photos and files for the panel, on a thread of its own.
fn files_request(request: Request) {
    let text = |err: io::Error| err.to_string();
    match request {
        Request::Gallery => {
            let names = crate::gallery::list().unwrap_or_else(|err| {
                log(&format!("photos: not listed: {err}"));
                Vec::new()
            });
            let photos = names
                .into_iter()
                .map(|name| {
                    let thumb = crate::gallery::thumbnail(&name).ok();
                    (name, thumb)
                })
                .collect();
            send_to_panel(PanelInput::Gallery(photos));
        }
        Request::ShowPhoto(name) => {
            let preview = crate::gallery::preview(&name).map_err(text);
            send_to_panel(PanelInput::Preview(name, preview));
        }
        Request::ListFolder(folder) => {
            let entries = crate::files::list(&folder).map_err(text);
            send_to_panel(PanelInput::Folder(folder, entries));
        }
        Request::ReadFile(path) => {
            let lines = crate::files::read_start(&path)
                .map(|(bytes, size)| (crate::files::view_lines(&bytes, crate::ui::VIEW_COLUMNS), size))
                .map_err(text);
            send_to_panel(PanelInput::FileText(path, lines));
        }
        _ => {}
    }
}

/// Does the panel's slow work, one request at a time, so the screen keeps responding.
fn panel_requests(requests: mpsc::Receiver<Request>) {
    let say = |text: String| send_to_panel(PanelInput::Message(text));
    for request in requests {
        match request {
            Request::Restart => {
                log("panel: restarting");
                let err = KernelPlatform.reboot(None);
                say(format!("Restart failed: {err}"));
            }
            Request::PowerOff => {
                log("panel: powering off");
                let err = KernelPlatform.power_off();
                say(format!("Power off failed: {err}"));
            }
            Request::Scan => match crate::network::scan() {
                Ok(networks) => {
                    say(format!("{} networks found", networks.len()));
                    send_to_panel(PanelInput::Networks(networks));
                }
                Err(err) => say(format!("Scan failed: {err}")),
            },
            // The passphrase goes no further than `network::join`, which does not log it.
            Request::Join(credentials) => {
                log("panel: joining a network");
                match crate::network::join(&credentials) {
                    Ok(_) => say(format!("Joined: {}", crate::network::address().unwrap_or_default())),
                    Err(err) => say(format!("Not joined: {err}")),
                }
            }
            // Handled by the panel loop, which owns the view; never sent here.
            Request::Live(_) | Request::StopLive => {}
            Request::Photo { camera, flash } => match take_photo(camera, flash) {
                Ok(photo) => {
                    let taken = format!("{:.1} s", photo.elapsed.as_secs_f32());
                    send_to_panel(PanelInput::Photo(photo.image.clone()));
                    say(save_photo(&photo).map_or_else(
                        |err| format!("Taken in {taken}, not kept: {err}"),
                        |_| format!("Kept in Photos, taken in {taken}"),
                    ));
                }
                Err(err) => say(format!("Photo failed: {err}")),
            },
            Request::Display { brightness, timeout, .. } => {
                if let Err(err) = set_display(Some(brightness), Some(timeout)) {
                    say(format!("Display: {err}"));
                }
            }
            Request::DeletePhoto(name) => match crate::gallery::delete(&name) {
                Ok(()) => {
                    log(&format!("photos: deleted {name}"));
                    say("Deleted".to_string());
                }
                Err(err) => say(format!("Not deleted: {err}")),
            },
            Request::DeleteFile(path) => {
                match crate::files::delete(&path) {
                    Ok(()) => {
                        log(&format!("files: deleted {path}"));
                        say(format!("Deleted {}", crate::files::file_name(&path)));
                    }
                    Err(err) => say(format!("Not deleted: {err}")),
                }
                let folder = crate::files::parent(&path).unwrap_or_else(|| "/".to_string());
                let entries = crate::files::list(&folder).map_err(|err| err.to_string());
                send_to_panel(PanelInput::Folder(folder, entries));
            }
            // Handled by the panel loop; never sent here.
            Request::TerminalSize { .. }
            | Request::TerminalInput(_)
            | Request::Level(_)
            | Request::Devices(_)
            | Request::ScreenOff
            | Request::Gallery
            | Request::ShowPhoto(_)
            | Request::ListFolder(_)
            | Request::ReadFile(_) => {}
            Request::Hardware(command) => match hardware_command(command) {
                Ok(text) => say(capitalize(&text)),
                Err(err) => say(format!("Failed: {err}")),
            },
            Request::Gpu(view) => match gpu_draw(view) {
                Ok((image, report)) => {
                    say(report.text());
                    send_to_panel(PanelInput::GpuImage(image));
                }
                Err(err) => say(format!("GPU: {err}")),
            },
            Request::Gps(command) => match gps_command(command) {
                Ok(status) => say(status.text()),
                Err(err) => say(format!("GPS: {err}")),
            },
            Request::Radio(command) => match radio_command(command) {
                Ok(status) => {
                    say(status.text());
                    send_to_panel(PanelInput::Radio(status));
                }
                Err(err) => say(format!("Radio: {err}")),
            },
            Request::Echo { headset_microphone, output, volume } => {
                let input = if headset_microphone { crate::audio::Input::Headset } else { crate::audio::Input::Main };
                match crate::audio::record(input, Duration::from_secs(3)) {
                    Ok(samples) => {
                        let (peak, _) = crate::audio::level(&samples);
                        say(format!("Playing back: peak {:.0} dB", crate::audio::decibels(peak)));
                        match crate::audio::play(output, volume, &samples) {
                            Ok(()) => say(format!("Heard {:.0} dB at the peak, from the {}", crate::audio::decibels(peak), input.name())),
                            Err(err) => say(format!("Playback failed: {err}")),
                        }
                    }
                    Err(err) => say(format!("Recording failed: {err}")),
                }
            }
            Request::TouchWake(on) => {
                if let Err(err) = set_touch_wake(Some(on)) {
                    say(format!("Touch: {err}"));
                }
            }
            Request::Passcode(code) => match set_passcode(Some(code.as_deref().unwrap_or("off"))) {
                Ok(text) => say(capitalize(&text)),
                Err(err) => say(format!("Passcode: {err}")),
            },
            Request::Supply(mode) => match set_supply(Some(mode)) {
                Ok(_) => say(format!("Supply: {}", mode.setting())),
                Err(err) => say(format!("Supply failed: {err}")),
            },
            Request::Bluetooth(on) => match KernelPlatform.bluetooth(Some(on)) {
                Ok(report) => say(report.lines().next().unwrap_or_default().to_string()),
                Err(err) => say(format!("Bluetooth failed: {err}")),
            },
            Request::Forget => {
                log("panel: forgetting the network");
                match crate::network::forget() {
                    Ok(_) => say("Network forgotten".to_string()),
                    Err(err) => say(format!("Forget failed: {err}")),
                }
            }
        }
    }
}

fn capitalize(text: &str) -> String {
    let mut characters = text.chars();
    characters.next().map_or_else(String::new, |first| first.to_uppercase().chain(characters).collect())
}

fn read_charging(frame: u32) -> screen::Charging {
    let read = |path: &str| fs::read_to_string(path).map(|text| text.trim().to_string()).unwrap_or_default();
    screen::Charging { percent: read(BATTERY_CAPACITY).parse().unwrap_or(0), state: read(BATTERY_STATUS), frame }
}

/// Turns the backlight on or off. The panel itself stays powered, as on the A32.
fn set_screen(on: bool) {
    if on {
        SCREEN_ON_AT.store(since_start().as_millis() as u64, Ordering::Release);
    }
    {
        // With the brightness changing on another thread, the level written last
        // must match SCREEN_ON.
        let _writing = BACKLIGHT_WRITE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        SCREEN_ON.store(on, Ordering::Release);
        let level = if on { BRIGHTNESS.load(Ordering::Acquire) } else { 0 };
        if let Err(err) = fs::write(BACKLIGHT, level.to_string()) {
            log(&format!("screen: backlight: {err}"));
        }
    }
    if let Some(screen) = SCREEN_THREAD.get() {
        screen.unpark();
    }
}

/// In charger mode, with a supply mode that keeps the phone running, starts the
/// phone as the power key would. Waits a little, so a start loop stays visible in
/// the log and the console can still be reached.
fn start_from_charger_mode() {
    log("charger mode: the supply mode starts the phone on USB power, restarting");
    thread::sleep(SUPPLY_START_DELAY);
    let err = KernelPlatform.reboot(None);
    log(&format!("restart failed: {err}"));
}

/// In charger mode, powers off once the charger is unplugged, because otherwise the
/// phone would run on its battery while looking off.
fn charger_service() {
    let mut unplug = charger::Unplug::default();
    loop {
        thread::sleep(CHARGER_CHECK);
        if unplug.update(charger_attached()) {
            log("charger mode: charger unplugged, powering off");
            let err = KernelPlatform.power_off();
            log(&format!("power off failed: {err}"));
        }
    }
}

fn charger_attached() -> bool {
    let read = |path: &str| fs::read_to_string(path).is_ok_and(|text| charger::online(&text));
    read(USB_ONLINE) || read(AC_ONLINE)
}

/// Logs the battery, and powers off cleanly on an empty battery, before the voltage
/// falls far enough to cut power in the middle of a write. Runs in charger mode too,
/// where it records the charge.
fn power_service() {
    let empty_percent = EMPTY_PERCENT_TEST.and_then(|text| text.parse().ok()).unwrap_or(battery::EMPTY_PERCENT);
    if EMPTY_PERCENT_TEST.is_some() {
        log(&format!("power: test image, empty at {empty_percent}%, do not leave it flashed"));
    }
    let mut monitor = battery::Monitor::default();
    let mut next_log = Duration::ZERO;
    let mut supply_loaded = false;
    // The charger state when the float voltage was last written, and when.
    let mut supply_applied: Option<(bool, Duration)> = None;
    loop {
        heartbeat(Service::Power);
        if !supply_loaded && crate::network::DATA_READY.load(Ordering::Acquire) {
            supply_loaded = true;
            let mode = load_supply();
            log(&format!("power: supply {}", mode.setting()));
            if mode.starts_on_power() && CHARGING_ONLY.load(Ordering::Acquire) {
                thread::spawn(start_from_charger_mode);
            }
        }
        let attached = charger_attached();
        let due = supply_applied.is_none_or(|(was_attached, at)| was_attached != attached || since_start() >= at + SUPPLY_REFRESH);
        // Before the setting is read, the driver's own voltage stands.
        if supply_loaded && due {
            supply_applied = Some((attached, since_start()));
            if let Err(err) = apply_supply(supply_mode()) {
                log(&format!("power: float voltage: {err}"));
            }
        }
        let empty_percent = supply_mode().trusts_percent().then_some(empty_percent);
        let reading = match fs::read_to_string(BATTERY_UEVENT) {
            Ok(text) => battery::Reading::parse(&text, charger_attached()),
            Err(err) => {
                log(&format!("power: {BATTERY_UEVENT}: {err}, stopped"));
                retire(Service::Power);
                return;
            }
        };
        if !reading.is_ready() {
            thread::sleep(POWER_CHECK_EARLY);
            continue;
        }
        let now = since_start();
        let events = monitor.update(&reading, empty_percent);
        if events.contains(&battery::Event::Empty) {
            log(&format!("power: battery empty, powering off: {}", reading.describe()));
            let err = KernelPlatform.power_off();
            log(&format!("power: power off failed: {err}"));
        } else if events.contains(&battery::Event::Changed) || now >= next_log {
            log(&format!("power: {}", reading.describe()));
            next_log = now + POWER_LOG_INTERVAL;
        }
        thread::sleep(POWER_CHECK);
    }
}

/// Finds a thermal zone by its type and returns millidegrees.
fn zone_temperature(wanted: &str) -> Option<i64> {
    for entry in fs::read_dir(THERMAL_ZONES).ok()?.flatten() {
        let path = entry.path();
        if fs::read_to_string(path.join("type")).is_ok_and(|name| name.trim() == wanted) {
            return fs::read_to_string(path.join("temp")).ok()?.trim().parse().ok();
        }
    }
    None
}

/// Slows the CPU when it is too hot, and as a last resort turns the phone off.
fn thermal_service() {
    let cap_at = CPU_CAP_TEST_DEGREES.and_then(|text| text.parse().ok()).unwrap_or(CPU_CAP_DEGREES);
    if CPU_CAP_TEST_DEGREES.is_some() {
        log(&format!("thermal: test image, CPU capped at {cap_at} C, do not leave it flashed"));
    }
    let mut policy = thermal::Policy::new(cap_at);
    // A limit left by a test or an earlier init would otherwise hold until a restart.
    if let Err(err) = fs::write(CPU_FREQUENCY_LIMIT, "0") {
        log(&format!("thermal: {CPU_FREQUENCY_LIMIT}: {err}"));
    }
    loop {
        heartbeat(Service::Thermal);
        let cpu = zone_temperature(CPU_ZONE);
        let battery = zone_temperature(BATTERY_ZONE);
        let temperatures = format!("cpu {} battery {}", thermal::describe(cpu), thermal::describe(battery));
        let result = match policy.decide(cpu, battery) {
            ThermalAction::None => Ok(()),
            ThermalAction::Cap => {
                log(&format!("thermal: capping the CPU at {CPU_CAPPED_KHZ} kHz, {temperatures}"));
                fs::write(CPU_FREQUENCY_LIMIT, CPU_CAPPED_KHZ)
            }
            ThermalAction::Release => {
                log(&format!("thermal: releasing the CPU, {temperatures}"));
                fs::write(CPU_FREQUENCY_LIMIT, "0")
            }
            ThermalAction::PowerOff => {
                log(&format!("thermal: too hot, powering off, {temperatures}"));
                Err(KernelPlatform.power_off())
            }
        };
        if let Err(err) = result {
            log(&format!("thermal: action failed: {err}"));
        }
        let _ = fs::write(THERMAL_STATE, format!("capped: {}
{temperatures}
", policy.is_capped()));
        thread::sleep(THERMAL_CHECK);
    }
}

/// Runs the power key. A failure leaves the console and the screen usable.
fn power_key() {
    if let Err(err) = run_power_key() {
        log(&format!("power key: stopped: {err}"));
    }
}

fn run_power_key() -> io::Result<()> {
    let (major, minor) = find_input_device(KEYPAD_NAME)?;
    make_device(KEYPAD_DEVICE, S_IFCHR | 0o600, major, minor)?;
    let mut device = File::open(KEYPAD_DEVICE)?;
    log("power key: ready");

    let start = Instant::now();
    let mut key = PowerKey::default();
    loop {
        let timeout = key.wait_limit(start.elapsed());
        let action = if wait_readable(&device, timeout)? {
            let mut raw = [0u8; EVENT_LEN];
            device.read_exact(&mut raw)?;
            // The keypad also has volume down and home.
            if let Some((code, true)) = input::key_event(&raw) {
                if code != input::KEY_POWER {
                    other_key(code);
                }
            }
            input::parse_event(&raw).and_then(|event| key.event(event, start.elapsed()))
        } else {
            key.tick(start.elapsed())
        };
        match action {
            Some(Action::ToggleScreen) => set_screen(!SCREEN_ON.load(Ordering::Acquire)),
            // As under Android, holding the key on a charging phone starts it.
            Some(Action::PowerOff) if CHARGING_ONLY.load(Ordering::Acquire) => {
                log("power key: leaving charger mode, restarting");
                let err = KernelPlatform.reboot(None);
                log(&format!("restart failed: {err}"));
            }
            Some(Action::PowerOff) => {
                log("power key: powering off");
                let err = KernelPlatform.power_off();
                log(&format!("power off failed: {err}"));
            }
            None => {}
        }
    }
}

/// The volume the panel shows, for sounds started from the console too.
static VOLUME: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(crate::audio::DEFAULT_VOLUME);

/// Draws a view with the GPU; one drawing at a time.
fn gpu_draw(view: usize) -> io::Result<(crate::photo::Rgb, crate::gpu::Report)> {
    static DRAWING: Mutex<()> = Mutex::new(());
    let _one = DRAWING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let view = crate::gpu::VIEWS.get(view).ok_or_else(|| io::Error::other("no such view"))?;
    crate::gpu::draw(view)
}

/// Runs a GPS command; while it runs, its reports reach the panel.
fn gps_command(command: crate::gps::Command) -> io::Result<crate::gps::Status> {
    let status = crate::gps::command(command, |status| send_to_panel(PanelInput::Gps(status)))?;
    send_to_panel(PanelInput::Gps(status.clone()));
    Ok(status)
}

/// Runs a radio command at the panel's volume, on the headset when one is in.
fn radio_command(command: crate::fm::Command) -> io::Result<crate::fm::Status> {
    let output = if crate::devices::headset().is_some() { crate::audio::Output::Headset } else { crate::audio::Output::Speaker };
    crate::fm::command(command, VOLUME.load(Ordering::Acquire), output)
}

/// Runs a hardware command from the console or the panel, and describes the result.
fn hardware_command(command: crate::devices::Command) -> io::Result<String> {
    use crate::audio;
    use crate::devices::{self, Command};
    match command {
        Command::Vibrate(ms) => devices::vibrate(ms).map(|()| format!("vibrating for {ms} ms")),
        Command::Torch { front, on } => devices::set_torch(front, on)
            .map(|()| format!("{} light {}", if front { "front" } else { "rear" }, if on { "on" } else { "off" })),
        Command::Proximity => {
            // On just for this reading, unless the devices page already has it on.
            let was_on = PROXIMITY_ON.load(Ordering::Acquire);
            if !was_on {
                devices::set_proximity(true)?;
                thread::sleep(Duration::from_millis(300));
            }
            let reading = devices::read_proximity();
            if !was_on {
                devices::set_proximity(false)?;
            }
            match reading {
                Some((raw, near)) => Ok(format!("proximity {raw}, {}", if near { "near" } else { "far" })),
                None => Err(io::Error::other("no reading")),
            }
        }
        Command::Card => Ok(format!("sdcard: {} (mounted on {})", devices::card().text(), devices::CARD_DIR)),
        Command::Play { output, volume, file } => {
            let samples = match &file {
                Some(path) => audio::parse_wav(&fs::read(path)?).map_err(io::Error::other)?,
                None => audio::chime(),
            };
            let started = Instant::now();
            audio::play(output, volume, &samples)?;
            log(&format!("sound: played {} s on the {}", samples.len() as u32 / audio::RATE, output.name()));
            Ok(format!("played {:.1} s on the {} at volume {volume}", started.elapsed().as_secs_f32(), output.name()))
        }
        Command::Record { seconds, path, headset } => {
            let input = if headset { audio::Input::Headset } else { audio::Input::Main };
            let samples = audio::record(input, Duration::from_secs(u64::from(seconds)))?;
            let mut file = OpenOptions::new().write(true).create_new(true).open(&path)?;
            file.write_all(&audio::wav(&samples))?;
            let (peak, rms) = audio::level(&samples);
            Ok(format!(
                "recorded {seconds} s from the {}: peak {:.0} dB, average {:.0} dB of full scale",
                input.name(),
                audio::decibels(peak),
                audio::decibels(rms)
            ))
        }
    }
}

/// A key besides power: logged, and passed to the panel.
fn other_key(code: u16) {
    log(&format!("key: {}", crate::devices::key_name(code).map_or_else(|| format!("code {code}"), str::to_string)));
    if !CHARGING_ONLY.load(Ordering::Acquire) {
        send_to_panel(PanelInput::Key(code));
    }
}

/// Reads the keys of another input device, such as `gpio_keys` (volume up and
/// home) or `ACCDET` (the headset's button). A failure leaves the rest running.
fn key_service(name: &'static str, node: &'static str) {
    let result = (|| -> io::Result<()> {
        let (major, minor) = find_input_device(name)?;
        make_device(node, S_IFCHR | 0o600, major, minor)?;
        let mut device = File::open(node)?;
        let mut buffer = [0u8; EVENT_LEN * 16];
        loop {
            let length = device.read(&mut buffer)?;
            if length == 0 || length % EVENT_LEN != 0 {
                return Err(io::Error::other(format!("read {length} bytes, not whole events")));
            }
            for raw in buffer[..length].as_chunks::<EVENT_LEN>().0 {
                if let Some((code, true)) = input::key_event(raw) {
                    other_key(code);
                }
            }
        }
    })();
    if let Err(err) = result {
        log(&format!("keys: {name} stopped: {err}"));
    }
}

/// Sends touches to the panel. A failure leaves the rest running.
fn touch_service() {
    if let Err(err) = run_touch() {
        log(&format!("touch: stopped: {err}"));
    }
    // A finger that was down must not stay pressed.
    send_to_panel(PanelInput::Touch(None));
}

fn run_touch() -> io::Result<()> {
    let started = Instant::now();
    let (major, minor) = loop {
        match find_input_device(TOUCH_NAME) {
            Ok(found) => break found,
            Err(err) if started.elapsed() >= TOUCH_SEARCH => return Err(err),
            Err(_) => thread::sleep(Duration::from_millis(500)),
        }
    };
    make_device(TOUCH_DEVICE, S_IFCHR | 0o600, major, minor)?;
    let mut device = File::open(TOUCH_DEVICE)?;
    log(&format!("touch: ready after {} ms", started.elapsed().as_millis()));

    let mut touch = Touch::default();
    let mut last = None;
    // The kernel returns whole events, as many as fit.
    let mut buffer = [0u8; EVENT_LEN * 64];
    loop {
        let length = device.read(&mut buffer)?;
        if length == 0 || length % EVENT_LEN != 0 {
            return Err(io::Error::other(format!("read {length} bytes, not whole events")));
        }
        for raw in buffer[..length].as_chunks::<EVENT_LEN>().0 {
            // The touch keys beside home come from the touch screen too.
            if let Some((code, true)) = input::key_event(raw) {
                other_key(code);
                continue;
            }
            // Each report is passed on, so that a tap shorter than a read is not lost.
            if let Some(fingers) = touch.event(raw) {
                let first = fingers.first().copied();
                if first != last {
                    last = first;
                    send_to_panel(PanelInput::Touch(first));
                }
            }
        }
    }
}

fn find_input_device(wanted: &str) -> io::Result<(u32, u32)> {
    for entry in fs::read_dir(SYS_INPUT)? {
        let path = entry?.path();
        let matches = fs::read_to_string(path.join("device/name")).is_ok_and(|name| name.trim() == wanted);
        // `inputN` entries also match, but only `eventN` entries have `dev`.
        if matches {
            if let Ok(dev) = fs::read_to_string(path.join("dev")) {
                return usb::parse_dev(&dev).ok_or_else(|| io::Error::other(format!("bad device number: {dev}")));
            }
        }
    }
    Err(io::Error::other(format!("{wanted} not found")))
}

/// The sysfs directory of the input device with this name, such as
/// `/sys/class/input/input4`, where its driver's settings are.
pub(crate) fn find_input_dir(wanted: &str) -> io::Result<std::path::PathBuf> {
    for entry in fs::read_dir(SYS_INPUT)? {
        let path = entry?.path();
        if fs::read_to_string(path.join("name")).is_ok_and(|name| name.trim() == wanted) {
            return Ok(path);
        }
    }
    Err(io::Error::other(format!("{wanted} not found")))
}

/// Returns whether `file` has data before the timeout. `None` waits forever.
fn wait_readable(file: &File, timeout: Option<Duration>) -> io::Result<bool> {
    let mut entry = PollFd { fd: file.as_raw_fd(), events: POLLIN, revents: 0 };
    // Round up, so that a long press is not reported a moment too early and
    // then polled again with a timeout of zero.
    let timeout_ms = timeout.map_or(-1, |limit| limit.as_millis() as c_int + 1);
    // SAFETY: `entry` is one valid pollfd for the duration of the call.
    let ready = unsafe { poll(&mut entry, 1, timeout_ms) };
    if ready < 0 {
        let err = io::Error::last_os_error();
        return if err.kind() == io::ErrorKind::Interrupted { Ok(false) } else { Err(err) };
    }
    Ok(ready > 0)
}

fn read_status() -> Status {
    let read = |path: &str| fs::read_to_string(path).map(|text| text.trim().to_string());
    let uptime = read("/proc/uptime").unwrap_or_default();
    let uptime_seconds = uptime.split('.').next().and_then(|whole| whole.parse().ok()).unwrap_or(0);
    let battery = match (read(BATTERY_CAPACITY), read(BATTERY_STATUS)) {
        (Ok(capacity), Ok(state)) => format!("{capacity}% {}", state.to_lowercase()),
        (Ok(capacity), Err(_)) => format!("{capacity}%"),
        (Err(err), _) => err.to_string(),
    };
    let mounted = read("/proc/mounts").is_ok_and(|mounts| mounts.lines().any(|line| line.split(' ').nth(1) == Some(DATA_DIR)));
    let log_text = fs::read_to_string(INIT_LOG).unwrap_or_default();
    let lines: Vec<&str> = log_text.lines().collect();
    let capacity = read(BATTERY_CAPACITY).ok().and_then(|text| text.parse().ok());
    let address = crate::network::address();
    Status {
        uptime_seconds,
        time: SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).ok().map(|elapsed| elapsed.as_secs()),
        battery_percent: capacity,
        // The driver says Charging whenever a charger is on, even while a limit
        // holds the battery and it slowly gives current: count only current in.
        charging: read(BATTERY_STATUS).is_ok_and(|state| state.eq_ignore_ascii_case("charging"))
            && read(BATTERY_CURRENT).ok().and_then(|text| text.parse::<i32>().ok()).is_some_and(|ma| ma > 0),
        charger: charger_attached(),
        charge_limit: match supply_mode() {
            supply::Mode::Limit(millivolts) => Some(millivolts),
            _ => None,
        },
        wifi_up: address.is_some(),
        battery,
        data: if mounted { "mounted" } else { "not mounted" }.into(),
        usb: read(usb::STATE).unwrap_or_else(|err| err.to_string()),
        wifi: read(crate::network::STATE_FILE).map_or_else(|_| "not started".to_string(), |state| match address {
            Some(address) => address,
            None => state,
        }),
        network: crate::network::saved_network_name().unwrap_or_else(|| "none saved".to_string()),
        ssh: if crate::alpine::ssh_running() { "running" } else { "off" }.into(),
        bluetooth: bluetooth_summary(),
        bluetooth_sensors: panel_sensor_lines(),
        bluetooth_nearby: bluetooth_state()
            .devices
            .list()
            .iter()
            .take(BLUETOOTH_PANEL_NEARBY)
            .map(|device| match device.label() {
                Some(label) => format!("{:>4}  {label}", device.rssi),
                None => format!("{:>4}  {}", device.rssi, bluetooth::address_text(&device.address)),
            })
            .collect(),
        log: lines[lines.len().saturating_sub(SCREEN_LOG_LINES)..].iter().map(|line| line.to_string()).collect(),
    }
}

/// For each sensor, a label line with the name or address, the battery and the age,
/// and a values line with the temperature and humidity. Short enough for the panel.
fn panel_sensor_lines() -> Vec<(String, String)> {
    let state = bluetooth_state();
    let now = since_start();
    state
        .devices
        .sensors()
        .into_iter()
        .filter_map(|device| {
            let (reading, updated) = device.sensor.as_ref()?;
            let address = bluetooth::address_text(&device.address);
            // The end of the address too, because two sensors of one model share a name.
            let mut label = match &device.name {
                Some(name) => format!("{name} {}", &address[9..]),
                None => address,
            };
            if let Some(battery) = reading.battery_percent {
                label.push_str(&format!("  BAT {battery}%"));
            }
            label.push_str(&format!("  {} s", now.saturating_sub(*updated).as_secs()));
            let mut values = Vec::new();
            if let Some(value) = reading.temperature_centi {
                values.push(format!("{} C", sensors::centi_text(value.into())));
            }
            if let Some(value) = reading.humidity_centi {
                values.push(format!("{}%", sensors::centi_text(value.into())));
            }
            Some((label, values.join("  ")))
        })
        .collect()
}

fn storage_and_network() {
    match mount_data() {
        Ok(true) => {
            crate::network::DATA_READY.store(true, Ordering::Release);
            log("data: mounted");
            load_touch_wake();
            load_passcode();
            load_display();
            if let Err(err) = start_persistent_log() {
                log(&format!("log: not kept across restarts: {err}"));
            }
        }
        // Never formatted here: that would erase /data after any passing fault.
        Ok(false) => log("data: userdata is not ext4, so nothing is saved; format it by hand"),
        Err(err) => log(&format!("data: not mounted, nothing will be saved: {err}")),
    }
    if CHARGING_ONLY.load(Ordering::Acquire) {
        return;
    }
    // Before the network starts. SSH stays off if this fails.
    match crate::alpine::apply_firewall() {
        Ok(()) => {
            log("firewall: ready");
            // Only behind the firewall, like SSH.
            if let Err(err) = thread::Builder::new().spawn(web_service) {
                log(&format!("web: thread failed: {err}"));
            }
        }
        Err(err) => log(&format!("firewall: failed, so SSH and the web page stay off: {err}")),
    }
    // After /data, which holds the modem's NVRAM link and settings.
    if let Err(err) = thread::Builder::new().spawn(|| {
        if let Err(err) = crate::modem::start() {
            log(&format!("modem: not started: {err}"));
        }
    }) {
        log(&format!("modem: thread failed: {err}"));
    }
    // After /data, which holds the choice. It waits for the Wi-Fi start, which brings
    // up the chip Bluetooth shares.
    if let Err(err) = thread::Builder::new().spawn(bluetooth_service) {
        log(&format!("bluetooth: thread failed: {err}"));
    }
    // Wi-Fi works without /data, but then nothing about the network is kept.
    crate::network::run();
}

/// Checks and mounts /data if `userdata` holds ext4. Returns whether it mounted.
fn mount_data() -> io::Result<bool> {
    let mut superblock = [0u8; storage::SUPERBLOCK_PREFIX];
    let mut device = File::open(DATA_DEVICE)?;
    device.seek(SeekFrom::Start(storage::SUPERBLOCK_OFFSET))?;
    device.read_exact(&mut superblock)?;
    drop(device);
    if !storage::is_ext_superblock(&superblock) {
        return Ok(false);
    }
    let check = run_child(logged_command(E2FSCK, E2FSCK_LOG)?.args(["-p", DATA_DEVICE]))?;
    // Codes 1 and 2 mean it fixed something. Others are left to the mount below.
    if !check.success() {
        log(&format!("data: e2fsck ended with {check}, see {E2FSCK_LOG}"));
    }
    fs::create_dir_all(DATA_DIR)?;
    let source = cstring(DATA_DEVICE)?;
    let target = cstring(DATA_DIR)?;
    let fstype = cstring("ext4")?;
    // SAFETY: all pointers are valid NUL-terminated strings for the call duration.
    let rc = unsafe { mount(source.as_ptr(), target.as_ptr(), fstype.as_ptr(), MS_NOATIME, ptr::null()) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    fs::create_dir_all(SETTINGS_DIR)?;
    fs::set_permissions(SETTINGS_DIR, fs::Permissions::from_mode(0o700))?;
    Ok(true)
}

/// Starts copying log lines to /data, beginning with the lines of this session so far.
fn start_persistent_log() -> io::Result<()> {
    let mut on = PERSISTENT_LOG_ON.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    fs::create_dir_all(PERSISTENT_LOG_DIR)?;
    fs::set_permissions(PERSISTENT_LOG_DIR, fs::Permissions::from_mode(0o700))?;
    let earlier = fs::read_to_string(INIT_LOG).unwrap_or_default();
    let mut file = open_persistent_log()?;
    // Lines from before /data was mounted get the time they were copied, but keep
    // their uptime.
    let now = wall_clock_text();
    writeln!(file, "{now} --- session start ---")?;
    for line in earlier.lines() {
        writeln!(file, "{now} {line}")?;
    }
    *on = true;
    Ok(())
}

/// Opens the persistent log for appending, first moving a full one aside.
fn open_persistent_log() -> io::Result<File> {
    if fs::metadata(PERSISTENT_LOG).is_ok_and(|meta| meta.len() >= PERSISTENT_LOG_LIMIT) {
        fs::rename(PERSISTENT_LOG, PERSISTENT_LOG_OLD)?;
    }
    OpenOptions::new().create(true).append(true).mode(0o600).open(PERSISTENT_LOG)
}

/// The time from the RTC, which is not set from the network yet.
fn wall_clock_text() -> String {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or_else(|_| "before-1970".to_string(), |elapsed| storage::utc_text(elapsed.as_secs()))
}

/// A stock program that writes its output and errors to a new file.
pub(crate) fn logged_command(program: &str, log_path: &str) -> io::Result<Command> {
    let log = File::create(log_path)?;
    let mut command = stock_command(program);
    command.stdout(log.try_clone()?).stderr(log);
    Ok(command)
}

/// Catches a console setup that hangs instead of failing.
fn console_deadline() {
    thread::sleep(CONSOLE_DEADLINE);
    if !CONSOLE_READY.load(Ordering::Acquire) {
        fail_safe("console setup did not finish");
    }
}

/// Restarts into Download mode, where the boot image can be flashed back.
fn fail_safe(reason: &str) -> ! {
    log(&format!("fail-safe: {reason}"));
    thread::sleep(FAIL_SAFE_DELAY);
    let err = KernelPlatform.reboot(Some(DOWNLOAD_MODE));
    log(&format!("fail-safe reboot failed: {err}"));
    park()
}

struct KernelPlatform;

impl Platform for KernelPlatform {
    fn kernel_log(&self) -> io::Result<Vec<u8>> {
        // SAFETY: a null buffer with length 0 is valid for the size query.
        let size = unsafe { klogctl(SYSLOG_ACTION_SIZE_BUFFER, ptr::null_mut(), 0) };
        if size < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buffer = vec![0u8; size as usize];
        // SAFETY: `buffer` is writable for the `size` bytes passed to the kernel.
        let read = unsafe { klogctl(SYSLOG_ACTION_READ_ALL, buffer.as_mut_ptr().cast(), size) };
        if read < 0 {
            return Err(io::Error::last_os_error());
        }
        buffer.truncate(read as usize);
        Ok(buffer)
    }

    fn reboot(&self, target: Option<&str>) -> io::Error {
        // SAFETY: `sync` takes no arguments and has no memory safety requirements.
        unsafe { sync() };
        let rc = match target.map(cstring) {
            // SAFETY: this reboot command takes no pointer arguments.
            None => unsafe { syscall(SYS_REBOOT, REBOOT_MAGIC1, REBOOT_MAGIC2, REBOOT_CMD_RESTART, 0) },
            // SAFETY: `name` is a valid NUL-terminated string for the call duration.
            Some(Ok(name)) => unsafe {
                syscall(SYS_REBOOT, REBOOT_MAGIC1, REBOOT_MAGIC2, REBOOT_CMD_RESTART2, name.as_ptr())
            },
            Some(Err(err)) => return err,
        };
        if rc < 0 {
            io::Error::last_os_error()
        } else {
            io::Error::other("reboot returned")
        }
    }

    fn power_off(&self) -> io::Error {
        // SAFETY: `sync` takes no arguments and has no memory safety requirements.
        unsafe { sync() };
        // SAFETY: this reboot command takes no pointer arguments.
        unsafe { syscall(SYS_REBOOT, REBOOT_MAGIC1, REBOOT_MAGIC2, REBOOT_CMD_POWER_OFF, 0) };
        io::Error::last_os_error()
    }

    fn init_log(&self) -> io::Result<String> {
        fs::read_to_string(INIT_LOG)
    }

    fn set_screen(&self, on: bool) {
        set_screen(on);
    }

    fn touch(&self, path: &[(i32, i32)]) {
        for &position in path {
            send_to_panel(PanelInput::Touch(Some(position)));
        }
        send_to_panel(PanelInput::Touch(None));
    }

    fn wifi_status(&self) -> io::Result<String> {
        crate::network::status()
    }

    fn wifi_join(&self, credentials: &crate::wifi::Credentials) -> io::Result<String> {
        crate::network::join(credentials)
    }

    fn wifi_forget(&self) -> io::Result<String> {
        crate::network::forget()
    }

    fn dhcp(&self) -> io::Result<String> {
        crate::network::renew_lease()
    }

    fn bluetooth(&self, switch: Option<bool>) -> io::Result<String> {
        if let Some(on) = switch {
            if CHARGING_ONLY.load(Ordering::Acquire) {
                return Err(io::Error::other("not available in charger mode"));
            }
            if !crate::network::DATA_READY.load(Ordering::Acquire) {
                return Err(io::Error::other("/data is not mounted, so the choice could not be kept"));
            }
            if on {
                write_private_file(BLUETOOTH_SETTING, "on\n")?;
            } else {
                match fs::remove_file(BLUETOOTH_SETTING) {
                    Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
                    _ => File::open(SETTINGS_DIR)?.sync_all()?,
                }
            }
            bluetooth_state().wanted = on;
            log(&format!("bluetooth: turned {}", if on { "on" } else { "off" }));
            // The scan starts or stops within a couple of seconds.
            thread::sleep(BLUETOOTH_IDLE_CHECK + BLUETOOTH_POLL);
        }
        Ok(bluetooth_report())
    }

    fn run_alpine(&self, line: &str) -> io::Result<Vec<u8>> {
        crate::alpine::run_line(line)
    }

    fn receive_file(&self, path: &str, port: u16) -> io::Result<u64> {
        crate::alpine::with_open_port(port, || crate::transfer::receive(path, port))
    }

    fn photo(&self, camera: &str, path: &str) -> io::Result<String> {
        // Like `recv`, never replace an existing file.
        let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
        let photo = take_photo(camera, false)?;
        file.write_all(&photo.jpeg)?;
        Ok(format!("{}, saved to {path}", describe_photo(camera, &photo)))
    }

    fn hardware(&self, command: crate::devices::Command) -> io::Result<String> {
        hardware_command(command)
    }

    fn modem(&self) -> io::Result<String> {
        Ok(crate::modem::describe(get_property("mtk.md1.status").as_deref()))
    }

    fn gpu(&self, view: usize) -> io::Result<String> {
        let (image, report) = gpu_draw(view)?;
        send_to_panel(PanelInput::GpuImage(image));
        Ok(report.details(&crate::gpu::VIEWS[view]))
    }

    fn gps(&self, command: crate::gps::Command) -> io::Result<String> {
        gps_command(command).map(|status| status.text())
    }

    fn power_supply(&self, mode: Option<supply::Mode>) -> io::Result<String> {
        set_supply(mode)
    }

    fn touch_wake(&self, on: Option<bool>) -> io::Result<String> {
        set_touch_wake(on)
    }

    fn passcode(&self, code: Option<&str>) -> io::Result<String> {
        set_passcode(code)
    }

    fn display(&self, brightness: Option<u8>, timeout: Option<u32>) -> io::Result<String> {
        set_display(brightness, timeout)
    }

    fn radio(&self, command: crate::fm::Command) -> io::Result<String> {
        let status = radio_command(command)?;
        send_to_panel(PanelInput::Radio(status.clone()));
        Ok(status.text())
    }

    fn web_password(&self, password: Option<&str>) -> io::Result<String> {
        match password {
            None => {}
            Some(_) if !crate::network::DATA_READY.load(Ordering::Acquire) => {
                return Err(io::Error::other("/data is not mounted, so the password could not be kept"));
            }
            Some("off") => {
                match fs::remove_file(WEB_PASSWORD) {
                    Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
                    _ => File::open(SETTINGS_DIR)?.sync_all()?,
                }
                log("web: camera password removed, cameras off");
            }
            Some(password) => {
                if let Some(problem) = web::password_problem(password) {
                    return Err(io::Error::new(io::ErrorKind::InvalidInput, problem));
                }
                write_private_file(WEB_PASSWORD, &format!("{password}\n"))?;
                log("web: camera password set");
            }
        }
        Ok(if web_password().is_some() {
            "the web cameras are on, with a password (any user name)".to_string()
        } else {
            "the web cameras are off: no password is set".to_string()
        })
    }

    fn camera_peek(&self, address: u32, count: usize) -> io::Result<String> {
        camera::peek(address, count)
    }

    fn camera_mclk(&self, name: &str) -> io::Result<String> {
        camera::mclk_test(if name == "front" { 2 } else { 1 })
    }

    fn camera_poke(&self, address: u32, value: u32) -> io::Result<String> {
        log(&format!("camera: poke {address:08x} {value:08x}"));
        camera::poke(address, value)
    }

    fn camera_probe(&self, name: &str, pulse: Option<u32>) -> io::Result<String> {
        let socket = if name == "front" { 2 } else { 1 };
        let report = camera::probe(socket, pulse)?;
        let results: Vec<&str> = report.lines().filter(|line| line.starts_with("index")).collect();
        log(&format!("camera: probed {name} (pulse {pulse:?}): {}", results.join("; ")));
        Ok(format!("{report}The kernel log names each index's driver (dmesg)."))
    }

    fn run_stock_shell(&self, line: &str) -> io::Result<Vec<u8>> {
        // Output goes to a file instead of a pipe, so that a background program
        // started by the line cannot keep this call waiting.
        let output = File::create(STOCK_SHELL_OUTPUT)?;
        let status = run_child(
            stock_command(STOCK_SHELL)
                .args(["-c", line])
                .stdout(output.try_clone()?)
                .stderr(output),
        )?;
        let mut text = fs::read(STOCK_SHELL_OUTPUT)?;
        if !status.success() {
            text.extend_from_slice(format!("({status})\n").as_bytes());
        }
        Ok(text)
    }
}

/// JPEG quality for photos, as on the A32.
const PHOTO_QUALITY: u32 = 85;

/// Keeps a photo taken on the panel in Photos, and returns its name.
fn save_photo(photo: &camera::Photo) -> io::Result<String> {
    if !crate::network::DATA_READY.load(Ordering::Acquire) {
        return Err(io::Error::other("/data is not mounted"));
    }
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |since| since.as_secs());
    let name = crate::gallery::save(&photo.jpeg, &photo.image, now, since_start().as_secs())?;
    log(&format!("photos: kept {name}, {} bytes", photo.jpeg.len()));
    Ok(name)
}

/// Takes a photo with the named camera ("rear" or "front") and logs the result.
/// With `flash`, the LED beside that camera lights the scene from before the
/// exposure is measured until the photo is taken.
fn take_photo(name: &str, flash: bool) -> io::Result<camera::Photo> {
    if CHARGING_ONLY.load(Ordering::Acquire) {
        return Err(io::Error::other("not available in charger mode"));
    }
    let camera = camera::by_name(name)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("no camera named {name}")))?;
    let front = name == "front";
    if flash {
        if let Err(err) = crate::devices::set_flash(front, true) {
            log(&format!("camera: flash failed: {err}"));
        }
    }
    let taken = camera::take(camera, PHOTO_QUALITY);
    if flash {
        if let Err(err) = crate::devices::set_flash(front, false) {
            log(&format!("camera: flash off failed: {err}"));
        }
    }
    match taken {
        Ok(photo) => {
            log(&format!("camera: {}", describe_photo(name, &photo)));
            Ok(photo)
        }
        Err(err) => {
            log(&format!("camera: {name} photo failed: {err}"));
            Err(err)
        }
    }
}

fn describe_photo(name: &str, photo: &camera::Photo) -> String {
    format!(
        "{name} photo {}x{}, {} bytes, shutter {} lines, gain {:.2}x, level {:.0}, {} frames in {} ms, sensor frame {}x{}",
        photo.width,
        photo.height,
        photo.jpeg.len(),
        photo.exposure.shutter,
        photo.exposure.gain as f32 / crate::photo::UNIT_GAIN as f32,
        photo.mean_level,
        photo.frames,
        photo.elapsed.as_millis(),
        photo.sensor_frame.0,
        photo.sensor_frame.1,
    ) + &describe_focus(photo.focus.as_ref())
}

/// ", focus P (position:score ...)" for a lens that focuses, else nothing.
fn describe_focus(focus: Option<&camera::Focus>) -> String {
    let Some(focus) = focus else { return String::new() };
    let tried: Vec<String> = focus.scores.iter().map(|(position, score)| format!("{position}:{score:.4}")).collect();
    format!(", focus {} after {} frames ({})", focus.position, focus.settle_frames, tried.join(" "))
}

/// A stock program with the environment Android gives it.
pub(crate) fn stock_command(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", STOCK_PATH)
        .env("ANDROID_ROOT", SYSTEM_DIR)
        .env("ANDROID_DATA", "/data")
        .stdin(Stdio::null());
    command
}

/// Runs `work`, which waits for a child, while the reaper is kept from collecting
/// that child first.
pub(crate) fn with_child_waited<T>(work: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let _waiting = WAITED_CHILDREN.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    work()
}

/// Runs a program to its end and returns how it ended.
pub(crate) fn run_child(command: &mut Command) -> io::Result<ExitStatus> {
    let _waiting = WAITED_CHILDREN.read().unwrap_or_else(|poisoned| poisoned.into_inner());
    command.status()
}

/// The properties and the open area file, which the property service changes.
static PROPERTIES: Mutex<Option<(crate::properties::Store, File)>> = Mutex::new(None);
const PROPERTY_SOCKET: &str = "/dev/socket/property_service";

/// Writes the file bionic reads properties from. Bionic rejects it unless root owns
/// it and only root can write to it.
fn write_property_area() -> io::Result<()> {
    let store = crate::properties::Store::new(STOCK_PROPERTIES).map_err(io::Error::other)?;
    fs::write(PROPERTY_AREA, store.bytes())?;
    fs::set_permissions(PROPERTY_AREA, fs::Permissions::from_mode(0o444))?;
    let file = File::options().read(true).write(true).open(PROPERTY_AREA)?;
    *PROPERTIES.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((store, file));
    Ok(())
}

/// A property's value now.
pub(crate) fn get_property(name: &str) -> Option<String> {
    let properties = PROPERTIES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    properties.as_ref()?.0.get(name)
}

/// Sets a property in the live area, where every stock program sees it at once.
pub(crate) fn set_property(name: &str, value: &str) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    let mut properties = PROPERTIES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let (store, file) = properties.as_mut().ok_or_else(|| io::Error::other("no property area"))?;
    for (at, bytes) in store.set(name, value).map_err(io::Error::other)? {
        file.write_all_at(&bytes, at as u64)?;
    }
    Ok(())
}

/// Android's property service: stock programs send `property_set` requests to
/// this socket, one per connection, and wait for it to close. The modem's file
/// server, for one, waits for the modem's status that its starter sets.
fn property_service() {
    use std::os::unix::net::UnixListener;
    let listener = (|| {
        fs::create_dir_all("/dev/socket")?;
        let _ = fs::remove_file(PROPERTY_SOCKET);
        let listener = UnixListener::bind(PROPERTY_SOCKET)?;
        fs::set_permissions(PROPERTY_SOCKET, fs::Permissions::from_mode(0o666))?;
        Ok::<_, io::Error>(listener)
    })();
    let listener = match listener {
        Ok(listener) => listener,
        Err(err) => {
            log(&format!("properties: no service: {err}"));
            return;
        }
    };
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut message = [0u8; crate::properties::MESSAGE_LEN];
        if stream.read_exact(&mut message).is_err() {
            continue;
        }
        match crate::properties::parse_message(&message) {
            // Requests to start or stop Android services: the modem's.
            Some((name, value)) if name.starts_with("ctl.") => match crate::modem::control_request(&name, &value) {
                Ok(done) => log(&format!("properties: {name} {value}: {done}")),
                Err(err) => log(&format!("properties: {name} {value}: {err}")),
            },
            Some((name, value)) => match set_property(&name, &value) {
                Ok(()) => log(&format!("properties: {name}={value}")),
                Err(err) => log(&format!("properties: {name}={value} refused: {err}")),
            },
            None => log("properties: unreadable request"),
        }
        // Closing the connection tells the caller the property is set.
    }
}

/// Makes a writable /etc with links into /system/etc, which stock programs and the
/// Wi-Fi driver read, and a link to the DNS settings, which change at run time.
fn prepare_etc() -> io::Result<()> {
    fs::create_dir_all("/etc")?;
    for entry in fs::read_dir("/system/etc")? {
        let entry = entry?;
        let name = entry.file_name();
        if name != "resolv.conf" {
            std::os::unix::fs::symlink(entry.path(), Path::new("/etc").join(name))?;
        }
    }
    std::os::unix::fs::symlink(RESOLV_CONF, "/etc/resolv.conf")
}

/// Makes /dev/log/*, the kernel logger the stock programs write to, so that the
/// stock `logcat` can read it.
fn make_logger_devices() -> io::Result<()> {
    fs::create_dir_all("/dev/log")?;
    for name in ["main", "system", "events", "radio"] {
        let dev = fs::read_to_string(format!("/sys/class/misc/log_{name}/dev"))?;
        let (major, minor) = usb::parse_dev(&dev).ok_or_else(|| io::Error::other(format!("bad device number: {dev}")))?;
        make_char_device(&format!("/dev/log/{name}"), major, minor, 0o666)?;
        // The mode passed to mknod is reduced by the umask.
        fs::set_permissions(format!("/dev/log/{name}"), fs::Permissions::from_mode(0o666))?;
    }
    Ok(())
}

fn mount_system() -> io::Result<()> {
    fs::create_dir_all(SYSTEM_DIR)?;
    let source = cstring(SYSTEM_DEVICE)?;
    let target = cstring(SYSTEM_DIR)?;
    let fstype = cstring("ext4")?;
    let options = cstring(SYSTEM_MOUNT_OPTIONS)?;
    // SAFETY: all pointers are valid NUL-terminated strings for the call duration.
    let rc = unsafe { mount(source.as_ptr(), target.as_ptr(), fstype.as_ptr(), MS_RDONLY, options.as_ptr().cast()) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    std::os::unix::fs::symlink("/system/vendor", "/vendor")
}

pub(crate) fn cstring(value: &str) -> io::Result<CString> {
    CString::new(value).map_err(|_| io::ErrorKind::InvalidInput.into())
}

pub(crate) fn mount_fs(fstype: &str, target: &str) -> io::Result<()> {
    fs::create_dir_all(target)?;
    let source = cstring(fstype)?;
    let target = cstring(target)?;
    // SAFETY: all pointers are valid NUL-terminated strings for the call duration.
    let rc = unsafe { mount(source.as_ptr(), target.as_ptr(), source.as_ptr(), 0, ptr::null()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn makedev(major: u32, minor: u32) -> u64 {
    let (major, minor) = (u64::from(major), u64::from(minor));
    ((major & 0xfffff000) << 32) | ((major & 0x00000fff) << 8) | ((minor & 0xffffff00) << 12) | (minor & 0x000000ff)
}

pub(crate) fn make_char_device(path: &str, major: u32, minor: u32, permissions: c_uint) -> io::Result<()> {
    make_device(path, S_IFCHR | permissions, major, minor)
}

/// Writes a file only root can read, so that a crash cannot leave half of it.
pub(crate) fn write_private_file(path: &str, contents: &str) -> io::Result<()> {
    let temporary = format!("{path}.new");
    let mut file = OpenOptions::new().create(true).write(true).truncate(true).mode(0o600).open(&temporary)?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()?;
    fs::rename(&temporary, path)?;
    File::open(SETTINGS_DIR)?.sync_all()
}

pub(crate) fn make_device(path: &str, mode: c_uint, major: u32, minor: u32) -> io::Result<()> {
    let path = cstring(path)?;
    // SAFETY: `path` is a valid NUL-terminated string for the call duration.
    if unsafe { mknod(path.as_ptr(), mode, makedev(major, minor)) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn make_partition_devices() -> io::Result<()> {
    for entry in fs::read_dir("/sys/class/block")? {
        let path = entry?.path();
        let Ok(uevent) = fs::read_to_string(path.join("uevent")) else {
            continue;
        };
        let Some(name) = uevent.lines().find_map(|line| line.strip_prefix("PARTNAME=")) else {
            continue;
        };
        if EXPOSED_PARTITIONS.contains(&name) {
            let dev = fs::read_to_string(path.join("dev"))?;
            let (major, minor) =
                usb::parse_dev(&dev).ok_or_else(|| io::Error::other(format!("bad device number: {dev}")))?;
            make_device(&format!("/dev/{name}"), S_IFBLK | 0o400, major, minor)?;
        }
    }
    Ok(())
}

/// Writes each line to the kernel log, to /run/init.log and, once /data is
/// mounted, to the persistent log. Errors are ignored because there is nowhere else
/// to report them.
pub fn log(message: &str) {
    write_log(message, true);
}

/// Logs without waiting for another thread's log line, for a restart that must
/// happen even if a stuck eMMC holds that thread. The line may then miss /data.
fn log_without_waiting(message: &str) {
    write_log(message, false);
}

fn write_log(message: &str, wait: bool) {
    if let Ok(mut kmsg) = OpenOptions::new().write(true).open("/dev/kmsg") {
        for line in message.lines() {
            let _ = writeln!(kmsg, "j2-init: {line}");
        }
    }
    // Held across both files so that lines keep the same order in each.
    let guard = if wait {
        Some(PERSISTENT_LOG_ON.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
    } else {
        match PERSISTENT_LOG_ON.try_lock() {
            Ok(guard) => Some(guard),
            Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        }
    };
    let persistent = guard.as_deref().copied().unwrap_or(false);
    let uptime = fs::read_to_string("/proc/uptime").unwrap_or_default();
    let seconds = uptime.split_whitespace().next().unwrap_or("?");
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(INIT_LOG) {
        for line in message.lines() {
            let _ = writeln!(file, "[{seconds}] {line}");
        }
    }
    if persistent {
        if let Ok(mut file) = open_persistent_log() {
            let now = wall_clock_text();
            for line in message.lines() {
                let _ = writeln!(file, "{now} [{seconds}] {line}");
            }
        }
    }
}

/// Collects exited children, such as orphans re-parented to PID 1. It skips a
/// round while a child is being waited for.
fn reap_forever() -> ! {
    loop {
        heartbeat(Service::Reaper);
        if let Ok(_nobody_waiting) = WAITED_CHILDREN.try_write() {
            loop {
                let mut status = 0;
                // SAFETY: `status` is a valid writable c_int for the call duration.
                if unsafe { waitpid(-1, &mut status, WNOHANG) } <= 0 {
                    break;
                }
            }
        }
        thread::sleep(Duration::from_secs(1));
    }
}

fn park() -> ! {
    loop {
        thread::sleep(Duration::from_secs(3600));
    }
}
