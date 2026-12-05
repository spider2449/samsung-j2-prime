//! The cellular modem, started with MediaTek's stock tools as Android does.
//!
//! The bootloader loads the modem's image. `ccci_mdinit` boots it and watches it,
//! and `ccci_fsd` serves the modem's files: its NVRAM in `nvdata` (as
//! `/data/nvram/md`) and its protected records, such as the IMEI, in the
//! `protect1` and `protect2` partitions (as `/protect_f` and `/protect_s`). The
//! file server waits for the property `mtk.md1.status`, which the starter sets
//! through the property service.
//!
//! The starter asks init to start and stop Android services with `ctl.start` and
//! `ctl.stop`. The file server is one, and is really restarted; the others (the
//! radio interface daemon, the modem logger) do not exist here, so only their
//! `init.svc.*` state follows the request, which lets the starter carry on.
//!
//! The radio starts off. GPS turns it on: the receiver shares the modem's clock,
//! which the modem corrects only while its radio listens to the cells, and
//! without that the receiver hears no satellite. With no SIM it only listens.

/// The modem's state, from `mtk.md1.status`.
pub fn describe(status: Option<&str>) -> String {
    match status {
        None | Some("") => "modem not started".to_string(),
        Some("ready") => "modem ready".to_string(),
        Some(other) => format!("modem {other}"),
    }
}

/// What a `ctl.start` or `ctl.stop` request does: the `init.svc.` state to record,
/// and whether it is the file server, which init runs.
pub fn control(name: &str, service: &str) -> Option<(String, &'static str, bool)> {
    let state = match name {
        "ctl.start" | "ctl.restart" => "running",
        "ctl.stop" => "stopped",
        _ => return None,
    };
    // Some requests carry arguments after a colon.
    let service = service.split(':').next().unwrap_or(service);
    if service.is_empty() || !service.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-') {
        return None;
    }
    Some((format!("init.svc.{service}"), state, service == FILE_SERVER))
}

pub const FILE_SERVER: &str = "ccci_fsd";

/// Whether an AT reply is complete: `Some(true)` for OK, `Some(false)` for an error.
pub fn reply_finished(reply: &str) -> Option<bool> {
    reply.lines().map(str::trim).find_map(|line| match line {
        "OK" => Some(true),
        "ERROR" => Some(false),
        _ if line.starts_with("+CME ERROR") || line.starts_with("+CMS ERROR") => Some(false),
        _ => None,
    })
}

#[cfg(target_os = "linux")]
pub use device::*;

#[cfg(target_os = "linux")]
mod device {
    use super::*;
    use std::fs;
    use std::io;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process::{Child, Stdio};
    use std::sync::Mutex;
    use std::time::Duration;

    const STARTER: &str = "/system/bin/ccci_mdinit";
    const SERVER: &str = "/system/bin/ccci_fsd";
    const NODES: &str = "/sys/class/ccci_node";
    const NVDATA_DEVICE: &str = "/dev/nvdata";
    pub const NVDATA_DIR: &str = "/nvdata";
    const NVRAM_LINK: &str = "/data/nvram";
    /// Device node and mount point of the protected records.
    const PROTECTED: &[(&str, &str)] = &[("/dev/protect1", "/protect_f"), ("/dev/protect2", "/protect_s")];
    const SETTINGS_DIR: &str = "/data/ccci_cfg";
    const MS_NOATIME: u64 = 1024;

    static SERVER_PROCESS: Mutex<Option<Child>> = Mutex::new(None);
    /// The AT port, which only one may open at a time.
    const AT_PORT: &str = "/dev/ttyC0";
    static AT: Mutex<()> = Mutex::new(());

    #[repr(C)]
    struct PollFd {
        fd: std::ffi::c_int,
        events: i16,
        revents: i16,
    }

    extern "C" {
        fn poll(fds: *mut PollFd, count: std::ffi::c_ulong, timeout: std::ffi::c_int) -> std::ffi::c_int;
    }

    /// Sends one AT command and returns the reply, once it ends in OK.
    pub fn at(command: &str) -> io::Result<String> {
        use std::io::{Read, Write};
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;
        use std::time::Instant;
        let _one = AT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut port = fs::File::options().read(true).write(true).custom_flags(0o4000).open(AT_PORT)?;
        port.write_all(format!("{command}\r").as_bytes())?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut reply = String::new();
        let mut buffer = [0u8; 512];
        while Instant::now() < deadline {
            let mut pending = PollFd { fd: port.as_raw_fd(), events: 1, revents: 0 };
            // SAFETY: one valid pollfd for the call duration.
            if unsafe { poll(&mut pending, 1, 200) } <= 0 {
                continue;
            }
            match port.read(&mut buffer) {
                Ok(count) => reply.push_str(&String::from_utf8_lossy(&buffer[..count])),
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => continue,
                Err(err) => return Err(err),
            }
            match reply_finished(&reply) {
                Some(true) => return Ok(reply),
                Some(false) => return Err(io::Error::other(format!("{command}: {}", reply.trim()))),
                None => {}
            }
        }
        Err(io::Error::new(io::ErrorKind::TimedOut, format!("{command}: no reply")))
    }

