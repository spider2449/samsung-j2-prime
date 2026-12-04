//! The accelerometer, a Bosch BMA254, as a spirit level. The phone has no gyroscope.
//!
//! Samsung's `bma2x2` driver turns the chip's axes into Android's: x to the right of
//! the screen, y to its top and z out of its face, each reading the part of gravity
//! that points up, so a phone lying face up reads +1 g on z. It sets the chip to
//! +/-4 g, where 512 counts are 1 g. `raw_data` in sysfs gives the last values, less
//! the factory calibration. No I/O here, so it runs on the host in unit tests.

/// Counts per g at the driver's +/-4 g range.
pub const COUNTS_PER_G: f32 = 512.0;
/// How much of each new reading the smoothed one takes, at about 15 readings a second.
const SMOOTHING: f32 = 0.35;

/// Acceleration in g, on Android's axes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reading {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Reading {
    /// Parses `raw_data`, three counts such as `-24,439,246`.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.trim().split(',').map(|part| part.trim().parse::<i32>());
        let (Some(Ok(x)), Some(Ok(y)), Some(Ok(z)), None) = (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        let g = |counts: i32| counts as f32 / COUNTS_PER_G;
        Some(Self { x: g(x), y: g(y), z: g(z) })
    }

    #[cfg(test)]
    fn magnitude(self) -> f32 {
        (self.x * self.x + self.y * self.y + self.z * self.z).sqrt()
    }

    /// Moves part of the way to `next`, which steadies the bubble against shaking.
    pub fn smooth(self, next: Self) -> Self {
        let step = |old: f32, new: f32| old + (new - old) * SMOOTHING;
        Self { x: step(self.x, next.x), y: step(self.y, next.y), z: step(self.z, next.z) }
    }
}

fn degrees(opposite: f32, adjacent: f32) -> f32 {
    opposite.atan2(adjacent).to_degrees()
}

/// What the level shows for a reading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    /// Lying on its back or face, nearer flat than upright: a round bubble. `x` and
    /// `y` are how far the right and top edges are raised, in degrees, and `tilt` how
    /// far the screen is from flat in all.
    Flat { x: f32, y: f32, tilt: f32 },
    /// Standing on an edge: a tube along the screen's edge that is nearest level.
    /// `along_x` says the tube runs left to right (the phone upright or upside down)
    /// rather than top to bottom (on its side). `angle` is how far that edge is from
    /// level, in degrees, positive when the screen's right end (or top end) is the
    /// raised one, which is where the bubble goes. `lean` is how far the screen
    /// leans back from upright.
    Upright { along_x: bool, angle: f32, lean: f32 },
}

impl Level {
    pub fn of(reading: Reading) -> Self {
        let Reading { x, y, z } = reading;
        let in_plane = (x * x + y * y).sqrt();
        if z.abs() >= in_plane {
            // Face down, the screen's x runs the other way when seen from above, but
            // the person reading it looks from below, so the same signs hold.
            Level::Flat { x: degrees(x, z.abs()), y: degrees(y, z.abs()), tilt: degrees(in_plane, z.abs()) }
        } else {
            let lean = degrees(z, in_plane);
            // Gravity's upward share on an axis is positive towards its raised end,
            // whichever way up the phone stands.
            if y.abs() >= x.abs() {
                Level::Upright { along_x: true, angle: degrees(x, y.abs()), lean }
            } else {
                Level::Upright { along_x: false, angle: degrees(y, x.abs()), lean }
            }
        }
    }

    /// The same, less a level that was set as zero, when it is of the same kind.
    pub fn less(self, zero: Option<Level>) -> Self {
        match (self, zero) {
            (Level::Flat { x, y, .. }, Some(Level::Flat { x: zx, y: zy, .. })) => {
                let (x, y) = (x - zx, y - zy);
                Level::Flat { x, y, tilt: (x * x + y * y).sqrt() }
            }
            (Level::Upright { along_x, angle, lean }, Some(Level::Upright { along_x: zero_along, angle: zero_angle, .. }))
                if along_x == zero_along =>
            {
                Level::Upright { along_x, angle: angle - zero_angle, lean }
            }
            _ => self,
        }
    }
}

