//! The home screen's look, after the iPhone's: a wallpaper, a status bar, app icons
//! drawn from simple shapes, translucent panels for a widget and the dock, and the
//! local time. Hardware-independent: it only fills a canvas.

use std::sync::{Arc, Mutex};

use crate::display::{Canvas, Rect, Rgb};
use crate::screen::Status;

/// The phone is used in Taiwan, UTC+8, without daylight saving time.
pub const UTC_OFFSET_SECONDS: i64 = 8 * 3600;
/// Before this (2020) the clock has not been set from the network yet.
const CLOCK_SET_AFTER: u64 = 1_577_836_800;

pub const WHITE: Rgb = Rgb(255, 255, 255);
pub const GREY: Rgb = Rgb(142, 142, 147);
/// The background of a settings group, and of a row pressed in it.
pub const GROUP: Rgb = Rgb(28, 28, 30);
pub const GROUP_PRESSED: Rgb = Rgb(58, 58, 60);
pub const SEPARATOR: Rgb = Rgb(56, 56, 58);
const GREEN: Rgb = Rgb(52, 199, 89);
const RED: Rgb = Rgb(255, 69, 58);
/// The date over the clock, as on the iPhone's calendar.
const DATE_RED: Rgb = Rgb(255, 105, 97);

/// The height of the status bar at the top.
pub const STATUS_BAR: u32 = 48;
const CHAR_ADVANCE: u32 = 6;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum App {
    Camera,
    Console,
    Status,
    Settings,
    Radio,
    Gps,
    Level,
    Devices,
    Gpu,
    Wifi,
    Bluetooth,
    Touch,
    Power,
    Lock,
    Photos,
    Files,
    /// Display and brightness: a sun.
    Display,
    /// Symbols for Control Center and lists, not apps.
    Torch,
    Speaker,
    Document,
    Check,
}

impl App {
    /// The icon's color, and the color its symbol is drawn in.
    fn colors(self) -> (Rgb, Rgb) {
        match self {
            App::Camera => (Rgb(174, 174, 178), Rgb(44, 44, 48)),
            App::Console => (Rgb(36, 36, 40), Rgb(90, 230, 120)),
            App::Status => (Rgb(250, 250, 252), Rgb(48, 176, 199)),
            App::Settings => (Rgb(142, 142, 147), Rgb(58, 58, 62)),
            App::Radio => (Rgb(255, 149, 0), WHITE),
            App::Gps => (Rgb(52, 199, 89), WHITE),
            App::Level => (Rgb(36, 36, 40), Rgb(255, 214, 10)),
            App::Devices => (Rgb(0, 122, 255), WHITE),
            App::Gpu => (Rgb(175, 82, 222), WHITE),
            App::Wifi | App::Bluetooth => (Rgb(0, 122, 255), WHITE),
            App::Touch => (Rgb(255, 45, 85), WHITE),
            App::Power => (Rgb(52, 199, 89), WHITE),
            App::Lock => (Rgb(255, 59, 48), WHITE),
            App::Photos => (Rgb(250, 250, 252), Rgb(255, 149, 0)),
            App::Files => (Rgb(250, 250, 252), Rgb(0, 122, 255)),
            App::Display => (Rgb(0, 122, 255), WHITE),
            App::Torch | App::Speaker | App::Check | App::Document => (Rgb(99, 99, 102), WHITE),
        }
    }
}

/// A shape on a 64 x 64 grid, y down, that adds to the symbol or cuts it away.
#[derive(Clone, Copy)]
enum Shape {
    Disc { x: f32, y: f32, r: f32 },
    /// A box from (x0, y0) to (x1, y1) with rounded corners.
    Box { x0: f32, y0: f32, x1: f32, y1: f32, r: f32 },
    /// A line with round ends, `w` from its middle to its edge.
    Line { x0: f32, y0: f32, x1: f32, y1: f32, w: f32 },
    /// A band between two radii, from angle `a0` to `a1` in degrees, counted up from
    /// the right.
    Arc { x: f32, y: f32, inner: f32, outer: f32, a0: f32, a1: f32 },
    Triangle([f32; 6]),
}

