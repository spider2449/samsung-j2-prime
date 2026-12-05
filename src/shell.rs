//! The line-based console shell served on the USB serial port.
//!
//! It runs without any userspace programs, so the system can be inspected and
//! restarted even when nothing else works. The kernel tty echoes input, so the
//! shell itself never does.

use std::fs;
use std::io::{self, BufRead, Write};

pub const PROMPT: &str = "j2> ";

const HELP: &str = "commands:
  help                  this list
  info                  device report
  ls PATH               list a directory
  cat PATH              print a file
  write PATH VALUE      write VALUE to a file, such as a sysfs attribute
  dmesg [LINES]         kernel log, the last 50 lines by default
  log                   this init's log
  sh LINE               run LINE with the stock shell in /system
  wifi                  show the Wi-Fi state
  wifi join SSID PASS   join a WPA2 network, also a hidden one, and keep it;
                        use double quotes around a value with spaces
  wifi forget           leave the network and erase its saved details
  dhcp                  get a new Wi-Fi address now
  bluetooth             show the BLE scan and the devices heard
  bluetooth on|off      start or stop the BLE scan, kept for later starts
  alpine LINE           run LINE with the shell of Alpine in /data/alpine
  recv NEW_FILE PORT    save one TCP connection's data, unauthenticated;
                        check it with sha1sum afterwards
  screen on|off         turn the backlight on or off, as the power key does
  touch wake [on|off]   whether a touch turns the screen on, kept for later
                        starts; the power key and HOME always do
  camera rear|front NEW_FILE
                        take a photo and save it as a JPEG
  camera probe rear|front [PIN]
                        list the kernel's sensor drivers for that socket;
                        PIN is held low and raised just after MCLK starts
  camera peek ADDRESS [COUNT]
                        read camera hardware registers, address in hex
  camera poke ADDRESS VALUE
                        write one camera hardware register, both in hex
  camera mclk rear|front
                        turn that MCLK on briefly and check its pad
  web password          say whether the web cameras have a password
  web password NEW|off  set the password for the web cameras (10 to 64
                        printable characters, no spaces), or turn them off
  {DEVICES}
  fm                    the FM radio's state
  fm on [MHZ] | off     the radio, at MHZ or the last frequency; the
                        headset cable is its antenna
  fm tune MHZ | seek up|down | output speaker|headset
  modem                 the modem's state; it starts at boot, without a SIM
  gpu [VIEW]            draw the Mandelbrot set with the GPU, VIEW 0 (all of
                        it) to 4 (deepest), and say how long it took
  gps [on|off]          the GPS receiver's report, or start or stop it;
                        the first fix takes a minute or more outdoors
  passcode              say whether the lock screen asks for a passcode
  passcode DIGITS|off   set the lock screen's 4-digit passcode, or turn it off
  display               the screen's brightness and timeout
  display brightness N  set the backlight, 4 to 255, and keep it
  display timeout S     turn the screen off S seconds after the last touch:
                        15, 30, 60, 120, 300 or 600
  ui tap X Y            act as if the screen were touched at X Y
  ui drag X1 Y1 X2 Y2   act as if a finger moved from one point to another
  power                 how the phone takes its power
  power battery         charge to full, as stock
  power limit [MV]      hold the battery at MV (4010 to 4340, default 4100)
                        and run from USB; power on USB starts the phone
  power direct          run from a supply on the battery contacts: off only
                        at a low voltage; power on USB starts the phone
  reboot [TARGET]       restart; TARGET download or recovery
  poweroff              power off
";

