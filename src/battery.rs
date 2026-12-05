//! Watches the battery. Android's battery services do not run, so nothing else logs
//! the battery or turns the phone off before it is empty. The battery driver is
//! Samsung's `sec_battery`, with an S2MU005 charger and fuel gauge, not MediaTek's
//! as on the A32. No I/O here, so the decisions run in unit tests.

/// One reading of `/sys/class/power_supply/battery/uevent` and the charger.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    /// USB or mains power is attached.
    pub charger: bool,
    /// The driver's status, such as `Charging`, `Full`, `Not charging`, `Discharging`.
    pub status: String,
    /// The driver's health, such as `Good` or `Overheat`.
    pub health: String,
    pub present: bool,
    /// The fuel gauge's estimate, in percent.
    pub capacity: Option<u32>,
    pub millivolts: Option<u32>,
    /// In tenths of a degree Celsius.
    pub temperature: Option<i32>,
    /// As the driver reports it, in mA.
    pub current: Option<i32>,
}

impl Reading {
    /// Reads the `KEY=VALUE` lines of the battery's `uevent`. Unknown keys are left out.
    pub fn parse(uevent: &str, charger: bool) -> Reading {
        let mut reading = Reading { charger, ..Reading::default() };
        for line in uevent.lines() {
            let Some((key, value)) = line.trim().split_once('=') else {
                continue;
            };
            match key {
                "POWER_SUPPLY_STATUS" => reading.status = value.to_string(),
                "POWER_SUPPLY_HEALTH" => reading.health = value.to_string(),
                "POWER_SUPPLY_PRESENT" => reading.present = value == "1",
                "POWER_SUPPLY_CAPACITY" => reading.capacity = value.parse().ok(),
                // In microvolts.
                "POWER_SUPPLY_VOLTAGE_NOW" => reading.millivolts = value.parse::<u32>().ok().map(|uv| uv / 1000),
                "POWER_SUPPLY_TEMP" => reading.temperature = value.parse().ok(),
                "POWER_SUPPLY_CURRENT_NOW" => reading.current = value.parse().ok(),
                _ => {}
            }
        }
        reading
    }

    /// A driver that has not measured yet reads 0 V. Such a reading means nothing.
    pub fn is_ready(&self) -> bool {
        self.present && self.millivolts.is_some_and(|millivolts| millivolts > 0)
    }

    pub fn describe(&self) -> String {
        let show = |value: Option<String>| value.unwrap_or_else(|| "?".to_string());
        format!(
            "{}% {}, health {}, {} mV, {} mA, {} C, charger {}",
            show(self.capacity.map(|percent| percent.to_string())),
            self.status,
            self.health,
            show(self.millivolts.map(|millivolts| millivolts.to_string())),
            show(self.current.map(|current| current.to_string())),
            show(self.temperature.map(|tenths| format!("{}.{}", tenths / 10, (tenths % 10).abs()))),
            if self.charger { "attached" } else { "removed" },
        )
    }
}

/// Something worth a log line, or an action.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// The charger, the status or the health differs from the last reading.
    Changed,
    /// Running on a nearly empty battery. The phone should power off cleanly.
    Empty,
}

/// At or below this, the battery counts as empty. Either this or the voltage is
/// enough, because the percentage is only an estimate.
pub const EMPTY_PERCENT: u32 = 3;
// Lower than a working battery reads under this phone's light load.
const EMPTY_MILLIVOLTS: u32 = 3400;
// Readings in a row, so that one bad reading cannot turn the phone off.
const EMPTY_READINGS: u32 = 2;

#[derive(Default)]
pub struct Monitor {
    last: Option<(bool, String, String)>,
    empty_readings: u32,
}

