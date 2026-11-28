//! The status page drawn on the phone's screen. Hardware-independent: it only fills
//! a canvas, so it can be tested on the host.

use crate::display::{Canvas, Rgb, ACCENT, BACKGROUND, FOREGROUND};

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

pub fn draw(canvas: &mut Canvas, width: u32, height: u32, status: &Status) {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::tests::rgba8888;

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
        draw(&mut canvas, format.width, format.height, &status);
        // Something other than the background was drawn.
        let first = canvas.pixels()[..4].to_vec();
        assert!(canvas.pixels().chunks_exact(4).any(|pixel| pixel != first.as_slice()));
    }
}