/// What the shell needs from the running system, so it can be tested on the host.
pub trait Platform {
    fn kernel_log(&self) -> io::Result<Vec<u8>>;
    /// Restarts, into `target` if given. Returns only on failure.
    fn reboot(&self, target: Option<&str>) -> io::Error;
    /// Powers off. Returns only on failure.
    fn power_off(&self) -> io::Error;
    fn init_log(&self) -> io::Result<String>;
    /// Turns the backlight on or off.
    fn set_screen(&self, on: bool);
    /// Acts as if a finger touched the screen, moved through these positions, then
    /// lifted.
    fn touch(&self, path: &[(i32, i32)]);
    /// Runs a line with the stock shell and returns its output.
    fn run_stock_shell(&self, line: &str) -> io::Result<Vec<u8>>;
    fn wifi_status(&self) -> io::Result<String>;
    fn wifi_join(&self, credentials: &crate::wifi::Credentials) -> io::Result<String>;
    fn wifi_forget(&self) -> io::Result<String>;
    fn dhcp(&self) -> io::Result<String>;
    /// Turns the BLE scan on or off and keeps that choice, or with `None` describes it.
    fn bluetooth(&self, switch: Option<bool>) -> io::Result<String>;
    /// Runs a line with Alpine's shell and returns its output.
    fn run_alpine(&self, line: &str) -> io::Result<Vec<u8>>;
    /// Saves one incoming connection's data to a new file and returns its length.
    fn receive_file(&self, path: &str, port: u16) -> io::Result<u64>;
    /// Takes a photo with the rear or front camera, saves it as a JPEG and
    /// describes it.
    fn photo(&self, camera: &str, path: &str) -> io::Result<String>;
    /// Lists the sensor drivers the kernel offers for a camera's socket.
    fn camera_probe(&self, camera: &str, pulse: Option<u32>) -> io::Result<String>;
    /// Reads camera hardware registers, for debugging.
    fn camera_peek(&self, address: u32, count: usize) -> io::Result<String>;
    /// Writes one camera hardware register, for debugging.
    fn camera_poke(&self, address: u32, value: u32) -> io::Result<String>;
    fn camera_mclk(&self, camera: &str) -> io::Result<String>;
    /// Sets the web password for the cameras, removes it with `Some("off")`, or
    /// with `None` says whether one is set. Never shows the password.
    fn web_password(&self, password: Option<&str>) -> io::Result<String>;
    /// Runs a hardware command: the vibrator, torch, sensors, sound or SD card.
    fn hardware(&self, command: crate::devices::Command) -> io::Result<String>;
    /// Describes the modem's state.
    fn modem(&self) -> io::Result<String>;
    /// Draws a view of the Mandelbrot set with the GPU and describes the drawing.
    fn gpu(&self, view: usize) -> io::Result<String>;
    /// Runs a GPS command and describes the receiver after it.
    fn gps(&self, command: crate::gps::Command) -> io::Result<String>;
    /// Runs a radio command and describes the radio after it.
    fn radio(&self, command: crate::fm::Command) -> io::Result<String>;
    /// Sets how the phone takes its power and keeps that, or with `None`
    /// describes it.
    fn power_supply(&self, mode: Option<crate::supply::Mode>) -> io::Result<String>;
    /// Lets a touch wake the screen or not and keeps that choice, or with `None`
    /// describes it.
    fn touch_wake(&self, on: Option<bool>) -> io::Result<String>;
    /// Sets the lock screen's passcode, removes it with `Some("off")`, or with
    /// `None` says whether one is set. Never shows the passcode.
    fn passcode(&self, code: Option<&str>) -> io::Result<String>;
    /// Sets and keeps the brightness or the screen's timeout, or with neither
    /// describes them.
    fn display(&self, brightness: Option<u8>, timeout: Option<u32>) -> io::Result<String>;
}

/// Serves commands until input ends.
pub fn run(input: impl BufRead, mut out: impl Write, platform: &impl Platform) -> io::Result<()> {
    write!(out, "{PROMPT}")?;
    out.flush()?;
    for line in input.lines() {
        execute(line?.trim(), &mut out, platform)?;
        write!(out, "{PROMPT}")?;
        out.flush()?;
    }
    Ok(())
}

