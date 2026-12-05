//! An Android system property area, and the changes the property service makes.
//!
//! Stock Android programs read properties from a file mapped by bionic, and set
//! them by asking the init through a socket (see `pid1::property_service`). This
//! is the single-file layout that bionic in Android 7.0 reads when
//! `/dev/__properties__` is a file instead of a directory, copied from
//! amazing-a32-os. Bionic in Android 6.0, on the J2 Prime, uses the same header,
//! node and record layout.
//!
//! The file holds a header followed by a tree. Each dot-separated part of a name
//! is a node. Siblings form a binary tree, ordered by length and then by content.
//! All links are byte offsets from the end of the header, and 0 means no link.

const AREA_SIZE: usize = 128 * 1024;
const HEADER_LEN: usize = 128;
const MAGIC: u32 = 0x504f_5250;
const VERSION: u32 = 0xfc6e_d0ab;
/// The longest value bionic accepts, including the terminating NUL.
const VALUE_MAX: usize = 92;

// Field offsets in a tree node: namelen, prop, left, right, children, then name.
const NODE_LEN: usize = 20;
const NODE_PROP: usize = 4;
const NODE_LEFT: usize = 8;
const NODE_RIGHT: usize = 12;
const NODE_CHILDREN: usize = 16;
const NODE_NAME: usize = 20;

// Layout of a property record: serial, the value, then the full name.
const INFO_VALUE: usize = 4;
const INFO_NAME: usize = INFO_VALUE + VALUE_MAX;

/// The protocol's message: a command, then a name and a value, each NUL-padded.
pub const MESSAGE_LEN: usize = 4 + NAME_MAX + VALUE_MAX;
/// The longest name the protocol carries, including the terminating NUL.
pub const NAME_MAX: usize = 32;
const SET_PROPERTY: u32 = 1;

/// Reads a set-property request: `PROP_MSG_SETPROP`, a name and a value.
pub fn parse_message(message: &[u8]) -> Option<(String, String)> {
    if message.len() != MESSAGE_LEN || u32::from_ne_bytes(message[0..4].try_into().ok()?) != SET_PROPERTY {
        return None;
    }
    let text = |bytes: &[u8]| -> Option<String> {
        let length = bytes.iter().position(|&byte| byte == 0)?;
        String::from_utf8(bytes[..length].to_vec()).ok()
    };
    let name = text(&message[4..4 + NAME_MAX])?;
    let value = text(&message[4 + NAME_MAX..])?;
    (!name.is_empty()).then_some((name, value))
}

/// A byte range of the area file to write, in order.
pub type Write = (usize, Vec<u8>);

/// The properties, kept so that changes can be written into the live file.
pub struct Store {
    area: Area,
}

impl Store {
    pub fn new(properties: &[(&str, &str)]) -> Result<Self, String> {
        let mut area = Area::new();
        for (name, value) in properties {
            area.add(name, value)?;
        }
        area.stamp();
        Ok(Store { area })
    }

    /// The whole file.
    pub fn bytes(&self) -> &[u8] {
        &self.area.bytes
    }

    pub fn get(&self, name: &str) -> Option<String> {
        let info = self.area.find(name)?;
        let serial = self.area.read(info);
        let at = HEADER_LEN + info + INFO_VALUE;
        String::from_utf8(self.area.bytes[at..at + (serial >> 24) as usize].to_vec()).ok()
    }

