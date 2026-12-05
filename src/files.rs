//! The file manager's work: listing a folder, reading the start of a file as text or
//! as hex, and deleting. Only regular files are read, opened without blocking, so a
//! device or a file such as /proc/kmsg cannot hang it. Deleting is allowed only under
//! /data and on the microSD card: the rest is the system's.

/// How much of a file the viewer reads.
pub const VIEW_LIMIT: usize = 64 * 1024;
/// Where deleting is allowed.
const DELETABLE: [&str; 2] = ["/data/", "/mnt/sdcard/"];
/// The viewer's hex dump: bytes per line.
const HEX_BYTES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Directory,
    File,
    Link,
    /// A device, pipe or socket: listed, never read.
    Special,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub size: u64,
}

impl Entry {
    /// What the list shows at the right of a row.
    pub fn detail(&self) -> String {
        match self.kind {
            Kind::Directory => String::new(),
            Kind::File => size_text(self.size),
            Kind::Link => "link".to_string(),
            Kind::Special => "device".to_string(),
        }
    }
}

/// Folders first, then by name without regard to case.
pub fn sort(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        (a.kind != Kind::Directory, a.name.to_lowercase(), &a.name).cmp(&(b.kind != Kind::Directory, b.name.to_lowercase(), &b.name))
    });
}

/// `512 B`, `1.2 KB`, `34 MB`, `1.1 GB`.
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// The folder holding a path, or none for `/`.
pub fn parent(path: &str) -> Option<String> {
    if path == "/" {
        return None;
    }
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) => Some("/".to_string()),
        Some(at) => Some(trimmed[..at].to_string()),
        None => Some("/".to_string()),
    }
}

pub fn join(folder: &str, name: &str) -> String {
    if folder.ends_with('/') {
        format!("{folder}{name}")
    } else {
        format!("{folder}/{name}")
    }
}

/// The last part of a path.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().filter(|name| !name.is_empty()).unwrap_or(path)
}

/// Whether the file manager may delete this.
pub fn deletable(path: &str) -> bool {
    !path.split('/').any(|part| part == "..") && DELETABLE.iter().any(|root| path.starts_with(root) && path.len() > root.len())
}

/// Whether the start of a file looks like text: no NUL, and few control bytes.
fn looks_like_text(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(4096)];
    let odd = sample.iter().filter(|&&byte| byte < 0x20 && !matches!(byte, b'\n' | b'\r' | b'\t' | 0x1b)).count();
    !sample.contains(&0) && odd * 50 <= sample.len()
}

/// The viewer's lines, at most `columns` characters each: text wrapped, with tabs
/// as spaces and characters the font lacks as `?`, or a hex dump of binary data.
pub fn view_lines(bytes: &[u8], columns: usize) -> Vec<String> {
    let columns = columns.max(1);
    if !looks_like_text(bytes) {
        return bytes
            .chunks(HEX_BYTES)
            .enumerate()
            .map(|(index, chunk)| {
                let hex: Vec<String> = chunk.iter().map(|byte| format!("{byte:02x}")).collect();
                let text: String = chunk.iter().map(|&byte| if (0x20..0x7f).contains(&byte) { byte as char } else { '.' }).collect();
                format!("{:06x} {:<width$} {text}", index * HEX_BYTES, hex.join(" "), width = HEX_BYTES * 3 - 1)
            })
            .collect();
    }
    let text = String::from_utf8_lossy(bytes);
    let mut lines = Vec::new();
    for line in text.split('\n') {
        let mut shown = String::new();
        for character in line.trim_end_matches('\r').chars() {
            match character {
                '\t' => shown.push_str(&" ".repeat(4 - shown.chars().count() % 4)),
                ' '..='~' => shown.push(character),
                _ => shown.push('?'),
            }
        }
        let characters: Vec<char> = shown.chars().collect();
        if characters.is_empty() {
            lines.push(String::new());
        }
        for piece in characters.chunks(columns) {
            lines.push(piece.iter().collect());
        }
    }
    // A file ending in a newline has no empty last line.
    if text.ends_with('\n') {
        lines.pop();
    }
    lines
}

#[cfg(target_os = "linux")]
pub use disk::*;

#[cfg(target_os = "linux")]
mod disk {
    use super::*;
    use std::fs::{self, OpenOptions};
    use std::io::{self, Read};
    use std::os::unix::fs::OpenOptionsExt;

