//! The status page drawn on the phone's screen. Hardware-independent: it only fills
//! a canvas, so it can be tested on the host.

use crate::display::{Canvas, Rect, Rgb, ACCENT, BACKGROUND, FOREGROUND};

const DIM: Rgb = Rgb(140, 150, 165);
const MARGIN: u32 = 18;
const TITLE_SCALE: u32 = 5;
const ROW_SCALE: u32 = 3;
const LOG_SCALE: u32 = 2;
/// Five glyph columns plus one blank, per character, at scale 1.
const ADVANCE: u32 = 6;
/// Seven glyph rows plus three blank, per line, at scale 1.
const LINE: u32 = 10;

/// What the page shows. Values are already text, as read from the system.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Status {
    pub uptime_seconds: u64,
    pub battery: String,
    pub data: String,
    pub usb: String,
    pub wifi: String,
    pub ssh: String,
    /// The newest log lines, oldest first.
    pub log: Vec<String>,
}

/// `1h 02m 03s`, or shorter when hours or minutes are zero.
pub fn uptime_text(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    match (hours, minutes) {
        (0, 0) => format!("{seconds}s"),
        (0, _) => format!("{minutes}m {seconds:02}s"),
        _ => format!("{hours}h {minutes:02}m {seconds:02}s"),
    }
}

/// Cuts text to `columns` characters, so long lines never wrap into the next row.
fn fit(text: &str, columns: u32) -> String {
    text.chars().take(columns as usize).collect()
}

/// The fingers' positions, `none` when nothing touches the screen.
pub fn touch_text(touches: &[(i32, i32)]) -> String {
    if touches.is_empty() {
        return "none".into();
    }
    touches.iter().map(|(x, y)| format!("{x},{y}")).collect::<Vec<_>>().join(" ")
}

/// A cross centered on a finger, clipped to the frame.
fn draw_cross(canvas: &mut Canvas, (x, y): (i32, i32)) {
    const ARM: i32 = 40;
    const THICK: i32 = 4;
    let mut bar = |left: i32, top: i32, right: i32, bottom: i32| {
        let (left, top) = (left.max(0) as u32, top.max(0) as u32);
        let (right, bottom) = (right.max(0) as u32, bottom.max(0) as u32);
        canvas.fill(Rect { x: left, y: top, width: right.saturating_sub(left), height: bottom.saturating_sub(top) }, ACCENT);
    };
    bar(x - ARM, y - THICK / 2, x + ARM + 1, y + THICK / 2);
    bar(x - THICK / 2, y - ARM, x + THICK / 2, y + ARM + 1);
}

/// Draws the page, with a cross on each finger touching the screen.
pub fn draw(canvas: &mut Canvas, width: u32, height: u32, status: &Status, touches: &[(i32, i32)]) {
    canvas.clear(BACKGROUND);
    let mut y = MARGIN;
    canvas.draw_text(MARGIN, y, TITLE_SCALE, "J2 PRIME", ACCENT);
    y += LINE * TITLE_SCALE + MARGIN;

    let columns = (width - 2 * MARGIN) / (ADVANCE * ROW_SCALE);
    let rows = [
        ("UP", uptime_text(status.uptime_seconds)),
        ("BATTERY", status.battery.clone()),
        ("DATA", status.data.clone()),
        ("USB", status.usb.clone()),
        ("WIFI", status.wifi.clone()),
        ("SSH", status.ssh.clone()),
        ("TOUCH", touch_text(touches)),
    ];
    for (label, value) in rows {
        canvas.draw_text(MARGIN, y, ROW_SCALE, label, DIM);
        let value_x = MARGIN + 8 * ADVANCE * ROW_SCALE;
        canvas.draw_text(value_x, y, ROW_SCALE, &fit(&value, columns - 8), FOREGROUND);
        y += LINE * ROW_SCALE;
    }

    y += MARGIN;
    canvas.draw_text(MARGIN, y, ROW_SCALE, "LOG", DIM);
    y += LINE * ROW_SCALE;
    let columns = (width - 2 * MARGIN) / (ADVANCE * LOG_SCALE);
    let fits = (height.saturating_sub(y + MARGIN) / (LINE * LOG_SCALE)) as usize;
    let skip = status.log.len().saturating_sub(fits);
    for line in &status.log[skip..] {
        canvas.draw_text(MARGIN, y, LOG_SCALE, &fit(line, columns), FOREGROUND);
        y += LINE * LOG_SCALE;
    }
    for &touch in touches {
        draw_cross(canvas, touch);
    }
}

const CHARGE_GREEN: Rgb = Rgb(80, 200, 110);
const CHARGE_LOW: Rgb = Rgb(230, 70, 60);
/// Below this the fill is red.
const LOW_PERCENT: u32 = 15;
/// Frames of the animation, from the current level up to full.
const CHARGE_STEPS: u32 = 6;

/// What the charger mode page shows.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Charging {
    /// 0 to 100.
    pub percent: u32,
    /// The kernel's battery status, such as `Charging` or `Full`.
    pub state: String,
    /// Counts up by one per frame, for the animation.
    pub frame: u32,
}