impl Shape {
    fn contains(self, px: f32, py: f32) -> bool {
        match self {
            Shape::Disc { x, y, r } => (px - x).powi(2) + (py - y).powi(2) <= r * r,
            Shape::Box { x0, y0, x1, y1, r } => {
                if px < x0 || px > x1 || py < y0 || py > y1 {
                    return false;
                }
                let dx = (x0 + r - px).max(px - (x1 - r)).max(0.0);
                let dy = (y0 + r - py).max(py - (y1 - r)).max(0.0);
                dx * dx + dy * dy <= r * r
            }
            Shape::Line { x0, y0, x1, y1, w } => {
                let (dx, dy) = (x1 - x0, y1 - y0);
                let length = dx * dx + dy * dy;
                let t = if length == 0.0 { 0.0 } else { (((px - x0) * dx + (py - y0) * dy) / length).clamp(0.0, 1.0) };
                (px - x0 - t * dx).powi(2) + (py - y0 - t * dy).powi(2) <= w * w
            }
            Shape::Arc { x, y, inner, outer, a0, a1 } => {
                let distance = ((px - x).powi(2) + (py - y).powi(2)).sqrt();
                let angle = (y - py).atan2(px - x).to_degrees();
                distance >= inner && distance <= outer && angle >= a0 && angle <= a1
            }
            Shape::Triangle([ax, ay, bx, by, cx, cy]) => {
                let side = |x0: f32, y0: f32, x1: f32, y1: f32| (x1 - x0) * (py - y0) - (y1 - y0) * (px - x0);
                let (a, b, c) = (side(ax, ay, bx, by), side(bx, by, cx, cy), side(cx, cy, ax, ay));
                (a >= 0.0 && b >= 0.0 && c >= 0.0) || (a <= 0.0 && b <= 0.0 && c <= 0.0)
            }
        }
    }
}

fn disc(x: f32, y: f32, r: f32) -> Shape {
    Shape::Disc { x, y, r }
}

