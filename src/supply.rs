//! How the phone takes its power, for a phone left on USB or wired to a supply.
//!
//! - `battery`: as stock, the charger fills the battery to the driver's 4.34 V.
//! - `limit MV`: the charger holds the battery at MV. The S2MU005 here is revision 3,
//!   which Samsung's driver says has no buck-only mode, and every way the driver
//!   turns charging off (`store_mode`, `batt_slate_mode`) runs the phone from the
//!   battery (measured -150 mA). A lower float voltage does what is wanted: above it
//!   the battery runs the phone until it falls to MV, then the charger carries the
//!   phone from USB and the battery current stays near 0 (measured 0 to 25 mA at
//!   4.20 V on 2026-12-05).
//! - `direct`: the phone runs from a supply on the battery contacts, or a dummy
//!   battery. The fuel gauge's percentage means nothing then, so only a low voltage
//!   powers the phone off.
//!
//! In `limit` and `direct`, power on USB starts the phone: charger mode restarts
//! into a normal start, so the phone comes back by itself after a power cut. No I/O
//! here, so the decisions run in unit tests.

/// The driver's own float voltage, read from `batt_tune_float_voltage` on this phone,
/// for when the attribute cannot be read.
pub const STOCK_MILLIVOLTS: u32 = 4340;
/// The driver takes 4001 to 4400 mV; 4010 is about 70% on this battery.
pub const LOWEST_MILLIVOLTS: u32 = 4010;
/// About 80% to 85% on this battery: less wear than full, still hours of reserve.
pub const DEFAULT_LIMIT_MILLIVOLTS: u32 = 4100;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Battery,
    Limit(u32),
    Direct,
}

impl Mode {
    /// Reads the saved setting: `battery`, `limit MV` or `direct`.
    pub fn parse(text: &str) -> Option<Mode> {
        let words: Vec<&str> = text.split_whitespace().collect();
        match words.as_slice() {
            ["battery"] => Some(Mode::Battery),
            ["direct"] => Some(Mode::Direct),
            ["limit"] => Some(Mode::Limit(DEFAULT_LIMIT_MILLIVOLTS)),
            ["limit", millivolts] => millivolts.parse().ok().filter(|mv| valid_limit(*mv)).map(Mode::Limit),
            _ => None,
        }
    }

    /// The text `parse` reads back.
    pub fn setting(self) -> String {
        match self {
            Mode::Battery => "battery".to_string(),
            Mode::Limit(millivolts) => format!("limit {millivolts}"),
            Mode::Direct => "direct".to_string(),
        }
    }

    pub fn describe(self) -> String {
        match self {
            Mode::Battery => "battery: charges to full, as stock".to_string(),
            Mode::Limit(millivolts) => format!(
                "limit {millivolts} mV: the battery stays at {millivolts} mV and USB runs the phone; \
                 power on USB starts the phone"
            ),
            Mode::Direct => "direct: runs from a supply on the battery contacts; \
                             only a low voltage powers off; power on USB starts the phone"
                .to_string(),
        }
    }

    /// For the panel's button, short enough for one line.
    pub fn label(self) -> String {
        match self {
            Mode::Battery => "BATTERY".to_string(),
            Mode::Limit(millivolts) => format!("LIMIT {}.{:02} V", millivolts / 1000, millivolts % 1000 / 10),
            Mode::Direct => "DIRECT".to_string(),
        }
    }

    /// The next mode for the panel's button: battery, limit, direct, then battery.
    pub fn next(self) -> Mode {
        match self {
            Mode::Battery => Mode::Limit(DEFAULT_LIMIT_MILLIVOLTS),
            Mode::Limit(_) => Mode::Direct,
            Mode::Direct => Mode::Battery,
        }
    }

    /// The charger's float voltage. `stock` is the driver's own.
    pub fn float_millivolts(self, stock: u32) -> u32 {
        match self {
            Mode::Limit(millivolts) => millivolts,
            Mode::Battery | Mode::Direct => stock,
        }
    }

