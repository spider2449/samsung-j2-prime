//! Takes photos with the rear (Sony IMX219) and front (Samsung S5K5E3YX) cameras.
//!
//! Ported from amazing-a32-os (8594d69). There is no camera HAL here: the kernel's
//! sensor driver powers and programs the sensor, and this code sets up the sensor
//! interface (seninf), the MIPI receiver and the ISP's pass 1, then lets the ISP's
//! IMGO DMA write raw frames into an ION buffer. The seninf and MIPI steps are
//! A32's, which copy the stock HAL's SeninfDrvImp, and write the same values the
//! J2's stock camera left in those registers during preview.
//!
//! The ISP differs from the A32's: the MT6737T builds MediaTek's MT6735 "D1" ISP,
//! whose registers are laid out as in the MT6795 HAL's `isp_reg.h` (IMGO at 0x7300,
//! format and select at 0x4028 and 0x4034). Pass 1 here is the shortest path: TG1,
//! then PAK, then IMGO, taking the pure raw image before any processing, as the HAL
//! does for a pure raw IMGO port (CamIOPipe::configPipe). Live video (from A32
//! f0531e4) keeps streaming and develops smaller images of the frames it keeps
//! up with. One photo or view at a time.

use crate::photo::{self, Bayer, Exposure, ExposureLimits, RawFormat, Rotation, UNIT_GAIN};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::raw::{c_int, c_ulong, c_void};
use std::ptr;
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

extern "C" {
    fn ioctl(fd: c_int, request: c_int, ...) -> c_int;
    fn mmap(address: *mut c_void, length: usize, protection: c_int, flags: c_int, fd: c_int, offset: i64)
        -> *mut c_void;
    fn munmap(address: *mut c_void, length: usize) -> c_int;
}

const PROT_READ: c_int = 1;
const PROT_WRITE: c_int = 2;
const MAP_SHARED: c_int = 1;

const SENSOR_DEVICE: &str = "/dev/kd_camera_hw";
const ISP_DEVICE: &str = "/dev/camera-isp";
const ION_DEVICE: &str = "/dev/ion";
/// The rear lens's focus motor (`main_lens.c`).
const LENS_DEVICE: &str = "/dev/MAINAF";
/// Where the kernel publishes each device's number.
const DEVICE_NUMBERS: [(&str, &str); 4] = [
    (SENSOR_DEVICE, "/sys/class/sensordrv/kd_camera_hw/dev"),
    (ISP_DEVICE, "/sys/class/ispdrv/camera-isp/dev"),
    (ION_DEVICE, "/sys/class/misc/ion/dev"),
    (LENS_DEVICE, "/sys/class/actuatordrv_main_af/MAINAF/dev"),
];

/// The lens drivers' commands (`lens_info.h`, magic 'A').
const fn lens_iow(nr: c_ulong, size: c_ulong) -> c_ulong {
    (1 << 30) | (size << 16) | ((b'A' as c_ulong) << 8) | nr
}
/// Takes the position itself as the argument, 0 (far) to 1023.
const LENS_MOVE_TO: c_ulong = lens_iow(1, 4);
/// Picks the motor driver by name, a 32-byte string.
const LENS_SET_DRIVER: c_ulong = lens_iow(10, 32);
const LENS_TOP: u32 = 1023;
/// The module's own focus calibration, which the kernel reads from its OTP:
/// "valid macro infinity", such as "1 699 495".
const LENS_CALIBRATION: &str = "/sys/class/camera/rear/rear_afcal";
/// How far past the calibrated ends the search goes, and its step.
const FOCUS_MARGIN: u32 = 60;
const FOCUS_STEP: u32 = 24;

/// The lens positions to search, infinity end first. From the calibration, or a
/// wide middle range if it cannot be read.
fn lens_range() -> (u32, u32) {
    let text = fs::read_to_string(LENS_CALIBRATION).unwrap_or_default();
    photo::focus_range(&text, FOCUS_MARGIN, LENS_TOP).unwrap_or((400, 800))
}

const fn iowr(nr: c_ulong, size: c_ulong) -> c_ulong {
    (3 << 30) | (size << 16) | ((b'i' as c_ulong) << 8) | nr
}
const fn io(nr: c_ulong) -> c_ulong {
    ((b'i' as c_ulong) << 8) | nr
}

// kd_camera_hw commands, numbered as on the A32 (in steps of 5); the J2's stock
// camera used the same numbers and sizes.
const SENSOR_OPEN: c_ulong = io(0);
const SENSOR_FEATURE: c_ulong = iowr(15, 16); // { camera; feature; *para; *len }
const SENSOR_CONTROL: c_ulong = iowr(20, 16); // { camera; scenario; *window; *config }
const SENSOR_CLOSE: c_ulong = io(25);
const SENSOR_SET_DRIVER: c_ulong = iowr(35, 8); // u32[2]: socket << 16 | list index
const SENSOR_SET_MCLK_PLL: c_ulong = iowr(60, 8); // { u8 on; u32 source }
const SENSOR_SET_CURRENT: c_ulong = iowr(70, 4); // must precede open
const FEATURE_SHUTTER: u32 = 3004;
const FEATURE_GAIN: u32 = 3006;
/// MSDK_SCENARIO_ID_CAMERA_CAPTURE_JPEG: the full-size mode, which the stock
/// camera used for its preview on both sensors.
const SCENARIO_CAPTURE: u32 = 1;

/// ISP_RESET_CAM_P1 of camera_isp_D1.h.
const ISP_RESET: c_ulong = 0x6B00;

const ION_ALLOC: c_ulong = (3 << 30) | (20 << 16) | ((b'I' as c_ulong) << 8);
const ION_FREE: c_ulong = (3 << 30) | (4 << 16) | ((b'I' as c_ulong) << 8) | 1;
const ION_SHARE: c_ulong = (3 << 30) | (8 << 16) | ((b'I' as c_ulong) << 8) | 4;
const ION_CUSTOM: c_ulong = (3 << 30) | (8 << 16) | ((b'I' as c_ulong) << 8) | 6;
const ION_HEAP_MULTIMEDIA: u32 = 0x400;
const ION_CMD_SYSTEM: u32 = 0;
const ION_CMD_MULTIMEDIA: u32 = 1;
const ION_SYS_GET_PHYS: u32 = 1;
const ION_MM_CONFIG_BUFFER: u32 = 0;
/// M4U_PORT_IMGO in the MT6735 (D1) kernel's m4u_port.h.
const M4U_PORT_IMGO: u32 = 14;

const ISP_BASE: i64 = 0x1500_0000;
const SENINF_BASE: i64 = 0x1500_8000;
const MIPI_BASE: i64 = 0x1021_5000;

