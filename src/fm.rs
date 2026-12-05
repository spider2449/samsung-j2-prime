//! The FM radio: MediaTek's tuner in the combo chip, through `/dev/fm`, and its
//! sound, which reaches the codec over I2S without passing through this process.
//!
//! The ioctls and structures are MediaTek's (`drivers/misc/mediatek/fmradio/inc/
//! fm_ioctl.h` and `fm_main.h` in a public 3.18 MT6735 kernel tree). Each takes a
//! pointer; the request numbers encode a 4-byte size, the pointer's. Stock Android
//! powered up at 87.5 MHz, unmuted, then tuned. For sound it set `Audio FM I2S
//! Volume`, opened PCM 21 (`FM_I2S_Playback`) and only prepared it: preparing routes
//! the I2S input to the output, with no samples written. Then the amplifiers.
//! The headset cable is the antenna.
//!
//! Frequencies are in units of 10 kHz, as the driver takes them: 8750 is 87.5 MHz.

pub const LOWEST: u16 = 8750;
pub const HIGHEST: u16 = 10800;
/// 100 kHz between channels, as in Europe and Asia.
pub const STEP: u16 = 10;

const fn request(number: u8) -> u32 {
    (3 << 30) | (4 << 16) | (0xF5 << 8) | number as u32
}
pub const POWERUP: u32 = request(0);
pub const POWERDOWN: u32 = request(1);
pub const TUNE: u32 = request(2);
pub const MUTE: u32 = request(6);
pub const GET_RSSI: u32 = request(7);
pub const GET_CHIP_ID: u32 = request(10);
/// Tunes quietly and says whether a station is there: Android's FM app scans with it.
/// The old SEEK request (3) is refused with EPERM.
pub const SOFT_MUTE_TUNE: u32 = request(63);

/// `struct fm_tune_parm`: error, band, channel spacing, high/low side injection,
/// then the frequency.
pub fn tune_parm(frequency: u16) -> [u8; 6] {
    // Band 1 is 87.5 to 108 MHz; spacing 1 is 100 kHz; hilo 0 is automatic.
    let [low, high] = frequency.to_ne_bytes();
    [0, 1, 1, 0, low, high]
}

/// `struct fm_softmute_tune_t`: the RSSI (out), the frequency, two bytes of
/// padding, and whether a station is there (out, `fm_bool`, an enum: 4 bytes).
pub fn softmute_parm(frequency: u16) -> [u8; 12] {
    let mut raw = [0u8; 12];
    raw[4..6].copy_from_slice(&frequency.to_ne_bytes());
    raw
}

/// The RSSI and the verdict of a returned soft-mute tune.
pub fn softmute_result(raw: &[u8; 12]) -> (i32, bool) {
    (i32::from_ne_bytes([raw[0], raw[1], raw[2], raw[3]]), raw[8..12] != [0; 4])
}

/// A frequency as people write it: 8750 is "87.5 MHz".
pub fn megahertz(frequency: u16) -> String {
    format!("{}.{} MHz", frequency / 100, frequency % 100 / 10)
}

/// Parses "87.5" or "8750" into the driver's units, within the band.
pub fn parse_frequency(text: &str) -> Option<u16> {
    let value = if text.contains('.') {
        (text.parse::<f32>().ok()? * 100.0).round() as u32
    } else {
        text.parse::<u32>().ok().map(|value| if value < 1000 { value * 100 } else { value })?
    };
    let value = u16::try_from(value).ok()?;
    (LOWEST..=HIGHEST).contains(&value).then_some(value - (value - LOWEST) % STEP)
}

/// The next channel up or down, wrapping at the ends of the band.
pub fn step(frequency: u16, up: bool) -> u16 {
    match (up, frequency) {
        (true, f) if f + STEP > HIGHEST => LOWEST,
        (true, f) => f + STEP,
        (false, f) if f < LOWEST + STEP => HIGHEST,
        (false, f) => f - STEP,
    }
}

