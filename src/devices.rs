//! The small parts: the vibrator, the torch, the proximity sensor, the keys besides
//! power, the headset jack and the microSD card.
//!
//! - Vibrator: Samsung's `sec_vib` as `timed_output`; writing milliseconds runs it.
//! - Torch: the S2MU005 drives an LED beside each camera. Writing 0 to the LED
//!   class's `brightness` does not turn one off (`S2MU005_TORCH_LED` is the front
//!   one), so this uses Samsung's camera nodes, as Android's torch does:
//!   `rear_flash` takes 1003 for on, `front_flash` takes 1; both take 0 for off.
//! - Proximity: a Sharp GP2AP070S. `raw_data` reads the reflected light while the
//!   input device is enabled; the driver calls it near from `thresh_high` up.
//! - microSD: card detect makes `mmcblk1` appear and go; the card is mounted on
//!   /mnt/sdcard, and in Alpine's tree as well.
//!
//! The pure parts run on the host in unit tests.

/// A key's name for the panel, for the keys this phone has.
pub fn key_name(code: u16) -> Option<&'static str> {
    Some(match code {
        102 | 172 => "HOME",
        114 => "VOLUME DOWN",
        115 => "VOLUME UP",
        116 => "POWER",
        // The touch keys beside home, which the touch screen reports. Samsung's
        // kernel calls the left one KEY_RECENT.
        158 => "BACK",
        254 => "RECENT",
        // The headset's button, and the keys a headset with three may send.
        226 | 164 => "HEADSET BUTTON",
        163 => "HEADSET NEXT",
        165 => "HEADSET PREVIOUS",
        _ => return None,
    })
}

/// What the volume and home keys do, apart from showing on the devices page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    VolumeUp,
    VolumeDown,
    Home,
    /// The touch key right of home: what the page's BACK or CANCEL did.
    Back,
    /// The touch key left of home: the page used before this one.
    Recent,
    /// Shown only.
    Other,
}

pub fn key_action(code: u16) -> KeyAction {
    match code {
        115 => KeyAction::VolumeUp,
        114 => KeyAction::VolumeDown,
        102 | 172 => KeyAction::Home,
        158 => KeyAction::Back,
        254 => KeyAction::Recent,
        _ => KeyAction::Other,
    }
}

/// The headset jack's `h2w` switch state as text.
pub fn headset_text(state: Option<u32>) -> &'static str {
    match state {
        None => "none",
        Some(1) => "in, with microphone",
        Some(2) => "in, no microphone",
        Some(_) => "in",
    }
}

/// The microSD card as the panel shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Card {
    #[default]
    None,
    /// Mounted with this file system, its size and free space in bytes.
    Mounted { fs: &'static str, size: u64, free: u64 },
    /// Present but not mounted, and why.
    Failed(String),
}

impl Card {
    pub fn text(&self) -> String {
        match self {
            Card::None => "none".to_string(),
            Card::Mounted { fs, size, free } => format!("{} {fs}, {} free", gigabytes(*size), gigabytes(*free)),
            Card::Failed(why) => format!("not mounted: {why}"),
        }
    }
}

fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

/// What the devices page shows, read a few times a second while it is open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// The raw proximity reading and whether it counts as near.
    pub proximity: Option<(u32, bool)>,
    pub headset: Option<u32>,
    pub card: Card,
}

/// Parses the proximity sensor's `raw_data`, a number, and decides near from the
/// driver's high threshold.
pub fn proximity(raw: &str, threshold: u32) -> Option<(u32, bool)> {
    let value: u32 = raw.trim().parse().ok()?;
    Some((value, value >= threshold))
}

/// A console command for the hardware in this module and in src/audio.rs.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Vibrate(u32),
    /// Turns the LED beside the rear or the front camera on (and the other off),
    /// or off.
    Torch { front: bool, on: bool },
    Proximity,
    /// Plays a chime, or a WAV file, on an output at a volume.
    Play { output: crate::audio::Output, volume: u8, file: Option<String> },
    /// Records seconds from the phone's or the headset's microphone to a WAV file.
    Record { seconds: u32, path: String, headset: bool },
    Card,
}

pub const USAGE: &str = "vibrate MS            run the vibrator, up to 5000 ms
  torch [front] on|off  the LED beside the rear (or front) camera
  proximity             one proximity reading
  sound [OUTPUT [VOLUME [FILE.wav]]]
                        play a chime, or a 16-bit 48 kHz WAV file;
                        OUTPUT speaker, earpiece or headset, VOLUME 0-10
                        (4 if not given)
  record SECONDS NEW_FILE [headset]
                        record the microphone to a WAV file, 1-60 s
  sdcard                the microSD card's state";