// CAM (pass 1) registers of the D1 ISP, as offsets from ISP_BASE.
const CTL_EN_P1: usize = 0x4004;
const CTL_EN_P1_DMA: usize = 0x4008;
const CTL_CQ_EN: usize = 0x4020;
const CTL_SCENARIO: usize = 0x4024;
const CTL_FMT_SEL_P1: usize = 0x4028;
const CTL_SEL_P1: usize = 0x4034;
const CTL_SEL_GLOBAL: usize = 0x4040;
const CTL_INT_P1_EN: usize = 0x4048;
const CTL_IMGO_FBC: usize = 0x40F0;
const CTL_CLK_EN: usize = 0x4170;
const TG_SEN_MODE: usize = 0x4410;
const TG_VF_CON: usize = 0x4414;
const TG_GRAB_PXL: usize = 0x4418;
const TG_GRAB_LIN: usize = 0x441C;
const TG_PATH_CFG: usize = 0x4420;
const TG_FRMSIZE_ST: usize = 0x4448;
const TG_INTER_ST: usize = 0x444C;
const IMGO_BASE: usize = 0x7300;
const IMGO_OFST: usize = 0x7304;
const IMGO_XSIZE: usize = 0x7308;
const IMGO_YSIZE: usize = 0x730C;
const IMGO_STRIDE: usize = 0x7310;
const IMGO_CON: usize = 0x7314;
const IMGO_CON2: usize = 0x7318;
const IMGO_CROP: usize = 0x731C;

const EN_P1_TG1: u32 = 1 << 0;
const EN_P1_PAK: u32 = 1 << 12;
const EN_P1_DMA_IMGO: u32 = 1 << 0;
/// TG1_FMT RAW10 (bits 16-18), OUT_FMT BAYER10 (12-15), PAKG_FMT RAW10 (4-5).
const FMT_SEL_RAW10: u32 = (1 << 16) | (1 << 12) | (1 << 4);
/// IMG_SEL: IMGO takes the pure raw image, packed.
const SEL_P1_PURE_RAW: u32 = 1 << 6;
/// IMGO_STRIDE BUS_SIZE 1, as stock Android set it.
const IMGO_BUS_SIZE: u32 = 1 << 16;
/// IMGO FIFO settings stock Android set.
const IMGO_CON_STOCK: u32 = 0x8010_10B0;
const IMGO_CON2_STOCK: u32 = 0x00B0_B000;
/// The CAM clocks stock Android had on.
const CLK_EN_STOCK: u32 = 0xF;

/// One camera's fixed setup.
pub struct Camera {
    socket: u32,
    /// The sensor's index in the kernel's sensor list (`camera probe`).
    list_index: u32,
    /// First pixel of each line the TG takes, from the stock grab window.
    first_pixel: usize,
    pub width: usize,
    pub height: usize,
    /// Which seninf (and MIPI port: CSI0 for 1, CSI1 for 2) the sensor is on.
    seninf: usize,
    /// MIPI data lanes minus one.
    lanes: u32,
    limits: ExposureLimits,
    /// Color order and black level of the raw frames.
    format: RawFormat,
    /// Rotation that gives the stock camera's portrait orientation.
    pub rotation: Rotation,
    /// Live video uses every this many quads across and down.
    live_step: usize,
    /// The focus motor's driver name in the kernel, if the lens can focus.
    lens: Option<&'static str>,
    /// Longest shutter for a photo, in lines; longer than `limits` allows for
    /// video, since the sensor driver lengthens the frame to fit it.
    photo_max_shutter: u32,
}

impl Camera {
    /// Bytes in one IMGO line: RAW10, rounded up to 16 bytes.
    fn stride(&self) -> usize {
        (self.width * 10 / 8).next_multiple_of(16)
    }
}

// Seninf, lanes and grab windows are what stock Android left in the registers
// while previewing (phone-tools/backup/android-capture/cam-rear and cam-front).
pub const REAR: Camera = Camera {
    socket: 1,
    list_index: 0,
    first_pixel: 8,
    width: 3264,
    height: 2456,
    seninf: 1,
    lanes: 3,
    limits: ExposureLimits { max_shutter: 2500, max_gain: 8 * UNIT_GAIN },
    // RAW_R in the J2 kernel's imx219mipiraw_Sensor.c, which leaves mirror and
    // flip (0x0172) at 0; the pedestal is the sensor's default, 0x40.
    format: RawFormat { bayer: Bayer::Rggb, black: 64 },
    rotation: Rotation::Clockwise90,
    live_step: 2, // 614x816
    // libcameracustom.so lists DW9714AF and DW9807AF for the IMX219; only
    // DW9807AF moves this lens (`j2-init lens-test`, 2026-12-04).
    lens: Some("DW9807AF"),
    // A line is 3448 pixels at 278.4 MHz, 12.4 us: 8000 lines is 1/10 s.
    photo_max_shutter: 8000,
};

pub const FRONT: Camera = Camera {
    socket: 2,
    list_index: 1,
    first_pixel: 0,
    width: 2576,
    height: 1932,
    seninf: 2,
    lanes: 1,
    limits: ExposureLimits { max_shutter: 1990, max_gain: 8 * UNIT_GAIN },
    // RAW_Gr in the J2 kernel's s5k5e3yxmipiraw_Sensor.c, which never writes
    // mirror and flip (0x0101); the RAW10 pedestal is 64.
    format: RawFormat { bayer: Bayer::Grbg, black: 64 },
    rotation: Rotation::Clockwise270,
    live_step: 2, // 483x644
    lens: None,
    photo_max_shutter: 1990,
};

pub fn by_name(name: &str) -> Option<&'static Camera> {
    match name {
        "rear" => Some(&REAR),
        "front" => Some(&FRONT),
        _ => None,
    }
}

/// The last exposure each camera settled on, as a start for the next photo.
static LAST_EXPOSURE: Mutex<[Option<Exposure>; 2]> = Mutex::new([None, None]);
/// Only one camera job at a time: both cameras share the ISP and the sensor driver.
/// Photos and live views fail at once while it is held, since a view can last
/// minutes; the console's debug commands wait for it.
static BUSY: Mutex<()> = Mutex::new(());

fn busy() -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, "the camera is busy")
}

/// The last exposure, held to the video limits: a photo's long shutter would
/// otherwise slow the start of live video.
fn remembered_exposure(camera: &Camera) -> Exposure {
    let last = LAST_EXPOSURE.lock().unwrap_or_else(|p| p.into_inner())[(camera.socket - 1) as usize];
    let exposure = last.unwrap_or(Exposure { shutter: camera.limits.max_shutter / 2, gain: 2 * UNIT_GAIN });
    Exposure { shutter: exposure.shutter.min(camera.limits.max_shutter), gain: exposure.gain }
}

fn remember_exposure(camera: &Camera, exposure: Exposure) {
    LAST_EXPOSURE.lock().unwrap_or_else(|p| p.into_inner())[(camera.socket - 1) as usize] = Some(exposure);
}

/// A finished photo and how it was taken.
pub struct Photo {
    pub jpeg: Vec<u8>,
    /// The developed image the JPEG was made from, for the panel.
    #[allow(dead_code)]
    pub image: photo::Rgb,
    pub width: usize,
    pub height: usize,
    pub exposure: Exposure,
    pub mean_level: f32,
    pub frames: u32,
    pub elapsed: Duration,
    /// What the TG measured of the sensor's frames: pixels and lines.
    pub sensor_frame: (u32, u32),
    /// Where autofocus put the lens, for a lens that focuses.
    pub focus: Option<Focus>,
}

/// The outcome of a focus search.
#[derive(Clone, Debug)]
pub struct Focus {
    /// The lens position chosen, 0 (far) to 1023.
    pub position: u32,
    /// Every position tried, in order, with its sharpness.
    pub scores: Vec<(u32, f32)>,
    /// Frames the lens took to get back to the chosen position.
    pub settle_frames: u32,
}