    const O_NONBLOCK: i32 = 0o4000;

    pub fn list(folder: &str) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::new();
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let (kind, size) = match entry.path().symlink_metadata() {
                Ok(meta) => {
                    let kind = meta.file_type();
                    let kind = if kind.is_dir() {
                        Kind::Directory
                    } else if kind.is_symlink() {
                        // A link to a folder opens like one.
                        if fs::metadata(entry.path()).is_ok_and(|target| target.is_dir()) {
                            Kind::Directory
                        } else {
                            Kind::Link
                        }
                    } else if kind.is_file() {
                        Kind::File
                    } else {
                        Kind::Special
                    };
                    (kind, meta.len())
                }
                Err(_) => (Kind::Special, 0),
            };
            entries.push(Entry { name, kind, size });
        }
        sort(&mut entries);
        Ok(entries)
    }

    /// The start of a regular file, up to VIEW_LIMIT, and its size.
    pub fn read_start(path: &str) -> io::Result<(Vec<u8>, u64)> {
        let meta = fs::metadata(path)?;
        if !meta.is_file() {
            return Err(io::Error::other(if meta.is_dir() { "a folder" } else { "a device, not a file" }));
        }
        let file = OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(path)?;
        let mut bytes = Vec::new();
        match file.take(VIEW_LIMIT as u64).read_to_end(&mut bytes) {
            // Nothing to read yet, from a file like /proc/kmsg.
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
            Err(err) => return Err(err),
            Ok(_) => {}
        }
        Ok((bytes, meta.len()))
    }

    /// Deletes a file, a link, or an empty folder, where deleting is allowed.
    pub fn delete(path: &str) -> io::Result<()> {
        if !deletable(path) {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "only files on /data and the card can be deleted"));
        }
        if fs::symlink_metadata(path)?.is_dir() {
            fs::remove_dir(path)
        } else {
            fs::remove_file(path)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: Kind) -> Entry {
        Entry { name: name.to_string(), kind, size: 0 }
    }

    #[test]
    fn folders_come_first_then_names_without_case() {
        let mut entries = vec![entry("b.txt", Kind::File), entry("Zeta", Kind::Directory), entry("A.txt", Kind::File), entry("alpha", Kind::Directory)];
        sort(&mut entries);
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["alpha", "Zeta", "A.txt", "b.txt"]);
    }

    #[test]
    fn sizes_read_easily() {
        assert_eq!(size_text(512), "512 B");
        assert_eq!(size_text(1536), "1.5 KB");
        assert_eq!(size_text(34 * 1024 * 1024), "34 MB");
        assert_eq!(size_text(31_914_983_424), "30 GB");
    }

    #[test]
    fn paths_go_up_and_join() {
        assert_eq!(parent("/data/j2"), Some("/data".to_string()));
        assert_eq!(parent("/data"), Some("/".to_string()));
        assert_eq!(parent("/"), None);
        assert_eq!(join("/", "data"), "/data");
        assert_eq!(join("/data", "j2"), "/data/j2");
        assert_eq!(file_name("/data/j2/passcode"), "passcode");
        assert_eq!(file_name("/"), "/");
    }

    #[test]
    fn only_data_and_the_card_can_be_deleted() {
        assert!(deletable("/data/j2/photos/IMG_1.jpg"));
        assert!(deletable("/mnt/sdcard/x"));
        for path in ["/data/", "/data", "/system/bin/sh", "/proc/1", "/mnt/sdcard/", "/data/../system", "/dev/null"] {
            assert!(!deletable(path), "{path}");
        }
    }

    #[test]
    fn text_wraps_and_binary_shows_as_hex() {
        let lines = view_lines(b"ab\tc\r\nlong line here\n\xc3\xa9\n", 6);
        assert_eq!(lines, ["ab  c", "long l", "ine he", "re", "?"]);
        assert_eq!(view_lines(b"a\n\nb", 10), ["a", "", "b"]);
        let hex = view_lines(&[0, 1, b'A', b'B', 255, 0, 0, 0, 9], 45);
        assert_eq!(hex[0], "000000 00 01 41 42 ff 00 00 00 ..AB....");
        assert_eq!(hex[1], "000008 09                      .");
        assert!(hex.iter().all(|line| line.len() <= 45));
    }
}