/// Parses a hardware command, or returns its usage line.
pub fn parse_command(command: &str, rest: &str) -> Option<Result<Command, &'static str>> {
    use crate::audio::{Output, VOLUME_STEPS};
    let words: Vec<&str> = rest.split_whitespace().collect();
    Some(match (command, words.as_slice()) {
        ("vibrate", [ms]) => match ms.parse() {
            Ok(ms @ 1..=5000) => Ok(Command::Vibrate(ms)),
            _ => Err("usage: vibrate MS, 1 to 5000"),
        },
        ("vibrate", _) => Err("usage: vibrate MS, 1 to 5000"),
        ("torch", ["on"]) => Ok(Command::Torch { front: false, on: true }),
        ("torch", ["off"]) => Ok(Command::Torch { front: false, on: false }),
        ("torch", ["front", "on"]) => Ok(Command::Torch { front: true, on: true }),
        ("torch", ["front", "off"]) => Ok(Command::Torch { front: true, on: false }),
        ("torch", _) => Err("usage: torch [front] on|off"),
        ("proximity", []) => Ok(Command::Proximity),
        ("sdcard", []) => Ok(Command::Card),
        ("sound", words) if words.len() <= 3 => {
            let output = words.first().map_or(Some(Output::Speaker), |word| Output::parse(word));
            let volume = words.get(1).map_or(Some(crate::audio::DEFAULT_VOLUME), |word| word.parse().ok().filter(|&v| v <= VOLUME_STEPS));
            match (output, volume) {
                (Some(output), Some(volume)) => Ok(Command::Play { output, volume, file: words.get(2).map(|f| f.to_string()) }),
                _ => Err("usage: sound [speaker|earpiece|headset [VOLUME 0-10 [FILE.wav]]]"),
            }
        }
        ("sound", _) => Err("usage: sound [speaker|earpiece|headset [VOLUME 0-10 [FILE.wav]]]"),
        ("record", [seconds, path, rest @ ..]) if rest.is_empty() || rest == ["headset"] => match seconds.parse() {
            Ok(seconds @ 1..=60) => Ok(Command::Record { seconds, path: path.to_string(), headset: !rest.is_empty() }),
            _ => Err("usage: record SECONDS NEW_FILE [headset], 1 to 60 s"),
        },
        ("record", _) => Err("usage: record SECONDS NEW_FILE [headset], 1 to 60 s"),
        _ => return None,
    })
}

/// The file systems tried on a card, in order, with their mount options.
pub const CARD_FILESYSTEMS: &[(&str, &str)] =
    &[("vfat", "utf8,flush,umask=0022"), ("vfat", ""), ("exfat", ""), ("sdfat", ""), ("ext4", "")];

#[cfg(target_os = "linux")]
pub use device::*;

#[cfg(target_os = "linux")]
mod device {
    use super::*;
    use crate::pid1::{cstring, log};
    use std::fs;
    use std::io;
    use std::os::raw::{c_char, c_int, c_ulong, c_void};
    use std::path::Path;
    use std::sync::Mutex;
    use std::thread;
    use std::time::Duration;

    extern "C" {
        fn mount(source: *const c_char, target: *const c_char, fstype: *const c_char, flags: c_ulong, data: *const c_void) -> c_int;
        fn umount2(target: *const c_char, flags: c_int) -> c_int;
        fn statvfs(path: *const c_char, buffer: *mut c_void) -> c_int;
    }

    const VIBRATOR: &str = "/sys/class/timed_output/vibrator/enable";
    const REAR_TORCH: &str = "/sys/class/camera/flash/rear_flash";
    const FRONT_TORCH: &str = "/sys/class/camera/flash/front_flash";
    const PROXIMITY_INPUT: &str = "proximity_sensor";
    const PROXIMITY_DIR: &str = "/sys/class/sensors/proximity_sensor";
    const HEADSET_SWITCH: &str = "/sys/class/switch/h2w/state";
    const CARD_BLOCK: &str = "/sys/block/mmcblk1";
    const CARD_NODE: &str = "/dev/mmcblk1-card";
    pub const CARD_DIR: &str = "/mnt/sdcard";
    /// The same card inside Alpine, when Alpine is installed.
    const CARD_ALPINE_DIR: &str = "/data/alpine/mnt/sdcard";
    const CARD_CHECK: Duration = Duration::from_secs(2);
    const MS_BIND: c_ulong = 4096;
    const MS_NOATIME: c_ulong = 1024;
    const MNT_DETACH: c_int = 2;

    static CARD: Mutex<Card> = Mutex::new(Card::None);