fn rounded(x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> Shape {
    Shape::Box { x0, y0, x1, y1, r }
}

fn line(x0: f32, y0: f32, x1: f32, y1: f32, w: f32) -> Shape {
    Shape::Line { x0, y0, x1, y1, w }
}

/// The app's symbol: shapes added (true) or cut away (false), in order.
fn symbol(app: App) -> Vec<(bool, Shape)> {
    let add = |shape| (true, shape);
    let cut = |shape| (false, shape);
    match app {
        App::Camera => vec![
            add(rounded(6.0, 19.0, 58.0, 52.0, 6.0)),
            add(rounded(22.0, 12.0, 42.0, 22.0, 3.0)),
            cut(disc(32.0, 35.5, 12.5)),
            add(disc(32.0, 35.5, 8.0)),
            cut(disc(50.0, 26.0, 2.5)),
        ],
        App::Console => vec![
            add(line(12.0, 18.0, 25.0, 29.0, 3.5)),
            add(line(25.0, 29.0, 12.0, 40.0, 3.5)),
            add(rounded(30.0, 39.0, 50.0, 45.0, 1.5)),
        ],
        // A gauge: a dial open at the bottom, its marks, and the needle on its hub.
        App::Status => {
            let (x, y) = (32.0, 36.0);
            let mut shapes = vec![
                add(Shape::Arc { x, y, inner: 21.0, outer: 26.0, a0: -30.0, a1: 180.0 }),
                add(Shape::Arc { x, y, inner: 21.0, outer: 26.0, a0: -180.0, a1: -150.0 }),
            ];
            for mark in 0..5 {
                let angle = (210.0 - mark as f32 * 60.0).to_radians();
                let (c, s) = (angle.cos(), -angle.sin());
                shapes.push(add(line(x + 13.0 * c, y + 13.0 * s, x + 17.0 * c, y + 17.0 * s, 1.6)));
            }
            let needle = 40f32.to_radians();
            shapes.push(add(line(x, y, x + 16.0 * needle.cos(), y - 16.0 * needle.sin(), 2.4)));
            shapes.push(add(disc(x, y, 4.5)));
            shapes
        }
        App::Settings => {
            let mut shapes = vec![add(disc(32.0, 32.0, 19.0))];
            for tooth in 0..8 {
                let angle = (tooth as f32 * 45.0).to_radians();
                let (x, y) = (32.0 + 26.0 * angle.cos(), 32.0 + 26.0 * angle.sin());
                shapes.push(add(line(32.0, 32.0, x, y, 5.0)));
            }
            shapes.push(cut(disc(32.0, 32.0, 13.0)));
            shapes.push(add(disc(32.0, 32.0, 9.0)));
            shapes.push(cut(disc(32.0, 32.0, 5.0)));
            shapes
        }
        App::Radio => vec![
            add(line(16.0, 24.0, 46.0, 8.0, 2.0)),
            add(rounded(8.0, 24.0, 56.0, 54.0, 5.0)),
            cut(disc(22.0, 39.0, 9.0)),
            add(disc(22.0, 39.0, 4.0)),
            cut(rounded(36.0, 31.0, 50.0, 34.0, 1.0)),
            cut(rounded(36.0, 38.0, 50.0, 41.0, 1.0)),
            cut(rounded(36.0, 45.0, 50.0, 48.0, 1.0)),
        ],
        App::Gps => vec![
            add(disc(32.0, 25.0, 16.0)),
            add(Shape::Triangle([17.5, 30.0, 46.5, 30.0, 32.0, 57.0])),
            cut(disc(32.0, 25.0, 6.5)),
        ],
        App::Level => vec![
            add(rounded(6.0, 22.0, 58.0, 42.0, 10.0)),
            cut(rounded(10.0, 26.0, 54.0, 38.0, 6.0)),
            add(disc(32.0, 32.0, 5.0)),
            add(rounded(21.0, 17.0, 24.0, 47.0, 1.0)),
            add(rounded(40.0, 17.0, 43.0, 47.0, 1.0)),
        ],
        App::Devices => vec![
            add(rounded(19.0, 6.0, 45.0, 58.0, 6.0)),
            cut(rounded(23.0, 12.0, 41.0, 47.0, 1.0)),
            cut(disc(32.0, 52.5, 2.5)),
            add(line(11.0, 24.0, 11.0, 40.0, 2.0)),
            add(line(53.0, 24.0, 53.0, 40.0, 2.0)),
            add(line(4.0, 28.0, 4.0, 36.0, 2.0)),
            add(line(60.0, 28.0, 60.0, 36.0, 2.0)),
        ],
        App::Gpu => {
            let mut shapes = vec![
                add(rounded(15.0, 15.0, 49.0, 49.0, 4.0)),
                cut(rounded(20.0, 20.0, 44.0, 44.0, 2.0)),
                add(rounded(26.0, 26.0, 38.0, 38.0, 1.0)),
            ];
            for pin in 0..4 {
                let at = 20.5 + pin as f32 * 7.0;
                shapes.push(add(rounded(at, 7.0, at + 3.0, 15.0, 0.0)));
                shapes.push(add(rounded(at, 49.0, at + 3.0, 57.0, 0.0)));
                shapes.push(add(rounded(7.0, at, 15.0, at + 3.0, 0.0)));
                shapes.push(add(rounded(49.0, at, 57.0, at + 3.0, 0.0)));
            }
            shapes
        }
        App::Wifi => vec![
            add(Shape::Arc { x: 32.0, y: 50.0, inner: 34.0, outer: 42.0, a0: 45.0, a1: 135.0 }),
            add(Shape::Arc { x: 32.0, y: 50.0, inner: 20.0, outer: 28.0, a0: 45.0, a1: 135.0 }),
            add(disc(32.0, 47.0, 7.0)),
        ],
        App::Bluetooth => vec![
            add(line(28.0, 8.0, 28.0, 56.0, 3.0)),
            add(line(28.0, 8.0, 43.0, 21.0, 3.0)),
            add(line(43.0, 21.0, 17.0, 44.0, 3.0)),
            add(line(28.0, 56.0, 43.0, 43.0, 3.0)),
            add(line(43.0, 43.0, 17.0, 20.0, 3.0)),
        ],
        App::Touch => vec![
            add(disc(32.0, 32.0, 25.0)),
            cut(disc(32.0, 32.0, 21.0)),
            add(disc(32.0, 32.0, 15.0)),
            cut(disc(32.0, 32.0, 11.0)),
            add(disc(32.0, 32.0, 6.0)),
        ],
        App::Power => vec![
            add(rounded(8.0, 18.0, 52.0, 46.0, 5.0)),
            cut(rounded(12.0, 22.0, 48.0, 42.0, 2.0)),
            add(rounded(52.0, 26.0, 57.0, 38.0, 1.5)),
            add(rounded(15.0, 25.0, 36.0, 39.0, 1.0)),
        ],
        // A padlock: the shackle, the body, and a keyhole cut through it.
        App::Lock => vec![
            add(Shape::Arc { x: 32.0, y: 26.0, inner: 10.0, outer: 16.0, a0: 0.0, a1: 180.0 }),
            add(rounded(16.0, 25.0, 22.0, 32.0, 0.0)),
            add(rounded(42.0, 25.0, 48.0, 32.0, 0.0)),
            add(rounded(11.0, 30.0, 53.0, 58.0, 6.0)),
            cut(disc(32.0, 41.0, 4.5)),
            cut(rounded(30.0, 41.0, 34.0, 50.0, 1.5)),
        ],
        // A flower of eight petals around an open middle, as on the iPhone.
        App::Photos => {
            let mut shapes = Vec::new();
            for petal in 0..8 {
                let angle = (petal as f32 * 45.0).to_radians();
                shapes.push(add(disc(32.0 + 15.0 * angle.cos(), 32.0 + 15.0 * angle.sin(), 10.0)));
            }
            shapes.push(cut(disc(32.0, 32.0, 6.0)));
            shapes
        }
        App::Files => vec![
            add(rounded(6.0, 12.0, 28.0, 24.0, 3.0)),
            add(rounded(6.0, 18.0, 58.0, 52.0, 5.0)),
            cut(rounded(6.0, 22.0, 58.0, 24.0, 0.0)),
        ],
        App::Display => {
            let mut shapes = vec![add(disc(32.0, 32.0, 11.0))];
            for ray in 0..8 {
                let angle = (ray as f32 * 45.0).to_radians();
                let (c, s) = (angle.cos(), angle.sin());
                shapes.push(add(line(32.0 + 18.0 * c, 32.0 + 18.0 * s, 32.0 + 25.0 * c, 32.0 + 25.0 * s, 3.0)));
            }
            shapes
        }
        // A torch pointing up: a wide head, then the handle with its switch.
        App::Torch => vec![
            add(rounded(19.0, 6.0, 45.0, 16.0, 2.0)),
            add(Shape::Triangle([19.0, 15.0, 45.0, 15.0, 38.0, 27.0])),
            add(Shape::Triangle([19.0, 15.0, 38.0, 27.0, 26.0, 27.0])),
            add(rounded(26.0, 26.0, 38.0, 58.0, 3.0)),
            cut(rounded(30.0, 33.0, 34.0, 42.0, 2.0)),
        ],
        App::Speaker => vec![
            add(rounded(6.0, 24.0, 20.0, 40.0, 2.0)),
            add(Shape::Triangle([14.0, 32.0, 34.0, 10.0, 34.0, 54.0])),
            add(Shape::Arc { x: 36.0, y: 32.0, inner: 8.0, outer: 13.0, a0: -50.0, a1: 50.0 }),
            add(Shape::Arc { x: 36.0, y: 32.0, inner: 18.0, outer: 23.0, a0: -50.0, a1: 50.0 }),
        ],
        App::Check => vec![add(line(12.0, 34.0, 26.0, 48.0, 5.0)), add(line(26.0, 48.0, 52.0, 16.0, 5.0))],
        // A page with lines of text.
        App::Document => vec![
            add(rounded(13.0, 5.0, 51.0, 59.0, 5.0)),
            cut(rounded(18.0, 10.0, 46.0, 54.0, 2.0)),
            add(rounded(23.0, 18.0, 41.0, 22.0, 1.5)),
            add(rounded(23.0, 28.0, 41.0, 32.0, 1.5)),
            add(rounded(23.0, 38.0, 41.0, 42.0, 1.5)),
        ],
    }
}

/// The large clock's characters, on a grid DIGIT_GRID units wide and 112 high: strokes
/// with round ends that meet at the corners, as on a seven-segment display.
const DIGIT_GRID: f32 = 64.0;
const DIGIT_HEIGHT: f32 = 112.0;
/// The colon's width, on the same grid.
const COLON_GRID: f32 = 28.0;

fn clock_character(character: char) -> Vec<(bool, Shape)> {
    const W: f32 = 5.5;
    let (left, right, top, middle, bottom) = (9.0, 55.0, 9.0, 56.0, 103.0);
    // a: top, b: top right, c: bottom right, d: bottom, e: bottom left, f: top
    // left, g: middle.
    let segment = |name: char| match name {
        'a' => line(left, top, right, top, W),
        'b' => line(right, top, right, middle, W),
        'c' => line(right, middle, right, bottom, W),
        'd' => line(left, bottom, right, bottom, W),
        'e' => line(left, middle, left, bottom, W),
        'f' => line(left, top, left, middle, W),
        _ => line(left, middle, right, middle, W),
    };
    let segments = match character {
        '0' => "abcdef",
        '1' => return vec![(true, line(40.0, top, 40.0, bottom, W)), (true, line(40.0, top, 26.0, 22.0, W))],
        '2' => "abged",
        '3' => "abgcd",
        '4' => "fgbc",
        '5' => "afgcd",
        '6' => "afedcg",
        '7' => "abc",
        '8' => "abcdefg",
        '9' => "gfabcd",
        ':' => return vec![(true, disc(14.0, 38.0, 6.5)), (true, disc(14.0, 78.0, 6.5))],
        _ => return vec![(true, segment('g'))],
    };
    segments.chars().map(|name| (true, segment(name))).collect()
}

/// What a mask is drawn from: an app's symbol at a size, or a clock character at a
/// height.
#[derive(Clone, Copy, PartialEq)]
enum Drawing {
    Symbol(App, u32),
    Clock(char, u32),
}

/// The pixels a drawing covers, as runs along rows: (row, first, end).
struct Mask {
    runs: Vec<(u32, u32, u32)>,
}

impl Mask {
    fn new(drawing: Drawing) -> Self {
        let (shapes, grid_width, width, height) = match drawing {
            Drawing::Symbol(app, size) => (symbol(app), 64.0, size, size),
            Drawing::Clock(character, height) => {
                let grid = if character == ':' { COLON_GRID } else { DIGIT_GRID };
                let width = (grid * height as f32 / DIGIT_HEIGHT).round() as u32;
                (clock_character(character), grid, width, height)
            }
        };
        let mut runs = Vec::new();
        let unit = grid_width / width as f32;
        for row in 0..height {
            let mut start = None;
            for column in 0..=width {
                let (px, py) = ((column as f32 + 0.5) * unit, (row as f32 + 0.5) * unit);
                let inside = column < width
                    && shapes.iter().fold(false, |inside, &(adds, shape)| {
                        if shape.contains(px, py) {
                            adds
                        } else {
                            inside
                        }
                    });
                match (inside, start) {
                    (true, None) => start = Some(column),
                    (false, Some(first)) => {
                        runs.push((row, first, column));
                        start = None;
                    }
                    _ => {}
                }
            }
        }
        Self { runs }
    }
}

/// Masks already worked out, since icons and the clock are drawn on every frame.
static MASKS: Mutex<Vec<(Drawing, Arc<Mask>)>> = Mutex::new(Vec::new());

fn mask(drawing: Drawing) -> Arc<Mask> {
    let mut masks = MASKS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, mask)) = masks.iter().find(|(known, _)| *known == drawing) {
        return mask.clone();
    }
    let mask = Arc::new(Mask::new(drawing));
    masks.push((drawing, mask.clone()));
    mask
}