    /// Sets a property and returns the writes that make the change in the file,
    /// in the order bionic's readers need: a changed value is marked dirty, written,
    /// then marked clean; a new property is written before it is linked in. As in
    /// Android, `ro.` properties cannot change once set.
    pub fn set(&mut self, name: &str, value: &str) -> Result<Vec<Write>, String> {
        if value.len() >= VALUE_MAX {
            return Err(format!("value of {name} is too long"));
        }
        let mut writes = Vec::new();
        match self.area.find(name) {
            Some(_) if name.starts_with("ro.") => return Err(format!("{name} is read-only")),
            Some(info) => {
                let serial = self.area.read(info);
                let dirty = serial | 1;
                self.area.write(info, dirty);
                writes.push((HEADER_LEN + info, dirty.to_ne_bytes().to_vec()));
                let at = HEADER_LEN + info + INFO_VALUE;
                let mut padded = value.as_bytes().to_vec();
                padded.resize(VALUE_MAX, 0);
                self.area.bytes[at..at + VALUE_MAX].copy_from_slice(&padded);
                writes.push((at, padded));
                let clean = ((value.len() as u32) << 24) | (dirty.wrapping_add(1) & 0x00ff_ffff);
                self.area.write(info, clean);
                writes.push((HEADER_LEN + info, clean.to_ne_bytes().to_vec()));
            }
            None => {
                let before = self.area.bytes.clone();
                let used_before = self.area.used;
                self.area.add(name, value)?;
                // The new nodes and record, then every word that changed before
                // them: the link that makes them reachable.
                let start = HEADER_LEN + used_before;
                writes.push((start, self.area.bytes[start..HEADER_LEN + self.area.used].to_vec()));
                for word in (HEADER_LEN..start).step_by(4) {
                    if before[word..word + 4] != self.area.bytes[word..word + 4] {
                        writes.push((word, self.area.bytes[word..word + 4].to_vec()));
                    }
                }
            }
        }
        // The header last: bytes used, then the area's serial, which waiters watch.
        self.area.stamp();
        let serial = u32::from_ne_bytes(self.area.bytes[4..8].try_into().unwrap()).wrapping_add(1);
        self.area.bytes[4..8].copy_from_slice(&serial.to_ne_bytes());
        writes.push((0, self.area.bytes[0..8].to_vec()));
        Ok(writes)
    }
}

/// Builds the file contents for the given properties.
#[cfg(test)]
pub fn build_area(properties: &[(&str, &str)]) -> Result<Vec<u8>, String> {
    let mut area = Area::new();
    for (name, value) in properties {
        area.add(name, value)?;
    }
    Ok(area.finish())
}

struct Area {
    bytes: Vec<u8>,
    used: usize,
}

impl Area {
    fn new() -> Self {
        Self {
            bytes: vec![0; AREA_SIZE],
            // The root node has an empty name and sits at offset 0.
            used: NODE_LEN,
        }
    }

    #[cfg(test)]
    fn finish(mut self) -> Vec<u8> {
        self.stamp();
        self.bytes
    }

    /// Writes the header: bytes used, magic and version.
    fn stamp(&mut self) {
        let used = self.used as u32;
        self.bytes[0..4].copy_from_slice(&used.to_ne_bytes());
        self.bytes[8..12].copy_from_slice(&MAGIC.to_ne_bytes());
        self.bytes[12..16].copy_from_slice(&VERSION.to_ne_bytes());
    }

    /// The record of a property, if it exists, without adding nodes.
    fn find(&self, name: &str) -> Option<usize> {
        let mut node = 0;
        for part in name.split('.') {
            let mut current = self.read(node + NODE_CHILDREN) as usize;
            loop {
                if current == 0 {
                    return None;
                }
                match compare(part.as_bytes(), self.node_name(current)) {
                    std::cmp::Ordering::Equal => break,
                    std::cmp::Ordering::Less => current = self.read(current + NODE_LEFT) as usize,
                    std::cmp::Ordering::Greater => current = self.read(current + NODE_RIGHT) as usize,
                }
            }
            node = current;
        }
        match self.read(node + NODE_PROP) {
            0 => None,
            info => Some(info as usize),
        }
    }

    fn read(&self, offset: usize) -> u32 {
        let at = HEADER_LEN + offset;
        u32::from_ne_bytes([
            self.bytes[at],
            self.bytes[at + 1],
            self.bytes[at + 2],
            self.bytes[at + 3],
        ])
    }

    fn write(&mut self, offset: usize, value: u32) {
        let at = HEADER_LEN + offset;
        self.bytes[at..at + 4].copy_from_slice(&value.to_ne_bytes());
    }

    /// Reserves zeroed, 4-byte aligned space and returns its offset.
    fn allocate(&mut self, length: usize) -> Result<usize, String> {
        let aligned = length.next_multiple_of(4);
        if HEADER_LEN + self.used + aligned > AREA_SIZE {
            return Err("property area is full".to_string());
        }
        let offset = self.used;
        self.used += aligned;
        Ok(offset)
    }

