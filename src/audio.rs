//! Sound: the speaker, the earpiece, the headset and the microphones, through the
//! kernel's ALSA devices directly, without alsa-lib.
//!
//! Settings come from stock Android's mixer, captured in each use (see README,
//! Hardware capture). Lessons from amazing-a32-os, whose MediaTek driver is the same
//! kind: an amplifier switched on before playback runs stays silent, so it is
//! switched on after the first write; and the capture driver can panic the kernel
//! when its buffer is larger than the 32 KiB it maps, or when it is mapped at all.
//! So capture uses read calls and a 16 KiB buffer, and the device nodes exist only
//! while this module uses them, so that no other program opens them.
//!
//! The pure parts (mixer settings, tones, WAV files, levels) run on the host in tests.

/// Playback on `I2S0DL1_PLayback`, which stock Android uses for every output.
pub const PLAYBACK_DEVICE: u32 = 8;
/// `FM_I2S_Playback`: prepared, it carries the FM tuner's I2S input to the outputs.
pub const FM_DEVICE: u32 = 21;
/// Capture on `MultiMedia1_Capture`.
pub const CAPTURE_DEVICE: u32 = 1;
pub const RATE: u32 = 48000;
const CHANNELS: usize = 2;
const PERIOD_FRAMES: u32 = 1024;
/// 4096 stereo 16-bit frames: 16 KiB for playback and for capture.
const BUFFER_FRAMES: u32 = 4096;
/// The highest volume step.
pub const VOLUME_STEPS: u8 = 10;
/// The volume at start, and for console sounds without one: 18 dB under the loudest.
pub const DEFAULT_VOLUME: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Speaker,
    /// The receiver at the top, for calls.
    Earpiece,
    Headset,
}

impl Output {
    pub fn name(self) -> &'static str {
        match self {
            Output::Speaker => "speaker",
            Output::Earpiece => "earpiece",
            Output::Headset => "headset",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Output::Speaker, Output::Earpiece, Output::Headset].into_iter().find(|output| output.name() == text)
    }

    /// Gain settings: stock Android's, the speaker's 14 dB and the headset's 0 dB,
    /// or muted at volume 0. The hardware's own steps span only 9 dB, too little to
    /// hear between volumes, so the volume scales the samples instead (see `scale`).
    pub fn gain(self, volume: u8) -> Vec<(&'static str, u32)> {
        // Item 12 is 14 dB and item 0 mutes; item 8 is 0 dB and item 19 is -40 dB.
        let speaker = if volume == 0 { 0 } else { 12 };
        let line = if volume == 0 { 19 } else { 8 };
        match self {
            Output::Speaker => vec![("Audio_Speaker_PGA_gain", speaker)],
            Output::Earpiece => vec![("Handset_PGA_GAIN", line)],
            Output::Headset => vec![("Headset_PGAL_GAIN", line), ("Headset_PGAR_GAIN", line)],
        }
    }

    /// The amplifier switches, turned on (1) once playback runs and off (0) after.
    pub fn amplifiers(self) -> &'static [&'static str] {
        match self {
            Output::Speaker => &["Speaker_Amp_Switch"],
            Output::Earpiece => &["Voice_Amp_Switch"],
            Output::Headset => &["Audio_Amp_L_Switch", "Audio_Amp_R_Switch"],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// The phone's own microphone, at the bottom.
    Main,
    /// The headset's microphone.
    Headset,
}

impl Input {
    pub fn name(self) -> &'static str {
        match self {
            Input::Main => "microphone",
            Input::Headset => "headset microphone",
        }
    }

    /// Settings in order, before capture starts, as stock Android had them.
    pub fn on(self) -> Vec<(&'static str, u32)> {
        match self {
            Input::Main => vec![
                ("Audio_MicSource1_Setting", 0),
                ("Audio_Preamp1_Switch", 1),
                ("Audio_ADC_1_Sel", 2),
                ("Audio_PGA1_Setting", 3),
                ("Audio_ADC_1_Switch", 1),
            ],
            Input::Headset => vec![
                ("Audio_MicSource1_Setting", 1),
                ("Audio_Preamp1_Switch", 2),
                ("Audio_Preamp2_Switch", 2),
                ("Audio_ADC_1_Sel", 2),
                ("Audio_ADC_2_Sel", 2),
                ("Audio_PGA1_Setting", 4),
                ("Audio_PGA2_Setting", 4),
                ("Audio_ADC_1_Switch", 1),
                ("Audio_ADC_2_Switch", 1),
            ],
        }
    }

    /// Settings after capture, which leave every input off.
    pub fn off() -> Vec<(&'static str, u32)> {
        vec![
            ("Audio_ADC_1_Switch", 0),
            ("Audio_ADC_2_Switch", 0),
            ("Audio_Preamp1_Switch", 0),
            ("Audio_Preamp2_Switch", 0),
            ("Audio_MicSource1_Setting", 0),
        ]
    }
}

