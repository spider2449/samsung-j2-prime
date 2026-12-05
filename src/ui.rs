//! The touch panel: pages, buttons and the on-screen keyboard. Adapted from
//! amazing-a32-os, laid out for this 540x960 screen. It has no I/O: it takes touches
//! and status text, and returns requests, so it runs on the host in unit tests.

use crate::audio::{Output, VOLUME_STEPS};
use crate::devices::{self, KeyAction, Snapshot};
use crate::display::{Canvas, Rect, Rgb, ACCENT, BACKGROUND, FOREGROUND};
use crate::files::{self, Entry, Kind};
use crate::gallery;
use crate::home::{self, App};
use crate::level::{self, Level, Reading};
use crate::photo;
use crate::screen::{self, Status};
use crate::terminal::{key_bytes, Terminal};
use crate::wifi::{self, Credentials, Network};

const BUTTON: Rgb = Rgb(44, 58, 80);
const PRESSED: Rgb = Rgb(240, 150, 60);
const MUTED: Rgb = Rgb(150, 165, 180);
const DANGER: Rgb = Rgb(170, 50, 50);
const PANEL: Rgb = Rgb(28, 38, 54);
/// The level's bubble when within LEVEL_CLOSE of level.
const LEVEL_GREEN: Rgb = Rgb(80, 200, 120);

const TEXT_LARGE: u32 = 5;
const TEXT_MEDIUM: u32 = 3;
const TEXT_SMALL: u32 = 2;
const CHAR_WIDTH: u32 = 6;
const CHAR_HEIGHT: u32 = 7;
const MARGIN: u32 = 18;

pub const WIDTH: u32 = 540;
pub const HEIGHT: u32 = 960;
// Buttons leave space around them, so that a finger on the space presses nothing.
const BUTTON_GAP: u32 = 8;
const BOTTOM_ROW: Rect = Rect { x: MARGIN, y: HEIGHT - MARGIN - 74, width: WIDTH - MARGIN * 2, height: 74 };
/// A row of buttons over the bottom one, as on the radio and devices pages.
const UPPER_ROW: Rect = Rect { y: BOTTOM_ROW.y - BOTTOM_ROW.height - BUTTON_GAP, ..BOTTOM_ROW };
/// The devices page: a value per line, from this height down.
const DEVICES_TOP: u32 = 130;
const DEVICES_LINE: u32 = 92;
/// Volume when the init starts, of VOLUME_STEPS.
const START_VOLUME: u8 = crate::audio::DEFAULT_VOLUME;
const FIRST_ACTION: Rect = Rect { x: 60, y: 220, width: WIDTH - 120, height: 96 };
const SECOND_ACTION: Rect = Rect { x: 60, y: 360, width: WIDTH - 120, height: 96 };
// Below both of the above, so that a double tap on one cannot press this.
const CONFIRM_ACTION: Rect = Rect { x: 60, y: 520, width: WIDTH - 120, height: 96 };
/// The power page's supply button, under RESTART and POWER OFF, and its note.
const SUPPLY_ACTION: Rect = Rect { x: 60, y: 560, width: WIDTH - 120, height: 96 };
const SUPPLY_NOTE_Y: u32 = 690;
/// The touch page's note, under its one button.
const TOUCH_NOTE_Y: u32 = SECOND_ACTION.y;
const MESSAGE_Y: u32 = 90;
const NETWORK_ROWS: usize = 8;
const NETWORK_ROW_TOP: u32 = 124;
const NETWORK_ROW_STEP: u32 = 88;
const NETWORK_ROW_HEIGHT: u32 = 70;
const KEY_WIDTH: u32 = WIDTH / 10;
const KEY_TOP: u32 = 460;
const KEY_HEIGHT: u32 = 76;
/// SHIFT and DEL beside the last row of letters take the room of one and a half keys.
const KEY_SIDE: u32 = KEY_WIDTH * 3 / 2;
const PASSPHRASE_BOX: Rect = Rect { x: MARGIN, y: 160, width: WIDTH - MARGIN * 2, height: 220 };
const KEYBOARD_MESSAGE_Y: u32 = 410;
/// Where the camera page shows its photo, between the message and the buttons: a 3:4
/// portrait photo fills it.
const PHOTO_AREA: Rect = Rect { x: 0, y: 124, width: WIDTH, height: 720 };
/// The level page: a round level lying flat, a tube standing up, both reaching their
/// ends at LEVEL_RANGE degrees, and the angles under them.
const LEVEL_CENTER: (u32, u32) = (WIDTH / 2, 400);
const LEVEL_RADIUS: u32 = 220;
const BUBBLE_RADIUS: u32 = 34;
const LEVEL_RANGE: f32 = 10.0;
const LEVEL_CLOSE: f32 = 0.5;
const TUBE_WIDTH: u32 = 84;
const TUBE_LENGTH: u32 = 480;
const LEVEL_TEXT_Y: u32 = 660;

/// The home screen, after the iPhone's: a clock widget under the status bar, icons
/// with their names in four columns, and a dock of four icons at the bottom.
const ICON: u32 = 104;
const COLUMN: u32 = WIDTH / 4;
const WIDGET: Rect = Rect { x: 24, y: home::STATUS_BAR + 14, width: WIDTH - 48, height: 260 };
const GRID_TOP: u32 = WIDGET.y + WIDGET.height + 36;
const GRID_ROW: u32 = 168;
const DOCK: Rect = Rect { x: 16, y: HEIGHT - 150, width: WIDTH - 32, height: 134 };
const GRID_APPS: [(App, &str, Press); 7] = [
    (App::Photos, "Photos", Press::OpenPhotos),
    (App::Files, "Files", Press::OpenFiles),
    (App::Radio, "Radio", Press::OpenRadio),
    (App::Gps, "GPS", Press::OpenGps),
    (App::Level, "Level", Press::OpenLevel),
    (App::Devices, "Devices", Press::OpenDevices),
    (App::Gpu, "GPU", Press::OpenGpu),
];
const DOCK_APPS: [(App, Press); 4] = [
    (App::Camera, Press::OpenCamera),
    (App::Console, Press::OpenConsole),
    (App::Status, Press::OpenStatus),
    (App::Settings, Press::OpenSettings),
];
/// The settings page: one group of rows, each opening a page.
const SETTINGS_ROWS: [(App, &str, Press); 6] = [
    (App::Wifi, "Wi-Fi", Press::OpenNetworks),
    (App::Bluetooth, "Bluetooth", Press::OpenBluetooth),
    (App::Display, "Display", Press::OpenDisplay),
    (App::Touch, "Touch", Press::OpenTouch),
    (App::Lock, "Passcode", Press::OpenPasscode),
    (App::Power, "Power", Press::OpenPower),
];
const SETTINGS_TOP: u32 = 150;
const SETTINGS_ROW: u32 = 96;
const SETTINGS_ICON: u32 = 60;

/// A finger that moves further than this from where it came down drags instead of
/// pressing.
const TAP_SLOP: i32 = 16;

/// Control Center, after the iPhone's: pulled down from the top right of any page
/// but the lock screen, and closed by swiping up, tapping outside it, or BACK.
const PULL_EDGE: i32 = 44;
const PULL_DISTANCE: i32 = 90;
/// Wi-Fi, Bluetooth, GPS and the radio as round buttons in one panel, beside two
/// tall sliders for brightness and volume, then a row of four square buttons and a
/// wide one.
const CONNECTIVITY: Rect = Rect { x: 28, y: 110, width: 236, height: 236 };
const CONTROL_ROUND: u32 = 44;
const BRIGHTNESS_SLIDER: Rect = Rect { x: 284, y: 110, width: 108, height: 236 };
const VOLUME_SLIDER: Rect = Rect { x: 404, y: 110, width: 108, height: 236 };
const CONTROL_TILE_Y: u32 = 366;
const CONTROL_TILE: u32 = 108;
const CONTROL_TILE_X: [u32; 4] = [28, 156, 284, 404];
const CONTROL_WIDE: Rect = Rect { x: 28, y: 494, width: 484, height: 108 };
const CONTROL_MESSAGE_Y: u32 = 640;
/// The lowest brightness the sliders give: the backlight is off at 0.
pub const MIN_BRIGHTNESS: u8 = 4;
pub const DEFAULT_BRIGHTNESS: u8 = 80;
/// The display page: its slider, and the screen timeouts as rows to choose from.
const DISPLAY_SLIDER: Rect = Rect { x: 16, y: 182, width: WIDTH - 32, height: 100 };
const TIMEOUT_TOP: u32 = 360;
const TIMEOUT_ROW: u32 = 76;
pub const TIMEOUTS: [u32; 6] = [15, 30, 60, 120, 300, 600];
pub const DEFAULT_TIMEOUT: u32 = 60;

/// The photos page: a grid of square thumbnails, four to a row, under a header that
/// covers the rows scrolled past.
const PHOTOS_TOP: u32 = 130;
const PHOTO_STEP: u32 = gallery::THUMB as u32 + 2;
/// The viewer: a swipe this far sideways shows the next or previous photo.
const PHOTO_SWIPE: i32 = 100;
const VIEWER: Rect = Rect { x: 0, y: 124, width: WIDTH, height: 720 };

/// The files page: the folder's path, then a row per entry, scrolled by dragging.
const FILES_TOP: u32 = 150;
const FILES_ROW: u32 = 66;
const FILES_BOTTOM: u32 = BOTTOM_ROW.y - 10;
const FILES_ICON: u32 = 40;
/// Quick ways to the folders most used, along the bottom.
const PLACES: [(&str, &str); 4] = [("ROOT", "/"), ("DATA", "/data/j2"), ("CARD", "/mnt/sdcard"), ("PHOTOS", gallery::DIR)];
/// The file viewer: lines of small text, scrolled by dragging.
const VIEW_TOP: u32 = 116;
const VIEW_LINE: u32 = 20;
const VIEW_BOTTOM: u32 = BOTTOM_ROW.y - 10;
pub const VIEW_COLUMNS: usize = ((WIDTH - 2 * 12) / (CHAR_WIDTH * TEXT_SMALL)) as usize;

/// An icon on the home screen: what it opens, its name if shown, where a finger
/// presses it, and where it is drawn.
struct Slot {
    app: App,
    name: Option<&'static str>,
    press: Press,
    area: Rect,
    icon: (u32, u32),
}

fn home_slots() -> Vec<Slot> {
    let at = |index: u32, top: u32| (index * COLUMN + (COLUMN - ICON) / 2, top);
    let mut slots: Vec<Slot> = GRID_APPS
        .iter()
        .enumerate()
        .map(|(index, &(app, name, press))| {
            let (column, row) = (index as u32 % 4, index as u32 / 4);
            let top = GRID_TOP + row * GRID_ROW;
            let area = Rect { x: column * COLUMN + 8, y: top, width: COLUMN - 16, height: ICON + 36 };
            Slot { app, name: Some(name), press, area, icon: at(column, top) }
        })
        .collect();
    for (index, &(app, press)) in DOCK_APPS.iter().enumerate() {
        let top = DOCK.y + (DOCK.height - ICON) / 2;
        let area = Rect { x: index as u32 * COLUMN + 8, y: DOCK.y + 8, width: COLUMN - 16, height: DOCK.height - 16 };
        slots.push(Slot { app, name: None, press, area, icon: at(index as u32, top) });
    }
    slots
}

fn settings_row(index: usize) -> Rect {
    Rect { x: 16, y: SETTINGS_TOP + index as u32 * SETTINGS_ROW, width: WIDTH - 32, height: SETTINGS_ROW }
}

/// The lock screen, after the iPhone's: a padlock, the date and a large clock at
/// the top, and a bar to swipe up from at the bottom. A finger moved up this far
/// opens it; while it moves, the date and clock rise with it, up to LOCK_LIFT.
const UNLOCK_SWIPE: i32 = 120;
const LOCK_LIFT: u32 = 150;
const LOCK_SYMBOL: u32 = 44;
const LOCK_DATE_Y: u32 = 150;
const LOCK_CLOCK_Y: u32 = 196;
const LOCK_CLOCK_HEIGHT: u32 = 160;
const LOCK_HINT_Y: u32 = 872;
const LOCK_BAR: Rect = Rect { x: WIDTH / 2 - 70, y: 926, width: 140, height: 8 };
/// The passcode's digits, as on the iPhone's original four-digit passcode.
pub const PASSCODE_LENGTH: usize = 4;
/// The passcode page: a title, a dot per digit, a message, and round keys in
/// three columns, the last row CANCEL, 0 and DELETE.
const PASSCODE_TITLE_Y: u32 = 150;
const PASSCODE_DOTS_Y: u32 = 232;
const PASSCODE_MESSAGE_Y: u32 = 290;
const KEYPAD_TOP: u32 = 420;
const KEYPAD_ROW: u32 = 136;
const KEYPAD_COLUMN: u32 = 160;
const KEYPAD_RADIUS: u32 = 58;
const KEYPAD_DIGIT: u32 = 48;
/// A wrong passcode buzzes this long.
const WRONG_BUZZ_MS: u32 = 250;

/// Whether a text can be the passcode: PASSCODE_LENGTH digits.
pub fn valid_passcode(code: &str) -> bool {
    code.len() == PASSCODE_LENGTH && code.bytes().all(|byte| byte.is_ascii_digit())
}

const PASSPHRASE_LIMIT: usize = 63;
/// The console page: the title with two buttons beside it, the terminal, and a
/// keyboard of six short rows at the bottom, which can be hidden to show more lines.
/// The terminal starts right under the buttons: the page has no message line.
const TERMINAL_LEFT: u32 = 6;
const TERMINAL_TOP: u32 = 86;
const TERMINAL_LINE: u32 = 18;
const TERMINAL_COLUMNS: usize = ((WIDTH - TERMINAL_LEFT * 2) / (CHAR_WIDTH * TEXT_SMALL)) as usize;
const TERMINAL_KEY_HEIGHT: u32 = 48;
const TERMINAL_KEYS_TOP: u32 = HEIGHT - 6 * TERMINAL_KEY_HEIGHT;
/// Right of the title "CONSOLE", which ends at x 228.
const CONSOLE_BAR: Rect = Rect { x: 294, y: 14, width: WIDTH - MARGIN - 294, height: 60 };
/// Right of the title "CAMERA", which ends at x 198: the flash.
const CAMERA_BAR: Rect = Rect { x: 300, y: 14, width: WIDTH - MARGIN - 300, height: 60 };

// Laid out like a phone keyboard, as in amazing-a32-os 08defcb: digits on top, then
// three rows of letters, the last between SHIFT and DEL. The symbol layer holds every
// other printable character; the console's bottom row also has `/`, `-` and `.`,
// which commands and paths use most.
const LOWER: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm"];
const UPPER: [&str; 4] = ["1234567890", "QWERTYUIOP", "ASDFGHJKL", "ZXCVBNM"];
const SYMBOLS: [&str; 4] = ["!@#$%^&*()", "-_=+[]{}`~", ";:'\"<>?", "/\\|,."];