    fn add(&mut self, name: &str, value: &str) -> Result<(), String> {
        if value.len() >= VALUE_MAX {
            return Err(format!("value of {name} is too long"));
        }
        let mut node = 0;
        for part in name.split('.') {
            if part.is_empty() {
                return Err(format!("bad property name: {name}"));
            }
            node = self.child(node, part)?;
        }

        let info = self.allocate(INFO_NAME + name.len() + 1)?;
        // The value length is in the top byte of the serial. An even serial marks
        // the record as complete.
        self.write(info, (value.len() as u32) << 24);
        let at = HEADER_LEN + info;
        self.bytes[at + INFO_VALUE..at + INFO_VALUE + value.len()]
            .copy_from_slice(value.as_bytes());
        self.bytes[at + INFO_NAME..at + INFO_NAME + name.len()].copy_from_slice(name.as_bytes());
        self.write(node + NODE_PROP, info as u32);
        Ok(())
    }

    /// Finds or creates the child of `parent` named `part`.
    fn child(&mut self, parent: usize, part: &str) -> Result<usize, String> {
        let mut link = parent + NODE_CHILDREN;
        loop {
            let node = self.read(link) as usize;
            if node == 0 {
                let created = self.create_node(part)?;
                self.write(link, created as u32);
                return Ok(created);
            }
            match compare(part.as_bytes(), self.node_name(node)) {
                std::cmp::Ordering::Equal => return Ok(node),
                std::cmp::Ordering::Less => link = node + NODE_LEFT,
                std::cmp::Ordering::Greater => link = node + NODE_RIGHT,
            }
        }
    }

    fn create_node(&mut self, part: &str) -> Result<usize, String> {
        let node = self.allocate(NODE_LEN + part.len() + 1)?;
        self.write(node, part.len() as u32);
        let at = HEADER_LEN + node + NODE_NAME;
        self.bytes[at..at + part.len()].copy_from_slice(part.as_bytes());
        Ok(node)
    }

    fn node_name(&self, node: usize) -> &[u8] {
        let length = self.read(node) as usize;
        let at = HEADER_LEN + node + NODE_NAME;
        &self.bytes[at..at + length]
    }
}

