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
    fn describes_the_status() {
        assert_eq!(describe(None), "modem not started");
        assert_eq!(describe(Some("ready")), "modem ready");
        assert_eq!(describe(Some("wait to reset")), "modem wait to reset");
    }
}