/// Work the panel cannot do itself, because it would stop the screen responding.
pub enum Request {
    Restart,
    PowerOff,
    Scan,
    Join(Credentials),
    Forget,
    /// Turns the BLE scan on or off, and keeps that choice.
    Bluetooth(bool),
    /// Takes a photo with the named camera, "rear" or "front", lit by its LED if
    /// `flash`, and keeps it in Photos.
    Photo { camera: &'static str, flash: bool },
    /// Sets the backlight's level and the screen's timeout in seconds, at once, and
    /// keeps them if `save`: a slider sends many while it moves, and saves on lifting.
    Display { brightness: u8, timeout: u32, save: bool },
    /// Turns the screen off, which locks the phone.
    ScreenOff,
    /// Lists the photos kept, with their thumbnails.
    Gallery,
    /// Loads a kept photo's preview for the viewer.
    ShowPhoto(String),
    DeletePhoto(String),
    /// Lists a folder for the files page.
    ListFolder(String),
    /// Reads the start of a file for the viewer.
    ReadFile(String),
    /// Deletes a file or an empty folder, then lists its folder again.
    DeleteFile(String),
    /// Shows live video from the named camera on the camera page, in place of
    /// any live video already shown.
    Live(&'static str),
    StopLive,
    /// Starts the console's shell if it is not running, and gives it this size.
    TerminalSize { columns: usize, rows: usize },
    /// What was typed on the console page, for the shell.
    TerminalInput(Vec<u8>),
    /// Starts or stops reading the accelerometer, for the level page.
    Level(bool),
    /// Starts or stops reading the proximity sensor, jack and card, for the
    /// devices page.
    Devices(bool),
    /// Runs a hardware command, such as the vibrator or a chime.
    Hardware(devices::Command),
    /// A command for the FM radio.
    Radio(crate::fm::Command),
    /// A command for the GPS receiver.
    Gps(crate::gps::Command),
    /// Draws a view of the Mandelbrot set with the GPU, by index in gpu::VIEWS.
    Gpu(usize),
    /// Records a few seconds from the microphone, then plays them back.
    Echo { headset_microphone: bool, output: Output, volume: u8 },
    /// Sets how the phone takes its power, and keeps that choice.
    Supply(crate::supply::Mode),
    /// Lets a touch wake the screen or not, and keeps that choice.
    TouchWake(bool),
    /// Sets the passcode that opens the lock screen, or with `None` removes it.
    Passcode(Option<String>),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Layer {
    Lower,
    Upper,
    Symbols,
}

impl Layer {
    fn rows(self) -> [&'static str; 4] {
        match self {
            Layer::Lower => LOWER,
            Layer::Upper => UPPER,
            Layer::Symbols => SYMBOLS,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Page {
    Home,
    Power,
    ConfirmRestart,
    ConfirmPowerOff,
    ConfirmForget,
    Networks,
    Keyboard,
    Bluetooth,
    Camera,
    Console,
    Level,
    Devices,
    Radio,
    Gps,
    Gpu,
    Touch,
    Settings,
    Status,
    /// The lock screen, and the keypad that asks for the passcode.
    Lock,
    Passcode,
    /// Settings: set, change or turn off the passcode.
    PasscodeSettings,
    /// Control Center, over the page it was pulled down on.
    Control,
    /// Settings: brightness and the screen's timeout.
    Display,
    Photos,
    PhotoView,
    ConfirmDeletePhoto,
    Files,
    FileView,
    ConfirmDeleteFile,
}

/// What a finger moving on a slider sets.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Slider {
    Brightness,
    Volume,
}

/// A list that a finger drags: the photo grid, the files, or a file's lines.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Scroll {
    Photos,
    Files,
    File,
}

/// What the passcode page asks for.
#[derive(Clone, PartialEq, Debug)]
enum PasscodeStep {
    /// The passcode, to open the lock screen.
    Unlock,
    /// The passcode, before changing it or turning it off.
    Current(Then),
    /// A new passcode, then the same again.
    New,
    Confirm(String),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Then {
    Change,
    TurnOff,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Press {
    OpenNetworks,
    OpenPower,
    Home,
    AskRestart,
    AskPowerOff,
    Restart,
    PowerOff,
    Rescan,
    AskForget,
    Forget,
    OpenNetworksList,
    Pick(usize),
    Key(char),
    Delete,
    Shift,
    SwitchSymbols,
    ToggleShow,
    Join,
    CancelKeyboard,
    OpenBluetooth,
    BluetoothOn,
    BluetoothOff,
    OpenCamera,
    Photo(&'static str),
    ToggleLive,
    OpenConsole,
    /// Hides or shows the console's keyboard, to see more lines.
    ToggleConsoleKeys,
    /// The console's own keys: Ctrl for the next key, Esc, Tab, Enter, and the
    /// arrows by the letter of their escape sequence (A up, B down, C right, D left).
    Control,
    Escape,
    Tab,
    Enter,
    Arrow(u8),
    OpenLevel,
    /// Takes the level shown now as zero, or forgets the zero taken.
    ZeroLevel,
    OpenDevices,
    Vibrate,
    ToggleTorch,
    /// A chime on the headset when one is in, else on the speaker.
    Chime,
    Earpiece,
    Echo,
    OpenRadio,
    RadioPower,
    /// A channel up (true) or down.
    RadioStep(bool),
    /// The next station up or down.
    RadioSeek(bool),
    RadioOutput,
    OpenGps,
    GpsPower,
    OpenGpu,
    /// Draws the next, deeper view.
    GpuNext,
    /// Steps to the next power supply mode.
    NextSupply,
    OpenTouch,
    ToggleTouchWake,
    OpenSettings,
    OpenStatus,
    /// A key on the passcode page.
    Digit(u8),
    PasscodeDelete,
    CancelPasscode,
    OpenPasscode,
    /// Sets a passcode, or changes the one set.
    SetPasscode,
    PasscodeOff,
    OpenDisplay,
    /// Sets the screen's timeout, in seconds.
    Timeout(u32),
    /// The camera page's flash, on or off for the next photos.
    ToggleFlash,
    OpenPhotos,
    /// Opens a photo in the viewer, by its place in the grid.
    OpenPhoto(usize),
    /// The next, older photo (true) or the newer one.
    PhotoStep(bool),
    ClosePhoto,
    AskDeletePhoto,
    DeletePhoto,
    CancelDeletePhoto,
    OpenFiles,
    /// Opens an entry of the folder shown, by its place in the list.
    OpenEntry(usize),
    FolderUp,
    /// Opens one of PLACES.
    Place(usize),
    CloseFile,
    AskDeleteFile,
    DeleteFile,
    CancelDeleteFile,
    /// Control Center's buttons. Those that open a page close it first.
    CloseControl,
    ControlWifi,
    ControlBluetooth,
    ControlGps,
    ControlRadio,
    ControlTorch,
    ControlCamera,
    ControlPhotos,
    ControlLock,
    ControlSettings,
    /// Covers an area where a finger presses nothing, such as a panel's background.
    Nothing,
}

struct Button {
    area: Rect,
    label: String,
    press: Press,
    color: Rgb,
    scale: u32,
}

impl Button {
    fn new(area: Rect, label: &str, press: Press) -> Self {
        Self { area, label: label.to_string(), press, color: BUTTON, scale: TEXT_MEDIUM }
    }

    fn danger(mut self) -> Self {
        self.color = DANGER;
        self
    }
}

/// One of `parts` equal buttons side by side, with a gap between them.
fn split(area: Rect, parts: u32, index: u32) -> Rect {
    let each = area.width / parts;
    Rect { x: area.x + each * index + BUTTON_GAP / 2, y: area.y, width: each - BUTTON_GAP, height: area.height }
}

/// What opens a page from the home page, for pages that have it.
fn opener(page: Page) -> Option<Press> {
    Some(match page {
        Page::Networks => Press::OpenNetworks,
        Page::Bluetooth => Press::OpenBluetooth,
        Page::Camera => Press::OpenCamera,
        Page::Console => Press::OpenConsole,
        Page::Level => Press::OpenLevel,
        Page::Devices => Press::OpenDevices,
        Page::Radio => Press::OpenRadio,
        Page::Gps => Press::OpenGps,
        Page::Gpu => Press::OpenGpu,
        Page::Power => Press::OpenPower,
        Page::Touch => Press::OpenTouch,
        Page::Settings => Press::OpenSettings,
        Page::Status => Press::OpenStatus,
        Page::PasscodeSettings => Press::OpenPasscode,
        Page::Display => Press::OpenDisplay,
        Page::Photos => Press::OpenPhotos,
        Page::Files => Press::OpenFiles,
        Page::Home
        | Page::ConfirmRestart
        | Page::ConfirmPowerOff
        | Page::ConfirmForget
        | Page::Keyboard
        | Page::Lock
        | Page::Passcode
        | Page::Control
        | Page::PhotoView
        | Page::ConfirmDeletePhoto
        | Page::FileView
        | Page::ConfirmDeleteFile => return None,
    })
}

/// Cuts text to what fits in `width` pixels at `scale`.
fn fit(text: &str, width: u32, scale: u32) -> String {
    text.chars().take((width / (CHAR_WIDTH * scale)) as usize).collect()
}

pub struct Ui {
    page: Page,
    /// The button under the finger when it came down, and where the finger last was.
    pressed: Option<Press>,
    finger_down: bool,
    position: (i32, i32),
    networks: Vec<Network>,
    message: String,
    /// The chosen network, and what has been typed. Cleared when leaving the page.
    target: Option<Vec<u8>>,
    typed: String,
    show_typed: bool,
    layer: Layer,
    /// The last photo, already sized for the camera page, or live frame, not yet.
    photo: Option<photo::Rgb>,
    /// The camera showing live video, if any.
    live: Option<&'static str>,
    /// The console page: the shell's output, whether the keyboard shows, whether
    /// Ctrl is held for the next key, how many lines the view is scrolled back,
    /// and while a finger drags the text, where it started and the scroll then.
    terminal: Terminal,
    console_keys: bool,
    control: bool,
    console_scroll: usize,
    drag: Option<(i32, usize)>,
    /// The level page: the smoothed accelerometer reading, none until one arrives,
    /// and the level taken as zero. The zero lasts until it is cleared.
    reading: Option<Reading>,
    zero: Option<Level>,
    /// The devices page: the last readings, the last key pressed, whether the
    /// torch is on. The volume is for every sound the panel plays.
    devices: Snapshot,
    last_key: Option<&'static str>,
    torch: Torch,
    volume: u8,
    /// The radio's state, as last reported.
    radio: crate::fm::Status,
    /// The GPS receiver's latest report.
    gps: crate::gps::Status,
    /// The GPU page's view, and the picture drawn for it.
    gpu_view: usize,
    gpu_image: Option<photo::Rgb>,
    /// How the phone takes its power, as last set.
    supply: crate::supply::Mode,
    /// Whether a touch wakes the screen, as last set.
    touch_wake: bool,
    /// What opens the page used before this one, for the RECENT touch key.
    previous: Option<Press>,
    /// The page that opening the lock screen goes to.
    resume: Page,
    /// The passcode that opens the lock screen, if one is set.
    passcode: Option<String>,
    /// What the passcode page asks for, and the digits entered on it so far.
    passcode_step: PasscodeStep,
    entered: String,
    /// Where a finger came down on the lock screen, Control Center or the photo
    /// viewer, to swipe from.
    swipe_from: Option<(i32, i32)>,
    /// Where the finger came down, and whether it has moved past TAP_SLOP since.
    down_at: (i32, i32),
    moved: bool,
    /// Where a finger came down at the top right, to pull Control Center from.
    pull_from: Option<(i32, i32)>,
    /// The page under Control Center.
    control_under: Page,
    /// The slider under the finger, if any.
    slider: Option<Slider>,
    /// The list under the finger, with the scroll it had when the finger came down.
    scroll_drag: Option<(Scroll, u32)>,
    /// The backlight's level and the screen's timeout in seconds, as last set.
    brightness: u8,
    timeout: u32,
    /// Whether the BLE scan is on, from the latest status.
    bluetooth_on: bool,
    /// Whether the camera page's photos use the flash.
    flash: bool,
    /// The photos page: the names newest first, their thumbnails once loaded, how
    /// far the grid is scrolled in pixels, and whether the list has arrived.
    photos: Vec<String>,
    thumbs: Vec<Option<photo::Rgb>>,
    photos_scroll: u32,
    photos_loaded: bool,
    /// The viewer: which photo, and its preview once loaded.
    viewing: usize,
    preview: Option<photo::Rgb>,
    /// The files page: the folder shown, its entries, and the scroll in pixels.
    folder: String,
    entries: Vec<Entry>,
    files_scroll: u32,
    /// The file viewer: the file, its lines, its size, and the scroll in pixels.
    file_path: String,
    file_lines: Vec<String>,
    file_size: u64,
    file_scroll: u32,
}

/// Which LED the devices page has on: TORCH steps through them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Torch {
    #[default]
    Off,
    Rear,
    Front,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            page: Page::Home,
            pressed: None,
            finger_down: false,
            position: (0, 0),
            networks: Vec::new(),
            message: String::new(),
            target: None,
            typed: String::new(),
            show_typed: false,
            layer: Layer::Lower,
            photo: None,
            live: None,
            terminal: Terminal::new(TERMINAL_COLUMNS, terminal_rows(true)),
            console_keys: true,
            control: false,
            console_scroll: 0,
            drag: None,
            reading: None,
            zero: None,
            devices: Snapshot::default(),
            last_key: None,
            torch: Torch::Off,
            volume: START_VOLUME,
            radio: crate::fm::Status::default(),
            gps: crate::gps::Status::default(),
            gpu_view: 0,
            gpu_image: None,
            supply: crate::supply::Mode::default(),
            touch_wake: true,
            previous: None,
            resume: Page::Home,
            passcode: None,
            passcode_step: PasscodeStep::Unlock,
            entered: String::new(),
            swipe_from: None,
            down_at: (0, 0),
            moved: false,
            pull_from: None,
            control_under: Page::Home,
            slider: None,
            scroll_drag: None,
            brightness: DEFAULT_BRIGHTNESS,
            timeout: DEFAULT_TIMEOUT,
            bluetooth_on: false,
            flash: false,
            photos: Vec::new(),
            thumbs: Vec::new(),
            photos_scroll: 0,
            photos_loaded: false,
            viewing: 0,
            preview: None,
            folder: "/".to_string(),
            entries: Vec::new(),
            files_scroll: 0,
            file_path: String::new(),
            file_lines: Vec::new(),
            file_size: 0,
            file_scroll: 0,
        }
    }
}

/// The slider's position, 0 to 1, for a brightness: the square root, so that the
/// dim levels, where the eye tells steps apart, get more of the slider.
fn brightness_fraction(level: u8) -> f32 {
    ((f32::from(level.max(MIN_BRIGHTNESS)) - f32::from(MIN_BRIGHTNESS)) / f32::from(255 - MIN_BRIGHTNESS)).sqrt()
}

fn brightness_at(fraction: f32) -> u8 {
    let fraction = fraction.clamp(0.0, 1.0);
    (f32::from(MIN_BRIGHTNESS) + f32::from(255 - MIN_BRIGHTNESS) * fraction * fraction).round() as u8
}

/// `30 seconds`, `1 minute`, `10 minutes`.
pub fn timeout_text(seconds: u32) -> String {
    match seconds {
        60 => "1 minute".to_string(),
        s if s % 60 == 0 => format!("{} minutes", s / 60),
        s => format!("{s} seconds"),
    }
}

/// Where a thumbnail of the photo grid is, scrolled, from the top of the grid.
fn thumb_offset(index: usize) -> (u32, u32) {
    let (column, row) = (index as u32 % 4, index as u32 / 4);
    (column * PHOTO_STEP, row * PHOTO_STEP)
}

/// Rows of the photo grid, files or file lines, as tall as the list is, and the
/// height they show in: the furthest each can scroll.
fn max_scroll(content: u32, shown: u32) -> u32 {
    content.saturating_sub(shown)
}

/// How many lines the console shows, with or without the keyboard.
fn terminal_rows(keys: bool) -> usize {
    let bottom = if keys { TERMINAL_KEYS_TOP } else { HEIGHT };
    ((bottom - 6 - TERMINAL_TOP) / TERMINAL_LINE) as usize
}

impl Ui {
    /// A new accelerometer reading, for the level page.
    pub fn set_reading(&mut self, reading: Reading) {
        // One sent just before the page closed.
        if self.page != Page::Level {
            return;
        }
        self.reading = Some(self.reading.map_or(reading, |old| old.smooth(reading)));
    }

    /// The reader stopped: the level shows why until the page is opened again.
    pub fn level_ended(&mut self, message: String) {
        if self.page == Page::Level {
            self.message = message;
        }
        self.reading = None;
    }

    /// New readings for the devices page.
    pub fn set_devices(&mut self, snapshot: Snapshot) {
        self.devices = snapshot;
    }

    pub fn set_radio(&mut self, status: crate::fm::Status) {
        self.radio = status;
    }

    /// While the GPS page watches the receiver look for a fix, as a map would.
    pub fn keeps_screen_on(&self) -> bool {
        self.page == Page::Gps && self.gps.on
    }

    pub fn set_gpu_image(&mut self, image: photo::Rgb) {
        self.gpu_image = Some(image);
    }

    pub fn set_supply(&mut self, mode: crate::supply::Mode) {
        self.supply = mode;
    }

    pub fn set_touch_wake(&mut self, on: bool) {
        self.touch_wake = on;
    }

    /// The brightness and timeout, once read from /data.
    pub fn set_display(&mut self, brightness: u8, timeout: u32) {
        self.brightness = brightness.max(MIN_BRIGHTNESS);
        self.timeout = timeout;
    }

    /// What the panel shows from the latest status besides drawing it.
    pub fn note_status(&mut self, status: &Status) {
        self.bluetooth_on = status.bluetooth.starts_with("scanning");
    }

    /// The photos kept, newest first, with each one's thumbnail if it loaded.
    pub fn set_gallery(&mut self, photos: Vec<(String, Option<photo::Rgb>)>) {
        if self.page != Page::Photos {
            return;
        }
        self.message = if photos.is_empty() { String::new() } else { format!("{} photos", photos.len()) };
        (self.photos, self.thumbs) = photos.into_iter().unzip();
        self.photos_loaded = true;
        self.photos_scroll = self.photos_scroll.min(self.scroll_limit(Scroll::Photos));
    }

    /// A photo's preview for the viewer, unless another photo is shown by now.
    pub fn set_preview(&mut self, name: &str, preview: Result<photo::Rgb, String>) {
        if self.page != Page::PhotoView || self.photos.get(self.viewing).map(String::as_str) != Some(name) {
            return;
        }
        match preview {
            Ok(image) => {
                self.preview = Some(image);
                self.message.clear();
            }
            Err(err) => self.message = format!("Not shown: {err}"),
        }
    }

    /// A folder's entries, unless another folder is shown by now.
    pub fn set_folder(&mut self, folder: &str, entries: Result<Vec<Entry>, String>) {
        if folder != self.folder {
            return;
        }
        match entries {
            Ok(entries) => {
                if self.page == Page::Files && self.message.ends_with("...") {
                    self.message.clear();
                }
                self.entries = entries;
            }
            Err(err) => {
                self.entries.clear();
                self.message = format!("Not opened: {err}");
            }
        }
        self.files_scroll = self.files_scroll.min(self.scroll_limit(Scroll::Files));
    }

    /// A file's lines and size, unless another file is shown by now.
    pub fn set_file(&mut self, path: &str, text: Result<(Vec<String>, u64), String>) {
        if path != self.file_path || self.page != Page::FileView {
            return;
        }
        match text {
            Ok((lines, size)) => {
                self.message.clear();
                self.file_lines = lines;
                self.file_size = size;
            }
            Err(err) => self.message = format!("Not read: {err}"),
        }
    }

    /// How tall a list's content is, and how much of it shows.
    fn scroll_limit(&self, scroll: Scroll) -> u32 {
        match scroll {
            Scroll::Photos => {
                let rows = (self.photos.len() as u32).div_ceil(4);
                max_scroll(rows * PHOTO_STEP, HEIGHT - PHOTOS_TOP)
            }
            Scroll::Files => max_scroll(self.file_rows() as u32 * FILES_ROW, FILES_BOTTOM - FILES_TOP),
            Scroll::File => max_scroll(self.file_lines.len() as u32 * VIEW_LINE + VIEW_LINE, VIEW_BOTTOM - VIEW_TOP),
        }
    }

    fn scroll_value(&mut self, scroll: Scroll) -> &mut u32 {
        match scroll {
            Scroll::Photos => &mut self.photos_scroll,
            Scroll::Files => &mut self.files_scroll,
            Scroll::File => &mut self.file_scroll,
        }
    }

    /// The list a finger at this position drags, on the page shown.
    fn scroll_at(&self, (_, y): (i32, i32)) -> Option<Scroll> {
        let within = |top: u32, bottom: u32| y >= top as i32 && y < bottom as i32;
        match self.page {
            Page::Photos if within(PHOTOS_TOP, HEIGHT) => Some(Scroll::Photos),
            Page::Files if within(FILES_TOP, FILES_BOTTOM) => Some(Scroll::Files),
            Page::FileView if within(VIEW_TOP - 10, VIEW_BOTTOM) => Some(Scroll::File),
            _ => None,
        }
    }

    /// Rows on the files page: `..` first, unless at the root.
    fn file_rows(&self) -> usize {
        self.entries.len() + usize::from(files::parent(&self.folder).is_some())
    }

    /// The slider a finger at this position moves, on the page shown.
    fn slider_at(&self, (x, y): (i32, i32)) -> Option<Slider> {
        match self.page {
            Page::Control if BRIGHTNESS_SLIDER.contains(x, y) => Some(Slider::Brightness),
            Page::Control if VOLUME_SLIDER.contains(x, y) => Some(Slider::Volume),
            Page::Display if DISPLAY_SLIDER.contains(x, y) => Some(Slider::Brightness),
            _ => None,
        }
    }

    /// Moves a slider to the finger. Brightness is set at once, but kept only when
    /// the finger lifts.
    fn slide(&mut self, slider: Slider, (x, y): (i32, i32)) -> Option<Request> {
        let fraction = if self.page == Page::Control {
            let area = if slider == Slider::Brightness { BRIGHTNESS_SLIDER } else { VOLUME_SLIDER };
            (area.y + area.height) as f32 - y as f32
        } else {
            x as f32 - (DISPLAY_SLIDER.x + 40) as f32
        };
        let length = if self.page == Page::Control { BRIGHTNESS_SLIDER.height } else { DISPLAY_SLIDER.width - 80 };
        let fraction = fraction / length as f32;
        match slider {
            Slider::Brightness => {
                let level = brightness_at(fraction);
                if level == self.brightness {
                    return None;
                }
                self.brightness = level;
                Some(Request::Display { brightness: level, timeout: self.timeout, save: false })
            }
            Slider::Volume => {
                let volume = (fraction.clamp(0.0, 1.0) * f32::from(VOLUME_STEPS)).round() as u8;
                if volume == self.volume {
                    return None;
                }
                self.volume = volume;
                self.radio.frequency.map(|_| Request::Radio(crate::fm::Command::Volume(volume)))
            }
        }
    }

    /// Shows a folder on the files page, once listed.
    fn open_folder(&mut self, folder: String) -> Option<Request> {
        self.folder = folder.clone();
        self.entries.clear();
        self.files_scroll = 0;
        self.page = Page::Files;
        self.message = "Loading...".to_string();
        Some(Request::ListFolder(folder))
    }

    /// Opens Control Center over the page shown.
    fn open_control(&mut self) {
        self.control_under = self.page;
        self.page = Page::Control;
        self.pressed = None;
        self.message.clear();
    }

    /// The passcode, once read or set. Never shown or logged.
    pub fn set_passcode(&mut self, code: Option<String>) {
        self.passcode = code.filter(|code| valid_passcode(code));
    }

    /// Whether the lock screen, or the passcode that opens it, shows.
    fn locked(&self) -> bool {
        self.page == Page::Lock || (self.page == Page::Passcode && self.passcode_step == PasscodeStep::Unlock)
    }

    /// Swiping up on the lock screen: the passcode page if a passcode is set, else
    /// the page the phone was locked on.
    fn swipe_up(&mut self) {
        self.message.clear();
        self.entered.clear();
        if self.passcode.is_some() {
            self.page = Page::Passcode;
            self.passcode_step = PasscodeStep::Unlock;
        } else {
            self.unlock();
        }
    }

    fn unlock(&mut self) {
        self.page = self.resume;
        self.resume = Page::Home;
        self.entered.clear();
        self.message.clear();
    }

    /// A digit on the passcode page. The last digit checks the passcode, or keeps a
    /// new one; a wrong one buzzes.
    fn passcode_digit(&mut self, digit: u8) -> Option<Request> {
        if self.page != Page::Passcode || self.entered.len() >= PASSCODE_LENGTH {
            return None;
        }
        self.entered.push(char::from(b'0' + digit));
        if self.entered.len() < PASSCODE_LENGTH {
            self.message.clear();
            return None;
        }
        let entered = std::mem::take(&mut self.entered);
        let wrong = Some(Request::Hardware(devices::Command::Vibrate(WRONG_BUZZ_MS)));
        match self.passcode_step.clone() {
            PasscodeStep::Unlock if self.passcode.as_deref() == Some(entered.as_str()) => self.unlock(),
            PasscodeStep::Current(then) if self.passcode.as_deref() == Some(entered.as_str()) => match then {
                Then::Change => {
                    self.passcode_step = PasscodeStep::New;
                    self.message.clear();
                }
                Then::TurnOff => {
                    self.page = Page::PasscodeSettings;
                    self.passcode_step = PasscodeStep::Unlock;
                    self.message = "Turning off...".to_string();
                    return Some(Request::Passcode(None));
                }
            },
            PasscodeStep::Unlock | PasscodeStep::Current(_) => {
                self.message = "Wrong passcode".to_string();
                return wrong;
            }
            PasscodeStep::New => {
                self.passcode_step = PasscodeStep::Confirm(entered);
                self.message.clear();
            }
            PasscodeStep::Confirm(first) if first == entered => {
                self.page = Page::PasscodeSettings;
                self.passcode_step = PasscodeStep::Unlock;
                self.message = "Setting...".to_string();
                return Some(Request::Passcode(Some(entered)));
            }
            PasscodeStep::Confirm(_) => {
                self.passcode_step = PasscodeStep::New;
                self.message = "Did not match, try again".to_string();
                return wrong;
            }
        }
        None
    }

    pub fn set_gps(&mut self, status: crate::gps::Status) {
        self.gps = status;
    }

    pub fn volume(&self) -> u8 {
        self.volume
    }

    /// A key besides power was pressed. Volume keys set the volume, and home goes
    /// to the home page, which may stop what the page left had running.
    pub fn key(&mut self, code: u16) -> Option<Request> {
        if let Some(name) = devices::key_name(code) {
            self.last_key = Some(name);
        }
        // Locked, HOME opens the lock screen as a swipe would, BACK returns to it
        // from the passcode, and RECENT does nothing.
        if self.locked() {
            match devices::key_action(code) {
                KeyAction::Home if self.page == Page::Lock => {
                    self.swipe_up();
                    return None;
                }
                KeyAction::Home | KeyAction::Back if self.page == Page::Passcode => {
                    return self.act(Press::CancelPasscode);
                }
                KeyAction::Home | KeyAction::Back | KeyAction::Recent => return None,
                _ => {}
            }
        }
        // HOME and RECENT close Control Center first, then act on the page under it.
        if self.page == Page::Control && matches!(devices::key_action(code), KeyAction::Home | KeyAction::Recent) {
            self.page = self.control_under;
            self.slider = None;
            if self.page == Page::Home {
                return None;
            }
        }
        match devices::key_action(code) {
            KeyAction::VolumeUp | KeyAction::VolumeDown => {
                let up = devices::key_action(code) == KeyAction::VolumeUp;
                self.volume = if up { (self.volume + 1).min(VOLUME_STEPS) } else { self.volume.saturating_sub(1) };
                if self.page != Page::Home {
                    self.message = format!("Volume {}/{VOLUME_STEPS}", self.volume);
                }
                // The radio plays on with its own sound path.
                self.radio.frequency.map(|_| Request::Radio(crate::fm::Command::Volume(self.volume)))
            }
            KeyAction::Home if self.page != Page::Home => {
                // Nothing pressed on the page that is left.
                self.pressed = None;
                self.act(Press::Home)
            }
            KeyAction::Back => {
                let press = self.back_press()?;
                self.pressed = None;
                self.act(press)
            }
            // Back and forth between the last two pages, as on Android.
            KeyAction::Recent => {
                let press = self.previous.filter(|&press| opener(self.page) != Some(press))?;
                self.pressed = None;
                self.act(press)
            }
            _ => None,
        }
    }

    /// Where sound goes: the headset when one is in.
    fn output(&self) -> Output {
        if self.devices.headset.is_some() {
            Output::Headset
        } else {
            Output::Speaker
        }
    }

    fn level(&self) -> Option<Level> {
        self.reading.map(|reading| Level::of(reading).less(self.zero))
    }

    pub fn set_networks(&mut self, networks: Vec<Network>) {
        self.networks = networks;
    }

    pub fn set_message(&mut self, message: String) {
        self.message = message;
    }

    /// Shows a photo on the camera page, made smaller to fit it.
    pub fn set_photo(&mut self, image: &photo::Rgb) {
        self.photo = Some(photo::fit(image, PHOTO_AREA.width as usize, PHOTO_AREA.height as usize));
    }

    /// Shows a live frame, unless live video has stopped since it was taken. It is
    /// kept as it is and shrunk only as it is drawn, without averaging: averaging
    /// took longer than the camera takes to make a frame.
    pub fn show_live(&mut self, image: photo::Rgb) {
        if self.live.is_some() {
            self.photo = Some(image);
        }
    }

    /// Live video stopped on its own, for example at its time limit or when the
    /// camera was busy. The last frame stays.
    pub fn live_ended(&mut self, message: String) {
        self.live = None;
        self.message = message;
    }

    /// Output from the console's shell. A view scrolled back stays on the same lines.
    pub fn terminal_output(&mut self, bytes: &[u8]) {
        let added = self.terminal.feed(bytes);
        if self.console_scroll > 0 {
            self.console_scroll = (self.console_scroll + added).min(self.max_scroll());
        }
    }

    /// A note from this system on the console, such as that the shell ended.
    pub fn terminal_note(&mut self, text: &str) {
        self.terminal.note(text);
        self.console_scroll = 0;
    }

    /// The furthest the console can scroll back: to its first line at the top.
    fn max_scroll(&self) -> usize {
        self.terminal.lines().len().saturating_sub(self.terminal.rows())
    }

    /// The console's columns and rows now.
    pub fn terminal_dimensions(&self) -> (usize, usize) {
        (self.terminal.columns(), self.terminal.rows())
    }

    /// The console's size request, for when it opens or the keyboard changes.
    fn terminal_size(&self) -> Request {
        Request::TerminalSize { columns: self.terminal.columns(), rows: self.terminal.rows() }
    }

    /// Bytes for the shell; typing also brings the view back to the end.
    fn send(&mut self, bytes: Vec<u8>) -> Option<Request> {
        self.control = false;
        self.console_scroll = 0;
        Some(Request::TerminalInput(bytes))
    }

    /// Back to the home page, without anything typed. Used when the screen turns off,
    /// so that a passphrase does not stay on the panel.
    pub fn reset(&mut self) {
        if self.page == Page::Control {
            self.page = self.control_under;
        }
        if !self.locked() {
            // These pages hold nothing typed, and their hardware keeps running, so
            // opening the lock screen returns to them.
            if !matches!(self.page, Page::Gps | Page::Radio) {
                let page = self.page;
                self.page = Page::Home;
                self.left(page);
            }
            self.resume = self.page;
        }
        self.page = Page::Lock;
        self.passcode_step = PasscodeStep::Unlock;
        self.entered.clear();
        self.swipe_from = None;
        self.pull_from = None;
        self.slider = None;
        self.scroll_drag = None;
        self.pressed = None;
        self.finger_down = false;
        self.message.clear();
        // A photo should not wait on a dark screen for the next person to wake it,
        // and the gallery's images are loaded again when it opens.
        self.photo = None;
        self.preview = None;
        self.thumbs.clear();
        self.photos.clear();
        self.photos_loaded = false;
        self.file_lines.clear();
        self.live = None;
        self.reading = None;
        self.clear_typed();
        // The shell keeps running, and its output stays for scrolling back.
        self.control = false;
        self.console_scroll = 0;
        self.drag = None;
    }

    /// SHIFT applies to one key, as on a phone keyboard.
    fn release_shift(&mut self) {
        if self.layer == Layer::Upper {
            self.layer = Layer::Lower;
        }
    }

    fn clear_typed(&mut self) {
        self.typed.clear();
        self.target = None;
        self.show_typed = false;
        self.layer = Layer::Lower;
    }

    /// Takes the first finger's position, or `None` when it lifts. A button acts when
    /// the finger lifts over it, so that sliding off cancels the press.
    pub fn touch(&mut self, position: Option<(i32, i32)>) -> Option<Request> {
        match position {
            Some(position) => {
                let mut request = None;
                if !self.finger_down {
                    self.finger_down = true;
                    self.down_at = position;
                    self.moved = false;
                    self.pressed = self.press_at(position);
                    if matches!(self.page, Page::Lock | Page::Control | Page::PhotoView) {
                        self.swipe_from = Some(position);
                    }
                    if !self.locked() && self.page != Page::Control && position.1 < PULL_EDGE && position.0 >= (WIDTH / 2) as i32 {
                        self.pull_from = Some(position);
                    }
                    if let Some(slider) = self.slider_at(position) {
                        self.slider = Some(slider);
                        self.pressed = None;
                        request = self.slide(slider, position);
                    }
                    if let Some(scroll) = self.scroll_at(position) {
                        let from = *self.scroll_value(scroll);
                        self.scroll_drag = Some((scroll, from));
                    }
                    // On the console's text, a finger drags the view instead.
                    let text_bottom = if self.console_keys { TERMINAL_KEYS_TOP } else { HEIGHT };
                    if self.page == Page::Console
                        && self.pressed.is_none()
                        && position.1 >= TERMINAL_TOP as i32 - 6
                        && position.1 < text_bottom as i32
                    {
                        self.drag = Some((position.1, self.console_scroll));
                    }
                }
                if let Some((start, scroll)) = self.drag {
                    // Pulling the text down shows earlier lines.
                    let lines = (position.1 - start) / TERMINAL_LINE as i32;
                    let wanted = scroll as i64 + i64::from(lines);
                    self.console_scroll = wanted.clamp(0, self.max_scroll() as i64) as usize;
                }
                let (dx, dy) = (position.0 - self.down_at.0, position.1 - self.down_at.1);
                if dx.abs() > TAP_SLOP || dy.abs() > TAP_SLOP {
                    self.moved = true;
                }
                self.position = position;
                if let Some(slider) = self.slider {
                    return request.or_else(|| self.slide(slider, position));
                }
                // A list follows the finger once it moves, and nothing is pressed.
                if let Some((scroll, from)) = self.scroll_drag.filter(|_| self.moved) {
                    self.pressed = None;
                    let limit = self.scroll_limit(scroll);
                    *self.scroll_value(scroll) = (i64::from(from) - i64::from(dy)).clamp(0, i64::from(limit)) as u32;
                }
                request
            }
            None => {
                self.finger_down = false;
                self.drag = None;
                self.scroll_drag = None;
                let (from_x, from_y) = self.down_at;
                let (dx, dy) = (self.position.0 - from_x, self.position.1 - from_y);
                // A slider's drag is not a swipe; brightness is kept on lifting.
                if let Some(slider) = self.slider.take() {
                    self.swipe_from = None;
                    self.pull_from = None;
                    self.pressed = None;
                    return (slider == Slider::Brightness)
                        .then(|| Request::Display { brightness: self.brightness, timeout: self.timeout, save: true });
                }
                if self.pull_from.take().is_some() && dy >= PULL_DISTANCE {
                    self.swipe_from = None;
                    self.open_control();
                    return None;
                }
                if self.swipe_from.take().is_some() {
                    match self.page {
                        Page::Lock => {
                            if -dy >= UNLOCK_SWIPE {
                                self.swipe_up();
                            }
                            return None;
                        }
                        Page::Control if -dy >= UNLOCK_SWIPE => {
                            self.pressed = None;
                            return self.act(Press::CloseControl);
                        }
                        Page::PhotoView if dx.abs() >= PHOTO_SWIPE && dx.abs() > dy.abs() => {
                            self.pressed = None;
                            // Swiping left shows the next, older photo, as on the iPhone.
                            return self.act(Press::PhotoStep(dx < 0));
                        }
                        _ => {}
                    }
                }
                let pressed = self.pressed.take()?;
                if self.press_at(self.position) == Some(pressed) {
                    self.act(pressed)
                } else {
                    None
                }
            }
        }
    }

    fn press_at(&self, (x, y): (i32, i32)) -> Option<Press> {
        self.buttons().iter().find(|button| button.area.contains(x, y)).map(|button| button.press)
    }

    fn act(&mut self, press: Press) -> Option<Request> {
        // Control Center's buttons that open a page close it first, so that the
        // page under it is left as any page is.
        let opens = match press {
            Press::ControlWifi => Some(Press::OpenNetworks),
            Press::ControlCamera => Some(Press::OpenCamera),
            Press::ControlPhotos => Some(Press::OpenPhotos),
            Press::ControlSettings => Some(Press::OpenSettings),
            _ => None,
        };
        if let Some(opens) = opens {
            self.page = self.control_under;
            if opener(self.page) == Some(opens) {
                return None;
            }
            return self.act(opens);
        }
        // A message belongs to the page it was shown on. A slow reply can still arrive
        // later, which is how a result from another page reaches the screen.
        let page = self.page;
        let request = self.apply(press);
        self.left(page);
        // Live video only runs while its page shows.
        if page == Page::Camera && self.page != Page::Camera && self.live.take().is_some() {
            self.message.clear();
            return Some(Request::StopLive);
        }
        // So does the accelerometer.
        if page == Page::Level && self.page != Page::Level {
            self.message.clear();
            self.reading = None;
            return Some(Request::Level(false));
        }
        // And the proximity sensor.
        if page == Page::Devices && self.page != Page::Devices {
            self.message.clear();
            return Some(Request::Devices(false));
        }
        if self.page != page && request.is_none() {
            self.message.clear();
        }
        request
    }

    /// Remembers a page that was left for RECENT, unless only for one of its own,
    /// such as a confirmation, which BACK leaves.
    fn left(&mut self, page: Page) {
        if self.page != page && (self.page == Page::Home || opener(self.page).is_some()) {
            if let Some(press) = opener(page) {
                self.previous = Some(press);
            }
        }
    }

    /// What the BACK touch key does: what the page's own BACK or CANCEL did.
    fn back_press(&self) -> Option<Press> {
        Some(match self.page {
            Page::Home | Page::Lock => return None,
            Page::Passcode => Press::CancelPasscode,
            Page::PasscodeSettings => Press::OpenSettings,
            Page::ConfirmRestart | Page::ConfirmPowerOff => Press::OpenPower,
            Page::ConfirmForget => Press::OpenNetworksList,
            Page::Keyboard => Press::CancelKeyboard,
            Page::Control => Press::CloseControl,
            Page::PhotoView => Press::ClosePhoto,
            Page::ConfirmDeletePhoto => Press::CancelDeletePhoto,
            Page::FileView => Press::CloseFile,
            Page::ConfirmDeleteFile => Press::CancelDeleteFile,
            Page::Files if files::parent(&self.folder).is_some() => Press::FolderUp,
            // These open from the settings page.
            Page::Networks | Page::Bluetooth | Page::Touch | Page::Power | Page::Display => Press::OpenSettings,
            _ => Press::Home,
        })
    }

    fn apply(&mut self, press: Press) -> Option<Request> {
        match press {
            Press::OpenNetworks => {
                self.page = Page::Networks;
                self.message = "Scanning...".to_string();
                return Some(Request::Scan);
            }
            Press::OpenPower => self.page = Page::Power,
            Press::OpenBluetooth => self.page = Page::Bluetooth,
            Press::OpenCamera => self.page = Page::Camera,
            Press::OpenLevel => {
                self.page = Page::Level;
                self.reading = None;
                return Some(Request::Level(true));
            }
            Press::OpenGpu => {
                self.page = Page::Gpu;
                self.gpu_view = 0;
                self.gpu_image = None;
                self.message = "Drawing...".to_string();
                return Some(Request::Gpu(0));
            }
            Press::GpuNext => {
                self.gpu_view = (self.gpu_view + 1) % crate::gpu::VIEWS.len();
                self.message = "Drawing...".to_string();
                return Some(Request::Gpu(self.gpu_view));
            }
            Press::OpenGps => {
                self.page = Page::Gps;
                return Some(Request::Gps(crate::gps::Command::Status));
            }
            Press::GpsPower => {
                let command = if self.gps.on { crate::gps::Command::Off } else { crate::gps::Command::On };
                self.message = "...".to_string();
                return Some(Request::Gps(command));
            }
            Press::OpenRadio => {
                self.page = Page::Radio;
                return Some(Request::Radio(crate::fm::Command::Status));
            }
            Press::RadioPower => {
                let command = if self.radio.frequency.is_some() { crate::fm::Command::Off } else { crate::fm::Command::On(None) };
                self.message = "...".to_string();
                return Some(Request::Radio(command));
            }
            Press::RadioStep(up) => return Some(Request::Radio(crate::fm::Command::Step(up))),
            Press::RadioSeek(up) => {
                self.message = "Seeking...".to_string();
                return Some(Request::Radio(crate::fm::Command::Seek(up)));
            }
            Press::RadioOutput => {
                let output = if self.radio.output == Some(Output::Speaker) { Output::Headset } else { Output::Speaker };
                return Some(Request::Radio(crate::fm::Command::Output(output)));
            }
            Press::OpenDevices => {
                self.page = Page::Devices;
                return Some(Request::Devices(true));
            }
            Press::Vibrate => return Some(Request::Hardware(devices::Command::Vibrate(400))),
            // Off, the rear LED, the front LED, off. Turning one on turns the other off.
            Press::ToggleTorch => {
                let (next, command) = match self.torch {
                    Torch::Off => (Torch::Rear, devices::Command::Torch { front: false, on: true }),
                    Torch::Rear => (Torch::Front, devices::Command::Torch { front: true, on: true }),
                    Torch::Front => (Torch::Off, devices::Command::Torch { front: true, on: false }),
                };
                self.torch = next;
                return Some(Request::Hardware(command));
            }
            Press::Chime => {
                self.message = format!("Chime on the {}", self.output().name());
                let command = devices::Command::Play { output: self.output(), volume: self.volume, file: None };
                return Some(Request::Hardware(command));
            }
            Press::Earpiece => {
                self.message = "Chime on the earpiece, at the top".to_string();
                let command = devices::Command::Play { output: Output::Earpiece, volume: self.volume, file: None };
                return Some(Request::Hardware(command));
            }
            Press::Echo => {
                self.message = "Recording 3 s: speak now".to_string();
                return Some(Request::Echo {
                    headset_microphone: self.devices.headset == Some(1),
                    output: self.output(),
                    volume: self.volume,
                });
            }
            Press::ZeroLevel => {
                self.zero = match self.zero {
                    Some(_) => None,
                    None => self.reading.map(Level::of),
                };
            }
            // During live video, REAR and FRONT switch cameras instead.
            Press::Photo(camera) if self.live.is_some() => {
                if self.live != Some(camera) {
                    self.live = Some(camera);
                    self.photo = None;
                    self.message = format!("Live: {camera}");
                    return Some(Request::Live(camera));
                }
            }
            Press::Photo(camera) => {
                self.message = if self.flash { "Taking a photo with the flash..." } else { "Taking a photo..." }.to_string();
                return Some(Request::Photo { camera, flash: self.flash });
            }
            Press::ToggleFlash => self.flash = !self.flash,
            Press::OpenDisplay => self.page = Page::Display,
            Press::Timeout(seconds) => {
                self.timeout = seconds;
                return Some(Request::Display { brightness: self.brightness, timeout: seconds, save: true });
            }
            Press::OpenPhotos => {
                self.page = Page::Photos;
                self.photos_scroll = 0;
                self.message = "Loading...".to_string();
                return Some(Request::Gallery);
            }
            Press::OpenPhoto(index) => {
                let name = self.photos.get(index)?.clone();
                self.viewing = index;
                self.preview = None;
                self.page = Page::PhotoView;
                self.message = "Loading...".to_string();
                return Some(Request::ShowPhoto(name));
            }
            Press::PhotoStep(older) => {
                let index = if older { self.viewing + 1 } else { self.viewing.checked_sub(1)? };
                return self.apply(Press::OpenPhoto(index));
            }
            Press::ClosePhoto => {
                self.page = Page::Photos;
                self.preview = None;
                // Back where the photo shows in the grid.
                let (_, top) = thumb_offset(self.viewing);
                let shown = HEIGHT - PHOTOS_TOP;
                if top < self.photos_scroll || top + PHOTO_STEP > self.photos_scroll + shown {
                    self.photos_scroll = top.saturating_sub(shown / 2).min(self.scroll_limit(Scroll::Photos));
                }
            }
            Press::AskDeletePhoto => self.page = Page::ConfirmDeletePhoto,
            Press::CancelDeletePhoto => self.page = Page::PhotoView,
            Press::DeletePhoto => {
                if self.viewing >= self.photos.len() {
                    self.page = Page::Photos;
                    return None;
                }
                let name = self.photos.remove(self.viewing);
                self.thumbs.remove(self.viewing);
                self.preview = None;
                self.page = Page::Photos;
                self.photos_scroll = self.photos_scroll.min(self.scroll_limit(Scroll::Photos));
                self.message = "Deleting...".to_string();
                return Some(Request::DeletePhoto(name));
            }
            Press::OpenFiles => {
                self.page = Page::Files;
                self.message = "Loading...".to_string();
                return Some(Request::ListFolder(self.folder.clone()));
            }
            Press::OpenEntry(index) => {
                let entry = self.entries.get(index)?.clone();
                let path = files::join(&self.folder, &entry.name);
                match entry.kind {
                    Kind::Directory => return self.open_folder(path),
                    Kind::Special => self.message = format!("{}: a device, not opened", entry.name),
                    Kind::File | Kind::Link => {
                        self.file_path = path.clone();
                        self.file_lines.clear();
                        self.file_size = entry.size;
                        self.file_scroll = 0;
                        self.page = Page::FileView;
                        self.message = "Reading...".to_string();
                        return Some(Request::ReadFile(path));
                    }
                }
            }
            Press::FolderUp => {
                let parent = files::parent(&self.folder)?;
                return self.open_folder(parent);
            }
            Press::Place(index) => return self.open_folder(PLACES.get(index)?.1.to_string()),
            Press::CloseFile => {
                self.page = Page::Files;
                self.file_lines.clear();
            }
            Press::AskDeleteFile => self.page = Page::ConfirmDeleteFile,
            Press::CancelDeleteFile => self.page = Page::FileView,
            Press::DeleteFile => {
                self.page = Page::Files;
                self.file_lines.clear();
                self.message = "Deleting...".to_string();
                return Some(Request::DeleteFile(self.file_path.clone()));
            }
            Press::CloseControl => self.page = self.control_under,
            Press::ControlBluetooth => {
                self.message = if self.bluetooth_on { "Bluetooth: turning off..." } else { "Bluetooth: turning on..." }.to_string();
                return Some(Request::Bluetooth(!self.bluetooth_on));
            }
            Press::ControlGps => {
                self.message = "GPS: ...".to_string();
                let command = if self.gps.on { crate::gps::Command::Off } else { crate::gps::Command::On };
                return Some(Request::Gps(command));
            }
            Press::ControlRadio => {
                self.message = "Radio: ...".to_string();
                let command = if self.radio.frequency.is_some() { crate::fm::Command::Off } else { crate::fm::Command::On(None) };
                return Some(Request::Radio(command));
            }
            Press::ControlTorch => {
                let command = match self.torch {
                    Torch::Off => devices::Command::Torch { front: false, on: true },
                    Torch::Rear => devices::Command::Torch { front: false, on: false },
                    Torch::Front => devices::Command::Torch { front: true, on: false },
                };
                self.torch = if self.torch == Torch::Off { Torch::Rear } else { Torch::Off };
                return Some(Request::Hardware(command));
            }
            Press::ControlLock => return Some(Request::ScreenOff),
            // Handled by `act`.
            Press::ControlWifi | Press::ControlCamera | Press::ControlPhotos | Press::ControlSettings | Press::Nothing => {}
            Press::ToggleLive => {
                if self.live.take().is_some() {
                    self.message = "Live video stopped".to_string();
                    return Some(Request::StopLive);
                }
                self.live = Some("rear");
                self.photo = None;
                self.message = "Live: rear".to_string();
                return Some(Request::Live("rear"));
            }
            Press::BluetoothOn => {
                self.message = "Turning on...".to_string();
                return Some(Request::Bluetooth(true));
            }
            Press::BluetoothOff => {
                self.message = "Turning off...".to_string();
                return Some(Request::Bluetooth(false));
            }
            Press::Home => self.page = Page::Home,
            Press::NextSupply => {
                let next = self.supply.next();
                self.message = "Setting the supply...".to_string();
                return Some(Request::Supply(next));
            }
            Press::OpenTouch => self.page = Page::Touch,
            Press::Digit(digit) => return self.passcode_digit(digit),
            Press::PasscodeDelete => {
                self.entered.pop();
            }
            Press::CancelPasscode => {
                self.entered.clear();
                self.page = if self.passcode_step == PasscodeStep::Unlock { Page::Lock } else { Page::PasscodeSettings };
                self.passcode_step = PasscodeStep::Unlock;
            }
            Press::OpenPasscode => self.page = Page::PasscodeSettings,
            Press::SetPasscode | Press::PasscodeOff => {
                let then = if press == Press::SetPasscode { Then::Change } else { Then::TurnOff };
                self.passcode_step = match (&self.passcode, then) {
                    (Some(_), then) => PasscodeStep::Current(then),
                    (None, Then::Change) => PasscodeStep::New,
                    // Already off.
                    (None, Then::TurnOff) => return None,
                };
                self.entered.clear();
                self.page = Page::Passcode;
            }
            Press::OpenSettings => self.page = Page::Settings,
            Press::OpenStatus => self.page = Page::Status,
            Press::ToggleTouchWake => return Some(Request::TouchWake(!self.touch_wake)),
            Press::AskRestart => self.page = Page::ConfirmRestart,
            Press::AskPowerOff => self.page = Page::ConfirmPowerOff,
            Press::Restart => {
                self.message = "Restarting...".to_string();
                return Some(Request::Restart);
            }
            Press::PowerOff => {
                self.message = "Powering off...".to_string();
                return Some(Request::PowerOff);
            }
            Press::Rescan => {
                self.message = "Scanning...".to_string();
                return Some(Request::Scan);
            }
            Press::AskForget => self.page = Page::ConfirmForget,
            Press::OpenNetworksList => self.page = Page::Networks,
            Press::Forget => {
                self.page = Page::Networks;
                self.message = "Forgetting...".to_string();
                return Some(Request::Forget);
            }
            Press::Pick(index) => {
                if let Some(network) = self.networks.get(index) {
                    self.target = Some(network.ssid.clone());
                    self.typed.clear();
                    self.message.clear();
                    self.page = Page::Keyboard;
                }
            }
            Press::Key(character) if self.page == Page::Console => {
                self.release_shift();
                let bytes = key_bytes(character, self.control);
                return self.send(bytes);
            }
            Press::Delete if self.page == Page::Console => return self.send(vec![0x7F]),
            Press::Key(character) => {
                self.release_shift();
                if self.typed.len() < PASSPHRASE_LIMIT {
                    self.typed.push(character);
                }
                self.message.clear();
            }
            Press::Delete => {
                self.typed.pop();
            }
            Press::OpenConsole => {
                self.page = Page::Console;
                return Some(self.terminal_size());
            }
            Press::ToggleConsoleKeys => {
                self.console_keys = !self.console_keys;
                self.terminal.resize(TERMINAL_COLUMNS, terminal_rows(self.console_keys));
                self.console_scroll = self.console_scroll.min(self.max_scroll());
                return Some(self.terminal_size());
            }
            Press::Control => self.control = !self.control,
            Press::Escape => return self.send(vec![0x1B]),
            Press::Tab => return self.send(vec![b'\t']),
            Press::Enter => return self.send(vec![b'\r']),
            Press::Arrow(letter) => {
                let introducer = if self.terminal.application_cursor() { b'O' } else { b'[' };
                return self.send(vec![0x1B, introducer, letter]);
            }
            Press::Shift => {
                self.layer = match self.layer {
                    Layer::Lower => Layer::Upper,
                    Layer::Upper => Layer::Lower,
                    Layer::Symbols => Layer::Symbols,
                }
            }
            Press::SwitchSymbols => {
                self.layer = match self.layer {
                    Layer::Lower | Layer::Upper => Layer::Symbols,
                    Layer::Symbols => Layer::Lower,
                }
            }
            Press::ToggleShow => self.show_typed = !self.show_typed,
            Press::CancelKeyboard => {
                self.clear_typed();
                self.page = Page::Networks;
            }
            Press::Join => {
                let ssid = self.target.as_deref().unwrap_or_default();
                match wifi::credentials(ssid, &self.typed) {
                    Ok(credentials) => {
                        self.clear_typed();
                        self.page = Page::Networks;
                        self.message = "Joining...".to_string();
                        return Some(Request::Join(credentials));
                    }
                    Err(err) => self.message = err.to_string(),
                }
            }
        }
        None
    }

    fn buttons(&self) -> Vec<Button> {
        match self.page {
            // Drawn as icons and rows, not as buttons.
            Page::Home => home_slots().into_iter().map(|slot| Button::new(slot.area, "", slot.press)).collect(),
            Page::Settings => {
                SETTINGS_ROWS.iter().enumerate().map(|(index, &(_, _, press))| Button::new(settings_row(index), "", press)).collect()
            }
            Page::Status | Page::Lock => Vec::new(),
            Page::Control => control_buttons(),
            Page::Display => TIMEOUTS
                .iter()
                .enumerate()
                .map(|(index, &seconds)| Button::new(timeout_row(index), "", Press::Timeout(seconds)))
                .collect(),
            Page::Photos => {
                let first = (self.photos_scroll / PHOTO_STEP) as usize * 4;
                (first..self.photos.len())
                    .filter_map(|index| {
                        let (x, top) = thumb_offset(index);
                        let y = (PHOTOS_TOP + top) as i32 - self.photos_scroll as i32;
                        let side = gallery::THUMB as i32;
                        // Only the part below the header presses it.
                        let shown_top = y.max(PHOTOS_TOP as i32);
                        (y < HEIGHT as i32 && y + side > shown_top).then(|| {
                            let area = Rect { x, y: shown_top as u32, width: side as u32, height: (y + side - shown_top) as u32 };
                            Button::new(area, "", Press::OpenPhoto(index))
                        })
                    })
                    .collect()
            }
            Page::PhotoView => {
                let mut buttons = vec![Button::new(split(BOTTOM_ROW, 3, 1), "DELETE", Press::AskDeletePhoto).danger()];
                if self.viewing > 0 {
                    buttons.push(Button::new(split(BOTTOM_ROW, 3, 0), "<", Press::PhotoStep(false)));
                }
                if self.viewing + 1 < self.photos.len() {
                    buttons.push(Button::new(split(BOTTOM_ROW, 3, 2), ">", Press::PhotoStep(true)));
                }
                buttons
            }
            Page::ConfirmDeletePhoto => vec![
                Button::new(CONFIRM_ACTION, "YES, DELETE", Press::DeletePhoto).danger(),
                Button::new(BOTTOM_ROW, "CANCEL", Press::CancelDeletePhoto),
            ],
            Page::Files => {
                let up = files::parent(&self.folder).is_some();
                let mut buttons: Vec<Button> = (0..self.file_rows())
                    .filter_map(|row| {
                        let y = (FILES_TOP + row as u32 * FILES_ROW) as i32 - self.files_scroll as i32;
                        let top = y.max(FILES_TOP as i32);
                        let bottom = (y + FILES_ROW as i32).min(FILES_BOTTOM as i32);
                        let press = match (up, row) {
                            (true, 0) => Press::FolderUp,
                            (true, row) => Press::OpenEntry(row - 1),
                            (false, row) => Press::OpenEntry(row),
                        };
                        (bottom > top).then(|| Button::new(Rect { x: 0, y: top as u32, width: WIDTH, height: (bottom - top) as u32 }, "", press))
                    })
                    .collect();
                for (index, (label, _)) in PLACES.iter().enumerate() {
                    let mut place = Button::new(split(BOTTOM_ROW, 4, index as u32), label, Press::Place(index));
                    place.scale = TEXT_SMALL;
                    buttons.push(place);
                }
                buttons
            }
            Page::FileView if files::deletable(&self.file_path) => {
                vec![Button::new(BOTTOM_ROW, "DELETE", Press::AskDeleteFile).danger()]
            }
            Page::FileView => Vec::new(),
            Page::ConfirmDeleteFile => vec![
                Button::new(CONFIRM_ACTION, "YES, DELETE", Press::DeleteFile).danger(),
                Button::new(BOTTOM_ROW, "CANCEL", Press::CancelDeleteFile),
            ],
            Page::Passcode => keypad_buttons(),
            Page::PasscodeSettings => {
                if self.passcode.is_some() {
                    vec![
                        Button::new(FIRST_ACTION, "CHANGE PASSCODE", Press::SetPasscode),
                        Button::new(SECOND_ACTION, "TURN OFF", Press::PasscodeOff).danger(),
                    ]
                } else {
                    vec![Button::new(FIRST_ACTION, "SET PASSCODE", Press::SetPasscode)]
                }
            }
            Page::Gpu => {
                let deeper = if self.gpu_view + 1 == crate::gpu::VIEWS.len() { "START" } else { "DEEPER" };
                vec![Button::new(BOTTOM_ROW, deeper, Press::GpuNext)]
            }
            Page::Gps => {
                let mut power = Button::new(BOTTOM_ROW, if self.gps.on { "OFF" } else { "ON" }, Press::GpsPower);
                if self.gps.on {
                    power.color = DANGER;
                }
                vec![power]
            }
            Page::Radio => {
                let on = self.radio.frequency.is_some();
                let mut power = Button::new(split(BOTTOM_ROW, 2, 0), if on { "OFF" } else { "ON" }, Press::RadioPower);
                if on {
                    power.color = DANGER;
                }
                let output = match self.radio.output {
                    Some(Output::Speaker) => "HEADSET",
                    _ => "SPEAKER",
                };
                let mut buttons = vec![power];
                if on {
                    buttons.extend([
                        Button::new(split(UPPER_ROW, 4, 0), "<<", Press::RadioSeek(false)),
                        Button::new(split(UPPER_ROW, 4, 1), "<", Press::RadioStep(false)),
                        Button::new(split(UPPER_ROW, 4, 2), ">", Press::RadioStep(true)),
                        Button::new(split(UPPER_ROW, 4, 3), ">>", Press::RadioSeek(true)),
                        Button::new(split(BOTTOM_ROW, 2, 1), output, Press::RadioOutput),
                    ]);
                }
                buttons
            }
            Page::Devices => {
                let label = match self.torch {
                    Torch::Off => "TORCH",
                    Torch::Rear => "REAR ON",
                    Torch::Front => "FRONT ON",
                };
                let mut torch = Button::new(split(UPPER_ROW, 3, 1), label, Press::ToggleTorch);
                if self.torch != Torch::Off {
                    torch.color = PRESSED;
                }
                vec![
                    Button::new(split(UPPER_ROW, 3, 0), "VIBRATE", Press::Vibrate),
                    torch,
                    Button::new(split(UPPER_ROW, 3, 2), "CHIME", Press::Chime),
                    Button::new(split(BOTTOM_ROW, 2, 0), "EARPIECE", Press::Earpiece),
                    Button::new(split(BOTTOM_ROW, 2, 1), "RECORD", Press::Echo),
                ]
            }
            Page::Level => {
                let zero = if self.zero.is_some() { "CLEAR" } else { "ZERO" };
                vec![Button::new(BOTTOM_ROW, zero, Press::ZeroLevel)]
            }
            Page::Console => self.console_buttons(),
            Page::Camera => {
                let mut live = Button::new(split(BOTTOM_ROW, 3, 2), "LIVE", Press::ToggleLive);
                if self.live.is_some() {
                    live.label = "STOP".to_string();
                    live.color = DANGER;
                }
                let mut buttons = vec![
                    Button::new(split(BOTTOM_ROW, 3, 0), "REAR", Press::Photo("rear")),
                    Button::new(split(BOTTOM_ROW, 3, 1), "FRONT", Press::Photo("front")),
                    live,
                ];
                // Photos only: live video has no flash.
                if self.live.is_none() {
                    let mut flash = Button::new(CAMERA_BAR, if self.flash { "FLASH ON" } else { "FLASH OFF" }, Press::ToggleFlash);
                    if self.flash {
                        flash.color = PRESSED;
                    }
                    buttons.push(flash);
                }
                buttons
            }
            Page::Power => vec![
                Button::new(FIRST_ACTION, "RESTART", Press::AskRestart),
                Button::new(SECOND_ACTION, "POWER OFF", Press::AskPowerOff).danger(),
                Button::new(SUPPLY_ACTION, &self.supply.label(), Press::NextSupply),
            ],
            Page::Touch => vec![
                Button::new(FIRST_ACTION, if self.touch_wake { "TAP TO WAKE: ON" } else { "TAP TO WAKE: OFF" }, Press::ToggleTouchWake),
            ],
            Page::ConfirmRestart => vec![
                Button::new(CONFIRM_ACTION, "YES, RESTART", Press::Restart).danger(),
                Button::new(BOTTOM_ROW, "CANCEL", Press::OpenPower),
            ],
            Page::ConfirmPowerOff => vec![
                Button::new(CONFIRM_ACTION, "YES, POWER OFF", Press::PowerOff).danger(),
                Button::new(BOTTOM_ROW, "CANCEL", Press::OpenPower),
            ],
            Page::ConfirmForget => vec![
                Button::new(CONFIRM_ACTION, "YES, FORGET", Press::Forget).danger(),
                Button::new(BOTTOM_ROW, "CANCEL", Press::OpenNetworksList),
            ],
            Page::Networks => {
                let mut buttons: Vec<Button> = self
                    .networks
                    .iter()
                    .take(NETWORK_ROWS)
                    .enumerate()
                    .map(|(index, network)| {
                        let area = Rect {
                            x: MARGIN,
                            y: NETWORK_ROW_TOP + index as u32 * NETWORK_ROW_STEP,
                            width: WIDTH - MARGIN * 2,
                            height: NETWORK_ROW_HEIGHT,
                        };
                        let label = fit(&network.label(), area.width - 2 * MARGIN, TEXT_SMALL);
                        let mut button = Button::new(area, &label, Press::Pick(index));
                        button.scale = TEXT_SMALL;
                        button
                    })
                    .collect();
                buttons.push(Button::new(split(BOTTOM_ROW, 2, 0), "SCAN", Press::Rescan));
                buttons.push(Button::new(split(BOTTOM_ROW, 2, 1), "FORGET", Press::AskForget).danger());
                buttons
            }
            Page::Keyboard => self.keyboard_buttons(),
            Page::Bluetooth => vec![
                Button::new(split(BOTTOM_ROW, 2, 0), "ON", Press::BluetoothOn),
                Button::new(split(BOTTOM_ROW, 2, 1), "OFF", Press::BluetoothOff),
            ],
        }
    }

    fn console_buttons(&self) -> Vec<Button> {
        let toggle = if self.console_keys { "HIDE" } else { "KEYS" };
        let mut buttons = vec![Button::new(split(CONSOLE_BAR, 2, 1), toggle, Press::ToggleConsoleKeys)];
        if !self.console_keys {
            return buttons;
        }
        let row = |index: u32| Rect {
            x: 0,
            y: TERMINAL_KEYS_TOP + index * TERMINAL_KEY_HEIGHT,
            width: WIDTH,
            height: TERMINAL_KEY_HEIGHT,
        };
        // The arrows as characters, since the font is ASCII. Up brings back earlier
        // commands, as the shell keeps them.
        let special = [
            ("CTRL", Press::Control),
            ("ESC", Press::Escape),
            ("TAB", Press::Tab),
            ("<", Press::Arrow(b'D')),
            ("^", Press::Arrow(b'A')),
            ("v", Press::Arrow(b'B')),
            (">", Press::Arrow(b'C')),
        ];
        for (index, (label, press)) in special.into_iter().enumerate() {
            let mut button = Button { scale: TEXT_SMALL, ..Button::new(split(row(0), 7, index as u32), label, press) };
            if press == Press::Control && self.control {
                button.color = PRESSED;
            }
            buttons.push(button);
        }
        buttons.extend(self.key_rows(row(1).y, TERMINAL_KEY_HEIGHT));
        // The bottom row, as on a phone, with what commands and paths use most.
        let symbols = if self.layer == Layer::Symbols { "abc" } else { "123" };
        let keys = [
            (66, symbols, Press::SwitchSymbols),
            (54, "/", Press::Key('/')),
            (54, "-", Press::Key('-')),
            (186, "SPACE", Press::Key(' ')),
            (54, ".", Press::Key('.')),
            (126, "ENTER", Press::Enter),
        ];
        let mut x = 0;
        for (width, label, press) in keys {
            buttons.push(Button::new(Rect { x, width, ..row(5) }, label, press));
            x += width;
        }
        buttons
    }

    fn keyboard_buttons(&self) -> Vec<Button> {
        let mut buttons = self.key_rows(KEY_TOP, KEY_HEIGHT);
        let row = Rect { x: 0, y: KEY_TOP + 4 * KEY_HEIGHT, width: WIDTH, height: KEY_HEIGHT };
        let symbols = if self.layer == Layer::Symbols { "abc" } else { "123" };
        buttons.push(Button::new(split(row, 4, 0), symbols, Press::SwitchSymbols));
        buttons.push(Button::new(split(row, 4, 1), "SPACE", Press::Key(' ')));
        buttons.push(Button::new(split(row, 4, 2), if self.show_typed { "HIDE" } else { "SHOW" }, Press::ToggleShow));
        buttons.push(Button::new(split(row, 4, 3), "JOIN", Press::Join));
        buttons.push(Button::new(BOTTOM_ROW, "CANCEL", Press::CancelKeyboard));
        buttons
    }

    /// The four rows of character keys from `top` down: digits, then three rows of
    /// letters or symbols, the last between SHIFT and DEL. The symbol layer has no
    /// SHIFT.
    fn key_rows(&self, top: u32, height: u32) -> Vec<Button> {
        let mut buttons = Vec::new();
        for (row, keys) in self.layer.rows().iter().enumerate() {
            let count = keys.chars().count() as u32;
            let y = top + row as u32 * height;
            let last = row == 3;
            let left = if last {
                KEY_SIDE + (WIDTH - 2 * KEY_SIDE - count * KEY_WIDTH) / 2
            } else {
                (WIDTH - count * KEY_WIDTH) / 2
            };
            if last && self.layer != Layer::Symbols {
                let area = Rect { x: 0, y, width: KEY_SIDE, height };
                let mut shift = Button { scale: TEXT_SMALL, ..Button::new(area, "SHIFT", Press::Shift) };
                if self.layer == Layer::Upper {
                    shift.color = PRESSED;
                }
                buttons.push(shift);
            }
            for (index, key) in keys.chars().enumerate() {
                let area = Rect { x: left + index as u32 * KEY_WIDTH, y, width: KEY_WIDTH, height };
                buttons.push(Button::new(area, &key.to_string(), Press::Key(key)));
            }
            if last {
                buttons.push(Button::new(Rect { x: WIDTH - KEY_SIDE, y, width: KEY_SIDE, height }, "DEL", Press::Delete));
            }
        }
        buttons
    }

    /// The typed text, showing only its last character unless asked to show it all.
    fn typed_text(&self) -> String {
        if self.show_typed {
            return self.typed.clone();
        }
        let count = self.typed.chars().count();
        let last = self.typed.chars().last().map(String::from).unwrap_or_default();
        format!("{}{last}", "*".repeat(count.saturating_sub(1)))
    }

    pub fn render(&self, canvas: &mut Canvas, status: &Status) {
        canvas.clear(BACKGROUND);
        let say = |canvas: &mut Canvas, lines: &[&str]| {
            for (index, line) in lines.iter().enumerate() {
                canvas.draw_text(MARGIN, 120 + index as u32 * 40, TEXT_MEDIUM, line, FOREGROUND);
            }
        };
        match self.page {
            Page::Home => self.render_home(canvas, status),
            Page::Lock => self.render_lock(canvas, status),
            Page::Passcode => self.render_passcode(canvas, status),
            Page::PasscodeSettings => {
                title(canvas, "PASSCODE");
                let note: &[&str] = if self.passcode.is_some() {
                    &["Swiping up on the", "lock screen asks for", "the passcode."]
                } else {
                    &["Swiping up on the", "lock screen opens", "the phone."]
                };
                for (index, line) in note.iter().enumerate() {
                    canvas.draw_text(MARGIN, CONFIRM_ACTION.y + index as u32 * 40, TEXT_MEDIUM, line, FOREGROUND);
                }
            }
            Page::Settings => self.render_settings(canvas, status),
            Page::Status => screen::draw(canvas, WIDTH, HEIGHT - MARGIN, status),
            Page::Power => {
                title(canvas, "POWER");
                let note: &[&str] = match self.supply {
                    crate::supply::Mode::Battery => &["Charges to full.", "Tap to change."],
                    crate::supply::Mode::Limit(_) => {
                        &["Battery held here,", "USB runs the phone.", "USB power starts it."]
                    }
                    crate::supply::Mode::Direct => {
                        &["Supply on battery", "contacts: off only at", "low voltage."]
                    }
                };
                for (index, line) in note.iter().enumerate() {
                    canvas.draw_text(MARGIN, SUPPLY_NOTE_Y + index as u32 * 40, TEXT_MEDIUM, line, FOREGROUND);
                }
            }
            Page::Touch => {
                title(canvas, "TOUCH");
                let note: &[&str] = if self.touch_wake {
                    &["A touch turns the", "screen on."]
                } else {
                    &["Only the power key", "and HOME turn the", "screen on."]
                };
                for (index, line) in note.iter().enumerate() {
                    canvas.draw_text(MARGIN, TOUCH_NOTE_Y + index as u32 * 40, TEXT_MEDIUM, line, FOREGROUND);
                }
            }
            Page::ConfirmRestart => {
                title(canvas, "RESTART?");
                say(canvas, &["SSH will drop for", "about 30 seconds."]);
            }
            Page::ConfirmPowerOff => {
                title(canvas, "POWER OFF?");
                if self.supply.starts_on_power() {
                    say(canvas, &["With USB attached it", "starts again, as the", "supply mode says."]);
                } else {
                    say(canvas, &["With USB attached it", "starts again, only", "to charge."]);
                }
            }
            Page::ConfirmForget => {
                title(canvas, "FORGET WI-FI?");
                say(canvas, &["It leaves the network,", "and SSH stops working", "until it joins again."]);
            }
            Page::Networks => title(canvas, "WI-FI"),
            Page::Keyboard => self.render_keyboard_top(canvas),
            Page::Bluetooth => render_bluetooth(canvas, status),
            Page::Camera => self.render_camera(canvas),
            Page::Console => self.render_console(canvas),
            Page::Level => self.render_level(canvas),
            Page::Devices => self.render_devices(canvas),
            Page::Radio => self.render_radio(canvas),
            Page::Gps => self.render_gps(canvas),
            Page::Gpu => self.render_gpu(canvas),
            Page::Control => self.render_control(canvas, status),
            Page::Display => self.render_display(canvas, status),
            Page::Photos => self.render_photos(canvas, status),
            Page::PhotoView => self.render_viewer(canvas, status),
            Page::Files => self.render_files(canvas, status),
            Page::FileView => self.render_file(canvas),
            Page::ConfirmDeletePhoto => {
                title(canvas, "DELETE PHOTO?");
                let name = self.photos.get(self.viewing).map_or_else(String::new, |name| gallery::caption(name));
                say(canvas, &["It is removed from", "the phone for good.", name.as_str()]);
            }
            Page::ConfirmDeleteFile => {
                title(canvas, "DELETE?");
                let name = fit(files::file_name(&self.file_path), WIDTH - 2 * MARGIN, TEXT_MEDIUM);
                say(canvas, &["It is removed from", "the phone for good.", name.as_str()]);
            }
        }
        // Drawn in their own way, without plain buttons.
        let drawn = matches!(self.page, Page::Home | Page::Settings | Page::Passcode | Page::Control | Page::Display | Page::Photos);
        for button in self.buttons() {
            if drawn {
                break;
            }
            // The rows of the files page are drawn as a list.
            if self.page == Page::Files && !matches!(button.press, Press::Place(_)) {
                continue;
            }
            let color = if self.pressed == Some(button.press) { PRESSED } else { button.color };
            canvas.fill(button.area.inset(2), color);
            canvas.draw_text_centered(button.area, button.scale, &button.label, FOREGROUND);
        }
        // The console has no message line: its text starts under the title. Pages
        // after the iPhone's place their own.
        if !self.message.is_empty()
            && !matches!(
                self.page,
                Page::Home
                    | Page::Console
                    | Page::Settings
                    | Page::Status
                    | Page::Lock
                    | Page::Passcode
                    | Page::Control
                    | Page::Display
                    | Page::Photos
                    | Page::PhotoView
                    | Page::Files
                    | Page::FileView
            )
        {
            let y = if self.page == Page::Keyboard { KEYBOARD_MESSAGE_Y } else { MESSAGE_Y };
            canvas.draw_text(MARGIN, y, TEXT_SMALL, &fit(&self.message, WIDTH - 2 * MARGIN, TEXT_SMALL), ACCENT);
        }
    }

    fn render_home(&self, canvas: &mut Canvas, status: &Status) {
        home::draw_wallpaper(canvas, WIDTH, HEIGHT);
        home::status_bar(canvas, WIDTH, status);
        home::clock_widget(canvas, WIDGET, HEIGHT, status);
        home::glass(canvas, DOCK, 40, HEIGHT, home::WHITE, 0.2);
        for slot in home_slots() {
            let (x, y) = slot.icon;
            home::icon(canvas, slot.app, x, y, ICON, self.pressed == Some(slot.press));
            if let Some(name) = slot.name {
                let column = Rect { x: x - (COLUMN - ICON) / 2, y: y + ICON + 12, width: COLUMN, height: 14 };
                home::label(canvas, column, name);
            }
        }
    }

    /// The lock screen. While a finger swipes up, the date and clock rise with it.
    fn render_lock(&self, canvas: &mut Canvas, status: &Status) {
        home::draw_wallpaper(canvas, WIDTH, HEIGHT);
        home::status_icons(canvas, WIDTH, status);
        let lift = match self.swipe_from {
            Some((_, from)) if self.finger_down => (from - self.position.1).clamp(0, LOCK_LIFT as i32) as u32,
            _ => 0,
        };
        home::symbol_only(canvas, App::Lock, (WIDTH - LOCK_SYMBOL) / 2, 66, LOCK_SYMBOL, home::WHITE);
        let clock = status.time.and_then(home::Clock::at);
        let date = clock.map_or_else(|| "Waiting for network time".to_string(), home::Clock::date_text);
        centered_text(canvas, LOCK_DATE_Y - lift, TEXT_MEDIUM, &date, home::WHITE);
        let time = clock.map_or_else(|| "--:--".to_string(), home::Clock::time_text);
        let time_x = (WIDTH - home::clock_text_width(&time, LOCK_CLOCK_HEIGHT)) / 2;
        home::clock_text(canvas, time_x, LOCK_CLOCK_Y - lift, LOCK_CLOCK_HEIGHT, &time, home::WHITE);
        if let (Some(percent), Some(charge)) = (status.battery_percent, home::charge_text(status)) {
            let y = LOCK_CLOCK_Y + LOCK_CLOCK_HEIGHT + 28 - lift;
            let mut charge = charge.chars();
            let first = charge.next().map(|letter| letter.to_ascii_uppercase()).unwrap_or_default();
            centered_text(canvas, y, TEXT_SMALL, &format!("{first}{}, {percent}%", charge.as_str()), home::WHITE);
        }
        let hint = if self.passcode.is_some() { "Swipe up to unlock" } else { "Swipe up to open" };
        centered_text(canvas, LOCK_HINT_Y, TEXT_SMALL, hint, home::mix(home::WHITE, Rgb(0, 0, 0), 0.2));
        home::rounded_box(canvas, LOCK_BAR, LOCK_BAR.height / 2, |_| home::WHITE);
    }

    /// The passcode page: the wallpaper darkened, a dot per digit, and round keys
    /// that let it show through.
    fn render_passcode(&self, canvas: &mut Canvas, status: &Status) {
        for y in 0..HEIGHT {
            canvas.fill(Rect { x: 0, y, width: WIDTH, height: 1 }, dim_wallpaper(y));
        }
        home::status_bar(canvas, WIDTH, status);
        let prompt = match self.passcode_step {
            PasscodeStep::Unlock => "Enter Passcode",
            PasscodeStep::Current(_) => "Enter your passcode",
            PasscodeStep::New => "Enter a new passcode",
            PasscodeStep::Confirm(_) => "Enter it again",
        };
        centered_text(canvas, PASSCODE_TITLE_Y, TEXT_MEDIUM, prompt, home::WHITE);
        let spacing = 48;
        let first = WIDTH / 2 - spacing * (PASSCODE_LENGTH as u32 - 1) / 2;
        for index in 0..PASSCODE_LENGTH {
            let dot = Rect { x: first + index as u32 * spacing - 11, y: PASSCODE_DOTS_Y - 11, width: 22, height: 22 };
            home::rounded_box(canvas, dot, 11, |_| home::WHITE);
            if index >= self.entered.len() {
                home::rounded_box(canvas, dot.inset(2), 9, dim_wallpaper);
            }
        }
        if !self.message.is_empty() {
            centered_text(canvas, PASSCODE_MESSAGE_Y, TEXT_SMALL, &self.message, home::WHITE);
        }
        for button in keypad_buttons() {
            let pressed = self.pressed == Some(button.press);
            if let Press::Digit(_) = button.press {
                let amount = if pressed { 0.55 } else { 0.18 };
                home::rounded_box(canvas, button.area, KEYPAD_RADIUS, |y| home::mix(dim_wallpaper(y), home::WHITE, amount));
                let x = button.area.x + (button.area.width - home::clock_text_width(&button.label, KEYPAD_DIGIT)) / 2;
                let y = button.area.y + (button.area.height - KEYPAD_DIGIT) / 2;
                home::clock_text(canvas, x, y, KEYPAD_DIGIT, &button.label, home::WHITE);
            } else {
                let color = if pressed { home::GREY } else { home::WHITE };
                canvas.draw_text_centered(button.area, TEXT_MEDIUM, &button.label, color);
            }
        }
    }

    /// A list as on the iPhone's settings: an icon, a name, the current value and an
    /// arrow on each row.
    fn render_settings(&self, canvas: &mut Canvas, status: &Status) {
        canvas.clear(Rgb(0, 0, 0));
        home::status_bar(canvas, WIDTH, status);
        canvas.draw_text(24, 74, TEXT_LARGE, "Settings", home::WHITE);
        let group = Rect { height: SETTINGS_ROWS.len() as u32 * SETTINGS_ROW, ..settings_row(0) };
        home::rounded_box(canvas, group, 20, |_| home::GROUP);
        let last = SETTINGS_ROWS.len() - 1;
        for (index, &(app, name, press)) in SETTINGS_ROWS.iter().enumerate() {
            let row = settings_row(index);
            if self.pressed == Some(press) {
                if index == 0 || index == last {
                    home::rounded_box(canvas, row, 20, |_| home::GROUP_PRESSED);
                } else {
                    canvas.fill(row, home::GROUP_PRESSED);
                }
            }
            home::icon(canvas, app, row.x + 18, row.y + (SETTINGS_ROW - SETTINGS_ICON) / 2, SETTINGS_ICON, false);
            let text_x = row.x + 18 + SETTINGS_ICON + 22;
            canvas.draw_text(text_x, row.y + 38, TEXT_MEDIUM, name, home::WHITE);
            let value = match press {
                Press::OpenNetworks if status.wifi_up => status.network.clone(),
                Press::OpenNetworks => "Off".to_string(),
                Press::OpenBluetooth if status.bluetooth.starts_with("scanning") => "On".to_string(),
                Press::OpenBluetooth => "Off".to_string(),
                Press::OpenTouch if self.touch_wake => "Tap to wake".to_string(),
                Press::OpenTouch => "No tap wake".to_string(),
                Press::OpenPasscode if self.passcode.is_some() => "On".to_string(),
                Press::OpenPasscode => "Off".to_string(),
                Press::OpenDisplay => format!("{:.0}%, {}", brightness_fraction(self.brightness) * 100.0, timeout_text(self.timeout)),
                _ => self.supply.label(),
            };
            let chevron_x = row.x + row.width - 34;
            let name_end = text_x + name.len() as u32 * CHAR_WIDTH * TEXT_MEDIUM;
            let value = fit(&value, chevron_x - 16 - name_end - 16, TEXT_SMALL);
            let value_width = (value.chars().count() as u32 * CHAR_WIDTH).saturating_sub(1) * TEXT_SMALL;
            canvas.draw_text(chevron_x - 16 - value_width, row.y + 41, TEXT_SMALL, &value, home::GREY);
            canvas.draw_text(chevron_x, row.y + 38, TEXT_MEDIUM, ">", home::GREY);
            if index != last {
                canvas.fill(Rect { x: text_x, y: row.y + row.height - 1, width: row.x + row.width - text_x, height: 1 }, home::SEPARATOR);
            }
        }
        let footer = group.y + group.height + 28;
        let lines = [
            format!("J2 Prime, up {}", screen::uptime_text(status.uptime_seconds)),
            format!("Wi-Fi {}", if status.wifi_up { status.wifi.as_str() } else { "not connected" }),
        ];
        for (index, line) in lines.iter().enumerate() {
            canvas.draw_text(36, footer + index as u32 * 28, TEXT_SMALL, &fit(line, WIDTH - 72, TEXT_SMALL), home::GREY);
        }
    }

    fn render_camera(&self, canvas: &mut Canvas) {
        title(canvas, "CAMERA");
        match &self.photo {
            Some(image) => {
                let (width, height) =
                    photo::fit_size(image.width, image.height, PHOTO_AREA.width as usize, PHOTO_AREA.height as usize);
                let (width, height) = (width as u32, height as u32);
                let x = PHOTO_AREA.x + PHOTO_AREA.width.saturating_sub(width) / 2;
                let y = PHOTO_AREA.y + PHOTO_AREA.height.saturating_sub(height) / 2;
                let size = (image.width as u32, image.height as u32);
                canvas.draw_rgb_scaled(x, y, size, &image.data, width, height);
            }
            None if self.live.is_some() => {
                canvas.draw_text(MARGIN, 200, TEXT_MEDIUM, "Starting the camera...", FOREGROUND);
            }
            None => {
                canvas.draw_text(MARGIN, 200, TEXT_MEDIUM, "Tap REAR or FRONT", FOREGROUND);
                canvas.draw_text(MARGIN, 240, TEXT_MEDIUM, "to take a photo, or", FOREGROUND);
                canvas.draw_text(MARGIN, 280, TEXT_MEDIUM, "LIVE for video.", FOREGROUND);
                canvas.draw_text(MARGIN, 340, TEXT_SMALL, "Photos are kept in the Photos app.", MUTED);
                canvas.draw_text(MARGIN, 366, TEXT_SMALL, "FLASH lights the scene with the", MUTED);
                canvas.draw_text(MARGIN, 392, TEXT_SMALL, "LED beside the camera used.", MUTED);
            }
        }
    }

    /// Control Center over the wallpaper, darkened: round buttons for Wi-Fi,
    /// Bluetooth, GPS and the radio, tall sliders for brightness and volume, square
    /// buttons, and a wide one with the battery and network that opens settings.
    fn render_control(&self, canvas: &mut Canvas, status: &Status) {
        let shade = |y: u32| home::mix(home::wallpaper(y, HEIGHT), Rgb(0, 0, 0), 0.6);
        for y in 0..HEIGHT {
            canvas.fill(Rect { x: 0, y, width: WIDTH, height: 1 }, shade(y));
        }
        home::status_icons(canvas, WIDTH, status);
        let panel = |canvas: &mut Canvas, area: Rect, radius: u32, amount: f32| {
            home::rounded_box(canvas, area, radius, |y| home::mix(shade(y), home::WHITE, amount));
        };
        let off = 0.22;
        panel(canvas, CONNECTIVITY, 40, 0.12);
        for ((x, y), app, press) in control_rounds() {
            let on = match press {
                Press::ControlWifi => status.wifi_up,
                Press::ControlBluetooth => self.bluetooth_on,
                Press::ControlGps => self.gps.on,
                _ => self.radio.frequency.is_some(),
            };
            let area = Rect { x: x - CONTROL_ROUND, y: y - CONTROL_ROUND, width: CONTROL_ROUND * 2, height: CONTROL_ROUND * 2 };
            let pressed = self.pressed == Some(press);
            let color = match (on, app) {
                (true, App::Gps) => Rgb(52, 199, 89),
                (true, App::Radio) => Rgb(255, 149, 0),
                (true, _) => Rgb(0, 122, 255),
                (false, _) => home::WHITE,
            };
            let darken = |color: Rgb| if pressed { home::mix(color, Rgb(0, 0, 0), 0.35) } else { color };
            if on {
                home::rounded_box(canvas, area, CONTROL_ROUND, |_| darken(color));
            } else {
                home::rounded_box(canvas, area, CONTROL_ROUND, |y| darken(home::mix(shade(y), home::WHITE, off)));
            }
            let size = 48;
            home::symbol_only(canvas, app, x - size / 2, y - size / 2, size, home::WHITE);
        }
        // Sliders fill from the bottom, white, with their symbol at the bottom.
        let volume = f32::from(self.volume) / f32::from(VOLUME_STEPS);
        for (area, app, fraction) in
            [(BRIGHTNESS_SLIDER, App::Display, brightness_fraction(self.brightness)), (VOLUME_SLIDER, App::Speaker, volume)]
        {
            let filled = (area.height as f32 * fraction).round() as u32;
            let line = area.y + area.height - filled;
            home::rounded_box(canvas, area, 30, |y| if y >= line { home::WHITE } else { home::mix(shade(y), home::WHITE, off) });
            let size = 44;
            let symbol = if fraction > 0.25 { Rgb(99, 99, 102) } else { home::WHITE };
            home::symbol_only(canvas, app, area.x + (area.width - size) / 2, area.y + area.height - size - 20, size, symbol);
        }
        for (index, &(app, press)) in CONTROL_TILES.iter().enumerate() {
            let area = control_tile(index);
            let on = press == Press::ControlTorch && self.torch != Torch::Off;
            let pressed = self.pressed == Some(press);
            let amount = if pressed { 0.4 } else { off };
            if on {
                home::rounded_box(canvas, area, 28, |_| home::WHITE);
            } else {
                panel(canvas, area, 28, amount);
            }
            let size = 52;
            let color = if on { Rgb(255, 159, 10) } else { home::WHITE };
            home::symbol_only(canvas, app, area.x + (area.width - size) / 2, area.y + (area.height - size) / 2, size, color);
        }
        panel(canvas, CONTROL_WIDE, 28, if self.pressed == Some(Press::ControlSettings) { 0.4 } else { off });
        let battery = match status.battery_percent {
            Some(percent) => match home::charge_text(status) {
                Some(charge) => format!("Battery {percent}%, {charge}"),
                None => format!("Battery {percent}%"),
            },
            None => "Battery ?".to_string(),
        };
        let wifi = if status.wifi_up { format!("Wi-Fi {}", status.network) } else { "Wi-Fi not connected".to_string() };
        let room = CONTROL_WIDE.width - 2 * 28;
        canvas.draw_text(CONTROL_WIDE.x + 28, CONTROL_WIDE.y + 26, TEXT_MEDIUM, &fit(&battery, room, TEXT_MEDIUM), home::WHITE);
        canvas.draw_text(CONTROL_WIDE.x + 28, CONTROL_WIDE.y + 68, TEXT_SMALL, &fit(&wifi, room, TEXT_SMALL), home::GREY);
        if !self.message.is_empty() {
            centered_text(canvas, CONTROL_MESSAGE_Y, TEXT_SMALL, &self.message, home::WHITE);
        }
        centered_text(canvas, LOCK_HINT_Y, TEXT_SMALL, "Swipe up or tap outside to close", home::GREY);
        home::rounded_box(canvas, LOCK_BAR, LOCK_BAR.height / 2, |_| home::WHITE);
    }

    /// The display settings: a brightness slider between a small and a large sun, and
    /// the screen's timeout as a list to choose from, with a tick on the one set.
    fn render_display(&self, canvas: &mut Canvas, status: &Status) {
        canvas.clear(Rgb(0, 0, 0));
        ios_header(canvas, status, "Display");
        canvas.draw_text(36, DISPLAY_SLIDER.y - 30, TEXT_SMALL, "BRIGHTNESS", home::GREY);
        home::rounded_box(canvas, DISPLAY_SLIDER, 20, |_| home::GROUP);
        let (left, right) = (DISPLAY_SLIDER.x + 40, DISPLAY_SLIDER.x + DISPLAY_SLIDER.width - 40);
        let middle = DISPLAY_SLIDER.y + DISPLAY_SLIDER.height / 2;
        home::symbol_only(canvas, App::Display, DISPLAY_SLIDER.x + 8, middle - 12, 24, home::GREY);
        home::symbol_only(canvas, App::Display, right + 4, middle - 16, 32, home::GREY);
        let track = Rect { x: left + 8, y: middle - 4, width: right - left - 16, height: 8 };
        let knob_x = track.x + (track.width as f32 * brightness_fraction(self.brightness)).round() as u32;
        home::rounded_box(canvas, track, 4, |_| home::SEPARATOR);
        home::rounded_box(canvas, Rect { width: knob_x - track.x, ..track }, 4, |_| Rgb(0, 122, 255));
        let knob = Rect { x: knob_x - 20, y: middle - 20, width: 40, height: 40 };
        home::rounded_box(canvas, knob, 20, |_| home::WHITE);

        canvas.draw_text(36, TIMEOUT_TOP - 30, TEXT_SMALL, "TURN THE SCREEN OFF AFTER", home::GREY);
        let group = Rect { height: TIMEOUTS.len() as u32 * TIMEOUT_ROW, ..timeout_row(0) };
        home::rounded_box(canvas, group, 20, |_| home::GROUP);
        let last = TIMEOUTS.len() - 1;
        for (index, &seconds) in TIMEOUTS.iter().enumerate() {
            let row = timeout_row(index);
            if self.pressed == Some(Press::Timeout(seconds)) {
                if index == 0 || index == last {
                    home::rounded_box(canvas, row, 20, |_| home::GROUP_PRESSED);
                } else {
                    canvas.fill(row, home::GROUP_PRESSED);
                }
            }
            canvas.draw_text(row.x + 24, row.y + 28, TEXT_MEDIUM, &timeout_text(seconds), home::WHITE);
            if seconds == self.timeout {
                home::symbol_only(canvas, App::Check, row.x + row.width - 60, row.y + 20, 36, Rgb(0, 122, 255));
            }
            if index != last {
                canvas.fill(Rect { x: row.x + 24, y: row.y + row.height - 1, width: row.width - 24, height: 1 }, home::SEPARATOR);
            }
        }
        let note_y = group.y + group.height + 24;
        canvas.draw_text(36, note_y, TEXT_SMALL, "Counted from the last touch.", home::GREY);
        canvas.draw_text(36, note_y + 26, TEXT_SMALL, "Brightness is also in Control", home::GREY);
        canvas.draw_text(36, note_y + 52, TEXT_SMALL, "Center: pull down at the top right.", home::GREY);
        ios_message(canvas, 116, &self.message);
    }

    /// The photos kept, as a grid of squares, newest first. The header is drawn over
    /// the rows scrolled up under it.
    fn render_photos(&self, canvas: &mut Canvas, status: &Status) {
        canvas.clear(Rgb(0, 0, 0));
        let first = (self.photos_scroll / PHOTO_STEP) as usize * 4;
        for (index, thumb) in self.thumbs.iter().enumerate().skip(first) {
            let (x, top) = thumb_offset(index);
            let y = (PHOTOS_TOP + top) as i32 - self.photos_scroll as i32;
            if y >= HEIGHT as i32 {
                break;
            }
            // Whole squares above the grid are under the header anyway.
            if y < 0 {
                continue;
            }
            let side = gallery::THUMB as u32;
            match thumb {
                Some(image) if image.width as u32 == side && image.height as u32 == side => {
                    canvas.draw_rgb(x, y as u32, side, side, &image.data);
                }
                _ => canvas.fill(Rect { x, y: y as u32, width: side, height: side }, home::GROUP),
            }
            if self.pressed == Some(Press::OpenPhoto(index)) {
                for row in 0..side {
                    if row % 2 == 0 {
                        canvas.fill(Rect { x, y: y as u32 + row, width: side, height: 1 }, Rgb(0, 0, 0));
                    }
                }
            }
        }
        canvas.fill(Rect { x: 0, y: 0, width: WIDTH, height: PHOTOS_TOP }, Rgb(0, 0, 0));
        ios_header(canvas, status, "Photos");
        if self.photos_loaded && self.photos.is_empty() {
            centered_text(canvas, 420, TEXT_MEDIUM, "No photos yet", home::WHITE);
            centered_text(canvas, 470, TEXT_SMALL, "Photos taken with Camera show here.", home::GREY);
        }
        if !self.message.is_empty() {
            let x = WIDTH - 24 - home::text_width(&self.message, TEXT_SMALL).min(WIDTH - 48);
            canvas.draw_text(x, 86, TEXT_SMALL, &fit(&self.message, WIDTH - 48, TEXT_SMALL), home::GREY);
        }
    }

    /// One photo, as large as the screen allows, with its date over it.
    fn render_viewer(&self, canvas: &mut Canvas, status: &Status) {
        canvas.clear(Rgb(0, 0, 0));
        home::status_bar(canvas, WIDTH, status);
        if let Some(name) = self.photos.get(self.viewing) {
            centered_text(canvas, 64, TEXT_MEDIUM, &gallery::caption(name), home::WHITE);
            let count = format!("{} of {}", self.viewing + 1, self.photos.len());
            centered_text(canvas, 98, TEXT_SMALL, &count, home::GREY);
        }
        match &self.preview {
            Some(image) => {
                let (width, height) = photo::fit_size(image.width, image.height, VIEWER.width as usize, VIEWER.height as usize);
                let (width, height) = (width as u32, height as u32);
                let x = VIEWER.x + VIEWER.width.saturating_sub(width) / 2;
                let y = VIEWER.y + VIEWER.height.saturating_sub(height) / 2;
                canvas.draw_rgb_scaled(x, y, (image.width as u32, image.height as u32), &image.data, width, height);
            }
            None => centered_text(canvas, VIEWER.y + VIEWER.height / 2, TEXT_MEDIUM, &self.message, home::GREY),
        }
        if self.preview.is_some() && !self.message.is_empty() {
            centered_text(canvas, VIEWER.y + VIEWER.height - 30, TEXT_SMALL, &self.message, home::WHITE);
        }
    }

    /// A folder: its path, then a row per entry with a symbol, the name and the
    /// size, scrolled under the header.
    fn render_files(&self, canvas: &mut Canvas, status: &Status) {
        canvas.clear(Rgb(0, 0, 0));
        let up = files::parent(&self.folder).is_some();
        for row in 0..self.file_rows() {
            let y = (FILES_TOP + row as u32 * FILES_ROW) as i32 - self.files_scroll as i32;
            if y >= FILES_BOTTOM as i32 {
                break;
            }
            if y + (FILES_ROW as i32) < FILES_TOP as i32 || y < 0 {
                continue;
            }
            let y = y as u32;
            let entry = if up { row.checked_sub(1).and_then(|index| self.entries.get(index)) } else { self.entries.get(row) };
            let press = match entry {
                None => Press::FolderUp,
                Some(_) if up => Press::OpenEntry(row - 1),
                Some(_) => Press::OpenEntry(row),
            };
            if self.pressed == Some(press) {
                canvas.fill(Rect { x: 0, y, width: WIDTH, height: FILES_ROW }, home::GROUP_PRESSED);
            }
            let (symbol, color, name, detail) = match entry {
                None => (App::Files, Rgb(0, 122, 255), "..".to_string(), "up".to_string()),
                Some(entry) => {
                    let (symbol, color) = match entry.kind {
                        Kind::Directory => (App::Files, Rgb(0, 122, 255)),
                        Kind::File | Kind::Link => (App::Document, home::GREY),
                        Kind::Special => (App::Gpu, home::GREY),
                    };
                    (symbol, color, entry.name.clone(), entry.detail())
                }
            };
            home::symbol_only(canvas, symbol, 20, y + (FILES_ROW - FILES_ICON) / 2, FILES_ICON, color);
            let detail_width = home::text_width(&detail, TEXT_SMALL);
            let name_x = 20 + FILES_ICON + 18;
            let room = WIDTH - name_x - detail_width - 36;
            let scale = if home::text_width(&name, TEXT_MEDIUM) <= room { TEXT_MEDIUM } else { TEXT_SMALL };
            let name_y = y + (FILES_ROW - CHAR_HEIGHT * scale) / 2;
            canvas.draw_text(name_x, name_y, scale, &fit(&name, room, scale), home::WHITE);
            canvas.draw_text(WIDTH - 20 - detail_width, y + (FILES_ROW - CHAR_HEIGHT * TEXT_SMALL) / 2, TEXT_SMALL, &detail, home::GREY);
            canvas.fill(Rect { x: name_x, y: y + FILES_ROW - 1, width: WIDTH - name_x, height: 1 }, home::SEPARATOR);
        }
        canvas.fill(Rect { x: 0, y: 0, width: WIDTH, height: FILES_TOP }, Rgb(0, 0, 0));
        canvas.fill(Rect { x: 0, y: FILES_BOTTOM, width: WIDTH, height: HEIGHT - FILES_BOTTOM }, Rgb(0, 0, 0));
        ios_header(canvas, status, "Files");
        // The end of a long path, which says where it is.
        let columns = ((WIDTH - 48) / (CHAR_WIDTH * TEXT_SMALL)) as usize;
        let count = self.folder.chars().count();
        let path: String = if count > columns {
            format!("...{}", self.folder.chars().skip(count + 3 - columns).collect::<String>())
        } else {
            self.folder.clone()
        };
        canvas.draw_text(24, 122, TEXT_SMALL, &path, home::GREY);
        if self.entries.is_empty() && self.message.is_empty() {
            centered_text(canvas, 420, TEXT_SMALL, "Empty folder", home::GREY);
        }
        if !self.message.is_empty() {
            let x = WIDTH - 24 - home::text_width(&self.message, TEXT_SMALL).min(WIDTH - 48);
            canvas.draw_text(x, 86, TEXT_SMALL, &fit(&self.message, WIDTH - 48, TEXT_SMALL), home::GREY);
        }
    }

    /// A file's lines, or its first bytes in hex.
    fn render_file(&self, canvas: &mut Canvas) {
        let name = files::file_name(&self.file_path);
        canvas.draw_text(MARGIN, 26, TEXT_MEDIUM, &fit(name, WIDTH - 2 * MARGIN, TEXT_MEDIUM), ACCENT);
        let shown = self.file_lines.len();
        let size = if self.file_size as usize > files::VIEW_LIMIT {
            format!("{}, the first {} shown", files::size_text(self.file_size), files::size_text(files::VIEW_LIMIT as u64))
        } else {
            files::size_text(self.file_size)
        };
        let info = if self.message.is_empty() { format!("{size}, {shown} lines") } else { self.message.clone() };
        canvas.draw_text(MARGIN, 66, TEXT_SMALL, &fit(&info, WIDTH - 2 * MARGIN, TEXT_SMALL), if self.message.is_empty() { MUTED } else { ACCENT });
        canvas.fill(Rect { x: 0, y: VIEW_TOP - 10, width: WIDTH, height: VIEW_BOTTOM - VIEW_TOP + 10 }, PANEL);
        let first = (self.file_scroll / VIEW_LINE) as usize;
        let rows = ((VIEW_BOTTOM - VIEW_TOP) / VIEW_LINE) as usize;
        for (index, line) in self.file_lines.iter().skip(first).take(rows).enumerate() {
            canvas.draw_text(12, VIEW_TOP + index as u32 * VIEW_LINE, TEXT_SMALL, line, FOREGROUND);
        }
    }

    fn render_console(&self, canvas: &mut Canvas) {
        title(canvas, "CONSOLE");
        let rows = self.terminal.rows();
        let height = rows as u32 * TERMINAL_LINE + 8;
        canvas.fill(Rect { x: 0, y: TERMINAL_TOP - 6, width: WIDTH, height }, PANEL);
        let lines = self.terminal.lines();
        let end = lines.len().saturating_sub(self.console_scroll);
        let start = end.saturating_sub(rows);
        let cell_width = CHAR_WIDTH * TEXT_SMALL;
        for (index, line) in lines[start..end].iter().enumerate() {
            let y = TERMINAL_TOP + index as u32 * TERMINAL_LINE;
            // Runs of normal and reverse cells, the reverse ones dark on a light bar.
            let mut offset = 0;
            for run in line.chunk_by(|a, b| a.reverse == b.reverse) {
                let x = TERMINAL_LEFT + offset * cell_width;
                offset += run.len() as u32;
                let text: String = run.iter().map(|cell| cell.character).collect();
                let color = if run[0].reverse {
                    let width = run.len() as u32 * cell_width;
                    canvas.fill(Rect { x, y: y - 2, width, height: TERMINAL_LINE }, FOREGROUND);
                    PANEL
                } else {
                    FOREGROUND
                };
                canvas.draw_text(x, y, TEXT_SMALL, &text, color);
            }
        }
        // The cursor, as a bar under its character, while it is shown and in view.
        let (row, column) = self.terminal.cursor();
        if self.terminal.cursor_visible() && (start..end).contains(&row) {
            let x = TERMINAL_LEFT + column as u32 * CHAR_WIDTH * TEXT_SMALL;
            let y = TERMINAL_TOP + (row - start) as u32 * TERMINAL_LINE + CHAR_HEIGHT * TEXT_SMALL + 1;
            canvas.fill(Rect { x, y, width: (CHAR_WIDTH - 1) * TEXT_SMALL, height: 2 }, ACCENT);
        }
        if self.console_scroll > 0 {
            // At the top right of the text, on a bar of its own.
            let text = format!("{} lines up", self.console_scroll);
            let width = text.len() as u32 * CHAR_WIDTH * TEXT_SMALL + 12;
            let area = Rect { x: WIDTH - width, y: TERMINAL_TOP - 6, width, height: TERMINAL_LINE + 4 };
            canvas.fill(area, BUTTON);
            canvas.draw_text(area.x + 6, TERMINAL_TOP, TEXT_SMALL, &text, ACCENT);
        }
    }

    fn render_level(&self, canvas: &mut Canvas) {
        title(canvas, "LEVEL");
        let Some(shown) = self.level() else {
            if self.message.is_empty() {
                canvas.draw_text(MARGIN, 200, TEXT_MEDIUM, "Reading the sensor...", FOREGROUND);
            }
            return;
        };
        if self.zero.is_some() {
            canvas.draw_text(MARGIN, 110, TEXT_SMALL, "Zeroed: angles from the zero taken.", MUTED);
        }
        let (cx, cy) = LEVEL_CENTER;
        let travel = |angle: f32, room: u32| (angle / LEVEL_RANGE).clamp(-1.0, 1.0) * room as f32;
        let bubble = |close: bool| if close { LEVEL_GREEN } else { ACCENT };
        match shown {
            Level::Flat { x, y, tilt } => {
                fill_disc(canvas, cx, cy, LEVEL_RADIUS, PANEL);
                canvas.fill(Rect { x: cx - LEVEL_RADIUS, y: cy - 1, width: LEVEL_RADIUS * 2, height: 2 }, BUTTON);
                canvas.fill(Rect { x: cx - 1, y: cy - LEVEL_RADIUS, width: 2, height: LEVEL_RADIUS * 2 }, BUTTON);
                ring(canvas, cx, cy, BUBBLE_RADIUS + 6, MUTED);
                // The bubble goes to the raised side, as far as the edge at LEVEL_RANGE.
                let room = LEVEL_RADIUS - BUBBLE_RADIUS;
                let scale = if tilt > LEVEL_RANGE { LEVEL_RANGE / tilt } else { 1.0 };
                let bx = cx as f32 + travel(x * scale, room);
                let by = cy as f32 - travel(y * scale, room);
                fill_disc(canvas, bx.round() as u32, by.round() as u32, BUBBLE_RADIUS, bubble(tilt < LEVEL_CLOSE));
                level_value(canvas, MARGIN, "X", &level::angle_text(x));
                level_value(canvas, MARGIN + 168, "Y", &level::angle_text(y));
                level_value(canvas, MARGIN + 336, "TILT", &format!("{tilt:.1}"));
            }
            Level::Upright { along_x, angle, lean } => {
                let half = TUBE_LENGTH / 2;
                let room = half - BUBBLE_RADIUS - 6;
                let close = angle.abs() < LEVEL_CLOSE;
                if along_x {
                    let tube = Rect { x: cx - half, y: cy - TUBE_WIDTH / 2, width: TUBE_LENGTH, height: TUBE_WIDTH };
                    canvas.fill(tube, PANEL);
                    for side in [cx - BUBBLE_RADIUS - 8, cx + BUBBLE_RADIUS + 6] {
                        canvas.fill(Rect { x: side, y: tube.y, width: 2, height: tube.height }, MUTED);
                    }
                    let bx = cx as f32 + travel(angle, room);
                    fill_disc(canvas, bx.round() as u32, cy, BUBBLE_RADIUS, bubble(close));
                } else {
                    let tube = Rect { x: cx - TUBE_WIDTH / 2, y: cy - half, width: TUBE_WIDTH, height: TUBE_LENGTH };
                    canvas.fill(tube, PANEL);
                    for side in [cy - BUBBLE_RADIUS - 8, cy + BUBBLE_RADIUS + 6] {
                        canvas.fill(Rect { x: tube.x, y: side, width: tube.width, height: 2 }, MUTED);
                    }
                    let by = cy as f32 - travel(angle, room);
                    fill_disc(canvas, cx, by.round() as u32, BUBBLE_RADIUS, bubble(close));
                }
                level_value(canvas, MARGIN, "ANGLE", &level::angle_text(angle));
                level_value(canvas, MARGIN + 252, "LEANS BACK", &format!("{:.0}", lean));
            }
        }
        canvas.draw_text(MARGIN, LEVEL_TEXT_Y + 100, TEXT_SMALL, "Degrees. The bubble goes to the", MUTED);
        canvas.draw_text(MARGIN, LEVEL_TEXT_Y + 124, TEXT_SMALL, "raised side.", MUTED);
    }

    fn render_gpu(&self, canvas: &mut Canvas) {
        title(canvas, "GPU");
        let size = crate::gpu::SIZE as u32;
        let (x, y) = ((WIDTH - size) / 2, 190);
        match &self.gpu_image {
            Some(image) if image.width as u32 == size && image.height as u32 == size => {
                canvas.draw_rgb(x, y, size, size, &image.data);
            }
            _ => canvas.draw_text(MARGIN, 260, TEXT_MEDIUM, "Drawing with the Mali-T720...", MUTED),
        }
        let view = crate::gpu::VIEWS[self.gpu_view];
        canvas.draw_text(MARGIN, y + size + 20, TEXT_SMALL, &format!("view {} of {}, {} iterations a pixel", self.gpu_view + 1, crate::gpu::VIEWS.len(), view.iterations), MUTED);
    }

    fn render_gps(&self, canvas: &mut Canvas) {
        title(canvas, "GPS");
        let gps = &self.gps;
        if !gps.on {
            canvas.draw_text(MARGIN, 200, TEXT_MEDIUM, "Off.", FOREGROUND);
            canvas.draw_text(MARGIN, 260, TEXT_SMALL, "Outdoors, with open sky, the first fix", MUTED);
            canvas.draw_text(MARGIN, 286, TEXT_SMALL, "takes a minute or more. It keeps", MUTED);
            canvas.draw_text(MARGIN, 312, TEXT_SMALL, "running with the screen off.", MUTED);
            return;
        }
        let mut y = 130;
        let mut line = |label: &str, value: String, canvas: &mut Canvas| {
            canvas.draw_text(MARGIN, y, TEXT_MEDIUM, label, MUTED);
            canvas.draw_text(MARGIN + 200, y, TEXT_MEDIUM, &value, FOREGROUND);
            y += 50;
        };
        let time = gps.time.as_deref().map_or_else(|| "-".to_string(), |t| format!("{}:{}:{} UTC", &t[..2], &t[2..4], &t[4..6]));
        line("TIME", time, canvas);
        match gps.fix {
            Some(fix) => {
                line("FIX", format!("{} satellites", fix.used), canvas);
                line("LAT", format!("{:.6}", fix.latitude), canvas);
                line("LON", format!("{:.6}", fix.longitude), canvas);
                line("HEIGHT", format!("{:.0} m", fix.altitude), canvas);
                line("SPEED", gps.speed_kmh.map_or_else(|| "-".to_string(), |speed| format!("{speed:.1} km/h")), canvas);
            }
            None => line("FIX", "searching".to_string(), canvas),
        }
        line("ACCURACY", gps.accuracy.map_or_else(|| "-".to_string(), |metres| format!("{metres:.0} m")), canvas);
        line("IN VIEW", gps.satellites().to_string(), canvas);
        for (system, count) in &gps.in_view {
            let name = match system.as_str() {
                "GP" => "GPS",
                "GL" => "GLONASS",
                "BD" | "GB" => "BEIDOU",
                "GA" => "GALILEO",
                other => other,
            };
            line(&format!("  {name}"), count.to_string(), canvas);
        }
    }

    fn render_radio(&self, canvas: &mut Canvas) {
        title(canvas, "FM RADIO");
        let Some(frequency) = self.radio.frequency else {
            canvas.draw_text(MARGIN, 200, TEXT_MEDIUM, "Off.", FOREGROUND);
            canvas.draw_text(MARGIN, 260, TEXT_SMALL, "Plug in a headset first: its cable is", MUTED);
            canvas.draw_text(MARGIN, 286, TEXT_SMALL, "the antenna. The radio plays on with", MUTED);
            canvas.draw_text(MARGIN, 312, TEXT_SMALL, "the screen off.", MUTED);
            return;
        };
        // The frequency large, centred, with MHz under it.
        let number = format!("{}.{}", frequency / 100, frequency % 100 / 10);
        let scale = 12;
        let width = number.len() as u32 * CHAR_WIDTH * scale;
        canvas.draw_text((WIDTH - width) / 2, 220, scale, &number, ACCENT);
        canvas.draw_text((WIDTH - 3 * CHAR_WIDTH * TEXT_MEDIUM) / 2, 330, TEXT_MEDIUM, "MHz", MUTED);
        let signal = self.radio.rssi.map_or_else(|| "signal ?".to_string(), |rssi| format!("signal {rssi} dBm"));
        canvas.draw_text(MARGIN, 440, TEXT_MEDIUM, &signal, FOREGROUND);
        let output = self.radio.output.map_or("", Output::name);
        canvas.draw_text(MARGIN, 490, TEXT_MEDIUM, &format!("on the {output}"), FOREGROUND);
        canvas.draw_text(MARGIN, 540, TEXT_MEDIUM, &format!("volume {} of {VOLUME_STEPS}", self.volume), FOREGROUND);
    }

    fn render_devices(&self, canvas: &mut Canvas) {
        title(canvas, "DEVICES");
        let proximity = match self.devices.proximity {
            Some((raw, near)) => format!("{} ({raw})", if near { "NEAR" } else { "far" }),
            None => "reading...".to_string(),
        };
        let key = self.last_key.unwrap_or("press one");
        let volume = format!("{} of {VOLUME_STEPS} (volume keys)", self.volume);
        let card = self.devices.card.text();
        let lines = [
            ("PROXIMITY", proximity.as_str()),
            ("HEADSET", devices::headset_text(self.devices.headset)),
            ("MICROSD", card.as_str()),
            ("LAST KEY", key),
            ("VOLUME", volume.as_str()),
        ];
        for (index, (label, value)) in lines.into_iter().enumerate() {
            let y = DEVICES_TOP + index as u32 * DEVICES_LINE;
            canvas.draw_text(MARGIN, y, TEXT_SMALL, label, MUTED);
            let scale = if value.len() as u32 * CHAR_WIDTH * TEXT_MEDIUM <= WIDTH - 2 * MARGIN { TEXT_MEDIUM } else { TEXT_SMALL };
            canvas.draw_text(MARGIN, y + 26, scale, &fit(value, WIDTH - 2 * MARGIN, scale), FOREGROUND);
        }
    }

    fn render_keyboard_top(&self, canvas: &mut Canvas) {
        title(canvas, "PASSPHRASE");
        let name = self.target.as_deref().map(wifi::display_ssid).unwrap_or_default();
        canvas.draw_text(MARGIN, 110, TEXT_SMALL, &fit(&name, WIDTH - 2 * MARGIN, TEXT_SMALL), MUTED);
        canvas.fill(PASSPHRASE_BOX, PANEL);
        // Up to 3 lines at this size, which holds the longest allowed passphrase.
        let columns = ((PASSPHRASE_BOX.width - MARGIN * 2) / (CHAR_WIDTH * TEXT_MEDIUM)) as usize;
        let text: Vec<char> = self.typed_text().chars().collect();
        for (index, line) in text.chunks(columns).enumerate() {
            let line: String = line.iter().collect();
            let y = PASSPHRASE_BOX.y + 20 + index as u32 * (CHAR_HEIGHT * TEXT_MEDIUM + 18);
            canvas.draw_text(PASSPHRASE_BOX.x + MARGIN, y, TEXT_MEDIUM, &line, FOREGROUND);
        }
    }
}

/// The scan's state, the sensors, then the strongest devices, as many as fit. Lines
/// are cut to the width of the screen.
fn render_bluetooth(canvas: &mut Canvas, status: &Status) {
    const SENSOR_ROWS: usize = 4;
    const NEARBY_TOP: u32 = 500;
    const NEARBY_STEP: u32 = 34;
    let width = WIDTH - 2 * MARGIN;
    title(canvas, "BLUETOOTH");
    let state = if status.bluetooth.is_empty() { "off" } else { status.bluetooth.as_str() };
    canvas.draw_text(MARGIN, 110, TEXT_SMALL, &fit(state, width, TEXT_SMALL), FOREGROUND);
    canvas.draw_text(MARGIN, 136, TEXT_SMALL, "Scanning slows Wi-Fi.", MUTED);

    canvas.fill(Rect { x: 0, y: 170, width: WIDTH, height: 310 }, PANEL);
    canvas.draw_text(MARGIN, 182, TEXT_SMALL, "SENSORS", ACCENT);
    if status.bluetooth_sensors.is_empty() {
        canvas.draw_text(MARGIN, 220, TEXT_SMALL, "None heard.", MUTED);
    }
    for (index, (label, values)) in status.bluetooth_sensors.iter().take(SENSOR_ROWS).enumerate() {
        let y = 214 + index as u32 * 66;
        canvas.draw_text(MARGIN, y, TEXT_SMALL, &fit(label, width, TEXT_SMALL), MUTED);
        canvas.draw_text(MARGIN, y + 24, TEXT_MEDIUM, &fit(values, width, TEXT_MEDIUM), FOREGROUND);
    }

    canvas.draw_text(MARGIN, NEARBY_TOP, TEXT_SMALL, "STRONGEST", ACCENT);
    let rows = ((BOTTOM_ROW.y - NEARBY_TOP - 40) / NEARBY_STEP) as usize;
    for (index, line) in status.bluetooth_nearby.iter().take(rows).enumerate() {
        let y = NEARBY_TOP + 34 + index as u32 * NEARBY_STEP;
        canvas.draw_text(MARGIN, y, TEXT_SMALL, &fit(line, width, TEXT_SMALL), FOREGROUND);
    }
}

/// A label over a value, under the level.
fn level_value(canvas: &mut Canvas, x: u32, label: &str, value: &str) {
    canvas.draw_text(x, LEVEL_TEXT_Y, TEXT_SMALL, label, MUTED);
    canvas.draw_text(x, LEVEL_TEXT_Y + 26, TEXT_LARGE, value, FOREGROUND);
}

/// A filled circle, one row at a time. It must lie on the screen.
fn fill_disc(canvas: &mut Canvas, cx: u32, cy: u32, radius: u32, color: Rgb) {
    let r = radius as i64;
    for dy in -r..=r {
        let half = ((r * r - dy * dy) as f64).sqrt() as u32;
        let y = (cy as i64 + dy) as u32;
        canvas.fill(Rect { x: cx - half, y, width: half * 2 + 1, height: 1 }, color);
    }
}

/// A circle 3 pixels wide, on the panel's background.
fn ring(canvas: &mut Canvas, cx: u32, cy: u32, radius: u32, color: Rgb) {
    fill_disc(canvas, cx, cy, radius, color);
    fill_disc(canvas, cx, cy, radius - 3, PANEL);
}

/// Control Center's round buttons in the connectivity panel: centres and presses.
fn control_rounds() -> [((u32, u32), App, Press); 4] {
    let (left, top) = (CONNECTIVITY.x + 60, CONNECTIVITY.y + 60);
    [
        ((left, top), App::Wifi, Press::ControlWifi),
        ((left + 116, top), App::Bluetooth, Press::ControlBluetooth),
        ((left, top + 116), App::Gps, Press::ControlGps),
        ((left + 116, top + 116), App::Radio, Press::ControlRadio),
    ]
}

const CONTROL_TILES: [(App, Press); 4] =
    [(App::Torch, Press::ControlTorch), (App::Camera, Press::ControlCamera), (App::Photos, Press::ControlPhotos), (App::Lock, Press::ControlLock)];

fn control_tile(index: usize) -> Rect {
    Rect { x: CONTROL_TILE_X[index], y: CONTROL_TILE_Y, width: CONTROL_TILE, height: CONTROL_TILE }
}

/// Control Center's buttons, then the rest of the screen, which closes it.
fn control_buttons() -> Vec<Button> {
    let mut buttons: Vec<Button> = control_rounds()
        .into_iter()
        .map(|((x, y), _, press)| {
            let side = CONTROL_ROUND * 2;
            Button::new(Rect { x: x - CONTROL_ROUND, y: y - CONTROL_ROUND, width: side, height: side }, "", press)
        })
        .collect();
    for (index, &(_, press)) in CONTROL_TILES.iter().enumerate() {
        buttons.push(Button::new(control_tile(index), "", press));
    }
    buttons.push(Button::new(CONTROL_WIDE, "", Press::ControlSettings));
    // The panels themselves press nothing.
    for panel in [CONNECTIVITY, BRIGHTNESS_SLIDER, VOLUME_SLIDER] {
        buttons.push(Button::new(panel, "", Press::Nothing));
    }
    buttons.push(Button::new(Rect { x: 0, y: 0, width: WIDTH, height: HEIGHT }, "", Press::CloseControl));
    buttons
}

/// A row of the display page's timeouts.
fn timeout_row(index: usize) -> Rect {
    Rect { x: 16, y: TIMEOUT_TOP + index as u32 * TIMEOUT_ROW, width: WIDTH - 32, height: TIMEOUT_ROW }
}

/// The passcode page's keys: 1 to 9 in rows of three, then CANCEL, 0 and DELETE.
fn keypad_buttons() -> Vec<Button> {
    let key = |column: u32, row: u32, label: &str, press: Press| {
        let x = WIDTH / 2 - KEYPAD_COLUMN + column * KEYPAD_COLUMN;
        let y = KEYPAD_TOP + row * KEYPAD_ROW;
        let side = KEYPAD_RADIUS * 2;
        Button::new(Rect { x: x - KEYPAD_RADIUS, y: y - KEYPAD_RADIUS, width: side, height: side }, label, press)
    };
    let mut keys: Vec<Button> =
        (1..=9u8).map(|digit| key(u32::from(digit - 1) % 3, u32::from(digit - 1) / 3, &digit.to_string(), Press::Digit(digit))).collect();
    keys.push(key(0, 3, "Cancel", Press::CancelPasscode));
    keys.push(key(1, 3, "0", Press::Digit(0)));
    keys.push(key(2, 3, "Delete", Press::PasscodeDelete));
    keys
}

/// The wallpaper, darkened behind the passcode's keys.
fn dim_wallpaper(y: u32) -> Rgb {
    home::mix(home::wallpaper(y, HEIGHT), Rgb(0, 0, 0), 0.45)
}

fn centered_text(canvas: &mut Canvas, y: u32, scale: u32, text: &str, color: Rgb) {
    let text = fit(text, WIDTH, scale);
    canvas.draw_text(WIDTH.saturating_sub(home::text_width(&text, scale)) / 2, y, scale, &text, color);
}

/// The top of a page after the iPhone's: the status bar and a large title.
fn ios_header(canvas: &mut Canvas, status: &Status, text: &str) {
    home::status_bar(canvas, WIDTH, status);
    canvas.draw_text(24, 74, TEXT_LARGE, text, home::WHITE);
}

/// A page's message, right-aligned beside or under its title.
fn ios_message(canvas: &mut Canvas, y: u32, message: &str) {
    if message.is_empty() {
        return;
    }
    let text = fit(message, WIDTH - 48, TEXT_SMALL);
    canvas.draw_text(WIDTH - 24 - home::text_width(&text, TEXT_SMALL), y, TEXT_SMALL, &text, ACCENT);
}

fn title(canvas: &mut Canvas, text: &str) {
    canvas.draw_text(MARGIN, 26, TEXT_LARGE, text, ACCENT);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(name: &str) -> Network {
        Network { ssid: name.as_bytes().to_vec(), signal: -40 }
    }

    fn tap(ui: &mut Ui, x: i32, y: i32) -> Option<Request> {
        ui.touch(Some((x, y)));
        ui.touch(None)
    }

    /// Taps a button on the page shown. From the home page, a page that opens from
    /// settings is reached through settings, as by hand.
    fn tap_button(ui: &mut Ui, press: Press) -> Option<Request> {
        if ui.page == Page::Home && SETTINGS_ROWS.iter().any(|&(_, _, row)| row == press) {
            tap_button(ui, Press::OpenSettings);
        }
        let button = ui
            .buttons()
            .into_iter()
            .find(|button| button.press == press)
            .unwrap_or_else(|| panic!("no button {press:?} on {:?}", ui.page));
        tap(ui, (button.area.x + 2) as i32, (button.area.y + 2) as i32)
    }

    fn swipe_up(ui: &mut Ui) {
        ui.touch(Some((270, 900)));
        ui.touch(Some((270, 600)));
        assert!(ui.touch(None).is_none());
    }

    fn enter(ui: &mut Ui, code: &str) -> Option<Request> {
        let mut last = None;
        for digit in code.bytes() {
            last = tap_button(ui, Press::Digit(digit - b'0'));
        }
        last
    }

    fn type_text(ui: &mut Ui, text: &str) {
        for character in text.chars() {
            let has = |layer: Layer| character == ' ' || layer.rows().concat().contains(character);
            let target = [ui.layer, Layer::Lower, Layer::Upper, Layer::Symbols]
                .into_iter()
                .find(|&layer| has(layer))
                .unwrap_or_else(|| panic!("no layer has {character:?}"));
            while ui.layer != target {
                let same_group = matches!((ui.layer, target), (Layer::Lower | Layer::Upper, Layer::Lower | Layer::Upper));
                tap_button(ui, if same_group { Press::Shift } else { Press::SwitchSymbols });
            }
            tap_button(ui, Press::Key(character));
        }
    }

    #[test]
    fn every_printable_character_can_be_typed() {
        let mut ui = Ui { page: Page::Keyboard, ..Ui::default() };
        let all: String = (0x20u8..=0x7e).map(char::from).collect();
        type_text(&mut ui, &all[..PASSPHRASE_LIMIT]);
        assert_eq!(ui.typed, all[..PASSPHRASE_LIMIT]);
        ui.typed.clear();
        type_text(&mut ui, &all[PASSPHRASE_LIMIT..]);
        assert_eq!(ui.typed, all[PASSPHRASE_LIMIT..]);
    }

    #[test]
    fn a_button_acts_on_release_over_it() {
        let mut ui = Ui::default();
        // Settings, the last icon in the dock, then Wi-Fi, its first row.
        ui.touch(Some((WIDTH as i32 - 60, (DOCK.y + 60) as i32)));
        assert_eq!(ui.page, Page::Home);
        assert!(ui.touch(None).is_none());
        assert_eq!(ui.page, Page::Settings);
        ui.touch(Some((100, (SETTINGS_TOP + 40) as i32)));
        assert!(matches!(ui.touch(None), Some(Request::Scan)));
        assert_eq!(ui.page, Page::Networks);
    }

    #[test]
    fn the_devices_page_reads_only_while_it_shows() {
        let mut ui = Ui::default();
        assert!(matches!(tap_button(&mut ui, Press::OpenDevices), Some(Request::Devices(true))));
        assert_eq!(ui.page, Page::Devices);
        assert!(matches!(ui.key(158), Some(Request::Devices(false))));
        // The home key leaves it the same way.
        tap_button(&mut ui, Press::OpenDevices);
        assert!(matches!(ui.key(172), Some(Request::Devices(false))));
        assert_eq!(ui.page, Page::Home);
        assert_eq!(ui.last_key, Some("HOME"));
    }

    #[test]
    fn the_back_key_does_what_back_and_cancel_did() {
        let mut ui = Ui::default();
        assert!(ui.key(158).is_none());
        assert_eq!(ui.page, Page::Home);
        tap_button(&mut ui, Press::OpenPower);
        tap_button(&mut ui, Press::AskPowerOff);
        ui.key(158);
        assert_eq!(ui.page, Page::Power);
        // Back to settings, where power opened from, then home.
        ui.key(158);
        assert_eq!(ui.page, Page::Settings);
        ui.key(158);
        assert_eq!(ui.page, Page::Home);
        ui.page = Page::Keyboard;
        ui.typed = "secret".to_string();
        ui.key(158);
        assert_eq!(ui.page, Page::Networks);
        assert!(ui.typed.is_empty());
        assert_eq!(ui.last_key, Some("BACK"));
    }

    #[test]
    fn the_recent_key_goes_back_and_forth_between_two_pages() {
        let mut ui = Ui::default();
        // Nothing was used yet.
        assert!(ui.key(254).is_none());
        assert_eq!(ui.page, Page::Home);
        tap_button(&mut ui, Press::OpenCamera);
        ui.key(158);
        // From home it opens the page left, the way its button does.
        assert!(matches!(ui.key(254), None));
        assert_eq!(ui.page, Page::Camera);
        ui.key(158);
        tap_button(&mut ui, Press::OpenLevel);
        assert!(matches!(ui.key(254), Some(Request::Level(false))));
        assert_eq!(ui.page, Page::Camera);
        assert!(matches!(ui.key(254), Some(Request::Level(true))));
        assert_eq!(ui.page, Page::Level);
        // A confirmation is part of its page, not a page to come back to.
        ui.key(254);
        ui.key(158);
        tap_button(&mut ui, Press::OpenPower);
        tap_button(&mut ui, Press::AskRestart);
        ui.key(158);
        // Power opened from settings, the page used before it.
        ui.key(254);
        assert_eq!(ui.page, Page::Settings);
        ui.key(254);
        assert_eq!(ui.page, Page::Power);
        assert_eq!(ui.last_key, Some("RECENT"));
    }

    #[test]
    fn pages_have_no_back_button() {
        let mut ui = Ui::default();
        for press in [
            Press::OpenNetworks, Press::OpenBluetooth, Press::OpenCamera, Press::OpenConsole, Press::OpenLevel,
            Press::OpenDevices, Press::OpenRadio, Press::OpenGps, Press::OpenGpu, Press::OpenPower, Press::OpenTouch,
        ] {
            ui.page = Page::Home;
            ui.act(press);
            assert_eq!(opener(ui.page), Some(press));
            assert!(ui.buttons().iter().all(|button| button.press != Press::Home), "{:?}", ui.page);
        }
    }

    #[test]
    fn the_gpu_page_goes_deeper_and_starts_over() {
        let mut ui = Ui::default();
        assert!(matches!(tap_button(&mut ui, Press::OpenGpu), Some(Request::Gpu(0))));
        for view in 1..crate::gpu::VIEWS.len() {
            assert!(matches!(tap_button(&mut ui, Press::GpuNext), Some(Request::Gpu(v)) if v == view));
        }
        assert!(matches!(tap_button(&mut ui, Press::GpuNext), Some(Request::Gpu(0))));
    }

    #[test]
    fn the_gps_page_turns_it_on_and_off() {
        use crate::gps::{Command, Status};
        let mut ui = Ui::default();
        assert!(matches!(tap_button(&mut ui, Press::OpenGps), Some(Request::Gps(Command::Status))));
        assert!(matches!(tap_button(&mut ui, Press::GpsPower), Some(Request::Gps(Command::On))));
        assert!(!ui.keeps_screen_on());
        ui.set_gps(Status { on: true, ..Status::default() });
        assert!(ui.keeps_screen_on());
        ui.reset();
        assert_eq!(ui.page, Page::Lock);
        swipe_up(&mut ui);
        assert_eq!(ui.page, Page::Gps);
        assert!(matches!(tap_button(&mut ui, Press::GpsPower), Some(Request::Gps(Command::Off))));
    }

    #[test]
    fn the_radio_page_follows_the_radio() {
        use crate::fm::{Command, Status};
        let mut ui = Ui::default();
        assert!(matches!(tap_button(&mut ui, Press::OpenRadio), Some(Request::Radio(Command::Status))));
        // Off: only ON.
        assert_eq!(ui.buttons().len(), 1);
        assert!(matches!(tap_button(&mut ui, Press::RadioPower), Some(Request::Radio(Command::On(None)))));
        assert!(ui.key(115).is_none());
        ui.set_radio(Status { frequency: Some(9890), rssi: Some(-70), output: Some(Output::Speaker) });
        assert!(matches!(tap_button(&mut ui, Press::RadioSeek(true)), Some(Request::Radio(Command::Seek(true)))));
        assert!(matches!(tap_button(&mut ui, Press::RadioOutput), Some(Request::Radio(Command::Output(Output::Headset)))));
        // While it plays, the volume keys reach it.
        assert!(matches!(ui.key(114), Some(Request::Radio(Command::Volume(_)))));
        assert!(matches!(tap_button(&mut ui, Press::RadioPower), Some(Request::Radio(Command::Off))));
    }

    #[test]
    fn volume_keys_set_the_volume_within_its_range() {
        let mut ui = Ui::default();
        for _ in 0..20 {
            assert!(ui.key(115).is_none());
        }
        assert_eq!(ui.volume, VOLUME_STEPS);
        for _ in 0..20 {
            ui.key(114);
        }
        assert_eq!(ui.volume, 0);
        assert_eq!(ui.last_key, Some("VOLUME DOWN"));
    }

    #[test]
    fn sound_goes_to_the_headset_when_one_is_in() {
        let mut ui = Ui { page: Page::Devices, ..Ui::default() };
        let Some(Request::Hardware(devices::Command::Play { output, volume, .. })) = tap_button(&mut ui, Press::Chime) else {
            panic!()
        };
        assert_eq!((output, volume), (Output::Speaker, START_VOLUME));
        ui.set_devices(Snapshot { headset: Some(2), ..Snapshot::default() });
        let Some(Request::Echo { headset_microphone, output, .. }) = tap_button(&mut ui, Press::Echo) else { panic!() };
        // That headset has no microphone.
        assert!(!headset_microphone);
        assert_eq!(output, Output::Headset);
    }

    fn drag(ui: &mut Ui, from: (i32, i32), to: (i32, i32)) -> Vec<Request> {
        let mut requests = Vec::new();
        for step in 0..=10 {
            let x = from.0 + (to.0 - from.0) * step / 10;
            let y = from.1 + (to.1 - from.1) * step / 10;
            requests.extend(ui.touch(Some((x, y))));
        }
        requests.extend(ui.touch(None));
        requests
    }

    #[test]
    fn control_center_pulls_down_from_the_top_right_and_closes() {
        let mut ui = Ui::default();
        // From the top left nothing opens; from the top right it does.
        drag(&mut ui, (60, 10), (60, 300));
        assert_eq!(ui.page, Page::Home);
        drag(&mut ui, (480, 10), (480, 300));
        assert_eq!(ui.page, Page::Control);
        // Swiping up closes it, back to the page under it.
        drag(&mut ui, (270, 800), (270, 500));
        assert_eq!(ui.page, Page::Home);
        // So does a tap outside its panels, and BACK.
        tap_button(&mut ui, Press::OpenLevel);
        drag(&mut ui, (480, 10), (480, 300));
        assert_eq!((ui.page, ui.control_under), (Page::Control, Page::Level));
        tap(&mut ui, 270, 760);
        assert_eq!(ui.page, Page::Level);
        drag(&mut ui, (480, 10), (480, 300));
        ui.key(158);
        assert_eq!(ui.page, Page::Level);
        // Not over the lock screen.
        ui.reset();
        drag(&mut ui, (480, 10), (480, 300));
        assert_eq!(ui.page, Page::Lock);
    }

    #[test]
    fn control_center_buttons_leave_the_page_under_it_properly() {
        let mut ui = Ui::default();
        tap_button(&mut ui, Press::OpenCamera);
        tap_button(&mut ui, Press::ToggleLive);
        ui.open_control();
        // Opening Photos from it stops live video on the camera page under it.
        assert!(matches!(tap_button(&mut ui, Press::ControlPhotos), Some(Request::StopLive)));
        assert_eq!(ui.page, Page::Photos);
        ui.open_control();
        assert!(matches!(tap_button(&mut ui, Press::ControlTorch), Some(Request::Hardware(devices::Command::Torch { front: false, on: true }))));
        assert!(matches!(tap_button(&mut ui, Press::ControlTorch), Some(Request::Hardware(devices::Command::Torch { front: false, on: false }))));
        assert!(matches!(tap_button(&mut ui, Press::ControlBluetooth), Some(Request::Bluetooth(true))));
        assert!(matches!(tap_button(&mut ui, Press::ControlLock), Some(Request::ScreenOff)));
        assert_eq!(ui.page, Page::Control);
        // HOME closes it and goes home from the page under it.
        ui.key(172);
        assert_eq!(ui.page, Page::Home);
    }

    #[test]
    fn sliders_set_brightness_at_once_and_keep_it_on_lifting() {
        let mut ui = Ui::default();
        ui.open_control();
        let bottom = (BRIGHTNESS_SLIDER.y + BRIGHTNESS_SLIDER.height) as i32;
        let x = (BRIGHTNESS_SLIDER.x + 50) as i32;
        let requests = drag(&mut ui, (x, bottom - 100), (x, bottom - 400));
        assert!(requests.len() > 2);
        assert!(matches!(requests.last(), Some(Request::Display { brightness: 255, save: true, .. })));
        assert!(requests[..requests.len() - 1].iter().all(|request| matches!(request, Request::Display { save: false, .. })));
        // It stays open, and the slider pressed nothing.
        assert_eq!(ui.page, Page::Control);
        drag(&mut ui, (x, bottom - 10), (x, bottom + 50));
        assert_eq!(ui.brightness, MIN_BRIGHTNESS);
        // Volume, the other slider, goes from silent to full.
        let x = (VOLUME_SLIDER.x + 50) as i32;
        drag(&mut ui, (x, bottom - 100), (x, bottom - 400));
        assert_eq!(ui.volume, VOLUME_STEPS);
        // Dragging it up as far as a swipe does not close Control Center.
        assert_eq!(ui.page, Page::Control);
        for level in [MIN_BRIGHTNESS, 20, 80, 200, 255] {
            assert_eq!(brightness_at(brightness_fraction(level)), level);
        }
    }

    #[test]
    fn the_display_page_sets_the_timeout() {
        let mut ui = Ui::default();
        assert!(matches!(tap_button(&mut ui, Press::OpenDisplay), None));
        assert_eq!(ui.page, Page::Display);
        assert!(matches!(tap_button(&mut ui, Press::Timeout(300)), Some(Request::Display { timeout: 300, save: true, .. })));
        assert_eq!(ui.timeout, 300);
        ui.key(158);
        assert_eq!(ui.page, Page::Settings);
        assert_eq!(timeout_text(30), "30 seconds");
        assert_eq!(timeout_text(60), "1 minute");
        assert_eq!(timeout_text(600), "10 minutes");
    }

    #[test]
    fn the_flash_goes_with_the_photo() {
        let mut ui = Ui::default();
        tap_button(&mut ui, Press::OpenCamera);
        tap_button(&mut ui, Press::ToggleFlash);
        assert!(matches!(tap_button(&mut ui, Press::Photo("rear")), Some(Request::Photo { camera: "rear", flash: true })));
        // No flash button during live video.
        tap_button(&mut ui, Press::ToggleLive);
        assert!(ui.buttons().iter().all(|button| button.press != Press::ToggleFlash));
    }

    fn gallery(count: usize) -> Vec<(String, Option<photo::Rgb>)> {
        let side = gallery::THUMB;
        (0..count)
            .map(|index| (format!("IMG_2026120{}_0000{:02}.jpg", 9 - index / 60, 59 - index % 60), Some(photo::Rgb { width: side, height: side, data: vec![90; side * side * 3] })))
            .collect()
    }

    #[test]
    fn photos_open_step_and_delete() {
        let mut ui = Ui::default();
        assert!(matches!(tap_button(&mut ui, Press::OpenPhotos), Some(Request::Gallery)));
        ui.set_gallery(gallery(30));
        assert_eq!(ui.message, "30 photos");
        let Some(Request::ShowPhoto(name)) = tap_button(&mut ui, Press::OpenPhoto(5)) else { panic!() };
        assert_eq!(name, ui.photos[5]);
        assert_eq!(ui.page, Page::PhotoView);
        // A preview for another photo is not shown.
        ui.set_preview(&ui.photos[4].clone(), Ok(photo::Rgb { width: 3, height: 4, data: vec![0; 36] }));
        assert!(ui.preview.is_none());
        // Swiping left shows the next, older photo; right the newer one.
        let Some(Request::ShowPhoto(older)) = drag(&mut ui, (400, 500), (150, 520)).pop() else { panic!() };
        assert_eq!(older, ui.photos[6]);
        let Some(Request::ShowPhoto(newer)) = drag(&mut ui, (150, 500), (400, 480)).pop() else { panic!() };
        assert_eq!(newer, ui.photos[5]);
        tap_button(&mut ui, Press::AskDeletePhoto);
        assert_eq!(ui.page, Page::ConfirmDeletePhoto);
        ui.key(158);
        assert_eq!(ui.page, Page::PhotoView);
        tap_button(&mut ui, Press::AskDeletePhoto);
        let Some(Request::DeletePhoto(deleted)) = tap_button(&mut ui, Press::DeletePhoto) else { panic!() };
        assert_eq!(deleted, name);
        assert_eq!((ui.page, ui.photos.len(), ui.thumbs.len()), (Page::Photos, 29, 29));
        assert!(!ui.photos.contains(&name));
    }

    #[test]
    fn the_photo_grid_scrolls_without_opening_a_photo() {
        let mut ui = Ui::default();
        tap_button(&mut ui, Press::OpenPhotos);
        ui.set_gallery(gallery(100));
        let requests = drag(&mut ui, (200, 800), (200, 300));
        assert!(requests.is_empty());
        assert_eq!(ui.page, Page::Photos);
        assert_eq!(ui.photos_scroll, 500);
        // Not past the end.
        drag(&mut ui, (200, 900), (200, 100));
        drag(&mut ui, (200, 900), (200, 100));
        drag(&mut ui, (200, 900), (200, 100));
        assert_eq!(ui.photos_scroll, ui.scroll_limit(Scroll::Photos));
        // A tap opens the photo under the finger.
        let first_shown = ui.buttons().into_iter().find(|button| matches!(button.press, Press::OpenPhoto(_))).unwrap();
        assert!(first_shown.area.y >= PHOTOS_TOP);
        let Press::OpenPhoto(index) = first_shown.press else { panic!() };
        assert!(index > 0);
        assert!(matches!(tap_button(&mut ui, first_shown.press), Some(Request::ShowPhoto(_))));
    }

    #[test]
    fn files_browse_read_and_delete() {
        let mut ui = Ui::default();
        assert!(matches!(tap_button(&mut ui, Press::OpenFiles), Some(Request::ListFolder(folder)) if folder == "/"));
        ui.set_folder("/", Ok(vec![Entry { name: "data".to_string(), kind: Kind::Directory, size: 0 }]));
        // At the root there is no row for going up.
        let Some(Request::ListFolder(folder)) = tap_button(&mut ui, Press::OpenEntry(0)) else { panic!() };
        assert_eq!(folder, "/data");
        // A listing that arrives late, for another folder, is ignored.
        ui.set_folder("/", Ok(Vec::new()));
        ui.set_folder(
            "/data",
            Ok(vec![
                Entry { name: "j2".to_string(), kind: Kind::Directory, size: 0 },
                Entry { name: "notes.txt".to_string(), kind: Kind::File, size: 12 },
            ]),
        );
        assert_eq!(ui.file_rows(), 3);
        let Some(Request::ReadFile(path)) = tap_button(&mut ui, Press::OpenEntry(1)) else { panic!() };
        assert_eq!(path, "/data/notes.txt");
        ui.set_file(&path, Ok((vec!["hello".to_string()], 12)));
        assert_eq!(ui.file_lines, ["hello"]);
        tap_button(&mut ui, Press::AskDeleteFile);
        let Some(Request::DeleteFile(deleted)) = tap_button(&mut ui, Press::DeleteFile) else { panic!() };
        assert_eq!(deleted, "/data/notes.txt");
        assert_eq!(ui.page, Page::Files);
        // BACK goes up a folder, and at the root home.
        assert!(matches!(ui.key(158), Some(Request::ListFolder(folder)) if folder == "/"));
        ui.key(158);
        assert_eq!(ui.page, Page::Home);
        // Files outside /data and the card have no DELETE.
        ui.page = Page::FileView;
        ui.file_path = "/proc/version".to_string();
        assert!(ui.buttons().is_empty());
        ui.page = Page::Files;
        assert!(matches!(tap_button(&mut ui, Press::Place(3)), Some(Request::ListFolder(folder)) if folder == gallery::DIR));
    }

    #[test]
    fn torch_steps_through_both_lights() {
        use devices::Command::Torch as T;
        let mut ui = Ui { page: Page::Devices, ..Ui::default() };
        let mut steps = Vec::new();
        for _ in 0..3 {
            let Some(Request::Hardware(command)) = tap_button(&mut ui, Press::ToggleTorch) else { panic!() };
            steps.push(command);
        }
        assert_eq!(steps, [T { front: false, on: true }, T { front: true, on: true }, T { front: true, on: false }]);
        assert_eq!(ui.torch, Torch::Off);
    }

    #[test]
    #[ignore = "writes JPEGs of pages, to look at the layout"]
    fn draw_pages() {
        use crate::display::tests::j2_format;
        let format = j2_format();
        let mut canvas = Canvas::new(format);
        let mut ui = Ui::default();
        ui.set_devices(Snapshot {
            proximity: Some((8, false)),
            headset: Some(1),
            card: devices::Card::Mounted { fs: "vfat", size: 31_914_983_424, free: 30_100_000_000 },
        });
        ui.last_key = Some("VOLUME UP");
        let status = Status {
            log: (0..100).map(|n| format!("line {n}")).collect(),
            // 2026-12-05 21:07 in Taiwan.
            time: Some(1_796_428_800 + 13 * 3600 + 7 * 60),
            battery: "87% charging".to_string(),
            battery_percent: Some(87),
            charging: false,
            charger: true,
            charge_limit: Some(4100),
            wifi: "192.168.1.104/24".to_string(),
            wifi_up: true,
            network: "home network".to_string(),
            bluetooth: "off".to_string(),
            uptime_seconds: 3725,
            ..Status::default()
        };
        ui.radio = crate::fm::Status { frequency: Some(10170), rssi: Some(-71), output: Some(Output::Headset) };
        ui.gps = crate::gps::Status {
            on: true,
            time: Some("031500".to_string()),
            fix: Some(crate::gps::Fix { latitude: 25.041667, longitude: 121.52, altitude: 45.0, used: 7 }),
            in_view: [("GP".to_string(), 11), ("GL".to_string(), 6)].into_iter().collect(),
            speed_kmh: Some(3.4),
            accuracy: Some(8.0),
        };
        ui.gpu_image = Some(photo::Rgb { width: 512, height: 512, data: (0..512 * 512 * 3).map(|i| (i % 251) as u8).collect() });
        ui.passcode = Some("1234".to_string());
        ui.entered = "12".to_string();
        ui.message = "Wrong passcode".to_string();
        for (page, name) in [(Page::Lock, "lock"), (Page::Passcode, "passcode"), (Page::Home, "home"), (Page::Settings, "settings"), (Page::Status, "status"), (Page::Devices, "devices"), (Page::Radio, "radio"), (Page::Gps, "gps"), (Page::Gpu, "gpu")] {
            ui.page = page;
            ui.render(&mut canvas, &status);
            let bytes = (format.bits_per_pixel / 8) as usize;
            let mut data = Vec::new();
            for y in 0..format.height as usize {
                for x in 0..format.width as usize {
                    let at = y * format.stride as usize + x * bytes;
                    let pixel = u32::from_le_bytes(canvas.pixels()[at..at + 4].try_into().unwrap());
                    for channel in [format.red, format.green, format.blue] {
                        data.push((pixel >> channel.offset) as u8);
                    }
                }
            }
            let image = photo::Rgb { width: format.width as usize, height: format.height as usize, data };
            std::fs::write(std::env::temp_dir().join(format!("j2-{name}.jpg")), photo::encode_jpeg(&image, 90)).unwrap();
        }
        ui.message.clear();
        let side = gallery::THUMB;
        ui.photos = (0..22).map(|index| format!("IMG_20261205_21{:02}00.jpg", 59 - index)).collect();
        ui.thumbs = (0..22)
            .map(|index| {
                let data = (0..side * side).flat_map(|at| [(index * 37 % 256) as u8, (at / side * 255 / side) as u8, (at % side * 255 / side) as u8]).collect();
                Some(photo::Rgb { width: side, height: side, data })
            })
            .collect();
        ui.photos_loaded = true;
        ui.photos_scroll = 40;
        ui.viewing = 3;
        ui.preview = Some(photo::Rgb {
            width: 540,
            height: 720,
            data: (0..540 * 720).flat_map(|at| [(at % 540 * 255 / 540) as u8, (at / 540 * 255 / 720) as u8, 120]).collect(),
        });
        ui.folder = "/data/j2".to_string();
        ui.entries = vec![
            Entry { name: "log".to_string(), kind: Kind::Directory, size: 0 },
            Entry { name: "photos".to_string(), kind: Kind::Directory, size: 0 },
            Entry { name: "bluetooth".to_string(), kind: Kind::File, size: 3 },
            Entry { name: "network-restarts".to_string(), kind: Kind::File, size: 2 },
            Entry { name: "sensors.csv".to_string(), kind: Kind::File, size: 834_000 },
            Entry { name: "a-very-long-file-name-that-does-not-fit.txt".to_string(), kind: Kind::File, size: 1234 },
            Entry { name: "tty".to_string(), kind: Kind::Special, size: 0 },
        ];
        ui.file_path = "/data/j2/log/init.log".to_string();
        ui.file_size = 300_000;
        ui.file_lines = files::view_lines(b"[0.89] starting\n[0.89] j2-init device report\n\tindented\nA long line that goes on and on past the width of the screen to wrap.\n", VIEW_COLUMNS);
        ui.brightness = 80;
        ui.timeout = 120;
        ui.torch = Torch::Rear;
        ui.bluetooth_on = true;
        ui.control_under = Page::Home;
        for (page, name) in [(Page::Control, "control"), (Page::Display, "display"), (Page::Photos, "photos"), (Page::PhotoView, "viewer"), (Page::Files, "files"), (Page::FileView, "file"), (Page::Camera, "camera"), (Page::Home, "home2"), (Page::Settings, "settings2")] {
            ui.page = page;
            ui.render(&mut canvas, &status);
            let bytes = (format.bits_per_pixel / 8) as usize;
            let mut data = Vec::new();
            for y in 0..format.height as usize {
                for x in 0..format.width as usize {
                    let at = y * format.stride as usize + x * bytes;
                    let pixel = u32::from_le_bytes(canvas.pixels()[at..at + 4].try_into().unwrap());
                    for channel in [format.red, format.green, format.blue] {
                        data.push((pixel >> channel.offset) as u8);
                    }
                }
            }
            let image = photo::Rgb { width: format.width as usize, height: format.height as usize, data };
            std::fs::write(std::env::temp_dir().join(format!("j2-{name}.jpg")), photo::encode_jpeg(&image, 90)).unwrap();
        }
    }

    #[test]
    fn the_screen_turning_off_locks_and_a_swipe_up_opens() {
        let mut ui = Ui::default();
        tap_button(&mut ui, Press::OpenLevel);
        ui.reset();
        assert_eq!(ui.page, Page::Lock);
        // A tap, a short swipe and a swipe down do not open it.
        tap(&mut ui, 270, 500);
        ui.touch(Some((270, 900)));
        ui.touch(Some((270, 850)));
        ui.touch(None);
        ui.touch(Some((270, 300)));
        ui.touch(Some((270, 800)));
        ui.touch(None);
        assert_eq!(ui.page, Page::Lock);
        // Locked again before opening, it still opens on the page it was locked on.
        ui.reset();
        swipe_up(&mut ui);
        assert_eq!(ui.page, Page::Home);
        // RECENT still goes back to the page used before locking.
        assert!(matches!(ui.key(254), Some(Request::Level(true))));
    }

    #[test]
    fn keys_do_not_get_past_the_lock_screen() {
        let mut ui = Ui::default();
        tap_button(&mut ui, Press::OpenSettings);
        ui.reset();
        assert!(ui.key(158).is_none());
        assert!(ui.key(254).is_none());
        assert_eq!(ui.page, Page::Lock);
        // HOME opens it as a swipe would.
        ui.key(172);
        assert_eq!(ui.page, Page::Home);

        ui.passcode = Some("2580".to_string());
        ui.reset();
        ui.key(172);
        assert_eq!(ui.page, Page::Passcode);
        assert!(ui.key(254).is_none());
        ui.key(172);
        assert_eq!(ui.page, Page::Lock);
        ui.key(172);
        ui.key(158);
        assert_eq!(ui.page, Page::Lock);
    }

    #[test]
    fn a_passcode_opens_the_lock_screen() {
        let mut ui = Ui { passcode: Some("2580".to_string()), ..Ui::default() };
        tap_button(&mut ui, Press::OpenCamera);
        ui.reset();
        swipe_up(&mut ui);
        assert_eq!(ui.page, Page::Passcode);
        assert!(matches!(enter(&mut ui, "1111"), Some(Request::Hardware(devices::Command::Vibrate(_)))));
        assert_eq!((ui.page, ui.message.as_str(), ui.entered.as_str()), (Page::Passcode, "Wrong passcode", ""));
        enter(&mut ui, "25");
        tap_button(&mut ui, Press::PasscodeDelete);
        assert_eq!(ui.entered, "2");
        assert!(enter(&mut ui, "580").is_none());
        assert_eq!(ui.page, Page::Home);
        // Nothing typed stays for the next time.
        ui.reset();
        swipe_up(&mut ui);
        enter(&mut ui, "25");
        ui.reset();
        assert_eq!((ui.page, ui.entered.as_str()), (Page::Lock, ""));
        swipe_up(&mut ui);
        tap_button(&mut ui, Press::CancelPasscode);
        assert_eq!(ui.page, Page::Lock);
    }

    #[test]
    fn a_passcode_is_set_twice_and_changed_only_with_the_old_one() {
        let mut ui = Ui::default();
        tap_button(&mut ui, Press::OpenPasscode);
        assert_eq!(ui.page, Page::PasscodeSettings);
        assert!(ui.buttons().iter().all(|button| button.press != Press::PasscodeOff));
        tap_button(&mut ui, Press::SetPasscode);
        assert_eq!(ui.passcode_step, PasscodeStep::New);
        enter(&mut ui, "1234");
        assert!(matches!(enter(&mut ui, "1235"), Some(Request::Hardware(_))));
        assert_eq!(ui.passcode_step, PasscodeStep::New);
        enter(&mut ui, "1234");
        let Some(Request::Passcode(Some(code))) = enter(&mut ui, "1234") else { panic!("not set") };
        assert_eq!((code.as_str(), ui.page), ("1234", Page::PasscodeSettings));
        ui.set_passcode(Some(code));

        // Changing it asks for it first.
        tap_button(&mut ui, Press::SetPasscode);
        assert!(matches!(enter(&mut ui, "9999"), Some(Request::Hardware(_))));
        enter(&mut ui, "1234");
        assert_eq!(ui.passcode_step, PasscodeStep::New);
        tap_button(&mut ui, Press::CancelPasscode);
        assert_eq!(ui.page, Page::PasscodeSettings);
        tap_button(&mut ui, Press::PasscodeOff);
        assert!(matches!(enter(&mut ui, "1234"), Some(Request::Passcode(None))));
        assert_eq!(ui.page, Page::PasscodeSettings);
        ui.set_passcode(Some("12a4".to_string()));
        assert_eq!(ui.passcode, None);
    }

    #[test]
    fn sliding_off_a_button_cancels_it() {
        let mut ui = Ui::default();
        ui.touch(Some((100, 900)));
        ui.touch(Some((100, 300)));
        assert!(ui.touch(None).is_none());
        assert_eq!(ui.page, Page::Home);
    }

    #[test]
    fn sliding_onto_a_button_does_not_press_it() {
        let mut ui = Ui::default();
        ui.touch(Some((100, 300)));
        ui.touch(Some((100, 900)));
        assert!(ui.touch(None).is_none());
        assert_eq!(ui.page, Page::Home);
    }

    #[test]
    fn restart_and_power_off_need_a_second_step() {
        let mut ui = Ui::default();
        tap_button(&mut ui, Press::OpenPower);
        assert!(tap_button(&mut ui, Press::AskRestart).is_none());
        assert_eq!(ui.page, Page::ConfirmRestart);
        tap_button(&mut ui, Press::OpenPower);
        assert_eq!(ui.page, Page::Power);
        assert!(tap_button(&mut ui, Press::AskPowerOff).is_none());
        assert!(matches!(tap_button(&mut ui, Press::PowerOff), Some(Request::PowerOff)));

        let mut ui = Ui::default();
        tap_button(&mut ui, Press::OpenPower);
        tap_button(&mut ui, Press::AskRestart);
        assert!(matches!(tap_button(&mut ui, Press::Restart), Some(Request::Restart)));
    }

    #[test]
    fn the_power_page_steps_through_supply_modes() {
        use crate::supply::Mode;
        let mut ui = Ui::default();
        tap_button(&mut ui, Press::OpenPower);
        let Some(Request::Supply(mode)) = tap_button(&mut ui, Press::NextSupply) else { panic!("no request") };
        assert_eq!(mode, Mode::Limit(crate::supply::DEFAULT_LIMIT_MILLIVOLTS));
        // The button shows the mode only once the init has set it.
        assert!(ui.buttons().iter().any(|button| button.label == "BATTERY"));
        ui.set_supply(mode);
        assert!(ui.buttons().iter().any(|button| button.label == "LIMIT 4.10 V"));
        assert!(matches!(tap_button(&mut ui, Press::NextSupply), Some(Request::Supply(Mode::Direct))));
    }

    #[test]
    fn the_touch_page_toggles_waking_by_touch() {
        let mut ui = Ui::default();
        assert!(tap_button(&mut ui, Press::OpenTouch).is_none());
        assert!(matches!(tap_button(&mut ui, Press::ToggleTouchWake), Some(Request::TouchWake(false))));
        // The button shows the choice only once the init has kept it.
        assert!(ui.buttons().iter().any(|button| button.label == "TAP TO WAKE: ON"));
        ui.set_touch_wake(false);
        assert!(ui.buttons().iter().any(|button| button.label == "TAP TO WAKE: OFF"));
        assert!(matches!(tap_button(&mut ui, Press::ToggleTouchWake), Some(Request::TouchWake(true))));
    }

    #[test]
    fn forgetting_needs_a_second_step() {
        let mut ui = Ui { page: Page::Networks, ..Ui::default() };
        assert!(tap_button(&mut ui, Press::AskForget).is_none());
        assert_eq!(ui.page, Page::ConfirmForget);
        tap_button(&mut ui, Press::OpenNetworksList);
        assert_eq!(ui.page, Page::Networks);
        tap_button(&mut ui, Press::AskForget);
        assert!(matches!(tap_button(&mut ui, Press::Forget), Some(Request::Forget)));
        assert_eq!(ui.page, Page::Networks);
    }

    #[test]
    fn the_confirm_button_is_not_under_the_first_ones() {
        // A double tap on POWER OFF or RESTART must not confirm it by accident.
        for (ask, confirm) in [(Press::AskRestart, Press::Restart), (Press::AskPowerOff, Press::PowerOff)] {
            let mut ui = Ui::default();
            tap_button(&mut ui, Press::OpenPower);
            let first = ui.buttons().into_iter().find(|b| b.press == ask).unwrap().area;
            tap_button(&mut ui, ask);
            let second = ui.buttons().into_iter().find(|b| b.press == confirm).unwrap().area;
            assert!(!first.overlaps(second), "{ask:?}");
        }
    }

    #[test]
    fn joining_sends_the_typed_passphrase_then_forgets_it() {
        let mut ui = Ui::default();
        tap_button(&mut ui, Press::OpenNetworks);
        ui.set_networks(vec![network("net")]);
        tap_button(&mut ui, Press::Pick(0));
        type_text(&mut ui, "Pass 123");
        match tap_button(&mut ui, Press::Join) {
            Some(Request::Join(credentials)) => {
                assert_eq!(credentials.ssid, "6e6574");
                assert_eq!(credentials.psk, "\"Pass 123\"");
            }
            _ => panic!("expected a join request"),
        }
        assert!(ui.typed.is_empty());
        assert_eq!(ui.page, Page::Networks);
    }

    #[test]
    fn a_short_passphrase_stays_on_the_keyboard() {
        let mut ui = Ui { page: Page::Networks, ..Ui::default() };
        ui.set_networks(vec![network("net")]);
        tap_button(&mut ui, Press::Pick(0));
        type_text(&mut ui, "short");
        assert!(tap_button(&mut ui, Press::Join).is_none());
        assert_eq!(ui.page, Page::Keyboard);
        assert_eq!(ui.typed, "short");
        assert!(!ui.message.is_empty());
    }

    #[test]
    fn the_space_between_buttons_presses_nothing() {
        let mut ui = Ui { page: Page::Networks, ..Ui::default() };
        ui.set_networks((0..NETWORK_ROWS).map(|index| network(&format!("n{index}"))).collect());
        let between = NETWORK_ROW_TOP + NETWORK_ROW_HEIGHT + 2;
        assert_eq!(ui.press_at((270, between as i32)), None);
        assert_eq!(ui.press_at((4, (NETWORK_ROW_TOP + 5) as i32)), None);

        // Between icons, and between an icon's name and the next row.
        let ui = Ui::default();
        for index in 1..4 {
            for y in [GRID_TOP + 20, DOCK.y + 60] {
                assert_eq!(ui.press_at(((index * COLUMN) as i32, y as i32)), None);
            }
        }
        assert_eq!(ui.press_at((70, (GRID_TOP + GRID_ROW - 2) as i32)), None);
        // The widget opens nothing.
        assert_eq!(ui.press_at((270, (WIDGET.y + 100) as i32)), None);
    }

    #[test]
    fn changing_page_clears_the_message() {
        let mut ui = Ui::default();
        ui.set_message("Scan failed".to_string());
        tap_button(&mut ui, Press::OpenPower);
        assert!(ui.message.is_empty());
    }

    #[test]
    fn a_request_keeps_its_own_message() {
        let mut ui = Ui::default();
        tap_button(&mut ui, Press::OpenNetworks);
        assert_eq!(ui.message, "Scanning...");
    }

    #[test]
    fn the_passphrase_length_is_limited() {
        let mut ui = Ui { page: Page::Keyboard, ..Ui::default() };
        for _ in 0..70 {
            tap_button(&mut ui, Press::Key('q'));
        }
        assert_eq!(ui.typed.len(), PASSPHRASE_LIMIT);
    }

    #[test]
    fn delete_removes_the_last_character() {
        let mut ui = Ui { page: Page::Keyboard, ..Ui::default() };
        type_text(&mut ui, "ab");
        tap_button(&mut ui, Press::Delete);
        assert_eq!(ui.typed, "a");
        tap_button(&mut ui, Press::Delete);
        tap_button(&mut ui, Press::Delete);
        assert_eq!(ui.typed, "");
    }

    #[test]
    fn the_passphrase_is_hidden_unless_asked_for() {
        let mut ui = Ui { page: Page::Keyboard, ..Ui::default() };
        type_text(&mut ui, "secret");
        assert_eq!(ui.typed_text(), "*****t");
        tap_button(&mut ui, Press::ToggleShow);
        assert_eq!(ui.typed_text(), "secret");
    }

    #[test]
    fn reset_clears_a_typed_passphrase() {
        let mut ui = Ui { page: Page::Keyboard, ..Ui::default() };
        type_text(&mut ui, "secret");
        ui.reset();
        assert!(ui.typed.is_empty());
        assert_eq!((ui.page, ui.resume), (Page::Lock, Page::Home));
    }

    #[test]
    fn cancel_clears_a_typed_passphrase() {
        let mut ui = Ui { page: Page::Keyboard, ..Ui::default() };
        type_text(&mut ui, "secret");
        tap_button(&mut ui, Press::CancelKeyboard);
        assert!(ui.typed.is_empty());
        assert_eq!(ui.page, Page::Networks);
    }

    #[test]
    fn a_new_scan_while_choosing_cannot_pick_a_missing_network() {
        let mut ui = Ui { page: Page::Networks, ..Ui::default() };
        ui.set_networks(vec![network("a"), network("b")]);
        assert!(ui.press_at((100, (NETWORK_ROW_TOP + NETWORK_ROW_STEP + 5) as i32)).is_some());
        ui.act(Press::Pick(5));
        assert_eq!(ui.page, Page::Networks);
    }

    #[test]
    fn buttons_stay_on_the_screen_and_do_not_overlap() {
        let mut ui = Ui::default();
        ui.set_networks((0..12).map(|index| network(&format!("network {index}"))).collect());
        let mut pages = vec![
            (Page::Home, Layer::Lower),
            (Page::Power, Layer::Lower),
            (Page::ConfirmRestart, Layer::Lower),
            (Page::ConfirmPowerOff, Layer::Lower),
            (Page::ConfirmForget, Layer::Lower),
            (Page::Networks, Layer::Lower),
            (Page::Bluetooth, Layer::Lower),
            (Page::Camera, Layer::Lower),
            (Page::Level, Layer::Lower),
        ];
        let keyboards = [Layer::Lower, Layer::Upper, Layer::Symbols];
        pages.extend(keyboards.map(|layer| (Page::Keyboard, layer)));
        pages.extend(keyboards.map(|layer| (Page::Console, layer)));
        for (page, layer) in pages {
            ui.page = page;
            ui.layer = layer;
            let buttons = ui.buttons();
            for (index, button) in buttons.iter().enumerate() {
                let area = button.area;
                assert!(area.x + area.width <= WIDTH && area.y + area.height <= HEIGHT, "{page:?} {:?}", button.press);
                for other in &buttons[index + 1..] {
                    assert!(!area.overlaps(other.area), "{page:?}: {:?} {:?}", button.press, other.press);
                }
            }
        }
    }

    #[test]
    fn rendering_every_page_does_not_panic() {
        use crate::display::tests::j2_format;
        let mut canvas = Canvas::new(j2_format());
        let mut ui = Ui::default();
        ui.set_networks(vec![network("a long network name that does not fit on one row at all")]);
        ui.set_message("A message that is far too long to fit on the screen at this size".to_string());
        let status = Status { log: (0..100).map(|n| format!("line {n}")).collect(), ..Status::default() };
        for page in [
            Page::Home,
            Page::Power,
            Page::ConfirmRestart,
            Page::ConfirmPowerOff,
            Page::ConfirmForget,
            Page::Networks,
            Page::Keyboard,
            Page::Bluetooth,
            Page::Camera,
            Page::Console,
            Page::Level,
            Page::Devices,
            Page::Radio,
            Page::Gps,
            Page::Gpu,
            Page::Touch,
            Page::Settings,
            Page::Status,
            Page::Lock,
            Page::Passcode,
            Page::PasscodeSettings,
        ] {
            ui.page = page;
            ui.typed = "x".repeat(PASSPHRASE_LIMIT);
            ui.render(&mut canvas, &status);
        }
        // The level at its limits: flat, standing up, on its side and upside down,
        // with the bubble pressed to each end.
        ui.page = Page::Level;
        for (x, y, z) in [(0.0, 0.0, 1.0), (0.9, -0.9, 1.0), (-1.0, 1.0, -1.0), (0.5, 1.0, 0.2), (-0.5, -1.0, 0.0), (1.0, 0.5, 0.0), (-1.0, -0.5, 0.3)] {
            ui.reading = Some(Reading { x, y, z });
            ui.render(&mut canvas, &status);
        }
        // A full Bluetooth page, with more rows than fit and over long lines.
        let status = Status {
            bluetooth: "scanning, 256 devices heard and a lot more words".to_string(),
            bluetooth_sensors: (0..9)
                .map(|index| (format!("sensor {index} with a very long name indeed, longer than the screen"), "-25.90 C  100.00%  and more".to_string()))
                .collect(),
            bluetooth_nearby: (0..40).map(|index| format!("aa:bb:cc:dd:ee:{index:02x}  -60 dBm random")).collect(),
            ..Status::default()
        };
        ui.page = Page::Bluetooth;
        ui.render(&mut canvas, &status);
    }

    #[test]
    fn button_labels_fit_their_buttons() {
        let mut ui = Ui::default();
        ui.set_networks((0..12).map(|index| network(&format!("network {index}"))).collect());
        for page in [Page::Home, Page::Power, Page::Networks, Page::Bluetooth, Page::Keyboard, Page::Camera, Page::Console, Page::Level, Page::Devices, Page::Radio, Page::Gps, Page::Gpu] {
            ui.page = page;
            for console_keys in [true, false] {
                ui.console_keys = console_keys;
                for button in ui.buttons() {
                    let width = button.label.chars().count() as u32 * CHAR_WIDTH * button.scale;
                    assert!(width <= button.area.width, "{page:?}: {:?}", button.label);
                }
            }
        }
    }

    #[test]
    fn camera_page_takes_photos_and_forgets_them() {
        use crate::display::tests::j2_format;
        let mut ui = Ui::default();
        assert!(tap_button(&mut ui, Press::OpenCamera).is_none());
        assert_eq!(ui.page, Page::Camera);
        assert!(matches!(tap_button(&mut ui, Press::Photo("rear")), Some(Request::Photo { camera: "rear", flash: false })));
        assert_eq!(ui.message, "Taking a photo...");
        assert!(matches!(tap_button(&mut ui, Press::Photo("front")), Some(Request::Photo { camera: "front", flash: false })));
        // The size of a rear photo.
        ui.set_photo(&photo::Rgb { width: 1228, height: 1632, data: vec![128; 1228 * 1632 * 3] });
        let shown = ui.photo.as_ref().map(|image| (image.width, image.height));
        assert_eq!(shown, Some((540, 717)));
        let mut canvas = Canvas::new(j2_format());
        ui.render(&mut canvas, &Status::default());
        // Under the message line and above the buttons.
        assert!(PHOTO_AREA.y > MESSAGE_Y + CHAR_HEIGHT * TEXT_SMALL && !PHOTO_AREA.overlaps(BOTTOM_ROW));
        ui.reset();
        assert!(ui.photo.is_none());
        assert_eq!((ui.page, ui.resume), (Page::Lock, Page::Home));
    }

    #[test]
    fn camera_page_shows_live_video_until_stopped_or_left() {
        use crate::display::tests::j2_format;
        // The size of a rear live frame.
        let frame = photo::Rgb { width: 614, height: 816, data: vec![90; 614 * 816 * 3] };
        let mut ui = Ui { page: Page::Camera, ..Ui::default() };
        assert!(matches!(tap_button(&mut ui, Press::ToggleLive), Some(Request::Live("rear"))));
        assert_eq!(ui.live, Some("rear"));
        let mut canvas = Canvas::new(j2_format());
        ui.render(&mut canvas, &Status::default());
        ui.show_live(frame.clone());
        assert_eq!(ui.photo.as_ref().map(|image| (image.width, image.height)), Some((614, 816)), "kept whole, shrunk as drawn");
        ui.render(&mut canvas, &Status::default());

        // REAR and FRONT switch cameras, and the same camera again does nothing.
        assert!(matches!(tap_button(&mut ui, Press::Photo("front")), Some(Request::Live("front"))));
        assert!(ui.photo.is_none(), "a frame from the other camera must not stay");
        assert!(tap_button(&mut ui, Press::Photo("front")).is_none());
        assert!(matches!(tap_button(&mut ui, Press::ToggleLive), Some(Request::StopLive)));
        assert_eq!(ui.live, None);
        // A frame sent before the stop arrives after it and is not shown.
        ui.show_live(frame.clone());
        assert!(ui.photo.is_none());
        // Stopped, REAR takes a photo again.
        assert!(matches!(tap_button(&mut ui, Press::Photo("rear")), Some(Request::Photo { camera: "rear", flash: false })));

        // Leaving the page stops it.
        tap_button(&mut ui, Press::ToggleLive);
        assert!(matches!(ui.key(158), Some(Request::StopLive)));
        assert_eq!((ui.page, ui.live), (Page::Home, None));

        // Stopping on its own leaves the last frame and says why.
        ui.page = Page::Camera;
        tap_button(&mut ui, Press::ToggleLive);
        ui.show_live(frame.clone());
        ui.live_ended("Live video ended after 3 min".to_string());
        assert_eq!(ui.live, None);
        assert!(ui.photo.is_some());
        assert!(ui.key(158).is_none());

        tap_button(&mut ui, Press::OpenCamera);
        tap_button(&mut ui, Press::ToggleLive);
        ui.reset();
        assert_eq!(ui.live, None);
    }

    #[test]
    fn bluetooth_page_turns_the_scan_on_and_off() {
        let mut ui = Ui::default();
        assert!(tap_button(&mut ui, Press::OpenBluetooth).is_none());
        assert_eq!(ui.page, Page::Bluetooth);
        assert!(matches!(tap_button(&mut ui, Press::BluetoothOn), Some(Request::Bluetooth(true))));
        assert_eq!(ui.message, "Turning on...");
        assert!(matches!(tap_button(&mut ui, Press::BluetoothOff), Some(Request::Bluetooth(false))));
        assert_eq!(ui.page, Page::Bluetooth);
        assert!(ui.key(158).is_none());
        assert_eq!(ui.page, Page::Settings);
    }

    /// The bytes of a request for the shell, or nothing.
    fn input(request: Option<Request>) -> Vec<u8> {
        match request {
            Some(Request::TerminalInput(bytes)) => bytes,
            _ => Vec::new(),
        }
    }

    #[test]
    fn console_sends_keys_to_the_shell() {
        let mut ui = Ui::default();
        match tap_button(&mut ui, Press::OpenConsole) {
            Some(Request::TerminalSize { columns, rows }) => assert_eq!((columns, rows), (44, 32)),
            _ => panic!("opening the console starts the shell at its size"),
        }
        assert_eq!(ui.page, Page::Console);
        let mut sent = Vec::new();
        for character in "ls /data".chars() {
            sent.extend(input(tap_button(&mut ui, Press::Key(character))));
        }
        sent.extend(input(tap_button(&mut ui, Press::Enter)));
        assert_eq!(sent, b"ls /data\r");
        assert!(ui.typed.is_empty(), "the passphrase is separate");
        // CTRL applies to the next key only, which is how Ctrl-C is typed.
        assert!(tap_button(&mut ui, Press::Control).is_none());
        assert_eq!(input(tap_button(&mut ui, Press::Key('c'))), [3]);
        assert_eq!(input(tap_button(&mut ui, Press::Key('c'))), b"c");
        assert_eq!(input(tap_button(&mut ui, Press::Arrow(b'A'))), b"\x1b[A");
        assert_eq!(input(tap_button(&mut ui, Press::Delete)), [0x7F]);
        assert_eq!(input(tap_button(&mut ui, Press::Tab)), b"\t");
        assert_eq!(input(tap_button(&mut ui, Press::Escape)), [0x1B]);

        // Output shows on the page, and stays when the screen turns off, because the
        // shell keeps running.
        ui.terminal_output(b"# ls /data\r\nalpine  j2\r\n# ");
        assert_eq!(ui.terminal.lines()[1].iter().map(|cell| cell.character).collect::<String>(), "alpine  j2");
        ui.reset();
        assert_eq!((ui.page, ui.resume), (Page::Lock, Page::Home));
        assert_eq!(ui.terminal.lines().len(), 3);
        // The init's own notes, such as that the shell ended, go on a line of their own.
        ui.terminal_note("[ended]");
        assert_eq!(ui.terminal.lines()[3].iter().map(|cell| cell.character).collect::<String>(), "[ended]");
        assert_eq!(ui.terminal_dimensions(), (44, 32));
    }

    #[test]
    fn console_hides_its_keys_for_more_lines() {
        let mut ui = Ui { page: Page::Console, ..Ui::default() };
        match tap_button(&mut ui, Press::ToggleConsoleKeys) {
            Some(Request::TerminalSize { columns, rows }) => assert_eq!((columns, rows), (44, 48)),
            _ => panic!("the shell is told the new size"),
        }
        assert!(ui.buttons().iter().all(|button| !matches!(button.press, Press::Key(_))));
        assert!(matches!(tap_button(&mut ui, Press::ToggleConsoleKeys), Some(Request::TerminalSize { rows: 32, .. })));
    }

    #[test]
    fn dragging_the_console_scrolls_back() {
        let mut ui = Ui { page: Page::Console, ..Ui::default() };
        let text: String = (0..100).map(|index| format!("line {index}\r\n")).collect();
        ui.terminal_output(text.as_bytes());
        let rows = ui.terminal.rows();
        // Pulling the text down 10 lines shows earlier ones.
        let top = TERMINAL_TOP as i32 + 20;
        for y in [top, top + 90, top + 10 * TERMINAL_LINE as i32] {
            assert!(ui.touch(Some((200, y))).is_none());
        }
        assert!(ui.touch(None).is_none(), "a drag presses nothing");
        assert_eq!(ui.console_scroll, 10);
        // New output keeps the same lines in view.
        ui.terminal_output(b"more\r\n");
        assert_eq!(ui.console_scroll, 11);
        // It stops at the first line.
        for _ in 0..2 {
            ui.touch(Some((200, top)));
            ui.touch(Some((200, HEIGHT as i32 - 1)));
            ui.touch(None);
        }
        assert_eq!(ui.console_scroll, ui.terminal.lines().len() - rows);
        // Typing goes back to the end.
        tap_button(&mut ui, Press::Key('x'));
        assert_eq!(ui.console_scroll, 0);
        // A drag that starts on a key does not scroll.
        ui.touch(Some((10, TERMINAL_KEYS_TOP as i32 + 10)));
        ui.touch(Some((10, TERMINAL_TOP as i32)));
        ui.touch(None);
        assert_eq!(ui.console_scroll, 0);
        // Both layouts render, scrolled and not.
        use crate::display::tests::j2_format;
        let mut canvas = Canvas::new(j2_format());
        ui.console_scroll = 3;
        ui.render(&mut canvas, &Status::default());
        tap_button(&mut ui, Press::ToggleConsoleKeys);
        ui.console_scroll = 0;
        ui.render(&mut canvas, &Status::default());
    }

    #[test]
    fn console_layout_fits_between_the_title_and_the_keyboard() {
        // The text starts under the buttons beside the title, which leave it alone.
        assert!(CONSOLE_BAR.x > MARGIN + "CONSOLE".len() as u32 * CHAR_WIDTH * TEXT_LARGE);
        assert!(CONSOLE_BAR.y + CONSOLE_BAR.height <= TERMINAL_TOP - 6);
        for keys in [true, false] {
            let rows = terminal_rows(keys);
            let bottom = if keys { TERMINAL_KEYS_TOP } else { HEIGHT };
            assert!(TERMINAL_TOP - 6 + rows as u32 * TERMINAL_LINE + 8 <= bottom);
        }
        assert_eq!(TERMINAL_LEFT * 2 + TERMINAL_COLUMNS as u32 * CHAR_WIDTH * TEXT_SMALL, WIDTH);
        // The bottom row of keys fills the width.
        let ui = Ui { page: Page::Console, ..Ui::default() };
        let enter = ui.buttons().into_iter().find(|button| button.press == Press::Enter).unwrap().area;
        assert_eq!((enter.x + enter.width, enter.y + enter.height), (WIDTH, HEIGHT));
    }

    #[test]
    fn keyboards_have_digits_and_a_one_key_shift() {
        for page in [Page::Keyboard, Page::Console] {
            let mut ui = Ui { page, ..Ui::default() };
            assert!(ui.buttons().iter().any(|button| button.press == Press::Key('7')), "{page:?}");
            let mut sent = Vec::new();
            tap_button(&mut ui, Press::Shift);
            assert_eq!(ui.layer, Layer::Upper);
            for key in "Ab1".chars() {
                sent.extend(input(tap_button(&mut ui, Press::Key(key))));
            }
            let typed = if page == Page::Console { String::from_utf8(sent).unwrap() } else { ui.typed.clone() };
            assert_eq!(typed, "Ab1", "{page:?}");
            // One symbol layer, and SHIFT is not on it.
            tap_button(&mut ui, Press::SwitchSymbols);
            assert!(ui.buttons().iter().all(|button| button.press != Press::Shift));
            tap_button(&mut ui, Press::SwitchSymbols);
            assert_eq!(ui.layer, Layer::Lower);
        }
        // The console's bottom row types a path without leaving the letters.
        let mut ui = Ui { page: Page::Console, ..Ui::default() };
        let mut sent = Vec::new();
        for character in "ls /data/j2-x.log".chars() {
            assert_eq!(ui.layer, Layer::Lower);
            sent.extend(input(tap_button(&mut ui, Press::Key(character))));
        }
        assert_eq!(sent, b"ls /data/j2-x.log");
    }

    #[test]
    fn the_level_reads_the_sensor_only_while_it_shows() {
        let mut ui = Ui::default();
        assert!(matches!(tap_button(&mut ui, Press::OpenLevel), Some(Request::Level(true))));
        assert_eq!(ui.page, Page::Level);
        ui.set_reading(Reading { x: 0.0, y: 0.0, z: 1.0 });
        assert!(ui.level().is_some());
        assert!(matches!(ui.key(158), Some(Request::Level(false))));
        assert_eq!(ui.page, Page::Home);
        assert!(ui.reading.is_none());
    }

    #[test]
    fn zero_takes_the_level_shown_and_clear_forgets_it() {
        let mut ui = Ui::default();
        tap_button(&mut ui, Press::OpenLevel);
        // Nothing read yet: there is nothing to take.
        tap_button(&mut ui, Press::ZeroLevel);
        assert!(ui.zero.is_none());
        ui.set_reading(Reading { x: 0.05, y: 0.0, z: 1.0 });
        tap_button(&mut ui, Press::ZeroLevel);
        let Some(Level::Flat { x, .. }) = ui.level() else { panic!() };
        assert!(x.abs() < 0.01);
        assert!(ui.buttons().iter().any(|button| button.label == "CLEAR"));
        tap_button(&mut ui, Press::ZeroLevel);
        assert!(ui.zero.is_none());
    }
}