fn draw_mask(canvas: &mut Canvas, drawing: Drawing, x: u32, y: u32, color: Rgb) {
    for &(row, first, end) in &mask(drawing).runs {
        canvas.fill(Rect { x: x + first, y: y + row, width: end - first, height: 1 }, color);
    }
}

/// Draws only the symbol, `size` square, in one color: for the status bar.
pub fn symbol_only(canvas: &mut Canvas, app: App, x: u32, y: u32, size: u32, color: Rgb) {
    draw_mask(canvas, Drawing::Symbol(app, size), x, y, color);
}

/// Draws a time such as 21:07 in the large clock's characters, `height` tall.
pub fn clock_text(canvas: &mut Canvas, x: u32, y: u32, height: u32, text: &str, color: Rgb) {
    let mut left = x;
    for character in text.chars() {
        draw_mask(canvas, Drawing::Clock(character, height), left, y, color);
        left += clock_advance(character, height);
    }
}

/// How far a clock character moves the next one along, gap included.
fn clock_advance(character: char, height: u32) -> u32 {
    let grid = if character == ':' { COLON_GRID } else { DIGIT_GRID };
    (grid * height as f32 / DIGIT_HEIGHT).round() as u32 + height / 10
}

/// How wide `clock_text` draws a text, without the gap after its last character.
pub fn clock_text_width(text: &str, height: u32) -> u32 {
    text.chars().map(|character| clock_advance(character, height)).sum::<u32>().saturating_sub(height / 10)
}