/// The level the battery is drawn filled to. While charging, a band sweeps from the
/// real level towards full, then starts again.
pub fn shown_level(percent: u32, charging: bool, frame: u32) -> u32 {
    let percent = percent.min(100);
    if !charging {
        return percent;
    }
    percent + (100 - percent) * (frame % CHARGE_STEPS) / (CHARGE_STEPS - 1)
}

/// A large battery with its level and the percentage, for charger mode.
pub fn draw_charging(canvas: &mut Canvas, width: u32, height: u32, charging: &Charging) {
    const BODY_WIDTH: u32 = 200;
    const BODY_HEIGHT: u32 = 360;
    const BORDER: u32 = 8;
    const GAP: u32 = 8;
    const CAP_WIDTH: u32 = 80;
    const CAP_HEIGHT: u32 = 24;
    canvas.clear(Rgb(0, 0, 0));

    let x = width.saturating_sub(BODY_WIDTH) / 2;
    // Above the middle, to leave room for the text below.
    let y = (height.saturating_sub(BODY_HEIGHT) / 2).saturating_sub(80).max(CAP_HEIGHT);
    let cap = Rect { x: width.saturating_sub(CAP_WIDTH) / 2, y: y - CAP_HEIGHT, width: CAP_WIDTH, height: CAP_HEIGHT };
    canvas.fill(cap, FOREGROUND);
    let body = Rect { x, y, width: BODY_WIDTH, height: BODY_HEIGHT };
    canvas.fill(body, FOREGROUND);
    canvas.fill(body.inset(BORDER), Rgb(0, 0, 0));

    let inner = body.inset(BORDER + GAP);
    let percent = charging.percent.min(100);
    let color = if percent < LOW_PERCENT { CHARGE_LOW } else { CHARGE_GREEN };
    let is_charging = charging.state.eq_ignore_ascii_case("charging");
    let real = inner.height * percent / 100;
    let shown = inner.height * shown_level(percent, is_charging, charging.frame) / 100;
    // The sweeping band is dimmer than the real charge.
    let dim = Rgb(color.0 / 2, color.1 / 2, color.2 / 2);
    canvas.fill(Rect { y: inner.y + inner.height - shown, height: shown, ..inner }, dim);
    canvas.fill(Rect { y: inner.y + inner.height - real, height: real, ..inner }, color);

    let below = y + BODY_HEIGHT + 40;
    canvas.draw_text_centered(Rect { x: 0, y: below, width, height: 7 * 10 }, 10, &format!("{percent}%"), FOREGROUND);
    canvas.draw_text_centered(Rect { x: 0, y: below + 100, width, height: 7 * 4 }, 4, &charging.state.to_uppercase(), DIM);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::tests::rgba8888;

    #[test]
    fn charging_level_sweeps_to_full_and_restarts() {
        assert_eq!(shown_level(40, true, 0), 40);
        assert_eq!(shown_level(40, true, 5), 100);
        assert_eq!(shown_level(40, true, 6), 40);
        assert!(shown_level(40, true, 2) > 40 && shown_level(40, true, 2) < 100);
        assert_eq!(shown_level(40, false, 3), 40);
        assert_eq!(shown_level(250, true, 3), 100);
    }

    #[test]
    fn draws_the_charging_page_at_any_level() {
        let format = rgba8888();
        let mut canvas = Canvas::new(format);
        for percent in [0, 5, 50, 100, 150] {
            let charging = Charging { percent, state: "Charging".into(), frame: 3 };
            draw_charging(&mut canvas, format.width, format.height, &charging);
        }
    }

    #[test]
    fn uptime_is_short() {
        assert_eq!(uptime_text(5), "5s");
        assert_eq!(uptime_text(65), "1m 05s");
        assert_eq!(uptime_text(3723), "1h 02m 03s");
    }

    #[test]
    fn fits_text_by_characters() {
        assert_eq!(fit("abcdef", 3), "abc");
        assert_eq!(fit("ab", 3), "ab");
    }

    #[test]
    fn draws_a_full_page_without_panicking() {
        let format = rgba8888();
        let mut canvas = Canvas::new(format);
        let status = Status {
            uptime_seconds: 4000,
            battery: "93% charging".into(),
            data: "mounted".into(),
            usb: "CONFIGURED".into(),
            wifi: "192.168.1.20/24".into(),
            ssh: "running".into(),
            log: (0..200).map(|n| format!("line {n} {}", "x".repeat(100))).collect(),
        };
        // Fingers at the corners and past the edges are clipped, not a panic.
        let touches = [(0, 0), (539, 959), (-50, 2000), (270, 480)];
        draw(&mut canvas, format.width, format.height, &status, &touches);
        // Something other than the background was drawn.
        let first = canvas.pixels()[..4].to_vec();
        assert!(canvas.pixels().chunks_exact(4).any(|pixel| pixel != first.as_slice()));
    }

    #[test]
    fn touch_text_lists_each_finger() {
        assert_eq!(touch_text(&[]), "none");
        assert_eq!(touch_text(&[(517, 933)]), "517,933");
        assert_eq!(touch_text(&[(415, 428), (161, 565)]), "415,428 161,565");
    }
}
