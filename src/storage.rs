//! Checks for the data partition and text for the persistent log.
//!
//! `userdata` holds Android's encrypted data until it is formatted by hand, so the
//! init only checks and mounts it when its superblock says ext4. It never formats.

/// Where the ext4 superblock starts.
pub const SUPERBLOCK_OFFSET: u64 = 1024;
/// Enough of the superblock to reach the magic number.
pub const SUPERBLOCK_PREFIX: usize = 58;
const MAGIC_OFFSET: usize = 56;
const EXT4_MAGIC: u16 = 0xef53;

/// Whether the bytes from `SUPERBLOCK_OFFSET` on hold an ext2, ext3 or ext4 magic.
pub fn is_ext_superblock(bytes: &[u8]) -> bool {
    bytes
        .get(MAGIC_OFFSET..MAGIC_OFFSET + 2)
        .is_some_and(|magic| u16::from_le_bytes([magic[0], magic[1]]) == EXT4_MAGIC)
}

/// Formats Unix seconds as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn utc_text(unix: u64) -> String {
    let days = (unix / 86400) as i64;
    let seconds = unix % 86400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 { shifted_month + 3 } else { shifted_month - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", seconds / 3600, seconds / 60 % 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_ext4_magic() {
        let mut block = vec![0; SUPERBLOCK_PREFIX];
        assert!(!is_ext_superblock(&block));
        block[56] = 0x53;
        block[57] = 0xef;
        assert!(is_ext_superblock(&block));
        assert!(!is_ext_superblock(&block[..57]));
        // The magic sits at byte 1080 of the partition.
        assert_eq!(SUPERBLOCK_OFFSET + MAGIC_OFFSET as u64, 1080);
    }

    #[test]
    fn formats_utc() {
        assert_eq!(utc_text(0), "1970-01-01T00:00:00Z");
        assert_eq!(utc_text(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(utc_text(1_262_304_000 + 3661), "2010-01-01T01:01:01Z");
    }
}