    /// Whether the fuel gauge's percentage can say the battery is empty.
    pub fn trusts_percent(self) -> bool {
        self != Mode::Direct
    }

    /// Whether charger mode should go on to a normal start.
    pub fn starts_on_power(self) -> bool {
        self != Mode::Battery
    }
}

fn valid_limit(millivolts: u32) -> bool {
    (LOWEST_MILLIVOLTS..=STOCK_MILLIVOLTS).contains(&millivolts)
}

/// A console command: `None` shows the mode, else the mode to set.
pub fn parse_command(args: &str) -> Result<Option<Mode>, String> {
    if args.trim().is_empty() {
        return Ok(None);
    }
    Mode::parse(args).map(Some).ok_or_else(|| {
        format!("usage: power [battery | limit [MV] | direct], MV {LOWEST_MILLIVOLTS} to {STOCK_MILLIVOLTS}")
    })
}

/// Reads `batt_tune_float_voltage`, which shows the driver's own value even after a
/// lower one was written.
pub fn parse_stock(text: &str) -> u32 {
    text.trim().parse().ok().filter(|mv| (4000..=4400).contains(mv)).unwrap_or(STOCK_MILLIVOLTS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_and_writes_settings() {
        for mode in [Mode::Battery, Mode::Limit(4050), Mode::Direct] {
            assert_eq!(Mode::parse(&mode.setting()), Some(mode));
        }
        assert_eq!(Mode::parse("limit\n"), Some(Mode::Limit(DEFAULT_LIMIT_MILLIVOLTS)));
        assert_eq!(Mode::parse("limit 4000"), None);
        assert_eq!(Mode::parse("limit 4400"), None);
        assert_eq!(Mode::parse("limit x"), None);
        assert_eq!(Mode::parse(""), None);
        assert_eq!(Mode::parse("on"), None);
    }

    #[test]
    fn parses_commands() {
        assert_eq!(parse_command(""), Ok(None));
        assert_eq!(parse_command("limit 4200"), Ok(Some(Mode::Limit(4200))));
        assert_eq!(parse_command("direct"), Ok(Some(Mode::Direct)));
        assert!(parse_command("limit 3900").is_err());
    }

    #[test]
    fn only_battery_mode_charges_to_full_and_stays_off() {
        assert_eq!(Mode::Battery.float_millivolts(4340), 4340);
        assert_eq!(Mode::Limit(4100).float_millivolts(4340), 4100);
        assert_eq!(Mode::Direct.float_millivolts(4340), 4340);
        assert!(!Mode::Battery.starts_on_power());
        assert!(Mode::Limit(4100).starts_on_power());
        assert!(Mode::Direct.starts_on_power());
        assert!(Mode::Battery.trusts_percent());
        assert!(!Mode::Direct.trusts_percent());
    }

    #[test]
    fn the_panel_steps_through_the_modes() {
        assert_eq!(Mode::Battery.next(), Mode::Limit(DEFAULT_LIMIT_MILLIVOLTS));
        assert_eq!(Mode::Limit(4200).next(), Mode::Direct);
        assert_eq!(Mode::Direct.next(), Mode::Battery);
        assert_eq!(Mode::Limit(4100).label(), "LIMIT 4.10 V");
        assert_eq!(Mode::Limit(4015).label(), "LIMIT 4.01 V");
        assert!(Mode::Limit(4100).describe().starts_with("limit 4100 mV"));
    }

    #[test]
    fn reads_the_stock_float_voltage() {
        assert_eq!(parse_stock("4340\n"), 4340);
        assert_eq!(parse_stock("4100"), 4100);
        assert_eq!(parse_stock("0"), STOCK_MILLIVOLTS);
        assert_eq!(parse_stock(""), STOCK_MILLIVOLTS);
    }
}
