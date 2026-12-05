//! GPS, through MediaTek's stock daemon.
//!
//! The receiver is part of the combo chip. Its position engine is closed source:
//! `libmnl.so`, driven by `/system/xbin/mnld`. Started as `mnld mnld factory`, the
//! daemon runs the engine without the Android framework's HAL, powers the receiver
//! on through `/dev/stpgps`, and writes NMEA sentences to `/dev/mtkgps` once a
//! second. Reading that device returns the latest batch. SIGTERM powers it off.
//!
//! Its driver must only be read without blocking: a blocking read that is waiting
//! when data arrives loops in the kernel, using a whole CPU, and no signal ends it.
//!
//! The daemon needs the chip id from the property `persist.mtk.wcn.combo.chipid`,
//! the receiver's calibration in the `nvdata` partition (as `/data/nvram`, which
//! the modem shares), and a
//! writable `/data/misc/gps` for its caches.

use std::collections::BTreeMap;

/// A position.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fix {
    pub latitude: f64,
    pub longitude: f64,
    /// Metres above sea level.
    pub altitude: f64,
    pub used: u32,
}

/// What the receiver reports, from its NMEA sentences.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub on: bool,
    /// The time of the last report, hhmmss UTC.
    pub time: Option<String>,
    pub fix: Option<Fix>,
    /// Satellites in view, by system (GP is GPS, GL GLONASS, BD BeiDou, GA Galileo).
    pub in_view: BTreeMap<String, u32>,
    pub speed_kmh: Option<f64>,
    /// The engine's own estimate, in metres.
    pub accuracy: Option<f64>,
}

impl Status {
    pub fn satellites(&self) -> u32 {
        self.in_view.values().sum()
    }

    pub fn text(&self) -> String {
        if !self.on {
            return "GPS off".to_string();
        }
        let view = format!("{} satellites in view", self.satellites());
        match self.fix {
            Some(fix) => format!(
                "GPS fix {:.6}, {:.6}, {:.0} m high, {} used, {view}, {}",
                fix.latitude,
                fix.longitude,
                fix.altitude,
                fix.used,
                self.accuracy.map_or_else(|| "accuracy unknown".to_string(), |metres| format!("within {metres:.0} m"))
            ),
            None => format!("GPS on, no fix yet, {view}"),
        }
    }

    /// Takes in one NMEA sentence. Ones that fail their checksum are ignored.
    pub fn update(&mut self, sentence: &str) {
        let Some(body) = checked(sentence) else { return };
        let fields: Vec<&str> = body.split(',').collect();
        let Some(kind) = fields.first() else { return };
        let (talker, name) = kind.split_at(kind.len().min(2));
        match name {
            "GGA" if fields.len() > 9 => {
                self.time = fields[1].get(..6).map(str::to_string);
                let quality: u32 = fields[6].parse().unwrap_or(0);
                self.fix = match (quality, coordinate(fields[2], fields[3]), coordinate(fields[4], fields[5])) {
                    (1.., Some(latitude), Some(longitude)) => Some(Fix {
                        latitude,
                        longitude,
                        altitude: fields[9].parse().unwrap_or(0.0),
                        used: fields[7].parse().unwrap_or(0),
                    }),
                    _ => None,
                };
            }
            "RMC" if fields.len() > 7 => {
                // Knots to km/h, only while the fix is valid.
                self.speed_kmh = (fields[2] == "A").then(|| fields[7].parse::<f64>().ok()).flatten().map(|knots| knots * 1.852);
            }
            "GSV" if fields.len() > 3 => {
                if let Ok(count) = fields[3].parse() {
                    self.in_view.insert(talker.to_string(), count);
                }
            }
            "ACCURACY" if fields.len() > 1 => self.accuracy = fields[1].parse().ok(),
            _ => {}
        }
    }
}

/// The part between `$` and `*` when the checksum after `*` matches.
fn checked(sentence: &str) -> Option<&str> {
    let (body, sum) = sentence.trim().strip_prefix('$')?.split_once('*')?;
    let expected = u8::from_str_radix(sum.get(..2)?, 16).ok()?;
    (body.bytes().fold(0, |sum, byte| sum ^ byte) == expected).then_some(body)
}

/// Degrees from NMEA's `dddmm.mmmm` and a hemisphere letter.
fn coordinate(value: &str, hemisphere: &str) -> Option<f64> {
    let number: f64 = value.parse().ok()?;
    let degrees = (number / 100.0).trunc() + (number % 100.0) / 60.0;
    match hemisphere {
        "N" | "E" => Some(degrees),
        "S" | "W" => Some(-degrees),
        _ => None,
    }
}

/// A GPS command from the console or the panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Status,
    On,
    Off,
}

pub const USAGE: &str = "usage: gps [on|off]";