pub fn mix(a: Rgb, b: Rgb, amount: f32) -> Rgb {
    let blend = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * amount).round() as u8;
    Rgb(blend(a.0, b.0), blend(a.1, b.1), blend(a.2, b.2))
}

/// How far in from each side a box with round corners starts, on a row from its top.
fn corner_inset(row: u32, height: u32, radius: u32) -> u32 {
    let radius = radius.min(height / 2);
    let from_edge = row.min(height - 1 - row);
    if from_edge >= radius {
        return 0;
    }
    let r = radius as f32;
    let dy = r - from_edge as f32 - 0.5;
    (r - (r * r - dy * dy).max(0.0).sqrt()).round() as u32
}

/// A box with round corners, its color per row from a function.
pub fn rounded_box(canvas: &mut Canvas, area: Rect, radius: u32, color: impl Fn(u32) -> Rgb) {
    for row in 0..area.height {
        let inset = corner_inset(row, area.height, radius);
        let width = area.width.saturating_sub(inset * 2);
        canvas.fill(Rect { x: area.x + inset, y: area.y + row, width, height: 1 }, color(area.y + row));
    }
}

/// An app icon, `size` square: a box with round corners shading from light to dark,
/// with the symbol on it. A pressed icon is darker, as on the iPhone.
pub fn icon(canvas: &mut Canvas, app: App, x: u32, y: u32, size: u32, pressed: bool) {
    let (background, foreground) = app.colors();
    let shade = |color: Rgb| if pressed { mix(color, Rgb(0, 0, 0), 0.4) } else { color };
    let top = shade(mix(background, WHITE, 0.14));
    let bottom = shade(mix(background, Rgb(0, 0, 0), 0.1));
    let area = Rect { x, y, width: size, height: size };
    rounded_box(canvas, area, size * 9 / 40, |row| mix(top, bottom, (row - y) as f32 / size as f32));
    let inner = size * 5 / 8;
    let at = (size - inner) / 2;
    symbol_only(canvas, app, x + at, y + at, inner, shade(foreground));
}

