//! The photos taken on the panel, kept on /data: each as a JPEG, a preview the size
//! of the screen and a square thumbnail. The previews are binary PPM, so the panel
//! shows them without decoding JPEG.

use crate::photo::{self, Rgb};

pub const DIR: &str = "/data/j2/photos";
/// The viewer's photo fits in this, a 3:4 portrait photo exactly.
pub const PREVIEW_WIDTH: usize = 540;
pub const PREVIEW_HEIGHT: usize = 720;
/// The grid's squares, four to a row of 540 with 2-pixel gaps.
pub const THUMB: usize = 133;

/// `IMG_20261205_210700.jpg`, from the local time; a counter after it keeps two in
/// one second apart.
pub fn photo_name(clock: Option<crate::home::Clock>, seconds: u32, uptime: u64, extra: u32) -> String {
    let stem = match clock {
        Some(clock) => format!(
            "IMG_{:04}{:02}{:02}_{:02}{:02}{:02}",
            clock.year, clock.month, clock.day, clock.hour, clock.minute, seconds
        ),
        // Before the clock is set, by uptime, which sorts before any dated name.
        None => format!("IMG_0_{uptime:010}"),
    };
    if extra == 0 {
        format!("{stem}.jpg")
    } else {
        format!("{stem}_{extra}.jpg")
    }
}

/// A name the store could have made: no path in it, a JPEG.
pub fn valid_name(name: &str) -> bool {
    name.starts_with("IMG_")
        && name.ends_with(".jpg")
        && name.len() <= 64
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'.')
}

/// `5 December 2026, 21:07` from a name the store made, or the name itself.
pub fn caption(name: &str) -> String {
    const MONTHS: [&str; 12] =
        ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let digits: Vec<u32> = name.bytes().filter(u8::is_ascii_digit).map(|byte| u32::from(byte - b'0')).collect();
    let number = |range: std::ops::Range<usize>| digits.get(range).map(|part| part.iter().fold(0, |sum, &d| sum * 10 + d));
    match (number(0..4), number(4..6), number(6..8), number(8..10), number(10..12)) {
        (Some(year), Some(month @ 1..=12), Some(day), Some(hour), Some(minute)) if name.starts_with("IMG_2") => {
            format!("{day} {} {year}, {hour:02}:{minute:02}", MONTHS[month as usize - 1])
        }
        _ => name.trim_end_matches(".jpg").to_string(),
    }
}

/// Newest first: the names sort by time.
pub fn sort_newest_first(names: &mut [String]) {
    names.sort_by(|a, b| b.cmp(a));
}

/// A binary PPM of the image.
pub fn encode_ppm(image: &Rgb) -> Vec<u8> {
    let mut bytes = format!("P6\n{} {}\n255\n", image.width, image.height).into_bytes();
    bytes.extend_from_slice(&image.data);
    bytes
}

/// Reads a binary PPM as `encode_ppm` writes it.
pub fn decode_ppm(bytes: &[u8]) -> Option<Rgb> {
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
    if fields[0] != "P6" || fields[3] != "255" || width == 0 || height == 0 || width * height > 4096 * 4096 {
        return None;
    }
    let data = bytes.get(at..at + width * height * 3)?.to_vec();
    Some(Rgb { width, height, data })
}

/// The middle square of an image, shrunk to `side`.
pub fn square_thumbnail(image: &Rgb, side: usize) -> Rgb {
    let edge = image.width.min(image.height);
    let (left, top) = ((image.width - edge) / 2, (image.height - edge) / 2);
    let mut data = Vec::with_capacity(edge * edge * 3);
    for row in top..top + edge {
        let start = (row * image.width + left) * 3;
        data.extend_from_slice(&image.data[start..start + edge * 3]);
    }
    photo::fit(&Rgb { width: edge, height: edge, data }, side, side)
}

#[cfg(target_os = "linux")]
pub use store::*;

#[cfg(target_os = "linux")]
mod store {
    use super::*;
    use std::fs;
    use std::io;
    use std::path::PathBuf;

    fn preview_path(name: &str) -> PathBuf {
        PathBuf::from(DIR).join(".previews").join(name.replace(".jpg", ".ppm"))
    }

    fn thumb_path(name: &str) -> PathBuf {
        PathBuf::from(DIR).join(".thumbs").join(name.replace(".jpg", ".ppm"))
    }