impl Monitor {
    /// Takes a reading and returns what changed. `empty_percent` is normally
    /// `EMPTY_PERCENT`; a test image raises it to try the power off. `None` leaves
    /// only the voltage, for a supply on the battery contacts, where the fuel
    /// gauge's percentage means nothing.
    pub fn update(&mut self, reading: &Reading, empty_percent: Option<u32>) -> Vec<Event> {
        let mut events = Vec::new();
        if !reading.is_ready() {
            return events;
        }
        let state = (reading.charger, reading.status.clone(), reading.health.clone());
        if self.last.replace(state.clone()).is_some_and(|last| last != state) {
            events.push(Event::Changed);
        }

        let low = reading.capacity.zip(empty_percent).is_some_and(|(percent, empty)| percent <= empty)
            || reading.millivolts.is_some_and(|millivolts| millivolts < EMPTY_MILLIVOLTS);
        self.empty_readings = if !reading.charger && low { self.empty_readings + 1 } else { 0 };
        if self.empty_readings == EMPTY_READINGS {
            events.push(Event::Empty);
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // As read on the phone in charger mode on 2026-11-29.
    const CHARGING: &str = "POWER_SUPPLY_NAME=battery
POWER_SUPPLY_STATUS=Charging
POWER_SUPPLY_CHARGE_TYPE=Fast
POWER_SUPPLY_HEALTH=Good
POWER_SUPPLY_PRESENT=1
POWER_SUPPLY_ONLINE=4
POWER_SUPPLY_TECHNOLOGY=Li-ion
POWER_SUPPLY_VOLTAGE_NOW=4250000
POWER_SUPPLY_VOLTAGE_AVG=4250000
POWER_SUPPLY_CURRENT_NOW=61
POWER_SUPPLY_CURRENT_AVG=66
POWER_SUPPLY_CHARGE_NOW=1
POWER_SUPPLY_CAPACITY=96
POWER_SUPPLY_TEMP=275
POWER_SUPPLY_TEMP_AMBIENT=275
POWER_SUPPLY_CHARGE_OTG_CONTROL=-1070837040
";

    fn reading(charger: bool, status: &str, capacity: u32, millivolts: u32) -> Reading {
        Reading {
            charger,
            status: status.to_string(),
            health: "Good".to_string(),
            present: true,
            capacity: Some(capacity),
            millivolts: Some(millivolts),
            temperature: Some(300),
            current: Some(-200),
        }
    }

    #[test]
    fn parses_the_driver_uevent() {
        let reading = Reading::parse(CHARGING, true);
        assert_eq!(reading, Reading {
            charger: true,
            status: "Charging".into(),
            health: "Good".into(),
            present: true,
            capacity: Some(96),
            millivolts: Some(4250),
            temperature: Some(275),
            current: Some(61),
        });
        assert!(reading.is_ready());
        assert_eq!(reading.describe(), "96% Charging, health Good, 4250 mV, 61 mA, 27.5 C, charger attached");
    }

    #[test]
    fn a_missing_or_unmeasured_battery_is_not_ready() {
        assert!(!Reading::parse("", false).is_ready());
        assert!(!Reading::parse(&CHARGING.replace("VOLTAGE_NOW=4250000", "VOLTAGE_NOW=0"), true).is_ready());
        assert!(!Reading::parse(&CHARGING.replace("PRESENT=1", "PRESENT=0"), true).is_ready());
        let mut monitor = Monitor::default();
        assert_eq!(monitor.update(&Reading { present: true, ..Reading::default() }, Some(EMPTY_PERCENT)), vec![]);
    }

    #[test]
    fn describes_a_cold_battery_and_unknown_values() {
        let reading = Reading { temperature: Some(-15), capacity: None, current: None, ..reading(false, "Discharging", 0, 3700) };
        assert_eq!(reading.describe(), "?% Discharging, health Good, 3700 mV, ? mA, -1.5 C, charger removed");
    }

    #[test]
    fn reports_changes_but_not_the_first_reading() {
        let mut monitor = Monitor::default();
        assert_eq!(monitor.update(&reading(true, "Charging", 50, 4000), Some(EMPTY_PERCENT)), vec![]);
        assert_eq!(monitor.update(&reading(true, "Charging", 51, 4010), Some(EMPTY_PERCENT)), vec![]);
        assert_eq!(monitor.update(&reading(true, "Full", 100, 4350), Some(EMPTY_PERCENT)), vec![Event::Changed]);
        assert_eq!(monitor.update(&reading(false, "Discharging", 100, 4300), Some(EMPTY_PERCENT)), vec![Event::Changed]);
        let hot = Reading { health: "Overheat".into(), ..reading(false, "Discharging", 99, 4290) };
        assert_eq!(monitor.update(&hot, Some(EMPTY_PERCENT)), vec![Event::Changed]);
    }

    #[test]
    fn empty_needs_two_low_readings_on_battery() {
        let mut monitor = Monitor::default();
        assert_eq!(monitor.update(&reading(false, "Discharging", 3, 3600), Some(EMPTY_PERCENT)), vec![]);
        assert_eq!(monitor.update(&reading(false, "Discharging", 4, 3600), Some(EMPTY_PERCENT)), vec![]);
        assert_eq!(monitor.update(&reading(false, "Discharging", 10, 3390), Some(EMPTY_PERCENT)), vec![]);
        assert_eq!(monitor.update(&reading(false, "Discharging", 10, 3380), Some(EMPTY_PERCENT)), vec![Event::Empty]);
        // Reported once, not on every later reading.
        assert_eq!(monitor.update(&reading(false, "Discharging", 2, 3370), Some(EMPTY_PERCENT)), vec![]);
    }

    #[test]
    fn a_low_battery_on_the_charger_is_not_empty() {
        let mut monitor = Monitor::default();
        for _ in 0..5 {
            assert_eq!(monitor.update(&reading(true, "Charging", 1, 3300), Some(EMPTY_PERCENT)), vec![]);
        }
    }

    #[test]
    fn without_the_percentage_only_the_voltage_counts() {
        let mut monitor = Monitor::default();
        for _ in 0..3 {
            assert_eq!(monitor.update(&reading(false, "Discharging", 0, 4000), None), vec![]);
        }
        assert_eq!(monitor.update(&reading(false, "Discharging", 0, 3300), None), vec![]);
        assert_eq!(monitor.update(&reading(false, "Discharging", 0, 3300), None), vec![Event::Empty]);
    }

    #[test]
    fn a_test_threshold_makes_any_battery_empty() {
        let mut monitor = Monitor::default();
        assert_eq!(monitor.update(&reading(false, "Discharging", 96, 4200), Some(100)), vec![]);
        assert_eq!(monitor.update(&reading(false, "Discharging", 96, 4200), Some(100)), vec![Event::Empty]);
    }
}