/// How much a volume scales the samples: full at VOLUME_STEPS, 3 dB less for each
/// step down, and silent at 0.
pub fn scale(volume: u8) -> f32 {
    if volume == 0 {
        0.0
    } else {
        10f32.powf(-3.0 * f32::from(VOLUME_STEPS - volume.min(VOLUME_STEPS)) / 20.0)
    }
}

/// A sine tone with short fades, so it starts and stops without clicks. Mono, at
/// RATE, `level` of full scale.
pub fn tone(frequency: f32, duration_ms: u32, level: f32) -> Vec<i16> {
    let count = (RATE as u64 * u64::from(duration_ms) / 1000) as usize;
    let fade = (RATE as usize / 100).min(count / 2).max(1);
    (0..count)
        .map(|index| {
            let edge = index.min(count - 1 - index);
            let envelope = (edge as f32 / fade as f32).min(1.0);
            let phase = 2.0 * std::f32::consts::PI * frequency * index as f32 / RATE as f32;
            (phase.sin() * level * envelope * i16::MAX as f32) as i16
        })
        .collect()
}

/// Three rising notes, for testing an output by ear.
pub fn chime() -> Vec<i16> {
    let mut samples = Vec::new();
    for frequency in [660.0, 880.0, 1320.0] {
        samples.extend(tone(frequency, 220, 0.3));
        samples.extend(std::iter::repeat_n(0, RATE as usize / 50));
    }
    samples
}

/// The peak and RMS of samples, as fractions of full scale.
pub fn level(samples: &[i16]) -> (f32, f32) {
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    let mean = samples.iter().map(|&sample| f64::from(sample)).sum::<f64>() / samples.len() as f64;
    let mut peak = 0f64;
    let mut squares = 0f64;
    for &sample in samples {
        let value = f64::from(sample) - mean;
        peak = peak.max(value.abs());
        squares += value * value;
    }
    let full = f64::from(i16::MAX);
    ((peak / full) as f32, ((squares / samples.len() as f64).sqrt() / full) as f32)
}

/// A level in decibels of full scale, at least -99.
pub fn decibels(fraction: f32) -> f32 {
    if fraction <= 0.0 {
        -99.0
    } else {
        (20.0 * fraction.log10()).max(-99.0)
    }
}

/// A mono 16-bit WAV file at RATE.
pub fn wav(samples: &[i16]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut file = Vec::with_capacity(44 + data as usize);
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&(36 + data).to_le_bytes());
    file.extend_from_slice(b"WAVEfmt ");
    file.extend_from_slice(&16u32.to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&1u16.to_le_bytes());
    file.extend_from_slice(&RATE.to_le_bytes());
    file.extend_from_slice(&(RATE * 2).to_le_bytes());
    file.extend_from_slice(&2u16.to_le_bytes());
    file.extend_from_slice(&16u16.to_le_bytes());
    file.extend_from_slice(b"data");
    file.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        file.extend_from_slice(&sample.to_le_bytes());
    }
    file
}

/// Reads a 16-bit PCM WAV file at RATE, mono or stereo, as mono samples.
pub fn parse_wav(file: &[u8]) -> Result<Vec<i16>, String> {
    if file.len() < 12 || &file[..4] != b"RIFF" || &file[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let mut at = 12;
    let mut format = None;
    while at + 8 <= file.len() {
        let id = &file[at..at + 4];
        let size = u32::from_le_bytes(file[at + 4..at + 8].try_into().unwrap()) as usize;
        let body = file.get(at + 8..(at + 8 + size).min(file.len())).unwrap_or_default();
        if id == b"fmt " && body.len() >= 16 {
            let word = |offset: usize| u16::from_le_bytes([body[offset], body[offset + 1]]);
            let rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
            format = Some((word(0), word(2), rate, word(14)));
        } else if id == b"data" {
            let Some((kind, channels, rate, bits)) = format else { return Err("no format before the data".into()) };
            if kind != 1 || bits != 16 || rate != RATE || !(1..=2).contains(&channels) {
                return Err(format!("need 16-bit PCM at {RATE} Hz, mono or stereo; this is format {kind}, {bits}-bit, {rate} Hz, {channels} channels"));
            }
            let samples = body.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]]));
            return Ok(samples.step_by(usize::from(channels)).collect());
        }
        at += 8 + size + size % 2;
    }
    Err("no data".into())
}

