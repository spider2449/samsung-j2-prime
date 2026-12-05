//! The Mali-T720 GPU, through the stock Android GL libraries.
//!
//! The GPU's user-space driver, `libGLES_mali.so`, is built for bionic, so the
//! drawing is done by `tools/gpu-probe`, a small bionic program embedded in this
//! init and written to /run when first used. It draws a view of the Mandelbrot set
//! with a fragment shader into an off-screen buffer, and saves it as a PPM file.

/// A view of the Mandelbrot set: its center and half its width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub x: f64,
    pub y: f64,
    pub half_width: f64,
    pub iterations: u32,
}

/// A tour, deeper each time, into the valley between the two largest parts.
/// Single-precision floats on the GPU stop it near a width of 1e-4.
pub const VIEWS: &[View] = &[
    View { x: -0.7, y: 0.0, half_width: 1.5, iterations: 128 },
    View { x: -0.745, y: 0.12, half_width: 0.15, iterations: 256 },
    View { x: -0.7435, y: 0.1314, half_width: 0.02, iterations: 384 },
    View { x: -0.74364, y: 0.13182, half_width: 0.002, iterations: 512 },
    View { x: -0.743643, y: 0.131825, half_width: 0.0003, iterations: 768 },
];

/// The probe's square size in pixels, which fits the panel's width.
pub const SIZE: usize = 512;

/// What a drawing took, from the probe's output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Vendor, renderer and version, as GL gives them.
    pub renderer: String,
    pub setup_ms: u32,
    pub draw_ms: u32,
}

impl Report {
    /// Reads the probe's two lines: "EGL 1.4, ARM, Mali-T720, OpenGL ES 3.1 v1.r7p0..."
    /// and "512x512, 128 iterations: setup 98 ms, draw 85 ms, saved ...".
    pub fn parse(output: &str) -> Option<Report> {
        let mut lines = output.lines().filter(|line| !line.starts_with("WARNING"));
        let renderer = lines.next()?.split_once(", ")?.1.trim().to_string();
        let times = lines.next()?;
        let number_after = |label: &str| -> Option<u32> {
            times.split(label).nth(1)?.trim_start().split(' ').next()?.parse().ok()
        };
        Some(Report { renderer, setup_ms: number_after("setup")?, draw_ms: number_after("draw")? })
    }

    /// The GPU's name, as "Mali-T720" in "ARM, Mali-T720, OpenGL ES 3.1 ...".
    pub fn gpu(&self) -> &str {
        self.renderer.split(", ").nth(1).unwrap_or(&self.renderer)
    }

    /// One short line, for the panel.
    pub fn text(&self) -> String {
        format!("{} drew it in {} ms", self.gpu(), self.draw_ms)
    }

    /// The whole story, for the console.
    pub fn details(&self, view: &View) -> String {
        format!(
            "{}: {} iterations a pixel, {}x{} pixels, width {}, drawn in {} ms after {} ms of setup",
            self.renderer,
            view.iterations,
            SIZE,
            SIZE,
            view.half_width * 2.0,
            self.draw_ms,
            self.setup_ms
        )
    }
}

/// Reads a binary PPM (P6, 8 bits) into RGB bytes.
pub fn parse_ppm(bytes: &[u8]) -> Option<crate::photo::Rgb> {
    let mut fields = Vec::new();
    let mut at = 0;
    while fields.len() < 4 {
        while bytes.get(at)?.is_ascii_whitespace() {
            at += 1;
        }
        let start = at;
        while !bytes.get(at)?.is_ascii_whitespace() {
            at += 1;
        }
        fields.push(std::str::from_utf8(&bytes[start..at]).ok()?);
    }
    // One whitespace byte ends the header.
    at += 1;
    let (width, height): (usize, usize) = (fields[1].parse().ok()?, fields[2].parse().ok()?);
    if fields[0] != "P6" || fields[3] != "255" {
        return None;
    }
    let data = bytes.get(at..at + width * height * 3)?.to_vec();
    Some(crate::photo::Rgb { width, height, data })
}

#[cfg(target_os = "linux")]
pub use device::*;