pub fn parse_command(words: &[&str]) -> Option<Command> {
    Some(match words {
        [] => Command::Status,
        ["on"] => Command::On,
        ["off"] => Command::Off,
        _ => return None,
    })
}

#[cfg(target_os = "linux")]
pub use device::*;

#[cfg(target_os = "linux")]
mod device {
    use super::*;
    use std::fs::{self, File};
    use std::io::{self, Read};
    use std::os::raw::{c_int, c_ulong};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    use std::path::Path;
    use std::process::{Child, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    const DAEMON: &str = "/system/xbin/mnld";
    const NMEA_DEVICE: &str = "/dev/mtkgps";
    const ENGINE_DEVICE: &str = "/dev/stpgps";
    const NMEA_SYSFS_DEV: &str = "/sys/class/gpsdrv/mtkgps/dev";
    /// The name of the engine device's major number in /proc/devices.
    const ENGINE_DRIVER: &str = "mtk_stp_GPS_chrdev";
    const CACHE_DIR: &str = "/data/misc/gps";
    const POLLIN: i16 = 1;
    const O_NONBLOCK: i32 = 0o4000;

    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: i16,
        revents: i16,
    }

    extern "C" {
        fn poll(fds: *mut PollFd, count: c_ulong, timeout: c_int) -> c_int;
        fn kill(pid: c_int, signal: c_int) -> c_int;
    }

    struct Receiver {
        daemon: Child,
        stop: Arc<AtomicBool>,
        reader: JoinHandle<()>,
    }

    static RECEIVER: Mutex<Option<Receiver>> = Mutex::new(None);
    static STATUS: Mutex<Option<Status>> = Mutex::new(None);

    /// Runs a GPS command. `report` is called with each new status while it runs.
    pub fn command(command: Command, report: fn(Status)) -> io::Result<Status> {
        let mut receiver = RECEIVER.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match command {
            Command::Status => {}
            Command::On if receiver.is_none() => {
                *receiver = Some(start(report)?);
                crate::pid1::log("gps: on");
            }
            Command::On => {}
            Command::Off => {
                if let Some(running) = receiver.take() {
                    stop(running);
                    crate::pid1::log("gps: off");
                }
            }
        }
        Ok(status())
    }

    pub fn status() -> Status {
        STATUS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone().unwrap_or_default()
    }

    fn set_status(status: Option<Status>) {
        *STATUS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = status;
    }