// ALSA's interface as the 32-bit ARM kernel sees it.
const SNDRV_CTL_ELEM_IFACE_MIXER: u32 = 2;
/// `struct snd_ctl_elem_value`: the id (64 bytes), a flag word, the value union at
/// offset 72 (it holds 64-bit integers, so it is 8-aligned), a timespec and padding.
const ELEM_VALUE_LEN: usize = 712;
const ELEM_VALUE_AT: usize = 72;
const ELEM_NAME_AT: usize = 16;
const ELEM_NAME_LEN: usize = 44;
const fn ioc(direction: u32, kind: u8, number: u8, size: usize) -> u32 {
    (direction << 30) | ((size as u32) << 16) | ((kind as u32) << 8) | number as u32
}
const READ: u32 = 2;
const WRITE: u32 = 1;
pub const CTL_ELEM_WRITE: u32 = ioc(READ | WRITE, b'U', 0x13, ELEM_VALUE_LEN);
/// `struct snd_pcm_hw_params` is 604 bytes: flags, 8 masks of 8 words, 21 intervals
/// of 3 words, 6 words of results, the FIFO size and 64 reserved bytes.
const HW_PARAMS_WORDS: usize = 151;
pub const PCM_HW_PARAMS: u32 = ioc(READ | WRITE, b'A', 0x11, HW_PARAMS_WORDS * 4);
pub const PCM_PREPARE: u32 = ioc(0, b'A', 0x40, 0);
pub const PCM_DRAIN: u32 = ioc(0, b'A', 0x44, 0);
pub const PCM_DROP: u32 = ioc(0, b'A', 0x43, 0);
pub const PCM_WRITEI: u32 = ioc(WRITE, b'A', 0x50, 12);
pub const PCM_READI: u32 = ioc(READ, b'A', 0x51, 12);
const ACCESS_RW_INTERLEAVED: u32 = 3;
pub const FORMAT_S16_LE: u32 = 2;

/// The mixer request that sets the named control's first two values, which covers
/// every control used here. Enumerated and integer values share the same place.
pub fn elem_value(name: &str, value: u32) -> [u8; ELEM_VALUE_LEN] {
    let mut raw = [0u8; ELEM_VALUE_LEN];
    raw[4..8].copy_from_slice(&SNDRV_CTL_ELEM_IFACE_MIXER.to_ne_bytes());
    let bytes = name.as_bytes();
    let length = bytes.len().min(ELEM_NAME_LEN - 1);
    raw[ELEM_NAME_AT..ELEM_NAME_AT + length].copy_from_slice(&bytes[..length]);
    for slot in 0..2 {
        let at = ELEM_VALUE_AT + slot * 4;
        raw[at..at + 4].copy_from_slice(&value.to_ne_bytes());
    }
    raw
}

/// Hardware parameters that fix everything: interleaved `format`, stereo, RATE,
/// PERIOD_FRAMES and BUFFER_FRAMES. Anything else is left for the driver.
pub fn hw_params(format: u32) -> [u32; HW_PARAMS_WORDS] {
    const MASKS_AT: usize = 1;
    const INTERVALS_AT: usize = 1 + 8 * 8;
    const RMASK_AT: usize = INTERVALS_AT + 21 * 3;
    let mut words = [0u32; HW_PARAMS_WORDS];
    // Access, format, subformat: one bit each; subformat STD is bit 0.
    for (mask, bit) in [(0, ACCESS_RW_INTERLEAVED), (1, format), (2, 0)] {
        words[MASKS_AT + mask * 8 + (bit / 32) as usize] = 1 << (bit % 32);
    }
    // The 12 intervals, from sample bits: open unless fixed below.
    for index in 0..12 {
        words[INTERVALS_AT + index * 3 + 1] = u32::MAX;
    }
    let mut fix = |index: usize, value: u32| {
        words[INTERVALS_AT + index * 3] = value;
        words[INTERVALS_AT + index * 3 + 1] = value;
        // The `integer` flag.
        words[INTERVALS_AT + index * 3 + 2] = 1 << 2;
    };
    fix(2, CHANNELS as u32);
    fix(3, RATE);
    fix(5, PERIOD_FRAMES);
    fix(9, BUFFER_FRAMES);
    words[RMASK_AT] = u32::MAX;
    words
}