/// Bionic's sibling order: shorter names first, then by content.
fn compare(one: &[u8], two: &[u8]) -> std::cmp::Ordering {
    one.len().cmp(&two.len()).then_with(|| one.cmp(two))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Follows the same steps as bionic's property lookup.
    fn lookup(bytes: &[u8], name: &str) -> Option<String> {
        let read = |offset: usize| {
            let at = HEADER_LEN + offset;
            u32::from_ne_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
        };
        let mut node = 0;
        for part in name.split('.') {
            let mut current = read(node + NODE_CHILDREN);
            loop {
                if current == 0 {
                    return None;
                }
                let start = HEADER_LEN + current + NODE_NAME;
                let found = &bytes[start..start + read(current)];
                match compare(part.as_bytes(), found) {
                    std::cmp::Ordering::Equal => break,
                    std::cmp::Ordering::Less => current = read(current + NODE_LEFT),
                    std::cmp::Ordering::Greater => current = read(current + NODE_RIGHT),
                }
            }
            node = current;
        }
        let info = read(node + NODE_PROP);
        if info == 0 {
            return None;
        }
        let serial = read(info);
        assert_eq!(serial & 1, 0, "a set low bit means the record is being written");
        let start = HEADER_LEN + info + INFO_VALUE;
        let value = &bytes[start..start + (serial >> 24)];

        let stored = &bytes[HEADER_LEN + info + INFO_NAME..];
        let length = stored.iter().position(|&byte| byte == 0).unwrap();
        assert_eq!(&stored[..length], name.as_bytes());
        Some(String::from_utf8(value.to_vec()).unwrap())
    }

    #[test]
    fn header_has_the_magic_and_version_bionic_checks() {
        let bytes = build_area(&[("a.b", "c")]).unwrap();
        assert_eq!(bytes.len(), AREA_SIZE);
        assert_eq!(bytes[8..12], MAGIC.to_ne_bytes());
        assert_eq!(bytes[12..16], VERSION.to_ne_bytes());
    }

    #[test]
    fn finds_properties_through_shared_and_sibling_nodes() {
        let properties = [
            ("service.wcn.driver.ready", "yes"),
            ("service.wcn.coredump.mode", "0"),
            ("ro.hardware", "mt6735"),
            ("ro.a", "1"),
            ("ro.zz", "2"),
            ("ro.mm", "3"),
            ("service", "top"),
        ];
        let bytes = build_area(&properties).unwrap();
        for (name, value) in properties {
            assert_eq!(lookup(&bytes, name).as_deref(), Some(value), "{name}");
        }
        assert_eq!(lookup(&bytes, "service.wcn"), None);
        assert_eq!(lookup(&bytes, "ro.missing"), None);
    }

    #[test]
    fn used_size_is_aligned_and_inside_the_area() {
        let bytes = build_area(&[("abc.de", "x")]).unwrap();
        let used = u32::from_ne_bytes(bytes[0..4].try_into().unwrap()) as usize;
        assert_eq!(used % 4, 0);
        assert!(used > NODE_LEN && used < AREA_SIZE);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(build_area(&[("a", &"x".repeat(VALUE_MAX))]).is_err());
        assert!(build_area(&[("a", &"x".repeat(VALUE_MAX - 1))]).is_ok());
        assert!(build_area(&[("a..b", "x")]).is_err());
    }

    /// Applies writes to a copy of the file, as the live file receives them.
    fn apply(file: &mut [u8], writes: &[Write]) {
        for (at, bytes) in writes {
            file[*at..*at + bytes.len()].copy_from_slice(bytes);
        }
    }

    #[test]
    fn the_store_changes_and_adds_properties_in_the_file() {
        let mut store = Store::new(&[("ro.build.type", "user"), ("mtk.md1.status", "init")]).unwrap();
        let mut file = store.bytes().to_vec();
        assert_eq!(lookup(&file, "mtk.md1.status").as_deref(), Some("init"));

        let writes = store.set("mtk.md1.status", "bootup").unwrap();
        // Dirty first, clean last, then the header.
        assert_eq!(u32::from_ne_bytes(writes[0].1[..4].try_into().unwrap()) & 1, 1);
        apply(&mut file, &writes);
        assert_eq!(lookup(&file, "mtk.md1.status").as_deref(), Some("bootup"));
        apply(&mut file, &store.set("mtk.md1.status", "ready").unwrap());
        assert_eq!(lookup(&file, "mtk.md1.status").as_deref(), Some("ready"));

        apply(&mut file, &store.set("gps.clock.type", "20").unwrap());
        apply(&mut file, &store.set("mtk.md2.status", "off").unwrap());
        assert_eq!(lookup(&file, "gps.clock.type").as_deref(), Some("20"));
        assert_eq!(lookup(&file, "mtk.md2.status").as_deref(), Some("off"));
        assert_eq!(lookup(&file, "mtk.md1.status").as_deref(), Some("ready"));
        assert_eq!(file, store.bytes(), "the writes rebuild the whole file");
        assert_eq!(store.get("gps.clock.type").as_deref(), Some("20"));

        assert!(store.set("ro.build.type", "eng").is_err());
        assert_eq!(lookup(&file, "ro.build.type").as_deref(), Some("user"));
    }

    #[test]
    fn reads_set_messages() {
        let mut message = vec![0u8; MESSAGE_LEN];
        message[0..4].copy_from_slice(&1u32.to_ne_bytes());
        message[4..18].copy_from_slice(b"mtk.md1.status");
        message[4 + NAME_MAX..4 + NAME_MAX + 6].copy_from_slice(b"bootup");
        assert_eq!(parse_message(&message), Some(("mtk.md1.status".to_string(), "bootup".to_string())));
        message[0] = 2;
        assert_eq!(parse_message(&message), None);
        assert_eq!(parse_message(&message[..10]), None);
    }

    #[test]
    fn reports_a_full_area_instead_of_overflowing() {
        let names: Vec<String> = (0..5000).map(|index| format!("name{index}")).collect();
        let properties: Vec<(&str, &str)> =
            names.iter().map(|name| (name.as_str(), "value")).collect();
        assert!(build_area(&properties).is_err());
    }
}
