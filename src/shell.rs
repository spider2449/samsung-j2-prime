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
  ui tap X Y            act as if the screen were touched at X Y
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
    /// Acts as if a finger touched the screen at a position and lifted.
    fn tap(&self, x: i32, y: i32);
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

fn execute(line: &str, out: &mut impl Write, platform: &impl Platform) -> io::Result<()> {
    let (command, rest) = line.split_once(' ').map_or((line, ""), |(c, r)| (c, r.trim()));
    match (command, rest) {
        ("", _) => Ok(()),
        ("help", _) => write!(out, "{HELP}"),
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
                    platform.tap(x, y);
                    Ok(())
                }
                _ => writeln!(out, "usage: ui tap X Y"),
            },
            _ => writeln!(out, "usage: ui tap X Y"),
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Fake {
        reboots: RefCell<Vec<Option<String>>>,
        screens: RefCell<Vec<bool>>,
        taps: RefCell<Vec<(i32, i32)>>,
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
        fn tap(&self, x: i32, y: i32) {
            self.taps.borrow_mut().push((x, y));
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
        let text = session("ui tap 10 20\nui tap 10\nui tap x 20\nui\n", &fake);
        assert_eq!(*fake.taps.borrow(), vec![(10, 20)]);
        assert_eq!(text.matches("usage: ui tap X Y").count(), 3);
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