/// `Audio FM I2S Volume` for a volume: 0x10000 is unity; Android used 0x79fd.
pub fn i2s_volume(volume: u8) -> u32 {
    (crate::audio::scale(volume) * 65536.0) as u32
}

/// What the radio is doing, for the console and the panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// The frequency, while on.
    pub frequency: Option<u16>,
    pub rssi: Option<i32>,
    pub output: Option<crate::audio::Output>,
}

impl Status {
    pub fn text(&self) -> String {
        match (self.frequency, self.output) {
            (Some(frequency), Some(output)) => {
                let signal = self.rssi.map_or_else(String::new, |rssi| format!(", signal {rssi} dBm"));
                format!("FM {} on the {}{signal}", megahertz(frequency), output.name())
            }
            _ => "FM off".to_string(),
        }
    }
}

/// A radio command from the console or the panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    Status,
    /// On at the frequency given, or the last one.
    On(Option<u16>),
    Off,
    Tune(u16),
    /// One channel up or down.
    Step(bool),
    /// To the next station up or down.
    Seek(bool),
    Output(crate::audio::Output),
    Volume(u8),
}

pub const USAGE: &str = "usage: fm [on [MHZ] | off | tune MHZ | seek up|down | output speaker|headset]";

/// Parses the words after `fm`.
pub fn parse_command(words: &[&str]) -> Option<Command> {
    use crate::audio::Output;
    Some(match words {
        [] => Command::Status,
        ["on"] => Command::On(None),
        ["on", frequency] => Command::On(Some(parse_frequency(frequency)?)),
        ["off"] => Command::Off,
        ["tune", frequency] => Command::Tune(parse_frequency(frequency)?),
        ["seek", "up"] => Command::Seek(true),
        ["seek", "down"] => Command::Seek(false),
        ["output", "speaker"] => Command::Output(Output::Speaker),
        ["output", "headset"] => Command::Output(Output::Headset),
        _ => return None,
    })
}

#[cfg(target_os = "linux")]
pub use device::*;

#[cfg(target_os = "linux")]
mod device {
    use super::*;
    use crate::audio::Output;
    use std::fs::{self, File, OpenOptions};
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::raw::{c_int, c_void};

    extern "C" {
        fn ioctl(fd: c_int, request: c_int, ...) -> c_int;
    }

    const NODE: &str = "/dev/fm";
    const MAJOR: u32 = 225;

    /// The powered tuner. Dropping it powers it down.
    pub struct Tuner {
        file: File,
        frequency: u16,
    }

