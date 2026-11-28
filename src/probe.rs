//! A read-only device report. It only reads /proc and /sys, so it is safe to run
//! under stock Android as well as from the console.

use std::fs;

const SOURCES: &[(&str, &str)] = &[
    ("kernel", "/proc/version"),
    ("uptime", "/proc/uptime"),
    ("boot mode", "/sys/class/BOOT/BOOT/boot/boot_mode"),
    ("usb state", "/sys/class/android_usb/android0/state"),
    ("usb functions", "/sys/class/android_usb/android0/functions"),
    ("cpus online", "/sys/devices/system/cpu/online"),
    ("battery %", "/sys/class/power_supply/battery/capacity"),
];

pub fn report() -> String {
    let mut out = String::from("j2-init device report\n");
    for (label, path) in SOURCES {
        let value = fs::read_to_string(path).map_or_else(|err| format!("({err})"), |text| text.trim().to_string());
        out.push_str(&format!("{label:14} {value}\n"));
    }
    if let Ok(cpuinfo) = fs::read_to_string("/proc/cpuinfo") {
        if let Some(line) = cpuinfo.lines().find(|line| line.starts_with("Hardware")) {
            out.push_str(&format!("{:14} {}\n", "hardware", field(line)));
        }
    }
    if let Ok(meminfo) = fs::read_to_string("/proc/meminfo") {
        for line in meminfo.lines().filter(|line| line.starts_with("MemTotal") || line.starts_with("MemAvailable")) {
            out.push_str(&format!("{:14} {}\n", line.split(':').next().unwrap_or(""), field(line)));
        }
    }
    out
}

/// The value after the first colon, trimmed.
fn field(line: &str) -> &str {
    line.split_once(':').map_or("", |(_, value)| value.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_always_has_every_label() {
        let text = report();
        for (label, _) in SOURCES {
            assert!(text.contains(label), "{label} missing");
        }
    }

    #[test]
    fn field_takes_the_value() {
        assert_eq!(field("Hardware\t: Samsung board"), "Samsung board");
        assert_eq!(field("no colon"), "");
    }
}
