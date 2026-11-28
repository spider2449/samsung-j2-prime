//! USB serial gadget setup through the kernel's android_usb sysfs interface.
//!
//! The stock `init.mt6735.usb.rc` uses 04e8:685d for `acm`, which is also the ID of
//! Download mode, so Windows would bind Samsung's modem driver and flashing tools
//! would mistake the console for Download mode. MediaTek's 0e8d:2007 with device
//! class 02 (CDC) gets Windows' built-in usbser driver instead, as on the A32.

use std::fs;
use std::io;
use std::path::Path;

#[cfg(target_os = "linux")]
pub const ANDROID_USB: &str = "/sys/class/android_usb/android0";
#[cfg(target_os = "linux")]
pub const SERIAL_SYSFS_DEV: &str = "/sys/class/tty/ttyGS0/dev";
#[cfg(target_os = "linux")]
pub const STATE: &str = "/sys/class/android_usb/android0/state";

/// Sysfs writes as (attribute, value), in order.
const ACM_SEQUENCE: &[(&str, &str)] = &[
    ("enable", "0"),
    ("idVendor", "0e8d"),
    ("idProduct", "2007"),
    ("f_acm/instances", "1"),
    ("functions", "acm"),
    ("bDeviceClass", "02"),
    ("enable", "1"),
];

/// Applies the serial-only sequence under `root`, stopping at the first failed write.
pub fn enable_serial(root: &Path) -> io::Result<()> {
    for (attribute, value) in ACM_SEQUENCE {
        fs::write(root.join(attribute), value)
            .map_err(|err| io::Error::new(err.kind(), format!("{attribute}: {err}")))?;
    }
    Ok(())
}

/// Parses a sysfs `major:minor` device number.
pub fn parse_dev(text: &str) -> Option<(u32, u32)> {
    let (major, minor) = text.trim().split_once(':')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_the_sequence_in_order() {
        let dir = std::env::temp_dir().join(format!("j2-usb-{}", std::process::id()));
        fs::create_dir_all(dir.join("f_acm")).unwrap();
        enable_serial(&dir).unwrap();
        assert_eq!(fs::read_to_string(dir.join("enable")).unwrap(), "1");
        assert_eq!(fs::read_to_string(dir.join("idVendor")).unwrap(), "0e8d");
        assert_eq!(fs::read_to_string(dir.join("functions")).unwrap(), "acm");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stops_at_the_first_failure() {
        let dir = std::env::temp_dir().join(format!("j2-usb-missing-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let err = enable_serial(&dir).unwrap_err();
        assert!(err.to_string().starts_with("f_acm/instances"));
        assert!(!dir.join("functions").exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn parses_device_numbers() {
        assert_eq!(parse_dev("229:0\n"), Some((229, 0)));
        assert_eq!(parse_dev("229"), None);
        assert_eq!(parse_dev("a:b"), None);
    }
}