/// Takes a photo and encodes it as a JPEG.
pub fn take(camera: &Camera, quality: u32) -> io::Result<Photo> {
    let _busy = BUSY.try_lock().map_err(|_| busy())?;
    let started = Instant::now();
    let start = remembered_exposure(camera);
    let frame = session(camera, start, |session| photo_frame(session, start))?;
    remember_exposure(camera, frame.exposure);
    let image = photo::develop(&frame.raw, camera.stride(), camera.width, camera.height, camera.format, camera.rotation);
    let jpeg = photo::encode_jpeg(&image, quality);
    Ok(Photo {
        jpeg,
        width: image.width,
        height: image.height,
        image,
        exposure: frame.exposure,
        mean_level: frame.mean_level,
        frames: frame.frames,
        elapsed: started.elapsed(),
        sensor_frame: frame.sensor_frame,
        focus: frame.focus,
    })
}

/// Lists the kernel's sensor drivers for a socket by setting each index in turn,
/// which only looks the driver up: the kernel logs each name, and the list ends at
/// the first index the kernel refuses. Then opens each, which powers the sensor and
/// checks its ID over I2C, so only the fitted sensor opens. Returns one line per index.
///
/// With `pulse`, that GPIO is held low as an output from before each open and
/// raised 0.5 ms after the kernel turns either MCLK on, as a reset released late.
pub fn probe(socket: u32, pulse: Option<u32>) -> io::Result<String> {
    let _busy = BUSY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    ensure_nodes()?;
    let isp_file = OpenOptions::new().read(true).write(true).open(ISP_DEVICE)?;
    let sensor_file = OpenOptions::new().read(true).write(true).open(SENSOR_DEVICE)?;
    let seninf = Registers::map(&isp_file, SENINF_BASE, 0x4000)?;
    mclk(&sensor_file, &seninf, true)?;
    let mut report = format!(
        "seninf top {:#010x}, TG1 clock {:#010x} {:#010x}, TG2 clock {:#010x} {:#010x}
",
        seninf.read(0x000),
        seninf.read(0x200),
        seninf.read(0x204),
        seninf.read(0x600),
        seninf.read(0x604)
    );
    // MAX_NUM_OF_SUPPORT_SENSOR is 16 in MediaTek's kernels.
    for index in 0..16u32 {
        let mut drivers = [(socket << 16) | index, 0u32];
        if let Err(err) = call(&sensor_file, SENSOR_SET_DRIVER, drivers.as_mut_ptr().cast(), "set driver") {
            report.push_str(&format!("index {index}: end of list ({err})\n"));
            break;
        }
        let mut current = socket;
        let sampler = Sampler::start(&isp_file, pulse)?;
        let opened = call(&sensor_file, SENSOR_SET_CURRENT, (&mut current as *mut u32).cast(), "set current")
            .and_then(|()| call_plain(&sensor_file, SENSOR_OPEN, "open"));
        report.push_str(&sampler.stop());
        match opened {
            Ok(()) => {
                report.push_str(&format!("index {index}: opened\n"));
                let _ = call_plain(&sensor_file, SENSOR_CLOSE, "close");
            }
            Err(err) => report.push_str(&format!("index {index}: {err}\n")),
        }
    }
    let _ = mclk(&sensor_file, &seninf, false);
    Ok(report)
}

/// Registers watched during a probe's open: the seninf TG1 and TG2 clocks, the
/// GPIO output values of pins 0-95 and the input levels of pins 47-50 and 64-95,
/// which show the camera I2C lines (pins 47 and 48) as they are.
const WATCHED: [(i64, usize); 8] = [
    (SENINF_BASE, 0x200),
    (SENINF_BASE, 0x600),
    (GPIO_BASE, 0x100),
    (GPIO_BASE, 0x110),
    (GPIO_BASE, 0x120),
    (GPIO_BASE, 0x200),
    (GPIO_BASE, 0x210),
    (GPIO_BASE, 0x220),
];
const GPIO_BASE: i64 = 0x1021_1000;

/// Files watched more slowly during a probe's open: the camera supplies and the
/// kernel's view of the camtg clock mux.
const WATCHED_FILES: [(&str, &str); 4] = [
    ("vcama", "/sys/class/regulator/regulator.4/state"),
    ("vcamd", "/sys/class/regulator/regulator.14/state"),
    ("vcamio", "/sys/class/regulator/regulator.17/state"),
    ("clk", CLOCK_SUMMARY),
];
const CLOCK_SUMMARY: &str = "/sys/kernel/debug/clk/clk_summary";