    fn call(file: &File, request: u32, argument: *mut c_void) -> io::Result<()> {
        // SAFETY: each caller passes a buffer of the structure the request takes.
        if unsafe { ioctl(file.as_raw_fd(), request as c_int, argument) } < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    impl Tuner {
        /// Powers the tuner up on `frequency` and unmutes it.
        pub fn start(frequency: u16) -> io::Result<Self> {
            if fs::metadata(NODE).is_err() {
                crate::pid1::make_device(NODE, crate::pid1::S_IFCHR | 0o600, MAJOR, 0)?;
            }
            let file = OpenOptions::new().read(true).write(true).open(NODE)?;
            let mut chip = 0u16;
            call(&file, GET_CHIP_ID, (&mut chip as *mut u16).cast())?;
            let mut parm = tune_parm(frequency);
            call(&file, POWERUP, parm.as_mut_ptr().cast()).map_err(|err| io::Error::new(err.kind(), format!("power up: {err}")))?;
            let mut tuner = Tuner { file, frequency };
            tuner.mute(false)?;
            tuner.tune(frequency)?;
            crate::pid1::log(&format!("fm: chip {chip:#x} on, {}", megahertz(frequency)));
            Ok(tuner)
        }

        pub fn frequency(&self) -> u16 {
            self.frequency
        }

        pub fn mute(&mut self, mute: bool) -> io::Result<()> {
            let mut value = u32::from(mute);
            call(&self.file, MUTE, (&mut value as *mut u32).cast())
        }

        pub fn tune(&mut self, frequency: u16) -> io::Result<()> {
            let mut parm = tune_parm(frequency);
            call(&self.file, TUNE, parm.as_mut_ptr().cast())?;
            self.frequency = frequency;
            Ok(())
        }

        /// Seeks to the next station up or down, around the band once, and tunes to
        /// it. Stays put, and returns `None`, when there is none.
        pub fn seek(&mut self, up: bool) -> io::Result<Option<u16>> {
            let mut candidate = self.frequency;
            for _ in 0..(HIGHEST - LOWEST) / STEP {
                candidate = step(candidate, up);
                let mut parm = softmute_parm(candidate);
                call(&self.file, SOFT_MUTE_TUNE, parm.as_mut_ptr().cast())?;
                if softmute_result(&parm).1 {
                    self.tune(candidate)?;
                    return Ok(Some(candidate));
                }
            }
            self.tune(self.frequency)?;
            Ok(None)
        }

        /// Signal strength in dBm.
        pub fn rssi(&self) -> io::Result<i32> {
            let mut value = 0i32;
            call(&self.file, GET_RSSI, (&mut value as *mut i32).cast())?;
            Ok(value)
        }
    }

    impl Drop for Tuner {
        fn drop(&mut self) {
            let mut kind = 0i32;
            if let Err(err) = call(&self.file, POWERDOWN, (&mut kind as *mut i32).cast()) {
                crate::pid1::log(&format!("fm: power down failed: {err}"));
            }
        }
    }

    /// The radio while it is on: the tuner and its sound.
    struct Radio {
        tuner: Tuner,
        sound: Sound,
        output: Output,
    }

    static RADIO: std::sync::Mutex<Option<Radio>> = std::sync::Mutex::new(None);
    /// The last frequency, kept for the next start while the init runs.
    static LAST: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(LOWEST);

    /// Runs a radio command. `volume` and `output` are for a start: the volume
    /// now, and where sound goes when no output was chosen.
    pub fn command(command: Command, volume: u8, output: Output) -> io::Result<Status> {
        use std::sync::atomic::Ordering;
        let mut radio = RADIO.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match command {
            Command::Status => {}
            Command::On(frequency) => {
                let frequency = frequency.unwrap_or(LAST.load(Ordering::Relaxed));
                if let Some(on) = radio.as_mut() {
                    on.tuner.tune(frequency)?;
                } else {
                    let tuner = Tuner::start(frequency)?;
                    let sound = Sound::start(output, volume)?;
                    *radio = Some(Radio { tuner, sound, output });
                }
            }
            Command::Off => {
                if let Some(off) = radio.take() {
                    // Sound off first, so the tuner's power down is not heard.
                    drop(off.sound);
                    drop(off.tuner);
                    crate::pid1::log("fm: off");
                }
            }
            Command::Tune(frequency) => on(&mut radio)?.tuner.tune(frequency)?,
            Command::Step(up) => {
                let tuner = &mut on(&mut radio)?.tuner;
                tuner.tune(step(tuner.frequency(), up))?;
            }
            Command::Seek(up) => {
                on(&mut radio)?.tuner.seek(up)?;
            }
            Command::Output(output) => {
                let on = on(&mut radio)?;
                if on.output != output {
                    // One route at a time: the old one is closed first.
                    on.sound = Sound::silent();
                    on.sound = Sound::start(output, volume)?;
                    on.output = output;
                }
            }
            Command::Volume(volume) => {
                if let Some(on) = radio.as_ref() {
                    on.sound.set_volume(volume)?;
                }
            }
        }
        Ok(match radio.as_ref() {
            Some(on) => {
                LAST.store(on.tuner.frequency(), Ordering::Relaxed);
                Status { frequency: Some(on.tuner.frequency()), rssi: on.tuner.rssi().ok(), output: Some(on.output) }
            }
            None => Status::default(),
        })
    }

    fn on(radio: &mut Option<Radio>) -> io::Result<&mut Radio> {
        radio.as_mut().ok_or_else(|| io::Error::other("the radio is off: fm on"))
    }

    /// The radio's sound on an output, which plays while this lives.
    pub struct Sound(Option<crate::audio::Route>);

    impl Sound {
        pub fn start(output: Output, volume: u8) -> io::Result<Self> {
            crate::audio::Route::start(output, &[("Audio FM I2S Volume", i2s_volume(volume))], crate::audio::FM_DEVICE)
                .map(|route| Sound(Some(route)))
        }

        /// No sound, to stand in while an output changes.
        fn silent() -> Self {
            Sound(None)
        }

        pub fn set_volume(&self, volume: u8) -> io::Result<()> {
            match &self.0 {
                Some(route) => route.set("Audio FM I2S Volume", i2s_volume(volume)),
                None => Ok(()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_numbers_match_the_driver_log() {
        // As Android's FM service logged them: cmd(0xc004f50a) and cmd(0xc004f500).
        assert_eq!(GET_CHIP_ID, 0xC004_F50A);
        assert_eq!(POWERUP, 0xC004_F500);
        assert_eq!(MUTE, 0xC004_F506);
        assert_eq!(TUNE, 0xC004_F502);
    }

    #[test]
    fn structures_hold_the_frequency() {
        assert_eq!(tune_parm(8750), [0, 1, 1, 0, 0x2e, 0x22]);
        assert_eq!(softmute_parm(10000)[4..6], 10000u16.to_ne_bytes());
        let mut answer = softmute_parm(9800);
        answer[..4].copy_from_slice(&(-80i32).to_ne_bytes());
        answer[8] = 1;
        assert_eq!(softmute_result(&answer), (-80, true));
        assert_eq!(SOFT_MUTE_TUNE, 0xC004_F53F);
    }

    #[test]
    fn frequencies_parse_and_print() {
        assert_eq!(parse_frequency("87.5"), Some(8750));
        assert_eq!(parse_frequency("100.3"), Some(10030));
        assert_eq!(parse_frequency("98"), Some(9800));
        assert_eq!(parse_frequency("10170"), Some(10170));
        // Off the 100 kHz grid: down to a channel.
        assert_eq!(parse_frequency("100.35"), Some(10030));
        assert_eq!(parse_frequency("120"), None);
        assert_eq!(parse_frequency("x"), None);
        assert_eq!(megahertz(8750), "87.5 MHz");
        assert_eq!(megahertz(10170), "101.7 MHz");
    }

    #[test]
    fn parses_commands() {
        use crate::audio::Output;
        assert_eq!(parse_command(&[]), Some(Command::Status));
        assert_eq!(parse_command(&["on", "98.9"]), Some(Command::On(Some(9890))));
        assert_eq!(parse_command(&["tune", "200"]), None);
        assert_eq!(parse_command(&["seek", "down"]), Some(Command::Seek(false)));
        assert_eq!(parse_command(&["output", "headset"]), Some(Command::Output(Output::Headset)));
        assert_eq!(parse_command(&["output", "earpiece"]), None);
    }

    #[test]
    fn status_text() {
        assert_eq!(Status::default().text(), "FM off");
        let on = Status { frequency: Some(9890), rssi: Some(-71), output: Some(crate::audio::Output::Headset) };
        assert_eq!(on.text(), "FM 98.9 MHz on the headset, signal -71 dBm");
    }

    #[test]
    fn steps_wrap_around_the_band() {
        assert_eq!(step(8750, true), 8760);
        assert_eq!(step(10800, true), 8750);
        assert_eq!(step(8750, false), 10800);
    }

    #[test]
    fn volume_scales_the_i2s_gain() {
        assert_eq!(i2s_volume(10), 65536);
        assert_eq!(i2s_volume(0), 0);
        assert!(i2s_volume(4) < 65536 / 4);
    }
}