    pub fn vibrate(milliseconds: u32) -> io::Result<()> {
        fs::write(VIBRATOR, milliseconds.to_string())
    }

    pub fn set_torch(front: bool, on: bool) -> io::Result<()> {
        if on {
            set_torch(!front, false)?;
        }
        match (front, on) {
            (false, true) => fs::write(REAR_TORCH, "1003"),
            (true, true) => fs::write(FRONT_TORCH, "1"),
            (false, false) => fs::write(REAR_TORCH, "0"),
            (true, false) => fs::write(FRONT_TORCH, "0"),
        }
    }

    /// The camera flash: the rear LED in the driver's factory mode, about four times
    /// as bright as the torch (the driver logs brightness 9 of 31 against 2), or the
    /// front LED, which has one level.
    pub fn set_flash(front: bool, on: bool) -> io::Result<()> {
        if on {
            set_torch(!front, false)?;
        }
        match (front, on) {
            (false, true) => fs::write(REAR_TORCH, "100"),
            (true, true) => fs::write(FRONT_TORCH, "1"),
            (false, false) => fs::write(REAR_TORCH, "0"),
            (true, false) => fs::write(FRONT_TORCH, "0"),
        }
    }

    pub fn set_proximity(on: bool) -> io::Result<()> {
        let input = crate::pid1::find_input_dir(PROXIMITY_INPUT)?;
        fs::write(input.join("enable"), if on { "1" } else { "0" })
    }

    pub fn read_proximity() -> Option<(u32, bool)> {
        let threshold = fs::read_to_string(format!("{PROXIMITY_DIR}/thresh_high")).ok()?.trim().parse().ok()?;
        proximity(&fs::read_to_string(format!("{PROXIMITY_DIR}/raw_data")).ok()?, threshold)
    }

    pub fn headset() -> Option<u32> {
        fs::read_to_string(HEADSET_SWITCH).ok()?.trim().parse().ok().filter(|&state| state != 0)
    }

    pub fn card() -> Card {
        CARD.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
    }

    pub fn snapshot(proximity_on: bool) -> Snapshot {
        Snapshot { proximity: if proximity_on { read_proximity() } else { None }, headset: headset(), card: card() }
    }

    /// Watches the card slot: mounts a card that comes and unmounts one that goes.
    pub fn card_service() {
        let mut present = false;
        loop {
            let now = Path::new(CARD_BLOCK).exists();
            if now != present {
                present = now;
                let state = if now { mount_card() } else { unmount_card() };
                log(&format!("sdcard: {}", state.text()));
                *CARD.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
            } else if let Card::Mounted { fs, size, .. } = card() {
                // Free space changes as files are written.
                if let Some(free) = free_space(CARD_DIR) {
                    *CARD.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Card::Mounted { fs, size, free };
                }
            }
            thread::sleep(CARD_CHECK);
        }
    }

    /// The card's first partition, or the whole card when it has none.
    fn card_device() -> io::Result<(u32, u32)> {
        let partition = format!("{CARD_BLOCK}/mmcblk1p1/dev");
        let dev = fs::read_to_string(&partition).or_else(|_| fs::read_to_string(format!("{CARD_BLOCK}/dev")))?;
        crate::usb::parse_dev(&dev).ok_or_else(|| io::Error::other(format!("bad device number: {dev}")))
    }

    fn mount_card() -> Card {
        let result = (|| {
            // The block device can take a moment to show its partitions.
            thread::sleep(Duration::from_millis(500));
            let (major, minor) = card_device()?;
            let _ = fs::remove_file(CARD_NODE);
            crate::pid1::make_device(CARD_NODE, crate::pid1::S_IFBLK | 0o600, major, minor)?;
            fs::create_dir_all(CARD_DIR)?;
            let mut last = io::Error::other("no file system tried");
            for &(fstype, options) in CARD_FILESYSTEMS {
                match mount_one(CARD_NODE, CARD_DIR, fstype, MS_NOATIME, options) {
                    Ok(()) => return Ok(fstype),
                    Err(err) => last = err,
                }
            }
            Err(io::Error::other(format!("no file system mounted: {last}")))
        })();
        match result {
            Ok(fstype) => {
                if Path::new(crate::alpine::ROOT).join("bin").exists() {
                    let bound = fs::create_dir_all(CARD_ALPINE_DIR).and_then(|()| mount_one(CARD_DIR, CARD_ALPINE_DIR, "", MS_BIND, ""));
                    if let Err(err) = bound {
                        log(&format!("sdcard: not shown in Alpine: {err}"));
                    }
                }
                let size = fs::read_to_string(format!("{CARD_BLOCK}/size"))
                    .ok()
                    .and_then(|text| text.trim().parse::<u64>().ok())
                    .map_or(0, |sectors| sectors * 512);
                Card::Mounted { fs: fstype, size, free: free_space(CARD_DIR).unwrap_or(0) }
            }
            Err(err) => Card::Failed(err.to_string()),
        }
    }