/// The wallpaper's color at a height, from deep blue at the top to plum at the
/// bottom.
pub fn wallpaper(y: u32, height: u32) -> Rgb {
    const STOPS: [Rgb; 3] = [Rgb(16, 30, 72), Rgb(58, 44, 118), Rgb(140, 60, 112)];
    let at = y as f32 / height.max(1) as f32 * 2.0;
    if at < 1.0 {
        mix(STOPS[0], STOPS[1], at)
    } else {
        mix(STOPS[1], STOPS[2], (at - 1.0).min(1.0))
    }
}

pub fn draw_wallpaper(canvas: &mut Canvas, width: u32, height: u32) {
    for y in 0..height {
        canvas.fill(Rect { x: 0, y, width, height: 1 }, wallpaper(y, height));
    }
}

/// A panel that lets the wallpaper show through: `tint` laid over it at `amount`.
pub fn glass(canvas: &mut Canvas, area: Rect, radius: u32, screen_height: u32, tint: Rgb, amount: f32) {
    rounded_box(canvas, area, radius, |y| mix(wallpaper(y, screen_height), tint, amount));
}

/// The local time and date.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clock {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    /// 0 is Sunday.
    pub weekday: u32,
    pub hour: u32,
    pub minute: u32,
}

const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

impl Clock {
    /// The local time at a Unix time, or none if the clock was never set.
    pub fn at(unix_seconds: u64) -> Option<Self> {
        if unix_seconds < CLOCK_SET_AFTER {
            return None;
        }
        let local = unix_seconds as i64 + UTC_OFFSET_SECONDS;
        let (days, seconds) = (local.div_euclid(86_400), local.rem_euclid(86_400));
        let (year, month, day) = civil_date(days);
        Some(Self {
            year,
            month,
            day,
            // 1 January 1970 was a Thursday.
            weekday: (days + 4).rem_euclid(7) as u32,
            hour: (seconds / 3600) as u32,
            minute: (seconds / 60 % 60) as u32,
        })
    }