/// Runs one line, writing its output and any error to `out`. Fails only if `out` does.
pub fn execute(line: &str, out: &mut impl Write, platform: &impl Platform) -> io::Result<()> {
    let (command, rest) = line.split_once(' ').map_or((line, ""), |(c, r)| (c, r.trim()));
    match (command, rest) {
        ("", _) => Ok(()),
        ("help", _) => write!(out, "{}", HELP.replace("{DEVICES}", crate::devices::USAGE)),
        ("info", _) => write!(out, "{}", crate::probe::report()),
        ("ls", path) => list(if path.is_empty() { "/" } else { path }, out),
        ("cat", path) if !path.is_empty() => match fs::read(path) {
            Ok(bytes) => {
                out.write_all(&bytes)?;
                if !bytes.ends_with(b"\n") && !bytes.is_empty() {
                    writeln!(out)?;
                }
                Ok(())
            }
            Err(err) => writeln!(out, "cat: {path}: {err}"),
        },
        ("write", args) => match args.split_once(' ') {
            Some((path, value)) => match fs::write(path, value) {
                Ok(()) => Ok(()),
                Err(err) => writeln!(out, "write: {path}: {err}"),
            },
            None => writeln!(out, "usage: write PATH VALUE"),
        },
        ("dmesg", count) => {
            let count = if count.is_empty() { Ok(50) } else { count.parse::<usize>() };
            match (count, platform.kernel_log()) {
                (Err(_), _) => writeln!(out, "usage: dmesg [LINES]"),
                (_, Err(err)) => writeln!(out, "dmesg: {err}"),
                (Ok(count), Ok(bytes)) => {
                    let text = String::from_utf8_lossy(&bytes);
                    let lines: Vec<&str> = text.lines().collect();
                    for line in &lines[lines.len().saturating_sub(count)..] {
                        writeln!(out, "{line}")?;
                    }
                    Ok(())
                }
            }
        }
        ("log", _) => match platform.init_log() {
            Ok(text) => write!(out, "{text}"),
            Err(err) => writeln!(out, "log: {err}"),
        },
        ("sh", "") => writeln!(out, "usage: sh LINE"),
        ("sh", rest) => match platform.run_stock_shell(rest) {
            Ok(bytes) => {
                out.write_all(&bytes)?;
                if !bytes.ends_with(b"\n") && !bytes.is_empty() {
                    writeln!(out)?;
                }
                Ok(())
            }
            Err(err) => writeln!(out, "sh: {err}"),
        },
        ("wifi", "") => report(out, platform.wifi_status()),
        ("wifi", "forget") => report(out, platform.wifi_forget()),
        ("wifi", rest) if rest.starts_with("join ") => {
            match crate::wifi::parse_join(&rest["join ".len()..]) {
                Ok(credentials) => report(out, platform.wifi_join(&credentials)),
                Err(err) => writeln!(out, "wifi: {err}"),
            }
        }
        ("dhcp", "") => report(out, platform.dhcp()),
        ("bluetooth", "") => report(out, platform.bluetooth(None)),
        ("bluetooth", "on") => report(out, platform.bluetooth(Some(true))),
        ("bluetooth", "off") => report(out, platform.bluetooth(Some(false))),
        ("touch", "wake") => report(out, platform.touch_wake(None)),
        ("touch", "wake on") => report(out, platform.touch_wake(Some(true))),
        ("touch", "wake off") => report(out, platform.touch_wake(Some(false))),
        ("passcode", "") => report(out, platform.passcode(None)),
        ("passcode", code) => report(out, platform.passcode(Some(code))),
        ("display", "") => report(out, platform.display(None, None)),
        ("display", rest) => match rest.split_once(' ') {
            Some(("brightness", level)) => match level.trim().parse() {
                Ok(level) => report(out, platform.display(Some(level), None)),
                Err(_) => writeln!(out, "usage: display brightness 4..255"),
            },
            Some(("timeout", seconds)) => match seconds.trim().parse() {
                Ok(seconds) => report(out, platform.display(None, Some(seconds))),
                Err(_) => writeln!(out, "usage: display timeout SECONDS"),
            },
            _ => writeln!(out, "usage: display [brightness N | timeout SECONDS]"),
        },
        ("alpine", "") => writeln!(out, "usage: alpine LINE"),
        ("alpine", rest) => match platform.run_alpine(rest) {
            Ok(bytes) => {
                out.write_all(&bytes)?;
                if !bytes.ends_with(b"
") && !bytes.is_empty() {
                    writeln!(out)?;
                }
                Ok(())
            }
            Err(err) => writeln!(out, "alpine: {err}"),
        },
        ("recv", args) => match args.split_once(' ').map(|(path, port)| (path, port.trim().parse::<u16>())) {
            Some((path, Ok(port))) => report(out, platform.receive_file(path, port).map(|bytes| format!("received {bytes} bytes"))),
            _ => writeln!(out, "usage: recv NEW_FILE PORT"),
        },
        ("camera", rest) => match rest.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["probe", camera @ ("rear" | "front")] => report(out, platform.camera_probe(camera, None)),
            ["probe", camera @ ("rear" | "front"), pin] => match pin.parse::<u32>() {
                Ok(pin) if pin < 96 => report(out, platform.camera_probe(camera, Some(pin))),
                _ => writeln!(out, "usage: camera probe rear|front [PIN], PIN 0-95"),
            },
            ["mclk", camera @ ("rear" | "front")] => report(out, platform.camera_mclk(camera)),
            ["poke", address, value] => {
                let parse = |text: &str| u32::from_str_radix(text.trim_start_matches("0x"), 16);
                match (parse(address), parse(value)) {
                    (Ok(address), Ok(value)) => report(out, platform.camera_poke(address, value)),
                    _ => writeln!(out, "usage: camera poke HEX_ADDRESS HEX_VALUE"),
                }
            }
            ["peek", address, rest @ ..] if rest.len() <= 1 => {
                let address = u32::from_str_radix(address.trim_start_matches("0x"), 16);
                let count = rest.first().map_or(Ok(1), |c| c.parse::<usize>());
                match (address, count) {
                    (Ok(address), Ok(count)) => report(out, platform.camera_peek(address, count)),
                    _ => writeln!(out, "usage: camera peek HEX_ADDRESS [COUNT]"),
                }
            }
            [camera @ ("rear" | "front"), path] => report(out, platform.photo(camera, path)),
            _ => writeln!(out, "usage: camera rear|front NEW_FILE, or camera probe rear|front [PIN]"),
        },
        ("web", rest) => match rest.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["password"] => report(out, platform.web_password(None)),
            ["password", password] => report(out, platform.web_password(Some(password))),
            _ => writeln!(out, "usage: web password [NEW|off]"),
        },
        ("modem", "") => report(out, platform.modem()),
        ("power", args) => match crate::supply::parse_command(args) {
            Ok(mode) => report(out, platform.power_supply(mode)),
            Err(usage) => writeln!(out, "{usage}"),
        },
        ("gpu", args) => match args.trim() {
            "" => report(out, platform.gpu(0)),
            step => match step.parse::<usize>() {
                Ok(step) if step < crate::gpu::VIEWS.len() => report(out, platform.gpu(step)),
                _ => writeln!(out, "usage: gpu [VIEW], VIEW 0 to {}", crate::gpu::VIEWS.len() - 1),
            },
        },
        ("gps", args) => match crate::gps::parse_command(&args.split_whitespace().collect::<Vec<_>>()) {
            Some(command) => report(out, platform.gps(command)),
            None => writeln!(out, "{}", crate::gps::USAGE),
        },
        ("fm", args) => match crate::fm::parse_command(&args.split_whitespace().collect::<Vec<_>>()) {
            Some(command) => report(out, platform.radio(command)),
            None => writeln!(out, "{}", crate::fm::USAGE),
        },
        (name, args) if crate::devices::parse_command(name, args).is_some() => {
            match crate::devices::parse_command(name, args) {
                Some(Ok(command)) => report(out, platform.hardware(command)),
                Some(Err(usage)) => writeln!(out, "{usage}"),
                None => Ok(()),
            }
        }
        ("reboot", "") => writeln!(out, "reboot failed: {}", platform.reboot(None)),
        ("reboot", target @ ("download" | "recovery")) => {
            writeln!(out, "reboot failed: {}", platform.reboot(Some(target)))
        }
        ("screen", "on") => {
            platform.set_screen(true);
            Ok(())
        }
        ("screen", "off") => {
            platform.set_screen(false);
            Ok(())
        }
        ("ui", rest) => match rest.split_whitespace().collect::<Vec<_>>().as_slice() {
            ["tap", x, y] => match (x.parse(), y.parse()) {
                (Ok(x), Ok(y)) => {
                    platform.touch(&[(x, y)]);
                    Ok(())
                }
                _ => writeln!(out, "usage: ui tap X Y"),
            },
            ["drag", numbers @ ..] if numbers.len() == 4 => {
                match numbers.iter().map(|number| number.parse::<i32>()).collect::<Result<Vec<_>, _>>() {
                    Ok(n) => {
                        platform.touch(&drag_path((n[0], n[1]), (n[2], n[3])));
                        Ok(())
                    }
                    Err(_) => writeln!(out, "usage: ui drag X1 Y1 X2 Y2"),
                }
            }
            _ => writeln!(out, "usage: ui tap X Y, or ui drag X1 Y1 X2 Y2"),
        },
        ("poweroff", _) => writeln!(out, "poweroff failed: {}", platform.power_off()),
        _ => writeln!(out, "unknown command: {line} (try help)"),
    }
}