    fn checked(name: &str) -> io::Result<()> {
        if valid_name(name) {
            Ok(())
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidInput, "not a photo name"))
        }
    }

    /// Keeps a photo with its preview and thumbnail, and returns its name.
    pub fn save(jpeg: &[u8], image: &Rgb, unix_time: u64, uptime: u64) -> io::Result<String> {
        fs::create_dir_all(PathBuf::from(DIR).join(".previews"))?;
        fs::create_dir_all(PathBuf::from(DIR).join(".thumbs"))?;
        let clock = crate::home::Clock::at(unix_time);
        let seconds = ((unix_time as i64 + crate::home::UTC_OFFSET_SECONDS) % 60) as u32;
        let mut extra = 0;
        let name = loop {
            let name = photo_name(clock, seconds, uptime, extra);
            if !PathBuf::from(DIR).join(&name).exists() {
                break name;
            }
            extra += 1;
        };
        let preview = photo::fit(image, PREVIEW_WIDTH, PREVIEW_HEIGHT);
        fs::write(preview_path(&name), encode_ppm(&preview))?;
        fs::write(thumb_path(&name), encode_ppm(&square_thumbnail(&preview, THUMB)))?;
        // The JPEG last, since listing looks for it.
        let temporary = PathBuf::from(DIR).join(format!(".{name}.part"));
        fs::write(&temporary, jpeg)?;
        fs::rename(&temporary, PathBuf::from(DIR).join(&name))?;
        Ok(name)
    }

    /// The photos' names, newest first.
    pub fn list() -> io::Result<Vec<String>> {
        let mut names = Vec::new();
        match fs::read_dir(DIR) {
            Ok(entries) => {
                for entry in entries {
                    let name = entry?.file_name().to_string_lossy().into_owned();
                    if valid_name(&name) {
                        names.push(name);
                    }
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
        sort_newest_first(&mut names);
        Ok(names)
    }

    /// A photo's thumbnail, made again from its preview if it is missing.
    pub fn thumbnail(name: &str) -> io::Result<Rgb> {
        checked(name)?;
        if let Some(image) = fs::read(thumb_path(name)).ok().and_then(|bytes| decode_ppm(&bytes)) {
            return Ok(image);
        }
        let thumb = square_thumbnail(&preview(name)?, THUMB);
        let _ = fs::write(thumb_path(name), encode_ppm(&thumb));
        Ok(thumb)
    }

    pub fn preview(name: &str) -> io::Result<Rgb> {
        checked(name)?;
        decode_ppm(&fs::read(preview_path(name))?).ok_or_else(|| io::Error::other("the preview is damaged"))
    }

    pub fn jpeg(name: &str) -> io::Result<Vec<u8>> {
        checked(name)?;
        fs::read(PathBuf::from(DIR).join(name))
    }

    pub fn delete(name: &str) -> io::Result<()> {
        checked(name)?;
        fs::remove_file(PathBuf::from(DIR).join(name))?;
        let _ = fs::remove_file(preview_path(name));
        let _ = fs::remove_file(thumb_path(name));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_sort_by_time_and_carry_no_path() {
        // 2026-12-05 21:07:09 in Taiwan.
        let clock = crate::home::Clock::at(1_796_428_800 + 13 * 3600 + 7 * 60 + 9);
        assert_eq!(photo_name(clock, 9, 0, 0), "IMG_20261205_210709.jpg");
        assert_eq!(photo_name(clock, 9, 0, 2), "IMG_20261205_210709_2.jpg");
        assert_eq!(photo_name(None, 0, 42, 0), "IMG_0_0000000042.jpg");
        assert!(valid_name("IMG_20261205_210709_2.jpg"));
        for bad in ["IMG_../x.jpg", "IMG_1.ppm", "x.jpg", "IMG_/etc.jpg", "IMG_a b.jpg"] {
            assert!(!valid_name(bad), "{bad}");
        }
        let mut names = vec!["IMG_0_0000000042.jpg".to_string(), "IMG_20261205_210709.jpg".to_string(), "IMG_20261206_080000.jpg".to_string()];
        sort_newest_first(&mut names);
        assert_eq!(names[0], "IMG_20261206_080000.jpg");
        assert_eq!(names[2], "IMG_0_0000000042.jpg");
        assert_eq!(caption("IMG_20261205_210709_2.jpg"), "5 December 2026, 21:07");
        assert_eq!(caption("IMG_0_0000000042.jpg"), "IMG_0_0000000042");
    }

    #[test]
    fn ppm_round_trips_and_rejects_junk() {
        let image = Rgb { width: 3, height: 2, data: (0..18).collect() };
        assert_eq!(decode_ppm(&encode_ppm(&image)), Some(image));
        assert_eq!(decode_ppm(b"P6\n3 2\n255\nshort"), None);
        assert_eq!(decode_ppm(b"P3\n1 1\n255\n\x00\x00\x00"), None);
        assert_eq!(decode_ppm(b""), None);
    }

    #[test]
    fn thumbnails_take_the_middle_square() {
        // A 4x8 portrait image: rows 2 to 5 are the middle square, coloured by row.
        let data = (0..8u8).flat_map(|row| [row * 30; 12]).collect();
        let thumb = square_thumbnail(&Rgb { width: 4, height: 8, data }, 4);
        assert_eq!((thumb.width, thumb.height), (4, 4));
        assert_eq!(thumb.data[0], 60);
        assert_eq!(thumb.data[thumb.data.len() - 1], 150);
    }
}