    pub fn time_text(self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    /// `Saturday, December 5`.
    pub fn date_text(self) -> String {
        format!("{}, {} {}", WEEKDAYS[self.weekday as usize], MONTHS[self.month as usize - 1], self.day)
    }
}

/// The year, month and day of a count of days from 1 January 1970, after Howard
/// Hinnant's civil_from_days.
pub(crate) fn civil_date(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * shifted_month + 2) / 5 + 1) as u32;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// How wide `Canvas::draw_text` draws a text at `scale`.
pub fn text_width(text: &str, scale: u32) -> u32 {
    (text.chars().count() as u32 * CHAR_ADVANCE).saturating_sub(1) * scale
}

/// The status bar: the time on the left; Wi-Fi, the battery's level and the battery
/// on the right. Drawn over what is already there.
pub fn status_bar(canvas: &mut Canvas, width: u32, status: &Status) {
    let time = status.time.and_then(Clock::at).map_or_else(|| "--:--".to_string(), Clock::time_text);
    canvas.draw_text(30, 16, 3, &time, WHITE);
    status_icons(canvas, width, status);
}

/// The right of the status bar only, for the lock screen, whose clock is large.
pub fn status_icons(canvas: &mut Canvas, width: u32, status: &Status) {
    // The battery: an outline, filled as far as its level, and its cap.
    let body = Rect { x: width - 30 - 46, y: 15, width: 42, height: 21 };
    let percent = status.battery_percent.unwrap_or(0).min(100);
    let fill = if status.charging || status.charger {
        GREEN
    } else if percent <= 20 {
        RED
    } else {
        WHITE
    };
    rounded_box(canvas, body, 6, |_| mix(WHITE, Rgb(0, 0, 0), 0.55));
    rounded_box(canvas, body.inset(2), 4, |_| Rgb(0, 0, 0));
    let inner = body.inset(4);
    let level = Rect { width: (inner.width * percent).div_ceil(100), ..inner };
    rounded_box(canvas, level, 2, |_| fill);
    canvas.fill(Rect { x: body.x + body.width + 1, y: body.y + 6, width: 3, height: 9 }, mix(WHITE, Rgb(0, 0, 0), 0.55));
    if status.charging || status.charger {
        bolt(canvas, body.x + body.width / 2, body.y + body.height / 2);
    }

    let text = status.battery_percent.map_or_else(String::new, |percent| format!("{percent}%"));
    let text_x = body.x - 10 - text_width(&text, 2);
    canvas.draw_text(text_x, 19, 2, &text, WHITE);
    let wifi = if status.wifi_up { WHITE } else { mix(WHITE, Rgb(0, 0, 0), 0.6) };
    symbol_only(canvas, App::Wifi, text_x - 12 - 30, 11, 30, wifi);
}

/// A lightning bolt centred on (x, y), white with a black edge so that it shows on
/// the battery's fill and on the empty part alike.
fn bolt(canvas: &mut Canvas, x: u32, y: u32) {
    // Two triangles on a 16 x 24 grid: the top half and the bottom half.
    let halves = [
        Shape::Triangle([11.0, 0.0, 1.0, 14.0, 9.0, 14.0]),
        Shape::Triangle([7.0, 9.0, 15.0, 9.0, 5.0, 23.0]),
    ];
    let inside = |px: i32, py: i32| halves.iter().any(|half| half.contains(px as f32 + 0.5, py as f32 + 0.5));
    let (left, top) = (x as i32 - 8, y as i32 - 12);
    for py in -1..25 {
        for px in -1..17 {
            let color = if inside(px, py) {
                WHITE
            } else if (-1..=1).any(|dy| (-1..=1).any(|dx| inside(px + dx, py + dy))) {
                Rgb(0, 0, 0)
            } else {
                continue;
            };
            canvas.fill(Rect { x: (left + px) as u32, y: (top + py) as u32, width: 1, height: 1 }, color);
        }
    }
}

/// How the charger is doing, for a battery line: charging, held at the limit set
/// on the Power page, or attached and holding a full battery.
pub fn charge_text(status: &Status) -> Option<String> {
    if status.charging {
        Some("charging".to_string())
    } else if !status.charger {
        None
    } else if let Some(millivolts) = status.charge_limit {
        Some(format!("held at {}.{:02} V", millivolts / 1000, millivolts % 1000 / 10))
    } else {
        Some("plugged in".to_string())
    }
}

