//! Charger mode: the bootloader starts the kernel this way when USB is plugged into
//! a powered-off phone, so a power off with USB attached comes back here. The phone
//! should then look off and only charge, as under Android. No I/O here, so the
//! decisions run in unit tests.

/// Readings in a row without a charger before powering off, so that a glitch in
/// charger detection does not end the charge.
const UNPLUGGED_READINGS: u32 = 3;

/// Whether the bootloader started the kernel in charger mode. On this phone
/// `/sys/class/BOOT/BOOT/boot/boot_mode` then reads 10, not MediaTek's usual 8.
pub fn is_charger_boot(cmdline: &str) -> bool {
    cmdline.split_whitespace().any(|word| word == "androidboot.mode=charger")
}

/// Whether a power supply's `online` file says it is attached.
pub fn online(text: &str) -> bool {
    text.trim() == "1"
}

/// Counts readings without a charger.
#[derive(Default)]
pub struct Unplug {
    readings: u32,
}

impl Unplug {
    /// Takes one reading. Returns true once the charger has been gone long enough.
    pub fn update(&mut self, attached: bool) -> bool {
        self.readings = if attached { 0 } else { self.readings + 1 };
        self.readings >= UNPLUGGED_READINGS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_charger_mode_on_the_command_line() {
        assert!(is_charger_boot("lcm=1 androidboot.mode=charger sec_debug=0\n"));
        assert!(!is_charger_boot("lcm=1 androidboot.mode=normal"));
        assert!(!is_charger_boot("xandroidboot.mode=charger"));
    }

    #[test]
    fn reads_online_files() {
        assert!(online("1\n"));
        assert!(!online("0\n"));
        assert!(!online(""));
    }

    #[test]
    fn powers_off_only_after_readings_in_a_row() {
        let mut unplug = Unplug::default();
        assert!(!unplug.update(false));
        assert!(!unplug.update(false));
        assert!(!unplug.update(true));
        assert!(!unplug.update(false));
        assert!(!unplug.update(false));
        assert!(unplug.update(false));
    }
}