/// Prints a result, or its error, which is never the passphrase.
fn report(out: &mut impl Write, result: io::Result<String>) -> io::Result<()> {
    match result {
        Ok(text) => writeln!(out, "{text}"),
        Err(err) => writeln!(out, "error: {err}"),
    }
}

fn list(path: &str, out: &mut impl Write) -> io::Result<()> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(err) => return writeln!(out, "ls: {path}: {err}"),
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|entry| {
            let mut name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                name.push('/');
            }
            name
        })
        .collect();
    names.sort();
    for name in names {
        writeln!(out, "{name}")?;
    }
    Ok(())
}

/// A finger's path from one point to another, in ten even steps.
fn drag_path(from: (i32, i32), to: (i32, i32)) -> Vec<(i32, i32)> {
    (0..=10).map(|step| (from.0 + (to.0 - from.0) * step / 10, from.1 + (to.1 - from.1) * step / 10)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake {
        reboots: RefCell<Vec<Option<String>>>,
        screens: RefCell<Vec<bool>>,
        touches: RefCell<Vec<Vec<(i32, i32)>>>,
    }

    impl Platform for Fake {
        fn kernel_log(&self) -> io::Result<Vec<u8>> {
            Ok((1..=60).map(|n| format!("line {n}\n")).collect::<String>().into_bytes())
        }
        fn reboot(&self, target: Option<&str>) -> io::Error {
            self.reboots.borrow_mut().push(target.map(str::to_string));
            io::Error::other("fake")
        }
        fn power_off(&self) -> io::Error {
            io::Error::other("fake")
        }
        fn init_log(&self) -> io::Result<String> {
            Ok("[0.5] started\n".into())
        }
        fn touch(&self, path: &[(i32, i32)]) {
            self.touches.borrow_mut().push(path.to_vec());
        }
        fn set_screen(&self, on: bool) {
            self.screens.borrow_mut().push(on);
        }
        fn run_stock_shell(&self, line: &str) -> io::Result<Vec<u8>> {
            Ok(format!("ran {line}").into_bytes())
        }
        fn wifi_status(&self) -> io::Result<String> {
            Ok("startup: ready".into())
        }
        fn wifi_join(&self, credentials: &crate::wifi::Credentials) -> io::Result<String> {
            Ok(format!("joining {}", credentials.ssid))
        }
        fn wifi_forget(&self) -> io::Result<String> {
            Err(io::Error::other("not joined"))
        }
        fn dhcp(&self) -> io::Result<String> {
            Ok("address 192.0.2.5/24".into())
        }
        fn bluetooth(&self, switch: Option<bool>) -> io::Result<String> {
            Ok(format!("bluetooth {switch:?}"))
        }
        fn run_alpine(&self, line: &str) -> io::Result<Vec<u8>> {
            Ok(format!("alpine ran {line}").into_bytes())
        }
        fn receive_file(&self, path: &str, port: u16) -> io::Result<u64> {
            Ok((path.len() + usize::from(port)) as u64)
        }
        fn photo(&self, camera: &str, path: &str) -> io::Result<String> {
            Ok(format!("photo {camera} {path}"))
        }
        fn camera_probe(&self, camera: &str, pulse: Option<u32>) -> io::Result<String> {
            Ok(format!("probe {camera} {pulse:?}"))
        }
        fn camera_peek(&self, address: u32, count: usize) -> io::Result<String> {
            Ok(format!("peek {address:x} {count}"))
        }
        fn camera_poke(&self, address: u32, value: u32) -> io::Result<String> {
            Ok(format!("poke {address:x} {value:x}"))
        }
        fn camera_mclk(&self, camera: &str) -> io::Result<String> {
            Ok(format!("mclk {camera}"))
        }
        fn hardware(&self, command: crate::devices::Command) -> io::Result<String> {
            Ok(format!("hardware {command:?}"))
        }

        fn radio(&self, command: crate::fm::Command) -> io::Result<String> {
            Ok(format!("radio {command:?}"))
        }

        fn gps(&self, command: crate::gps::Command) -> io::Result<String> {
            Ok(format!("gps {command:?}"))
        }

        fn gpu(&self, view: usize) -> io::Result<String> {
            Ok(format!("gpu view {view}"))
        }

        fn modem(&self) -> io::Result<String> {
            Ok("modem ready".to_string())
        }

        fn power_supply(&self, mode: Option<crate::supply::Mode>) -> io::Result<String> {
            Ok(format!("supply {mode:?}"))
        }

        fn touch_wake(&self, on: Option<bool>) -> io::Result<String> {
            Ok(format!("touch wake {on:?}"))
        }

        fn display(&self, brightness: Option<u8>, timeout: Option<u32>) -> io::Result<String> {
            Ok(format!("display {brightness:?} {timeout:?}"))
        }

        fn passcode(&self, code: Option<&str>) -> io::Result<String> {
            Ok(format!("passcode {code:?}"))
        }

        fn web_password(&self, password: Option<&str>) -> io::Result<String> {
            Ok(format!("web password {password:?}"))
        }
    }

    #[test]
    fn power_commands_reach_the_platform() {
        let fake = Fake::default();
        assert!(session("power\n", &fake).contains("supply None"));
        assert!(session("power limit 4050\n", &fake).contains("supply Some(Limit(4050))"));
        assert!(session("power direct\n", &fake).contains("supply Some(Direct)"));
        assert!(session("power limit 3000\n", &fake).contains("usage: power"));
    }

    #[test]
    fn hardware_commands_reach_the_platform() {
        let fake = Fake::default();
        assert!(session("vibrate 200\n", &fake).contains("hardware Vibrate(200)"));
        assert!(session("torch maybe\n", &fake).contains("usage: torch [front] on|off"));
        assert!(session("help\n", &fake).contains("sdcard"));
        assert!(session("fm on 98.9\n", &fake).contains("radio On(Some(9890))"));
        assert!(session("fm sideways\n", &fake).contains("usage: fm"));
        assert!(session("gps on\n", &fake).contains("gps On"));
        assert!(session("gps sideways\n", &fake).contains("usage: gps"));
        assert!(session("gpu 2\n", &fake).contains("gpu view 2"));
        assert!(session("gpu 99\n", &fake).contains("usage: gpu"));
        assert!(session("modem\n", &fake).contains("modem ready"));
    }

    #[test]
    fn web_password_takes_one_word() {
        let fake = Fake::default();
        assert!(session("web password\n", &fake).contains("web password None"));
        assert!(session("web password s3cret-value\n", &fake).contains("web password Some(\"s3cret-value\")"));
        assert!(session("web password off\n", &fake).contains("web password Some(\"off\")"));
        assert!(session("web password two words\n", &fake).contains("usage: web password"));
    }

    fn session(input: &str, fake: &Fake) -> String {
        let mut out = Vec::new();
        run(input.as_bytes(), &mut out, fake).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn prompts_after_every_line() {
        let text = session("\nhelp\n", &Fake::default());
        assert_eq!(text.matches(PROMPT).count(), 3);
        assert!(text.contains("reboot [TARGET]"));
    }

    #[test]
    fn dmesg_shows_the_tail() {
        let text = session("dmesg 2\n", &Fake::default());
        assert!(text.contains("line 59\nline 60\n"));
        assert!(!text.contains("line 58"));
        assert!(session("dmesg\n", &Fake::default()).contains("line 11\n"));
        assert!(session("dmesg x\n", &Fake::default()).contains("usage"));
    }

    #[test]
    fn camera_takes_a_side_and_a_file() {
        let fake = Fake::default();
        assert!(session("camera rear /data/a.jpg
", &fake).contains("photo rear /data/a.jpg"));
        assert!(session("camera front /data/b.jpg
", &fake).contains("photo front /data/b.jpg"));
        assert!(session("camera probe front
", &fake).contains("probe front"));
        assert!(session("camera probe front 79
", &fake).contains("probe front Some(79)"));
        assert!(session("camera probe front 96
", &fake).contains("usage: camera probe"));
        assert!(session("camera peek 0x15008200 4
", &fake).contains("peek 15008200 4"));
        assert!(session("camera peek zz
", &fake).contains("usage"));
        assert!(session("camera poke 10211c80 5666646
", &fake).contains("poke 10211c80 5666646"));
        assert!(session("camera mclk rear
", &fake).contains("mclk rear"));
        assert!(session("camera back /data/a.jpg
", &fake).contains("usage"));
        assert!(session("camera rear
", &fake).contains("usage"));
    }

    #[test]
    fn reboot_accepts_only_known_targets() {
        let fake = Fake::default();
        let text = session("reboot\nreboot download\nreboot bootloader\n", &fake);
        assert_eq!(*fake.reboots.borrow(), vec![None, Some("download".to_string())]);
        assert!(text.contains("unknown command: reboot bootloader"));
    }

    #[test]
    fn screen_takes_on_or_off() {
        let fake = Fake::default();
        let text = session("screen off\nscreen on\nscreen dim\n", &fake);
        assert_eq!(*fake.screens.borrow(), vec![false, true]);
        assert!(text.contains("unknown command: screen dim"));
    }

    #[test]
    fn tap_needs_a_position() {
        let fake = Fake::default();
        let text = session("ui tap 10 20\nui tap 10\nui tap x 20\nui\nui drag 1 2 3\nui drag 1 2 x 4\n", &fake);
        assert_eq!(*fake.touches.borrow(), vec![vec![(10, 20)]]);
        assert_eq!(text.matches("usage: ui tap X Y").count(), 4);
        assert_eq!(text.matches("usage: ui drag X1 Y1 X2 Y2").count(), 1);
        let fake = Fake::default();
        session("ui drag 0 0 10 100\n", &fake);
        let path = fake.touches.borrow()[0].clone();
        assert_eq!((path.len(), path[0], path[5], path[10]), (11, (0, 0), (5, 50), (10, 100)));
    }

    #[test]
    fn reads_writes_and_lists_files() {
        let dir = std::env::temp_dir().join(format!("j2-shell-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        let file = dir.join("value");
        let text = session(&format!("write {} 42\ncat {}\nls {}\n", file.display(), file.display(), dir.display()), &Fake::default());
        assert_eq!(fs::read_to_string(&file).unwrap(), "42");
        assert!(text.contains("42\n"));
        assert!(text.contains("sub/\nvalue\n"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sh_passes_the_whole_line() {
        let text = session("sh ls -l /system | head\nsh\n", &Fake::default());
        assert!(text.contains("ran ls -l /system | head\n"));
        assert!(text.contains("usage: sh LINE"));
    }

    #[test]
    fn display_sets_brightness_or_timeout() {
        let fake = Fake::default();
        assert!(session("display\n", &fake).contains("display None None"));
        assert!(session("display brightness 120\n", &fake).contains("display Some(120) None"));
        assert!(session("display timeout 300\n", &fake).contains("display None Some(300)"));
        assert!(session("display brightness 999\n", &fake).contains("usage"));
        assert!(session("display dim\n", &fake).contains("usage"));
    }

    #[test]
    fn touch_wake_takes_on_or_off() {
        let fake = Fake::default();
        assert!(session("touch wake\n", &fake).contains("touch wake None"));
        assert!(session("touch wake on\n", &fake).contains("touch wake Some(true)"));
        assert!(session("touch wake off\n", &fake).contains("touch wake Some(false)"));
        assert!(session("touch wake maybe\n", &fake).contains("unknown command"));
    }

    #[test]
    fn passcode_takes_digits_or_off() {
        let fake = Fake::default();
        assert!(session("passcode
", &fake).contains("passcode None"));
        assert!(session("passcode 1234
", &fake).contains("passcode Some(\"1234\")"));
        assert!(session("passcode off
", &fake).contains("passcode Some(\"off\")"));
    }

    #[test]
    fn bluetooth_takes_on_or_off() {
        let fake = Fake::default();
        assert!(session("bluetooth\n", &fake).contains("bluetooth None"));
        assert!(session("bluetooth on\n", &fake).contains("bluetooth Some(true)"));
        assert!(session("bluetooth off\n", &fake).contains("bluetooth Some(false)"));
        assert!(session("bluetooth maybe\n", &fake).contains("unknown command"));
    }

    #[test]
    fn wifi_commands_reach_the_platform() {
        let text = session("wifi
wifi join \"my net\" password1
wifi forget
dhcp
wifi join x short
", &Fake::default());
        assert!(text.contains("startup: ready"));
        // The SSID is passed on as hex.
        assert!(text.contains("joining 6d79206e6574"));
        assert!(text.contains("error: not joined"));
        assert!(text.contains("address 192.0.2.5/24"));
        assert!(text.contains("wifi: the passphrase must be 8 to 63"));
        assert!(!text.contains("password1
"));
    }

    #[test]
    fn alpine_and_recv_parse_their_arguments() {
        let text = session("alpine apk add openssh
recv /data/x 5202
recv /data/x
recv /data/x port
", &Fake::default());
        assert!(text.contains("alpine ran apk add openssh
"));
        assert!(text.contains("received 5209 bytes"));
        assert_eq!(text.matches("usage: recv NEW_FILE PORT").count(), 2);
    }

    #[test]
    fn reports_errors_and_unknown_commands() {
        let text = session("cat /no/such/file\nfrobnicate\nwrite onlypath\n", &Fake::default());
        assert!(text.contains("cat: /no/such/file:"));
        assert!(text.contains("unknown command: frobnicate"));
        assert!(text.contains("usage: write PATH VALUE"));
    }
}