    fn start(report: fn(Status)) -> io::Result<Receiver> {
        prepare()?;
        // The receiver hears no satellite unless the modem's radio corrects the
        // clock they share.
        if let Err(err) = crate::modem::radio(true) {
            crate::pid1::log(&format!("gps: modem radio not on, so no fix is likely: {err}"));
        }
        let daemon = crate::pid1::stock_command(DAEMON)
            .args(["mnld", "factory"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let stop = Arc::new(AtomicBool::new(false));
        set_status(Some(Status { on: true, ..Status::default() }));
        let reader = {
            let stop = stop.clone();
            thread::spawn(move || read_reports(&stop, report))
        };
        Ok(Receiver { daemon, stop, reader })
    }

    fn stop(mut receiver: Receiver) {
        receiver.stop.store(true, Ordering::Release);
        // SIGTERM: the daemon powers the receiver off before it ends.
        // SAFETY: plain system call on the daemon's own process id.
        unsafe { kill(receiver.daemon.id() as c_int, 15) };
        let _ = crate::pid1::with_child_waited(|| receiver.daemon.wait());
        let _ = receiver.reader.join();
        set_status(None);
        if let Err(err) = crate::modem::radio(false) {
            crate::pid1::log(&format!("gps: modem radio not turned off: {err}"));
        }
    }

    /// Reads each second's batch of sentences until told to stop.
    fn read_reports(stop: &AtomicBool, report: fn(Status)) {
        // The daemon opens the device first; it can take a moment.
        let mut device = None;
        for _ in 0..50 {
            if stop.load(Ordering::Acquire) {
                return;
            }
            // Never a blocking read: the driver spins in the kernel, deaf even to
            // SIGKILL, when data arrives while a blocking read waits.
            match File::options().read(true).custom_flags(O_NONBLOCK).open(NMEA_DEVICE) {
                Ok(file) => {
                    device = Some(file);
                    break;
                }
                Err(_) => thread::sleep(Duration::from_millis(100)),
            }
        }
        let Some(mut device) = device else {
            crate::pid1::log("gps: cannot open the NMEA device");
            return;
        };
        let mut buffer = [0u8; 4096];
        while !stop.load(Ordering::Acquire) {
            let mut pending = PollFd { fd: device.as_raw_fd(), events: POLLIN, revents: 0 };
            // SAFETY: one valid pollfd for the call duration.
            if unsafe { poll(&mut pending, 1, 500) } <= 0 {
                continue;
            }
            let count = match device.read(&mut buffer) {
                Ok(count) => count,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => continue,
                Err(_) => {
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };
            let text = String::from_utf8_lossy(&buffer[..count]);
            let mut status = status();
            if !status.on {
                continue;
            }
            for line in text.lines() {
                status.update(line);
            }
            set_status(Some(status.clone()));
            report(status);
        }
    }

    fn prepare() -> io::Result<()> {
        // Read-write, as the modem needs it; the daemon only reads it.
        crate::modem::mount_nvdata()?;
        fs::create_dir_all(CACHE_DIR)?;
        if !Path::new(NMEA_DEVICE).exists() {
            let dev = fs::read_to_string(NMEA_SYSFS_DEV)?;
            let (major, minor) =
                crate::usb::parse_dev(&dev).ok_or_else(|| io::Error::other(format!("bad device number: {dev}")))?;
            crate::pid1::make_char_device(NMEA_DEVICE, major, minor, 0o600)?;
        }
        if !Path::new(ENGINE_DEVICE).exists() {
            let devices = fs::read_to_string("/proc/devices")?;
            let major = devices
                .lines()
                .find_map(|line| line.strip_suffix(ENGINE_DRIVER)?.trim().parse().ok())
                .ok_or_else(|| io::Error::other("no GPS engine driver"))?;
            crate::pid1::make_char_device(ENGINE_DEVICE, major, 0, 0o600)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Recorded from this phone, indoors and then with checksums made for a fix.
    const NO_FIX: &str = "$GNGGA,005257.010,9000.0000,N,00000.0000,E,0,0,,137.0,M,-137.0,M,,*4D\r\n\
$GPGSA,A,1,,,,,,,,,,,,,99.99,99.99,99.99*30\r\n\
$GPGSV,1,1,0*49\r\n\
$GLGSV,1,1,0*55\r\n\
$GNRMC,005257.010,V,9000.0000,N,00000.0000,E,0.000,0.00,051226,,,N*57\r\n\
$GNACCURACY,3162.1*21\r\n";

    fn with_sum(body: &str) -> String {
        format!("${body}*{:02X}", body.bytes().fold(0, |sum, byte| sum ^ byte))
    }

    #[test]
    fn no_fix_indoors() {
        let mut status = Status { on: true, ..Status::default() };
        for line in NO_FIX.lines() {
            status.update(line);
        }
        assert_eq!(status.time.as_deref(), Some("005257"));
        assert_eq!(status.fix, None);
        assert_eq!(status.satellites(), 0);
        assert_eq!(status.accuracy, Some(3162.1));
        assert_eq!(status.speed_kmh, None);
        assert_eq!(status.text(), "GPS on, no fix yet, 0 satellites in view");
    }

    #[test]
    fn a_fix() {
        let mut status = Status { on: true, ..Status::default() };
        status.update(&with_sum("GNGGA,031500.000,2502.5000,N,12131.2000,E,1,7,1.2,45.0,M,15.0,M,,"));
        status.update(&with_sum("GPGSV,3,1,11,01,40,083,32"));
        status.update(&with_sum("GLGSV,2,1,6,70,40,083,30"));
        status.update(&with_sum("GNRMC,031500.000,A,2502.5000,N,12131.2000,E,10.0,0.00,051226,,,A"));
        status.update(&with_sum("GNACCURACY,8.0"));
        let fix = status.fix.unwrap();
        assert!((fix.latitude - 25.041_666).abs() < 1e-5);
        assert!((fix.longitude - 121.52).abs() < 1e-5);
        assert_eq!((fix.altitude, fix.used), (45.0, 7));
        assert_eq!(status.satellites(), 17);
        assert!((status.speed_kmh.unwrap() - 18.52).abs() < 1e-9);
        assert_eq!(status.text(), "GPS fix 25.041667, 121.520000, 45 m high, 7 used, 17 satellites in view, within 8 m");
    }

    #[test]
    fn south_and_west_are_negative() {
        assert_eq!(coordinate("3330.0000", "S"), Some(-33.5));
        assert_eq!(coordinate("07030.0000", "W"), Some(-70.5));
        assert_eq!(coordinate("07030.0000", ""), None);
    }

    #[test]
    fn bad_checksums_are_ignored() {
        let mut status = Status::default();
        status.update("$GNACCURACY,8.0*00");
        status.update("GNACCURACY,8.0");
        assert_eq!(status.accuracy, None);
    }

    #[test]
    fn commands() {
        assert_eq!(parse_command(&[]), Some(Command::Status));
        assert_eq!(parse_command(&["on"]), Some(Command::On));
        assert_eq!(parse_command(&["off"]), Some(Command::Off));
        assert_eq!(parse_command(&["maybe"]), None);
        assert_eq!(Status::default().text(), "GPS off");
    }
}