    /// Detaches the mounts at once: the card is already gone.
    fn unmount_card() -> Card {
        for target in [CARD_ALPINE_DIR, CARD_DIR] {
            if let Ok(path) = cstring(target) {
                // SAFETY: `path` is a valid NUL-terminated string.
                unsafe { umount2(path.as_ptr(), MNT_DETACH) };
            }
        }
        let _ = fs::remove_file(CARD_NODE);
        Card::None
    }

    /// Mounts an ext4 partition read-write.
    pub(crate) fn mount_ext4(source: &str, target: &str, flags: u64) -> io::Result<()> {
        mount_one(source, target, "ext4", flags as c_ulong, "")
    }

    fn mount_one(source: &str, target: &str, fstype: &str, flags: c_ulong, options: &str) -> io::Result<()> {
        let source = cstring(source)?;
        let target = cstring(target)?;
        let fstype = cstring(fstype)?;
        let options = cstring(options)?;
        // SAFETY: all pointers are valid NUL-terminated strings for the call.
        let result = unsafe { mount(source.as_ptr(), target.as_ptr(), fstype.as_ptr(), flags, options.as_ptr().cast()) };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// Free bytes, from musl's 32-bit `struct statvfs`: block size and fragment size
    /// as 32-bit words, then 64-bit block counts, free blocks first.
    fn free_space(path: &str) -> Option<u64> {
        let path = cstring(path).ok()?;
        let mut buffer = [0u64; 16];
        // SAFETY: the buffer is larger than musl's struct statvfs.
        if unsafe { statvfs(path.as_ptr(), buffer.as_mut_ptr().cast()) } != 0 {
            return None;
        }
        let fragment = buffer[0] >> 32;
        // f_blocks, f_bfree, f_bavail: the last is what a user can use.
        Some(buffer[3] * fragment)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_phone_keys() {
        assert_eq!(key_name(115), Some("VOLUME UP"));
        assert_eq!(key_name(172), Some("HOME"));
        assert_eq!(key_name(30), None);
        assert_eq!(key_action(114), KeyAction::VolumeDown);
        assert_eq!(key_action(102), KeyAction::Home);
        assert_eq!(key_action(158), KeyAction::Back);
        assert_eq!(key_action(254), KeyAction::Recent);
        assert_eq!(key_action(226), KeyAction::Other);
    }

    #[test]
    fn proximity_is_near_from_the_threshold() {
        assert_eq!(proximity("8\n", 110), Some((8, false)));
        assert_eq!(proximity("110", 110), Some((110, true)));
        assert_eq!(proximity("x", 110), None);
    }

    #[test]
    fn parses_commands() {
        use crate::audio::Output;
        assert_eq!(parse_command("vibrate", "300"), Some(Ok(Command::Vibrate(300))));
        assert!(parse_command("vibrate", "0").unwrap().is_err());
        assert!(parse_command("vibrate", "9000").unwrap().is_err());
        assert_eq!(parse_command("torch", "off"), Some(Ok(Command::Torch { front: false, on: false })));
        assert_eq!(parse_command("torch", "front on"), Some(Ok(Command::Torch { front: true, on: true })));
        assert_eq!(parse_command("sound", ""), Some(Ok(Command::Play { output: Output::Speaker, volume: 4, file: None })));
        assert_eq!(
            parse_command("sound", "headset 3 /data/a.wav"),
            Some(Ok(Command::Play { output: Output::Headset, volume: 3, file: Some("/data/a.wav".into()) }))
        );
        assert!(parse_command("sound", "speaker 11").unwrap().is_err());
        assert!(parse_command("sound", "radio").unwrap().is_err());
        assert_eq!(
            parse_command("record", "5 /data/r.wav headset"),
            Some(Ok(Command::Record { seconds: 5, path: "/data/r.wav".into(), headset: true }))
        );
        assert!(parse_command("record", "5").unwrap().is_err());
        assert_eq!(parse_command("ls", "/"), None);
    }

    #[test]
    fn card_text() {
        assert_eq!(Card::None.text(), "none");
        let card = Card::Mounted { fs: "vfat", size: 31_914_983_424, free: 12_100_000_000 };
        assert_eq!(card.text(), "31.9 GB vfat, 12.1 GB free");
        assert_eq!(headset_text(Some(1)), "in, with microphone");
    }
}