/// The clock widget: the date, the time large, and the battery and Wi-Fi under them.
pub fn clock_widget(canvas: &mut Canvas, area: Rect, screen_height: u32, status: &Status) {
    glass(canvas, area, 34, screen_height, Rgb(0, 0, 0), 0.3);
    let left = area.x + 28;
    let clock = status.time.and_then(Clock::at);
    let date = clock.map_or_else(|| "Waiting for network time".to_string(), Clock::date_text);
    canvas.draw_text(left, area.y + 26, 3, &date, DATE_RED);
    let time = clock.map_or_else(|| "--:--".to_string(), Clock::time_text);
    clock_text(canvas, left + 4, area.y + 64, 112, &time, WHITE);
    let soft = mix(WHITE, Rgb(0, 0, 0), 0.25);
    let battery = match status.battery_percent {
        Some(percent) => match charge_text(status) {
            Some(charge) => format!("{percent}%, {charge}"),
            None => format!("{percent}%"),
        },
        None => "?".to_string(),
    };
    let address = status.wifi.split('/').next().unwrap_or_default();
    let wifi = if status.wifi_up { address } else { "not connected" };
    let room = ((area.width - 56 - 120) / (CHAR_ADVANCE * 2)) as usize;
    for (index, (label, value)) in [("Battery", battery.as_str()), ("Wi-Fi", wifi)].into_iter().enumerate() {
        let y = area.y + 190 + index as u32 * 28;
        canvas.draw_text(left, y, 2, label, soft);
        let value: String = value.chars().take(room).collect();
        canvas.draw_text(left + 120, y, 2, &value, WHITE);
    }
}

/// A label centred under an icon, in a column of `width`.
pub fn label(canvas: &mut Canvas, column: Rect, text: &str) {
    let x = column.x + column.width.saturating_sub(text_width(text, 2)) / 2;
    canvas.draw_text(x, column.y, 2, text, WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_reads_taiwan_time() {
        // 2026-12-05 00:00 UTC.
        let midnight = 1_796_428_800;
        let clock = Clock::at(midnight + 13 * 3600 + 7 * 60).unwrap();
        assert_eq!(clock.time_text(), "21:07");
        assert_eq!(clock.date_text(), "Saturday, December 5");
        // 16:30 UTC is already the next day here.
        let clock = Clock::at(midnight + 16 * 3600 + 30 * 60).unwrap();
        assert_eq!((clock.day, clock.weekday, clock.hour), (6, 0, 0));
        assert_eq!(Clock::at(31 * 86_400 * 12), None);
    }

    #[test]
    fn the_charge_text_tells_a_held_battery_from_a_charging_one() {
        let plugged = Status { charger: true, ..Status::default() };
        assert_eq!(charge_text(&Status::default()), None);
        assert_eq!(charge_text(&Status { charging: true, ..plugged.clone() }).as_deref(), Some("charging"));
        assert_eq!(charge_text(&plugged).as_deref(), Some("plugged in"));
        let held = Status { charge_limit: Some(4100), ..plugged };
        assert_eq!(charge_text(&held).as_deref(), Some("held at 4.10 V"));
    }

    #[test]
    fn civil_dates_cross_leap_years() {
        assert_eq!(civil_date(0), (1970, 1, 1));
        // 2024-02-29 and 2024-03-01.
        assert_eq!(civil_date(19_782), (2024, 2, 29));
        assert_eq!(civil_date(19_783), (2024, 3, 1));
        assert_eq!(civil_date(20_453), (2025, 12, 31));
    }

    #[test]
    fn every_symbol_covers_part_of_its_icon() {
        for app in [
            App::Camera, App::Console, App::Status, App::Settings, App::Radio, App::Gps, App::Level,
            App::Devices, App::Gpu, App::Wifi, App::Bluetooth, App::Touch, App::Power, App::Lock, App::Photos,
            App::Files, App::Display, App::Torch, App::Speaker, App::Check, App::Document,
        ] {
            let mask = Mask::new(Drawing::Symbol(app, 64));
            let covered: u32 = mask.runs.iter().map(|(_, first, end)| end - first).sum();
            assert!(covered > 64 * 64 / 20 && covered < 64 * 64 * 3 / 4, "{app:?}: {covered}");
            assert!(mask.runs.iter().all(|&(row, _, end)| row < 64 && end <= 64));
        }
    }

    #[test]
    fn round_corners_start_inside_and_reach_the_sides() {
        assert!(corner_inset(0, 100, 20) > 10);
        assert_eq!(corner_inset(50, 100, 20), 0);
        assert_eq!(corner_inset(0, 100, 20), corner_inset(99, 100, 20));
    }
}