/// Text for an angle with one decimal and its sign, such as "+1.5" or "-0.3", with
/// no minus sign on a zero.
pub fn angle_text(angle: f32) -> String {
    let rounded = (angle * 10.0).round() / 10.0;
    if rounded == 0.0 {
        "0.0".to_string()
    } else {
        format!("{rounded:+.1}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.05
    }

    #[test]
    fn parses_raw_data() {
        // As read on the phone, propped up on a desk.
        let reading = Reading::parse("-24,439,246\n").unwrap();
        assert!(close(reading.y, 439.0 / 512.0));
        assert!(close(reading.magnitude(), 0.98));
        assert_eq!(Reading::parse("1,2"), None);
        assert_eq!(Reading::parse("1,2,3,4"), None);
        assert_eq!(Reading::parse("a,2,3"), None);
    }

    #[test]
    fn flat_on_its_back_is_level() {
        let level = Level::of(Reading { x: 0.0, y: 0.0, z: 1.0 });
        assert_eq!(level, Level::Flat { x: 0.0, y: 0.0, tilt: 0.0 });
    }

    #[test]
    fn raising_an_edge_moves_the_bubble_towards_it() {
        // The right edge raised by 5 degrees: gravity's upward share on x is positive.
        let (sin, cos) = 5f32.to_radians().sin_cos();
        let Level::Flat { x, y, tilt } = Level::of(Reading { x: sin, y: 0.0, z: cos }) else { panic!() };
        assert!(close(x, 5.0) && close(y, 0.0) && close(tilt, 5.0));
        let Level::Flat { y, .. } = Level::of(Reading { x: 0.0, y: -sin, z: cos }) else { panic!() };
        assert!(close(y, -5.0));
    }

    #[test]
    fn upright_measures_the_bottom_edge() {
        // The phone as read on the desk: upright, leaning back, its right end a little low.
        let Level::Upright { along_x, angle, lean } = Level::of(Reading::parse("-24,439,246").unwrap()) else {
            panic!()
        };
        assert!(along_x);
        assert!(close(angle, -3.1), "{angle}");
        assert!(close(lean, 29.2), "{lean}");
        // Upside down, the screen's right end is still the raised one when x is positive.
        let Level::Upright { angle, .. } = Level::of(Reading { x: 0.1, y: -1.0, z: 0.0 }) else { panic!() };
        assert!(close(angle, 5.7), "{angle}");
    }

    #[test]
    fn on_its_side_the_tube_runs_top_to_bottom() {
        // On its left side (x up), with the top end raised a little.
        let Level::Upright { along_x, angle, .. } = Level::of(Reading { x: 1.0, y: 0.05, z: 0.0 }) else { panic!() };
        assert!(!along_x);
        assert!(close(angle, 2.9), "{angle}");
        // On its right side, the bottom end raised.
        let Level::Upright { angle, .. } = Level::of(Reading { x: -1.0, y: -0.05, z: 0.0 }) else { panic!() };
        assert!(close(angle, -2.9), "{angle}");
    }

    #[test]
    fn zero_is_taken_off_only_the_same_kind() {
        let zero = Level::of(Reading { x: 0.02, y: 0.01, z: 1.0 });
        let Level::Flat { x, y, tilt } = Level::of(Reading { x: 0.02, y: 0.01, z: 1.0 }).less(Some(zero)) else {
            panic!()
        };
        assert!(close(x, 0.0) && close(y, 0.0) && close(tilt, 0.0));
        let upright = Level::of(Reading { x: 0.0, y: 1.0, z: 0.0 });
        assert_eq!(upright.less(Some(zero)), upright);
    }

    #[test]
    fn smoothing_moves_part_of_the_way() {
        let smoothed = Reading::default().smooth(Reading { x: 1.0, y: 0.0, z: 0.0 });
        assert!(smoothed.x > 0.2 && smoothed.x < 0.5);
    }

    #[test]
    fn angles_read_with_one_decimal() {
        assert_eq!(angle_text(1.46), "+1.5");
        assert_eq!(angle_text(-0.04), "0.0");
        assert_eq!(angle_text(-12.34), "-12.3");
    }
}