#[cfg(target_os = "linux")]
pub use device::*;

#[cfg(target_os = "linux")]
mod device {
    use super::*;
    use std::fs::{self, File, OpenOptions};
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::raw::{c_int, c_void};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Mutex;
    use std::time::Duration;

    extern "C" {
        fn ioctl(fd: c_int, request: c_int, ...) -> c_int;
    }

    const SOUND_SYSFS: &str = "/sys/class/sound";
    const NODE_DIR: &str = "/dev/snd";
    const EPIPE: i32 = 32;

    /// One playback and one recording at a time; they may overlap.
    static PLAYING: Mutex<()> = Mutex::new(());
    static RECORDING: Mutex<()> = Mutex::new(());

    /// A device node that is removed when dropped.
    struct Node {
        path: String,
        file: File,
    }

    impl Node {
        fn open(name: &str) -> io::Result<Self> {
            let dev = fs::read_to_string(format!("{SOUND_SYSFS}/{name}/dev"))?;
            let (major, minor) = crate::usb::parse_dev(&dev).ok_or_else(|| io::Error::other(format!("bad device number: {dev}")))?;
            fs::create_dir_all(NODE_DIR)?;
            // A name of its own, so that a playback and a recording do not share one.
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = format!("{NODE_DIR}/{name}.{}", NEXT.fetch_add(1, Ordering::Relaxed));
            let _ = fs::remove_file(&path);
            crate::pid1::make_device(&path, crate::pid1::S_IFCHR | 0o600, major, minor)?;
            let opened = OpenOptions::new().read(true).write(true).open(&path);
            match opened {
                Ok(file) => Ok(Node { path, file }),
                Err(err) => {
                    let _ = fs::remove_file(&path);
                    Err(err)
                }
            }
        }