    /// Turns the radio on (listening, with no SIM) or off.
    pub fn radio(on: bool) -> io::Result<()> {
        at(if on { "AT+CFUN=1" } else { "AT+CFUN=4" })?;
        crate::pid1::log(if on { "modem: radio on" } else { "modem: radio off" });
        Ok(())
    }

    /// Starts the modem: its files, then the file server, then the starter, which
    /// keeps running and watching the modem.
    pub fn start() -> io::Result<()> {
        make_nodes()?;
        mount_files()?;
        fs::create_dir_all(SETTINGS_DIR)?;
        start_server()?;
        crate::pid1::set_property("init.svc.ccci_fsd", "running")?;
        // The file server opens its port before the modem asks for anything.
        std::thread::sleep(Duration::from_secs(1));
        crate::pid1::stock_command(STARTER).arg("0").stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        crate::pid1::log("modem: starting");
        Ok(())
    }

    /// Runs a `ctl.start` or `ctl.stop` request: restarts the file server, and
    /// records the state of any service.
    pub fn control_request(name: &str, value: &str) -> io::Result<String> {
        let Some((property, state, server)) = control(name, value) else {
            return Err(io::Error::other(format!("not understood: {name} {value}")));
        };
        if server {
            if state == "running" {
                start_server()?;
            } else {
                stop_server();
            }
        }
        crate::pid1::set_property(&property, state)?;
        Ok(format!("{property}={state}"))
    }

    /// Starts the file server, unless it runs.
    pub fn start_server() -> io::Result<()> {
        let mut server = SERVER_PROCESS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(child) = server.as_mut() {
            if crate::pid1::with_child_waited(|| child.try_wait())?.is_none() {
                return Ok(());
            }
        }
        *server = Some(crate::pid1::stock_command(SERVER).arg("0").stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
        Ok(())
    }

    pub fn stop_server() {
        let mut server = SERVER_PROCESS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(mut child) = server.take() {
            let _ = child.kill();
            let _ = crate::pid1::with_child_waited(|| child.wait());
        }
    }

    /// The `/dev` nodes for the modem's ports, as Android's ueventd makes them.
    fn make_nodes() -> io::Result<()> {
        for entry in fs::read_dir(NODES)? {
            let entry = entry?;
            let path = Path::new("/dev").join(entry.file_name());
            if path.exists() {
                continue;
            }
            let dev = fs::read_to_string(entry.path().join("dev"))?;
            let (major, minor) =
                crate::usb::parse_dev(&dev).ok_or_else(|| io::Error::other(format!("bad device number: {dev}")))?;
            crate::pid1::make_char_device(&path.to_string_lossy(), major, minor, 0o660)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o660))?;
        }
        Ok(())
    }

    /// nvdata, read-write as Android has it, at /nvdata and as /data/nvram. GPS
    /// reads its calibration there too.
    pub fn mount_nvdata() -> io::Result<()> {
        static MOUNTING: Mutex<()> = Mutex::new(());
        let _one = MOUNTING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        fs::create_dir_all(NVDATA_DIR)?;
        if !is_mounted(NVDATA_DIR)? {
            crate::devices::mount_ext4(NVDATA_DEVICE, NVDATA_DIR, MS_NOATIME)?;
        }
        if fs::symlink_metadata(NVRAM_LINK).is_err() {
            std::os::unix::fs::symlink(NVDATA_DIR, NVRAM_LINK)?;
        }
        Ok(())
    }

    /// nvdata and the protected partitions.
    fn mount_files() -> io::Result<()> {
        mount_nvdata()?;
        for (node, dir) in PROTECTED {
            fs::create_dir_all(dir)?;
            if !is_mounted(dir)? {
                crate::devices::mount_ext4(node, dir, MS_NOATIME)?;
            }
        }
        Ok(())
    }

    pub fn is_mounted(dir: &str) -> io::Result<bool> {
        Ok(fs::read_to_string("/proc/mounts")?.lines().any(|line| line.split(' ').nth(1) == Some(dir)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_requests_record_service_states() {
        assert_eq!(control("ctl.start", "emdlogger1"), Some(("init.svc.emdlogger1".to_string(), "running", false)));
        assert_eq!(control("ctl.stop", "ccci_fsd"), Some(("init.svc.ccci_fsd".to_string(), "stopped", true)));
        assert_eq!(control("ctl.start", "dhcpcd_wlan0:-B"), Some(("init.svc.dhcpcd_wlan0".to_string(), "running", false)));
        assert_eq!(control("ctl.start", "../x"), None);
        assert_eq!(control("ctl.bogus", "x"), None);
    }

    #[test]
    fn knows_when_a_reply_ends() {
        assert_eq!(reply_finished("AT+CFUN=1\r\r\n"), None);
        assert_eq!(reply_finished("\r\n+CFUN: 1\r\n\r\nOK\r\n"), Some(true));
        assert_eq!(reply_finished("\r\n+CME ERROR: 10\r\n"), Some(false));
        assert_eq!(reply_finished("ERROR\r\n"), Some(false));
        assert_eq!(reply_finished("+COPS: (1,\"OK\")"), None);
    }

    #[test]
    fn describes_the_status() {
        assert_eq!(describe(None), "modem not started");
        assert_eq!(describe(Some("ready")), "modem ready");
        assert_eq!(describe(Some("wait to reset")), "modem wait to reset");
    }
}