#[cfg(target_os = "linux")]
mod device {
    use super::*;
    use std::fs;
    use std::io;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    const PROGRAM: &str = "/run/gpu-probe";
    const IMAGE: &str = "/run/gpu.ppm";
    /// The GPU, and the memory allocator its driver shares buffers through.
    const DEVICES: &[(&str, &str)] = &[("/dev/mali0", "mali0"), ("/dev/ion", "ion")];

    #[cfg(gpu_probe)]
    const PROBE: &[u8] = include_bytes!(env!("GPU_PROBE"));
    #[cfg(not(gpu_probe))]
    const PROBE: &[u8] = &[];

    /// Draws a view with the GPU.
    pub fn draw(view: &View) -> io::Result<(crate::photo::Rgb, Report)> {
        prepare()?;
        let output = crate::pid1::stock_command(PROGRAM)
            .args([
                IMAGE.to_string(),
                SIZE.to_string(),
                view.iterations.to_string(),
                view.x.to_string(),
                view.y.to_string(),
                view.half_width.to_string(),
            ])
            .stderr(std::process::Stdio::null())
            .output_waited()?;
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        if !output.status.success() {
            return Err(io::Error::other(format!("the probe failed ({}): {}", output.status, text.trim())));
        }
        let report = Report::parse(&text).ok_or_else(|| io::Error::other(format!("unexpected probe output: {text}")))?;
        let image = parse_ppm(&fs::read(IMAGE)?).ok_or_else(|| io::Error::other("bad image from the probe"))?;
        let _ = fs::remove_file(IMAGE);
        Ok((image, report))
    }

    fn prepare() -> io::Result<()> {
        if PROBE.is_empty() {
            return Err(io::Error::other("built without the GPU probe (tools/gpu-probe)"));
        }
        if fs::metadata(PROGRAM).map(|meta| meta.len() as usize) .ok() != Some(PROBE.len()) {
            fs::write(PROGRAM, PROBE)?;
            fs::set_permissions(PROGRAM, fs::Permissions::from_mode(0o755))?;
        }
        for (path, name) in DEVICES {
            if !Path::new(path).exists() {
                let dev = fs::read_to_string(format!("/sys/class/misc/{name}/dev"))?;
                let (major, minor) =
                    crate::usb::parse_dev(&dev).ok_or_else(|| io::Error::other(format!("bad device number: {dev}")))?;
                crate::pid1::make_char_device(path, major, minor, 0o600)?;
            }
        }
        Ok(())
    }

    /// `Command::output` while the reaper leaves the child alone.
    trait OutputWaited {
        fn output_waited(&mut self) -> io::Result<std::process::Output>;
    }

    impl OutputWaited for std::process::Command {
        fn output_waited(&mut self) -> io::Result<std::process::Output> {
            crate::pid1::with_child_waited(|| self.output())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_probe_report() {
        let output = "WARNING: linker: /run/gpu-probe: unsupported flags DT_FLAGS_1=0x8000001\n\
EGL 1.4, ARM, Mali-T720, OpenGL ES 3.1 v1.r7p0-02rel0.4ea33e6671ff828e33c99c982634cd65\n\
512x512, 512 iterations: setup 98 ms, draw 85 ms, saved /run/gpu.ppm\n";
        let report = Report::parse(output).unwrap();
        assert_eq!(report.renderer, "ARM, Mali-T720, OpenGL ES 3.1 v1.r7p0-02rel0.4ea33e6671ff828e33c99c982634cd65");
        assert_eq!((report.setup_ms, report.draw_ms), (98, 85));
        assert_eq!(report.text(), "Mali-T720 drew it in 85 ms");
        assert_eq!(Report::parse("nothing"), None);
    }

    #[test]
    fn reads_a_ppm() {
        let mut bytes = b"P6\n2 1\n255\n".to_vec();
        bytes.extend([1, 2, 3, 4, 5, 6]);
        let image = parse_ppm(&bytes).unwrap();
        assert_eq!((image.width, image.height, image.data), (2, 1, vec![1, 2, 3, 4, 5, 6]));
        assert!(parse_ppm(b"P6\n2 1\n255\n\x01").is_none());
        assert!(parse_ppm(b"P3\n1 1\n255\n\x01\x02\x03").is_none());
    }

    #[test]
    fn views_go_deeper() {
        assert!(VIEWS.windows(2).all(|pair| pair[1].half_width < pair[0].half_width));
    }
}