/// The camera clocks' lines of the kernel's clock summary, name, enable and
/// prepare counts and rate, mounting debugfs the first time.
fn camera_clocks() -> String {
    if !std::path::Path::new(CLOCK_SUMMARY).exists() {
        let _ = crate::pid1::mount_fs("debugfs", "/sys/kernel/debug");
    }
    let text = fs::read_to_string(CLOCK_SUMMARY).unwrap_or_else(|err| format!("{err}"));
    text.lines()
        .filter(|line| ["camtg_sel", "sen_tg", "sen_cam", "univpll_d26 "].iter().any(|name| line.contains(name)))
        .map(|line| line.split_whitespace().take(4).collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("; ")
}

type Row = ([u32; 8], u128, u32);

/// Reads `WATCHED` from one thread as fast as it can, and `WATCHED_FILES` from
/// another, while the kernel opens a sensor, and keeps each distinct set of values
/// with the time it first appeared, to see the power sequence.
struct Sampler {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: thread::JoinHandle<Vec<Row>>,
    files: thread::JoinHandle<Vec<(String, u128)>>,
}

impl Sampler {
    fn start(isp_file: &File, pulse: Option<u32>) -> io::Result<Self> {
        let file = isp_file.try_clone()?;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let started = Instant::now();
        let flag = stop.clone();
        let thread = thread::spawn(move || {
            let (Ok(seninf), Ok(gpio)) = (Registers::map(&file, SENINF_BASE, 0x1000), Registers::map(&file, GPIO_BASE, 0x1000))
            else {
                return Vec::new();
            };
            let mut seen: Vec<Row> = Vec::new();
            // Each 32 pins have DIR at 0x000 and DOUT at 0x100, 0x10 apart, with
            // SET at +4 and CLR at +8.
            let pin = pulse.map(|pin| (0x10 * (pin as usize / 32), 1u32 << (pin % 32)));
            if let Some((bank, bit)) = pin {
                gpio.write(0x100 + bank + 8, bit);
                gpio.write(bank + 4, bit);
            }
            let mut raise_at: Option<Instant> = None;
            while !flag.load(std::sync::atomic::Ordering::Acquire) {
                if let Some((bank, bit)) = pin {
                    if raise_at.is_none() && (seninf.read(0x200) | seninf.read(0x600)) & (1 << 29) != 0 {
                        raise_at = Some(Instant::now() + Duration::from_micros(500));
                    }
                    if raise_at.is_some_and(|at| Instant::now() >= at) {
                        gpio.write(0x100 + bank + 4, bit);
                        raise_at = Some(Instant::now() + Duration::from_secs(3600));
                    }
                }
                let mut values = [0u32; 8];
                for (value, (base, offset)) in values.iter_mut().zip(WATCHED) {
                    *value = if base == SENINF_BASE { seninf.read(offset) } else { gpio.read(offset) };
                }
                // Inputs 0-31 toggle all the time for another device; keep the
                // camera pins only: 47-50 (the I2C lines) of 32-63, none of 0-31.
                values[5] = 0;
                values[6] &= 0x0007_8000;
                if let Some((_, _, count)) = seen.last_mut().filter(|(last, _, _)| *last == values) {
                    *count += 1;
                } else if seen.len() < 400 {
                    seen.push((values, started.elapsed().as_micros(), 1));
                }
            }
            seen
        });
        let flag = stop.clone();
        let files = thread::spawn(move || {
            let mut seen: Vec<(String, u128)> = Vec::new();
            while !flag.load(std::sync::atomic::Ordering::Acquire) {
                let mut line = String::new();
                for (name, path) in WATCHED_FILES {
                    let text = std::fs::read_to_string(path).unwrap_or_else(|err| format!("{err}"));
                    let text = if name == "clk" { camera_clocks() } else { text.trim().to_string() };
                    line.push_str(&format!(" {name}={text}"));
                }
                if seen.last().is_none_or(|(last, _)| *last != line) && seen.len() < 30 {
                    seen.push((line, started.elapsed().as_micros()));
                }
                thread::sleep(Duration::from_micros(200));
            }
            seen
        });
        Ok(Sampler { stop, thread, files })
    }

    fn stop(self) -> String {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let seen = self.thread.join().unwrap_or_default();
        let files = self.files.join().unwrap_or_default();
        let mut text = String::from("  at_us    tg1clk   tg2clk   out0-31  out32-63 out64-95 in0-31   in32-63  in64-95  samples
");
        for (values, at, count) in seen {
            text.push_str(&format!("  {at:<8}"));
            for value in values {
                text.push_str(&format!(" {value:08x}"));
            }
            text.push_str(&format!(" {count}
"));
        }
        for (line, at) in files {
            text.push_str(&format!("  {at:<8}{line}
"));
        }
        text
    }
}

/// Reads `count` 32-bit registers from `address` on, through the ISP driver's
/// mappings (the ISP, seninf, MIPI and GPIO blocks), for debugging.
pub fn peek(address: u32, count: usize) -> io::Result<String> {
    let _busy = BUSY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    ensure_nodes()?;
    let isp_file = OpenOptions::new().read(true).write(true).open(ISP_DEVICE)?;
    let page = address & !0xFFF;
    let start = (address - page) as usize & !3;
    let len = (start + count.clamp(1, 256) * 4).next_multiple_of(0x1000);
    let registers = Registers::map(&isp_file, i64::from(page), len)?;
    let mut text = String::new();
    for i in 0..count.clamp(1, 256) {
        let offset = start + 4 * i;
        text.push_str(&format!("{:08x} {:08x}
", page as usize + offset, registers.read(offset)));
    }
    Ok(text)
}

/// Tries each focus motor driver on the rear lens while the sensor streams: for
/// each, moves through a few positions, waits for the lens to settle, and scores
/// the middle of the frame. A driver that matches the motor shows the score
/// change with the position. For finding the motor, run as `j2-init lens-test`
/// while the init is not using the camera.
pub fn lens_test(drivers: &[&str]) -> io::Result<String> {
    let camera = Camera { lens: None, ..REAR };
    let stride = camera.stride();
    session(&camera, remembered_exposure(&camera), |session| {
        let mut frames = wait_frames(session.isp, 2)?;
        let (exposure, mean) = session.settle_exposure(remembered_exposure(&camera), camera.limits, &mut frames)?;
        let mut text = format!(
            "exposure {} lines, gain {:.2}x, level {mean:.0}; calibration {:?}\n",
            exposure.shutter,
            exposure.gain as f32 / UNIT_GAIN as f32,
            fs::read_to_string(LENS_CALIBRATION).unwrap_or_default().trim()
        );
        let score = || photo::sharpness(session.buffer.bytes(), stride, camera.width, camera.height, camera.format);
        for driver in drivers {
            let lens = match Lens::open(driver) {
                Ok(lens) => lens,
                Err(err) => {
                    text += &format!("{driver}: {err}\n");
                    continue;
                }
            };
            text += &format!("{driver}:");
            for position in [0, 500, 1023, 500, 700, 0, 300, 600, 900] {
                if let Err(err) = lens.move_to(position) {
                    text += &format!(" {position}:{err}");
                    continue;
                }
                // Long enough for a slow lens; then two scores a frame apart.
                wait_frames(session.isp, 10)?;
                let first = score();
                wait_frames(session.isp, 1)?;
                text += &format!(" {position}:{first:.4}/{:.4}", score());
            }
            text += "\n";
        }
        Ok(text)
    })
}

/// Turns one camera's MCLK on as the kernel does (camtg through the PLL ioctl,
/// then the TG's PCEN and clock enable), and reads the input level of both MCLK
/// pads, 45 (rear) and 46 (front), many times before and while it is on, to show
/// whether a clock reaches the pad. Leaves MCLK off again.
pub fn mclk_test(socket: u32) -> io::Result<String> {
    let _busy = BUSY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    ensure_nodes()?;
    let isp_file = OpenOptions::new().read(true).write(true).open(ISP_DEVICE)?;
    let sensor_file = OpenOptions::new().read(true).write(true).open(SENSOR_DEVICE)?;
    let seninf = Registers::map(&isp_file, SENINF_BASE, 0x4000)?;
    let gpio = Registers::map(&isp_file, GPIO_BASE, 0x1000)?;
    let phase = if socket == 2 { 0x600 } else { 0x200 };
    let sample = |label: &str| {
        let (mut ones, mut changes, mut last) = ([0u32; 2], [0u32; 2], gpio.read(0x210));
        const SAMPLES: u32 = 20_000;
        for _ in 0..SAMPLES {
            let value = gpio.read(0x210);
            for (i, bit) in [13, 14].into_iter().enumerate() {
                ones[i] += (value >> bit) & 1;
                changes[i] += ((value ^ last) >> bit) & 1;
            }
            last = value;
        }
        format!(
            "{label}: TG {:#010x} {:#010x}; pin 45 high {}/{SAMPLES}, {} changes; pin 46 high {}/{SAMPLES}, {} changes
",
            seninf.read(phase),
            seninf.read(phase + 4),
            ones[0],
            changes[0],
            ones[1],
            changes[1]
        )
    };
    let mut report = sample("off");
    mclk(&sensor_file, &seninf, true)?;
    report.push_str(&sample("PLL and PCEN on"));
    seninf.set(phase, 1 << 29);
    report.push_str(&sample("clock enable on"));
    let imgsys = Registers::map(&isp_file, 0x1500_0000, 0x1000)?;
    report.push_str(&format!("  imgsys gates {:#010x}; {}
", imgsys.read(0), camera_clocks()));
    seninf.clear(phase, 1 << 29);
    mclk(&sensor_file, &seninf, false)?;
    report.push_str(&sample("off again"));
    Ok(report)
}

/// Writes one 32-bit register through the ISP driver's mappings, for debugging,
/// and returns what it reads back.
pub fn poke(address: u32, value: u32) -> io::Result<String> {
    let _busy = BUSY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    ensure_nodes()?;
    let isp_file = OpenOptions::new().read(true).write(true).open(ISP_DEVICE)?;
    let page = address & !0xFFF;
    let offset = (address - page) as usize & !3;
    let registers = Registers::map(&isp_file, i64::from(page), 0x1000)?;
    let before = registers.read(offset);
    registers.write(offset, value);
    Ok(format!("{:08x} {before:08x} -> {:08x}", page as usize + offset, registers.read(offset)))
}

struct Frame {
    raw: Vec<u8>,
    exposure: Exposure,
    mean_level: f32,
    frames: u32,
    sensor_frame: (u32, u32),
    focus: Option<Focus>,
}

/// Creates the device nodes the first time, from the numbers in sysfs.
fn ensure_nodes() -> io::Result<()> {
    for (path, number) in DEVICE_NUMBERS {
        if fs::metadata(path).is_ok() {
            continue;
        }
        let text = fs::read_to_string(number)?;
        let (major, minor) = crate::usb::parse_dev(&text)
            .ok_or_else(|| io::Error::other(format!("bad device number in {number}: {text}")))?;
        crate::pid1::make_char_device(path, major, minor, 0o600)?;
    }
    Ok(())
}

fn check(rc: c_int, what: &str) -> io::Result<()> {
    if rc < 0 {
        let err = io::Error::last_os_error();
        Err(io::Error::new(err.kind(), format!("{what}: {err}")))
    } else {
        Ok(())
    }
}

fn call(file: &File, request: c_ulong, argument: *mut c_void, what: &str) -> io::Result<()> {
    // SAFETY: callers pass a buffer of the size the request reads and writes,
    // valid for the duration of the call.
    check(unsafe { ioctl(file.as_raw_fd(), request as c_int, argument) }, what)
}

fn call_plain(file: &File, request: c_ulong, what: &str) -> io::Result<()> {
    // SAFETY: these requests take no argument.
    check(unsafe { ioctl(file.as_raw_fd(), request as c_int, 0usize) }, what)
}

/// A block of hardware registers mapped through the ISP driver, which accepts
/// only its own bases and only read-write mappings.
struct Registers {
    base: *mut u32,
    len: usize,
}

impl Registers {
    fn map(file: &File, physical: i64, len: usize) -> io::Result<Self> {
        // SAFETY: a new mapping chosen by the kernel touches no existing memory;
        // the result is checked before use.
        let base = unsafe {
            mmap(ptr::null_mut(), len, PROT_READ | PROT_WRITE, MAP_SHARED, file.as_raw_fd(), physical)
        };
        if base as isize == -1 {
            let err = io::Error::last_os_error();
            return Err(io::Error::new(err.kind(), format!("map registers at {physical:#x}: {err}")));
        }
        Ok(Registers { base: base.cast(), len })
    }

    fn read(&self, offset: usize) -> u32 {
        assert!(offset + 4 <= self.len);
        // SAFETY: the offset is inside the mapping; device registers need
        // volatile 32-bit accesses.
        unsafe { ptr::read_volatile(self.base.add(offset / 4)) }
    }

    fn write(&self, offset: usize, value: u32) {
        assert!(offset + 4 <= self.len);
        // SAFETY: as in `read`.
        unsafe { ptr::write_volatile(self.base.add(offset / 4), value) }
    }

    fn set(&self, offset: usize, bits: u32) {
        self.write(offset, self.read(offset) | bits);
    }

    fn clear(&self, offset: usize, bits: u32) {
        self.write(offset, self.read(offset) & !bits);
    }

    fn field(&self, offset: usize, shift: u32, width: u32, value: u32) {
        let mask = ((1u32 << width) - 1) << shift;
        self.write(offset, (self.read(offset) & !mask) | ((value << shift) & mask));
    }
}

impl Drop for Registers {
    fn drop(&mut self) {
        // SAFETY: the mapping came from `mmap` and nothing uses it after this.
        unsafe { munmap(self.base.cast(), self.len) };
    }
}

/// A buffer from the multimedia ION heap, mapped for the ISP (through the M4U)
/// and for this process.
struct IonBuffer<'a> {
    ion: &'a File,
    handle: i32,
    share: File,
    cpu: *mut u8,
    len: usize,
    device_address: u32,
}

impl<'a> IonBuffer<'a> {
    fn new(ion: &'a File, len: usize, port: u32) -> io::Result<Self> {
        let mut alloc = [len as u32, 0, ION_HEAP_MULTIMEDIA, 0, 0];
        call(ion, ION_ALLOC, alloc.as_mut_ptr().cast(), "ion alloc")?;
        let handle = alloc[4] as i32;
        // From here on the handle is freed by `drop` if a later step fails.
        let mut buffer =
            IonBuffer { ion, handle, share: File::open("/dev/null")?, cpu: ptr::null_mut(), len, device_address: 0 };
        let mut config = [ION_MM_CONFIG_BUFFER, handle as u32, port, 0, 0, 0, 0, 0];
        buffer.custom(ION_CMD_MULTIMEDIA, &mut config, "ion config buffer")?;
        let mut phys = [ION_SYS_GET_PHYS, handle as u32, 0, len as u32, 0, 0, 0, 0];
        buffer.custom(ION_CMD_SYSTEM, &mut phys, "ion get address")?;
        buffer.device_address = phys[2];
        let mut share = [handle, -1];
        call(ion, ION_SHARE, share.as_mut_ptr().cast(), "ion share")?;
        // SAFETY: the kernel just returned this new file descriptor to us.
        buffer.share = unsafe { <File as std::os::fd::FromRawFd>::from_raw_fd(share[1]) };
        // SAFETY: as in Registers::map.
        let cpu = unsafe {
            mmap(ptr::null_mut(), len, PROT_READ | PROT_WRITE, MAP_SHARED, buffer.share.as_raw_fd(), 0)
        };
        if cpu as isize == -1 {
            return Err(io::Error::other(format!("map ion buffer: {}", io::Error::last_os_error())));
        }
        buffer.cpu = cpu.cast();
        Ok(buffer)
    }

    fn custom(&self, command: u32, data: &mut [u32; 8], what: &str) -> io::Result<()> {
        let mut argument = [command, data.as_mut_ptr() as u32];
        call(self.ion, ION_CUSTOM, argument.as_mut_ptr().cast(), what)
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the mapping is `len` bytes and lives as long as `self`. The ISP
        // may still write to it; callers stop the ISP first or accept tearing.
        unsafe { std::slice::from_raw_parts(self.cpu, self.len) }
    }
}

impl Drop for IonBuffer<'_> {
    fn drop(&mut self) {
        if !self.cpu.is_null() {
            // SAFETY: the mapping came from `mmap` and nothing uses it after this.
            unsafe { munmap(self.cpu.cast(), self.len) };
        }
        let mut handle = [self.handle];
        let _ = call(self.ion, ION_FREE, handle.as_mut_ptr().cast(), "ion free");
    }
}

/// The focus motor, open while the sensor is powered. Closing it lets the kernel
/// driver set the lens down gently (DW9807AF_Release steps it down by 100s).
struct Lens {
    file: File,
}

impl Lens {
    fn open(driver: &str) -> io::Result<Lens> {
        let file = OpenOptions::new().read(true).write(true).open(LENS_DEVICE)?;
        let mut name = [0u8; 32];
        name[..driver.len().min(31)].copy_from_slice(&driver.as_bytes()[..driver.len().min(31)]);
        call(&file, LENS_SET_DRIVER, name.as_mut_ptr().cast(), "lens set driver")?;
        Ok(Lens { file })
    }

    fn move_to(&self, position: u32) -> io::Result<()> {
        // The position is the argument itself, not a pointer to it.
        call(&self.file, LENS_MOVE_TO, position.min(LENS_TOP) as usize as *mut c_void, "lens move")
    }
}

struct Sensor<'a> {
    file: &'a File,
    socket: u32,
}

impl Sensor<'_> {
    fn feature(&self, feature: u32, value: u32) -> io::Result<()> {
        // The drivers read these values as 64-bit numbers.
        let mut para = [value, 0u32];
        let mut len: u32 = 8;
        let mut argument = [self.socket, feature, para.as_mut_ptr() as u32, &mut len as *mut u32 as u32];
        call(self.file, SENSOR_FEATURE, argument.as_mut_ptr().cast(), "sensor feature")
    }

    fn set_exposure(&self, exposure: Exposure) -> io::Result<()> {
        self.feature(FEATURE_SHUTTER, exposure.shutter)?;
        self.feature(FEATURE_GAIN, exposure.gain)
    }
}

/// The sensor clock: the PLL through the sensor driver, then the TG1 and TG2
/// clock outputs in seninf, as SeninfDrvImp::setMclk1/2 do for 24 MHz. Stock
/// Android left 0x00010001 in both dividers, as this writes.
///
/// Each TG's clock reaches its pad (GPIO 45 for TG1, 46 for TG2) only while its
/// seninf block is enabled, bit 0 of SENINF1_CTRL or SENINF2_CTRL. Stock Android's
/// HAL enables those at its init; without them the kernel's power-on turns the
/// clock on in seninf, no clock leaves the chip, and the sensor never answers on
/// I2C. Found under stock Android on 2026-11-29 (README, Camera).
fn mclk(sensor: &File, seninf: &Registers, on: bool) -> io::Result<()> {
    let mut pll = [u32::from(on), 1u32]; // { on; source 1 = 48 MHz }
    call(sensor, SENSOR_SET_MCLK_PLL, pll.as_mut_ptr().cast(), "mclk pll")?;
    for (phase, clock, control) in [(0x200, 0x204, 0x100), (0x600, 0x604, 0x500)] {
        if !on {
            seninf.clear(phase, 1 << 31);
            continue;
        }
        seninf.set(control, 1); // SENINF_EN
        seninf.set(phase, 1 << 31); // PCEN
        seninf.set(0x000, 0xC00);
        seninf.write(clock, (seninf.read(clock) & !0x3F_3F3F) | 1 | (1 << 16)); // 48 MHz / 2
        let mut value = seninf.read(phase);
        value &= !((1 << 2) | (1 << 28) | (1 << 6) | 3);
        value |= 1; // TGCLK_SEL
        seninf.write(phase, value);
    }
    Ok(())
}

/// Seninf setup for a MIPI sensor on seninf `n` through the NCSI2 receiver:
/// setSeninfNCtrl, the MIPI analog calibration and setSeninfNNCSI2 for RAW10.
/// On the J2 this gives the NCSI2 control values stock Android had
/// (0x0589617F for the rear camera's four lanes, 0x05896173 for the front's two).
fn seninf_ncsi2(seninf: &Registers, mipi: &Registers, n: usize, lanes: u32) {
    let s = 0x400 * (n - 1);
    let a = 0x800 + 0x400 * (n - 1);
    seninf.set(s + 0x100, 1);
    seninf.field(s + 0x100, 28, 3, 0); // 10-bit pad
    seninf.field(s + 0x100, 12, 4, 8); // source: MIPI
    for offset in [76, 80] {
        mipi.write(a + offset, mipi.read(a + offset) & 0xFEFB_EFBE);
    }
    for offset in [0, 4, 8, 12, 16] {
        mipi.set(a + offset, 8);
    }
    mipi.set(a + 36, 1);
    thread::sleep(Duration::from_micros(30));
    mipi.set(a + 32, 3);
    thread::sleep(Duration::from_micros(1));
    for offset in [0, 4, 8, 12, 16] {
        mipi.set(a + offset, 1);
    }
    for bit in [0x10, 1, 2, 4, 8] {
        seninf.set(s + 0x3D8, bit);
    }
    seninf.set(s + 0x338, 1);
    seninf.write(s + 0x33C, 0x1541);
    seninf.set(s + 0x338, 4);
    thread::sleep(Duration::from_micros(500));
    seninf.clear(s + 0x338, 1);
    for bit in [0x10, 1, 2, 4, 8] {
        seninf.clear(s + 0x3D8, bit);
    }
    let settle = 85 * 300 / 1000;
    seninf.write(s + 0x3AC, 0);
    seninf.write(s + 0x100, (seninf.read(s + 0x100) & !0xF000) | 0x8000);
    seninf.clear(s + 0x3A0, 0x80);
    seninf.write(s + 0x3A8, (settle << 8) & 0xFFFF);
    seninf.set(s + 0x3A0, ((1 << (lanes + 1)) - 1) | (1 << 16) | 0x400_0000 | 0x10);
    seninf.write(s + 0x3B0, 0x8000_7FFF);
}

/// Mux 0 takes MIPI data in RAW format and feeds the ISP's TG1
/// (SeninfDrvImp::setSeninf1MuxCtrl and setSeninfTopMuxCtrl). Gives the
/// 0x9EFF8080 stock Android had.
fn seninf_mux(seninf: &Registers, from: usize) {
    let r = 0x120;
    seninf.set(r, 1 << 31);
    seninf.field(r, 12, 4, 8);
    seninf.clear(r, 0x100);
    seninf.write(r, (seninf.read(r) & !0x3000_0000) | 0x1000_0000);
    seninf.write(r, (seninf.read(r) & !0x0FC0_0000) | 0x0EC0_0000);
    seninf.set(r, 0x3F_0000);
    seninf.field(r, 10, 1, 0);
    seninf.field(r, 9, 1, 0);
    seninf.write(0x8, (seninf.read(0x8) & 0xFFF0) | (from as u32 - 1));
}

fn frame_count(isp: &Registers) -> u32 {
    isp.read(TG_INTER_ST) >> 24
}

/// Waits until `count` more frames have been written, or about a second each.
fn wait_frames(isp: &Registers, count: u32) -> io::Result<u32> {
    let start = frame_count(isp);
    let deadline = Instant::now() + Duration::from_millis(1000 * u64::from(count) + 500);
    loop {
        let done = frame_count(isp).wrapping_sub(start) & 0xFF;
        if done >= count {
            return Ok(done);
        }
        if Instant::now() > deadline {
            let size = isp.read(TG_FRMSIZE_ST);
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "the camera sends no frames (TG status {:#010x}, frame size {:#010x})",
                    isp.read(TG_INTER_ST),
                    size
                ),
            ));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// An open, streaming camera: the ISP writes each frame into `buffer`.
struct Session<'a> {
    camera: &'a Camera,
    sensor: Sensor<'a>,
    isp: &'a Registers,
    buffer: &'a IonBuffer<'a>,
    lens: Option<Lens>,
}

impl Session<'_> {
    fn mean_level(&self, raw: &[u8]) -> f32 {
        let camera = self.camera;
        photo::mean_level(raw, camera.stride(), camera.width, camera.height, 16)
    }

    /// Auto exposure within `limits` until it settles, from `exposure`; returns
    /// the exposure and the last mean level, and counts frames in `frames`.
    fn settle_exposure(
        &self,
        mut exposure: Exposure,
        limits: ExposureLimits,
        frames: &mut u32,
    ) -> io::Result<(Exposure, f32)> {
        let mut mean = 0.0;
        for _ in 0..8 {
            *frames += wait_frames(self.isp, 1)?;
            mean = self.mean_level(self.buffer.bytes());
            if photo::exposure_settled(mean, exposure, limits) {
                break;
            }
            exposure = photo::next_exposure(exposure, mean, limits);
            self.sensor.set_exposure(exposure)?;
            // The sensors apply a new exposure one or two frames later.
            *frames += wait_frames(self.isp, 2)?;
        }
        Ok((exposure, mean))
    }

    /// Contrast autofocus over the lens's calibrated range, scoring the middle of
    /// each frame, then back to the sharpest position. `None` for a camera
    /// without a focus motor. The sweep goes one way in small steps with a few
    /// frames each, and the return waits for the score to come back, so that a
    /// lens still moving is not scored.
    fn focus(&self, frames: &mut u32) -> io::Result<Option<Focus>> {
        let Some(lens) = &self.lens else { return Ok(None) };
        let camera = self.camera;
        let stride = camera.stride();
        let (top, bottom) = (camera.height / 3 & !1, (2 * camera.height / 3 + 2).min(camera.height) & !1);
        let mut scratch = vec![0u8; stride * camera.height];
        let mut score_now = |frames: &mut u32, wait: u32| -> io::Result<f32> {
            *frames += wait_frames(self.isp, wait)?;
            // Copy the middle out at once, ahead of the ISP's next frame.
            let bytes = self.buffer.bytes();
            scratch[top * stride..bottom * stride].copy_from_slice(&bytes[top * stride..bottom * stride]);
            Ok(photo::sharpness(&scratch, stride, camera.width, camera.height, camera.format))
        };

        let (near, far) = lens_range();
        lens.move_to(near)?;
        thread::sleep(Duration::from_millis(300));
        let mut scores: Vec<(u32, f32)> = Vec::new();
        for position in (near..=far).step_by(FOCUS_STEP as usize) {
            lens.move_to(position)?;
            // The frame in progress was partly exposed before the move.
            scores.push((position, score_now(frames, 3)?));
        }
        let (position, peak) = scores.iter().copied().fold((near, f32::MIN), |a, b| if b.1 > a.1 { b } else { a });

        // Back to the sharpest, until the score returns (or a second passes).
        lens.move_to(position)?;
        let mut settle = 0;
        for _ in 0..30 {
            settle += 1;
            if score_now(frames, 1)? >= 0.9 * peak {
                break;
            }
        }
        Ok(Some(Focus { position, scores, settle_frames: settle }))
    }
}

/// Powers the camera, starts streaming with exposure `start`, runs `body`, then
/// stops streaming and powers the camera off whatever `body` returned.
fn session<T>(camera: &Camera, start: Exposure, body: impl FnOnce(&Session) -> io::Result<T>) -> io::Result<T> {
    ensure_nodes()?;
    let isp_file = OpenOptions::new().read(true).write(true).open(ISP_DEVICE)?;
    let sensor_file = OpenOptions::new().read(true).write(true).open(SENSOR_DEVICE)?;
    let ion = OpenOptions::new().read(true).write(true).open(ION_DEVICE)?;
    call_plain(&isp_file, ISP_RESET, "isp reset")?;
    let isp = Registers::map(&isp_file, ISP_BASE, 0x1_0000)?;
    let seninf = Registers::map(&isp_file, SENINF_BASE, 0x4000)?;
    let mipi = Registers::map(&isp_file, MIPI_BASE, 0x3000)?;
    let buffer = IonBuffer::new(&ion, camera.stride() * camera.height, M4U_PORT_IMGO)?;

    // SeninfDrvImp::init, then the sensor clock.
    for offset in [0x120, 0x520, 0x920, 0xD20] {
        seninf.set(offset, 1 << 31);
    }
    for offset in [0x100, 0x500, 0x900] {
        seninf.set(offset, 1);
    }
    mclk(&sensor_file, &seninf, true)?;

    let result = (|| {
        let mut drivers = [(camera.socket << 16) | camera.list_index, 0u32];
        call(&sensor_file, SENSOR_SET_DRIVER, drivers.as_mut_ptr().cast(), "sensor set driver")?;
        let mut current = camera.socket;
        call(&sensor_file, SENSOR_SET_CURRENT, (&mut current as *mut u32).cast(), "sensor set current")?;
        call_plain(&sensor_file, SENSOR_OPEN, "sensor open")?;
        let sensor = Sensor { file: &sensor_file, socket: camera.socket };
        // The focus motor is powered with the sensor.
        let lens = camera.lens.map(Lens::open).transpose()?;
        start_streaming(camera, &sensor, &isp, &seninf, &mipi, &buffer, start)?;
        body(&Session { camera, sensor, isp: &isp, buffer: &buffer, lens })
    })();

    isp.clear(TG_VF_CON, 1);
    isp.write(CTL_EN_P1_DMA, 0);
    isp.write(CTL_EN_P1, 0);
    let _ = call_plain(&sensor_file, SENSOR_CLOSE, "sensor close");
    let _ = mclk(&sensor_file, &seninf, false);
    result
}

/// Pass 1 from TG1 to IMGO, pure raw RAW10 into `buffer`.
fn setup_pass1(camera: &Camera, isp: &Registers, buffer: &IonBuffer) {
    let stride = camera.stride() as u32;
    isp.write(CTL_CQ_EN, 0);
    isp.write(CTL_INT_P1_EN, 0);
    // No double buffering, so that every write takes effect at once.
    isp.write(CTL_SEL_GLOBAL, 0);
    isp.write(CTL_SCENARIO, 0); // ISP_SCENARIO_IC, sub mode RAW
    isp.write(CTL_FMT_SEL_P1, FMT_SEL_RAW10);
    isp.write(CTL_SEL_P1, SEL_P1_PURE_RAW);
    isp.write(CTL_CLK_EN, CLK_EN_STOCK);
    isp.write(CTL_IMGO_FBC, 0);
    isp.write(IMGO_BASE, buffer.device_address);
    isp.write(IMGO_OFST, 0);
    isp.write(IMGO_XSIZE, (camera.width * 10 / 8) as u32 - 1);
    isp.write(IMGO_YSIZE, camera.height as u32 - 1);
    isp.write(IMGO_STRIDE, stride | IMGO_BUS_SIZE);
    isp.write(IMGO_CON, IMGO_CON_STOCK);
    isp.write(IMGO_CON2, IMGO_CON2_STOCK);
    isp.write(IMGO_CROP, 0);
    isp.write(CTL_EN_P1, EN_P1_TG1 | EN_P1_PAK);
    isp.write(CTL_EN_P1_DMA, EN_P1_DMA_IMGO);
}

fn start_streaming(
    camera: &Camera,
    sensor: &Sensor,
    isp: &Registers,
    seninf: &Registers,
    mipi: &Registers,
    buffer: &IonBuffer,
    start: Exposure,
) -> io::Result<()> {
    // HalSensor::seninfControl for this sensor.
    let first = camera.first_pixel as u32;
    isp.field(TG_GRAB_PXL, 16, 15, first + camera.width as u32);
    isp.field(TG_GRAB_PXL, 0, 15, first);
    isp.field(TG_GRAB_LIN, 16, 13, camera.height as u32);
    isp.field(TG_GRAB_LIN, 0, 13, 0);
    isp.clear(TG_PATH_CFG, 3);
    seninf_mux(seninf, camera.seninf);
    isp.set(TG_SEN_MODE, 1 | 4);
    isp.set(TG_VF_CON, 0x1000);
    isp.clear(TG_VF_CON, 2);
    seninf_ncsi2(seninf, mipi, camera.seninf, camera.lanes);

    // Sensor: the full-size scenario, which starts streaming, and a first exposure.
    let mut window = [0u8; 256];
    let mut config = [0u8; 256];
    let mut control = [camera.socket, SCENARIO_CAPTURE, window.as_mut_ptr() as u32, config.as_mut_ptr() as u32];
    call(sensor.file, SENSOR_CONTROL, control.as_mut_ptr().cast(), "sensor scenario")?;
    sensor.set_exposure(start)?;

    setup_pass1(camera, isp, buffer);
    isp.set(TG_VF_CON, 1);
    Ok(())
}

/// Auto exposure at video frame rates, autofocus, then auto exposure again with
/// the longer photo shutter allowed, and one whole frame with the ISP stopped.
/// Focusing at 30 fps keeps it quick; the longer shutter then trades a slower
/// frame for less gain, and so less noise, in dim light.
fn photo_frame(session: &Session, start: Exposure) -> io::Result<Frame> {
    let (camera, isp) = (session.camera, session.isp);
    let mut frames = wait_frames(isp, 2)?;
    let size = isp.read(TG_FRMSIZE_ST);
    let sensor_frame = (size >> 16, size & 0xFFFF);
    let (mut exposure, mut mean) = session.settle_exposure(start, camera.limits, &mut frames)?;
    let focus = session.focus(&mut frames)?;
    if camera.photo_max_shutter > camera.limits.max_shutter {
        let limits = ExposureLimits { max_shutter: camera.photo_max_shutter, ..camera.limits };
        (exposure, mean) = session.settle_exposure(exposure, limits, &mut frames)?;
    }

    // Stop after the frame in progress, so the buffer holds one whole frame.
    frames += wait_frames(isp, 1)?;
    isp.clear(TG_VF_CON, 1);
    thread::sleep(Duration::from_millis(150));
    Ok(Frame { raw: session.buffer.bytes().to_vec(), exposure, mean_level: mean, frames, sensor_frame, focus })
}

/// Waits for the next frame after `last` (a frame count), returning the new count.
fn next_frame(isp: &Registers, last: u32) -> io::Result<u32> {
    let deadline = Instant::now() + Duration::from_millis(1500);
    loop {
        let count = frame_count(isp);
        if count != last {
            return Ok(count);
        }
        if Instant::now() > deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the camera sends no frames"));
        }
        thread::sleep(Duration::from_millis(2));
    }
}

/// Copies the lines `develop_scaled` reads at `step`, leaving the rest as they
/// were. Done right after a frame ends, this stays ahead of the ISP writing the
/// next frame into the same buffer from the top.
fn copy_lines(from: &[u8], to: &mut [u8], stride: usize, height: usize, step: usize) {
    for quad_row in (0..height / 2).step_by(step) {
        let start = 2 * quad_row * stride;
        let end = (start + 2 * stride).min(from.len()).min(to.len());
        to[start..end].copy_from_slice(&from[start..end]);
    }
}

/// How a live view went.
pub struct LiveSummary {
    /// Frames handed to the caller, and sensor frames passed over meanwhile.
    pub sent: u32,
    pub skipped: u32,
    pub width: usize,
    pub height: usize,
    pub exposure: Exposure,
    pub elapsed: Duration,
    /// Total time spent copying, developing and in the caller.
    pub copying: Duration,
    pub developing: Duration,
    pub delivering: Duration,
    /// Where autofocus put the lens at the start, for a lens that focuses.
    pub focus: Option<Focus>,
}

/// Live video: hands a developed image of every frame it keeps up with to
/// `each`, until `each` fails (for example when a viewer leaves) or `limit`
/// passes. Auto exposure keeps adjusting. Fails at once if the camera is busy.
pub fn live(
    camera: &Camera,
    limit: Duration,
    mut each: impl FnMut(photo::Rgb) -> io::Result<()>,
) -> io::Result<LiveSummary> {
    let _busy = BUSY.try_lock().map_err(|_| busy())?;
    let started = Instant::now();
    let start = remembered_exposure(camera);
    let mut summary = LiveSummary {
        sent: 0,
        skipped: 0,
        width: 0,
        height: 0,
        exposure: start,
        elapsed: Duration::ZERO,
        copying: Duration::ZERO,
        developing: Duration::ZERO,
        delivering: Duration::ZERO,
        focus: None,
    };
    let stride = camera.stride();
    let result = session(camera, start, |session| {
        // Focus once at the start, with the exposure settled first so that the
        // frames are worth scoring.
        if session.lens.is_some() {
            let mut frames = wait_frames(session.isp, 2)?;
            (summary.exposure, _) = session.settle_exposure(summary.exposure, camera.limits, &mut frames)?;
            summary.focus = session.focus(&mut frames)?;
        }
        let mut raw = vec![0u8; stride * camera.height];
        let mut since_change = 0;
        let mut count = frame_count(session.isp);
        while started.elapsed() < limit {
            let next = next_frame(session.isp, count)?;
            summary.skipped += (next.wrapping_sub(count) & 0xFF).saturating_sub(1);
            count = next;

            let t = Instant::now();
            copy_lines(session.buffer.bytes(), &mut raw, stride, camera.height, camera.live_step);
            summary.copying += t.elapsed();

            // A new exposure shows up a frame or two later, so wait before judging it.
            since_change += 1;
            if since_change >= 3 {
                let mean = session.mean_level(&raw);
                if !photo::exposure_settled(mean, summary.exposure, camera.limits) {
                    summary.exposure = photo::next_exposure(summary.exposure, mean, camera.limits);
                    session.sensor.set_exposure(summary.exposure)?;
                    since_change = 0;
                }
            }

            let t = Instant::now();
            let image = photo::develop_scaled(
                &raw,
                stride,
                camera.width,
                camera.height,
                camera.format,
                camera.rotation,
                camera.live_step,
            );
            summary.developing += t.elapsed();
            (summary.width, summary.height) = (image.width, image.height);

            // The caller failing ends the view; it is not the camera's failure.
            let t = Instant::now();
            let delivered = each(image);
            summary.delivering += t.elapsed();
            if delivered.is_err() {
                break;
            }
            summary.sent += 1;
        }
        Ok(())
    });
    remember_exposure(camera, summary.exposure);
    summary.elapsed = started.elapsed();
    result.map(|()| summary)
}