        fn ioctl(&self, request: u32, argument: *mut c_void) -> io::Result<c_int> {
            // SAFETY: each caller passes a buffer of the size encoded in `request`.
            let result = unsafe { ioctl(self.file.as_raw_fd(), request as c_int, argument) };
            if result < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(result)
            }
        }
    }

    impl Drop for Node {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    struct Mixer(Node);

    impl Mixer {
        fn open() -> io::Result<Self> {
            Node::open("controlC0").map(Mixer)
        }

        fn set(&self, name: &str, value: u32) -> io::Result<()> {
            let mut raw = elem_value(name, value);
            self.0
                .ioctl(CTL_ELEM_WRITE, raw.as_mut_ptr().cast())
                .map(drop)
                .map_err(|err| io::Error::new(err.kind(), format!("mixer {name}: {err}")))
        }

        fn set_all(&self, settings: &[(&str, u32)]) -> io::Result<()> {
            settings.iter().try_for_each(|&(name, value)| self.set(name, value))
        }
    }

    #[repr(C)]
    struct Transfer {
        result: i32,
        buffer: *mut c_void,
        frames: u32,
    }

    struct Pcm(Node);

    impl Pcm {
        fn open(device: u32, playback: bool, format: u32) -> io::Result<Self> {
            let node = Node::open(&format!("pcmC0D{device}{}", if playback { 'p' } else { 'c' }))?;
            let mut params = hw_params(format);
            node.ioctl(PCM_HW_PARAMS, params.as_mut_ptr().cast())
                .map_err(|err| io::Error::new(err.kind(), format!("hardware parameters: {err}")))?;
            node.ioctl(PCM_PREPARE, std::ptr::null_mut())?;
            Ok(Pcm(node))
        }

        /// Moves `frames` interleaved frames; an underrun or overrun prepares again.
        fn transfer(&self, request: u32, buffer: *mut c_void, frames: usize) -> io::Result<usize> {
            loop {
                let mut transfer = Transfer { result: 0, buffer, frames: frames as u32 };
                match self.0.ioctl(request, (&mut transfer as *mut Transfer).cast()) {
                    Ok(_) => return Ok(transfer.result.max(0) as usize),
                    Err(err) if err.raw_os_error() == Some(EPIPE) => {
                        self.0.ioctl(PCM_PREPARE, std::ptr::null_mut())?;
                    }
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                    Err(err) => return Err(err),
                }
            }
        }
    }

    /// Plays mono samples on `output`. Returns once they have been heard.
    pub fn play(output: Output, volume: u8, samples: &[i16]) -> io::Result<()> {
        let _busy = PLAYING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mixer = Mixer::open()?;
        mixer.set_all(&output.gain(volume))?;
        let pcm = Pcm::open(PLAYBACK_DEVICE, true, FORMAT_S16_LE)?;
        // Stereo 16-bit frames, then a period of silence so the end is not cut off.
        // Not 32-bit, as stock Android plays: 16-bit samples placed in the top half
        // of 32-bit ones came out wrapped around and heavily distorted.
        let factor = scale(volume);
        let mut frames: Vec<i16> = Vec::with_capacity((samples.len() + PERIOD_FRAMES as usize) * CHANNELS);
        for &sample in samples.iter().chain(std::iter::repeat_n(&0, PERIOD_FRAMES as usize * 2)) {
            let wide = (f32::from(sample) * factor) as i16;
            frames.extend_from_slice(&[wide, wide]);
        }
        let result = (|| {
            let mut amplifier_on = false;
            for chunk in frames.chunks_mut(PERIOD_FRAMES as usize * CHANNELS) {
                let count = chunk.len() / CHANNELS;
                let mut done = 0;
                while done < count {
                    let rest = &mut chunk[done * CHANNELS..];
                    done += pcm.transfer(PCM_WRITEI, rest.as_mut_ptr().cast(), count - done)?;
                }
                if !amplifier_on {
                    // Running now: the amplifier stays silent if it starts first.
                    for name in output.amplifiers() {
                        mixer.set(name, 1)?;
                    }
                    // Switching an amplifier on sets its gain back to the driver's
                    // own, so the volume is set again after it.
                    mixer.set_all(&output.gain(volume))?;
                    amplifier_on = true;
                }
            }
            pcm.0.ioctl(PCM_DRAIN, std::ptr::null_mut()).map(drop)
        })();
        for name in output.amplifiers() {
            let _ = mixer.set(name, 0);
        }
        drop(pcm);
        result
    }

    /// An output held on, for sound that does not pass through this process: the
    /// FM radio's. A PCM device is opened and prepared but never written, which
    /// routes the hardware's own input. Dropping it turns the output off.
    pub struct Route {
        mixer: Mixer,
        output: Output,
        // Closed after the amplifiers are off, in `drop`.
        pcm: Option<Pcm>,
    }

    impl Route {
        pub fn start(output: Output, settings: &[(&str, u32)], device: u32) -> io::Result<Self> {
            let mixer = Mixer::open()?;
            mixer.set_all(settings)?;
            let pcm = Pcm::open(device, true, FORMAT_S16_LE)?;
            for name in output.amplifiers() {
                mixer.set(name, 1)?;
            }
            mixer.set_all(&output.gain(VOLUME_STEPS))?;
            Ok(Route { mixer, output, pcm: Some(pcm) })
        }

        pub fn set(&self, name: &str, value: u32) -> io::Result<()> {
            self.mixer.set(name, value)
        }
    }

    impl Drop for Route {
        fn drop(&mut self) {
            for name in self.output.amplifiers() {
                let _ = self.mixer.set(name, 0);
            }
            self.pcm.take();
        }
    }

    /// Records `duration` from `input`, as mono samples: the left channel, where
    /// the microphone is.
    pub fn record(input: Input, duration: Duration) -> io::Result<Vec<i16>> {
        let _busy = RECORDING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mixer = Mixer::open()?;
        let wanted = (u128::from(RATE) * duration.as_millis() / 1000) as usize;
        let mut samples = Vec::with_capacity(wanted);
        let result = (|| {
            mixer.set_all(&input.on())?;
            let pcm = Pcm::open(CAPTURE_DEVICE, false, FORMAT_S16_LE)?;
            let mut period = vec![0i16; PERIOD_FRAMES as usize * CHANNELS];
            while samples.len() < wanted {
                let frames = pcm.transfer(PCM_READI, period.as_mut_ptr().cast(), PERIOD_FRAMES as usize)?;
                samples.extend(period[..frames * CHANNELS].iter().step_by(CHANNELS).copied());
            }
            let _ = pcm.0.ioctl(PCM_DROP, std::ptr::null_mut());
            Ok(())
        })();
        let _ = mixer.set_all(&Input::off());
        result.map(|()| {
            samples.truncate(wanted);
            samples
        })
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_numbers_match_the_32_bit_kernel() {
        assert_eq!(CTL_ELEM_WRITE, 0xC2C8_5513);
        assert_eq!(PCM_HW_PARAMS, 0xC25C_4111);
        assert_eq!(PCM_PREPARE, 0x4140);
        assert_eq!(PCM_WRITEI, 0x400C_4150);
        assert_eq!(PCM_READI, 0x800C_4151);
    }

    #[test]
    fn mixer_request_names_the_control_and_sets_both_values() {
        let raw = elem_value("Speaker_Amp_Switch", 1);
        assert_eq!(&raw[4..8], &2u32.to_ne_bytes());
        assert_eq!(&raw[16..34], b"Speaker_Amp_Switch");
        assert_eq!(raw[34], 0);
        assert_eq!(&raw[72..80], &[1, 0, 0, 0, 1, 0, 0, 0]);
    }

    #[test]
    fn hardware_parameters_fix_the_format() {
        let words = hw_params(10);
        assert_eq!(words[1], 1 << 3);
        assert_eq!(words[9], 1 << 10);
        assert_eq!(words[17], 1);
        // Channels, the third interval, starting at word 65.
        assert_eq!(&words[71..73], &[2, 2]);
        assert_eq!(&words[74..76], &[48000, 48000]);
        assert_eq!(words[65 + 63], u32::MAX);
    }

    #[test]
    fn volume_maps_to_mixer_items() {
        assert_eq!(Output::Speaker.gain(10), vec![("Audio_Speaker_PGA_gain", 12)]);
        assert_eq!(Output::Speaker.gain(1), vec![("Audio_Speaker_PGA_gain", 12)]);
        assert_eq!(Output::Speaker.gain(0), vec![("Audio_Speaker_PGA_gain", 0)]);
        assert_eq!(Output::Headset.gain(3)[0], ("Headset_PGAL_GAIN", 8));
        assert_eq!(Output::Earpiece.gain(0), vec![("Handset_PGA_GAIN", 19)]);
        // 3 dB a step, 27 dB from the loudest to the quietest.
        assert_eq!(scale(10), 1.0);
        assert_eq!(scale(0), 0.0);
        assert!((audio_db(scale(1)) + 27.0).abs() < 0.01);
        assert!((audio_db(scale(9)) + 3.0).abs() < 0.01);
        assert_eq!(scale(50), 1.0);
    }

    fn audio_db(factor: f32) -> f32 {
        20.0 * factor.log10()
    }

    #[test]
    fn tones_fade_in_and_out() {
        let samples = tone(1000.0, 100, 0.5);
        assert_eq!(samples.len(), 4800);
        assert_eq!(samples[0], 0);
        assert!(samples.last().unwrap().abs() < 200);
        let (peak, rms) = level(&samples);
        assert!((peak - 0.5).abs() < 0.01, "{peak}");
        assert!(rms > 0.3 && rms < 0.36, "{rms}");
    }

    #[test]
    fn levels_in_decibels() {
        assert_eq!(decibels(0.0), -99.0);
        assert!((decibels(0.1) + 20.0).abs() < 0.01);
        assert_eq!(level(&[]), (0.0, 0.0));
    }

    #[test]
    fn wav_files_round_trip() {
        let samples = tone(440.0, 10, 0.2);
        let file = wav(&samples);
        assert_eq!(file.len(), 44 + samples.len() * 2);
        assert_eq!(parse_wav(&file).unwrap(), samples);
        assert!(parse_wav(b"nonsense").is_err());
        let mut stereo = file.clone();
        stereo[22] = 2;
        assert_eq!(parse_wav(&stereo).unwrap().len(), samples.len() / 2);
        let mut slow = file;
        slow[24..28].copy_from_slice(&44100u32.to_le_bytes());
        assert!(parse_wav(&slow).unwrap_err().contains("44100"));
    }
}
