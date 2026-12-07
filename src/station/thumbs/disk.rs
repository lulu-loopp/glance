//! The pictures made, kept on disk, and read back as Glance starts: what was shown as it last ran is shown at once as
//! it is first drawn again (each file's icon, a program's, a video's frame), not its kind's mark till the shell makes
//! it anew. Kept a while after each is made (see `SAVE_EVERY`), those asked for last first, as many as `KEPT_BYTES`
//! hold, none larger than `KEPT_SIDE` (quick look's, made for a moment).

use super::{Key, Made};
use crate::ui::canvas::Picture;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

const FILE: &str = "pictures.bin";
/// What the file begins with: a file of another making (an older Glance's, another's) is not read.
const BEGINS: &[u8] = b"glance pictures 1\n";
/// The most bytes of pixels kept, and the largest side kept.
const KEPT_BYTES: usize = 24 << 20;
const KEPT_SIDE: u32 = 256;
/// How long after a picture is made those made are kept (any made meanwhile kept with it).
pub(super) const SAVE_EVERY: Duration = Duration::from_secs(10);

/// Those of `made` to keep, each with when it was last asked for (a number: the larger, the later), as `KEPT_BYTES` and
/// `KEPT_SIDE` let them be kept, `most` at most: the last asked for first.
pub(super) fn chosen(mut made: Vec<(u64, Key, Picture)>, most: usize) -> Vec<(Key, Picture)> {
    made.retain(|(_, key, picture)| key.side <= KEPT_SIDE && picture.size.0.max(picture.size.1) <= KEPT_SIDE);
    made.sort_by(|a, b| b.0.cmp(&a.0));
    let mut bytes = 0;
    let mut kept = Vec::new();
    for (_, key, picture) in made {
        bytes += picture.pixels.len();
        if bytes > KEPT_BYTES || kept.len() == most {
            break;
        }
        kept.push((key, picture));
    }
    kept
}

/// `pictures` kept in `dir`, whole or not at all.
pub(super) fn save(dir: &Path, pictures: &[(Key, Picture)]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut bytes = BEGINS.to_vec();
    bytes.extend(miniz_oxide::deflate::compress_to_vec(&encoded(pictures), 1));
    crate::elevation::write_in_place(dir, FILE, &bytes)
}

/// The pictures kept in `dir`, the last asked for first (none where none were kept, or what was kept does not read).
pub(super) fn load(dir: &Path) -> Vec<(Key, Picture)> {
    let Ok(bytes) = std::fs::read(dir.join(FILE)) else { return Vec::new() };
    let Some(packed) = bytes.strip_prefix(BEGINS) else { return Vec::new() };
    // (At most what was kept, and what tells each of them, unpacked: a file made otherwise is not read past it.)
    let Ok(raw) = miniz_oxide::inflate::decompress_to_vec_with_limit(packed, KEPT_BYTES + (16 << 20)) else { return Vec::new() };
    decoded(&raw).unwrap_or_default()
}

/// `pictures` as bytes: each one's path (its UTF-16 units), when its file was last written, the side and how it was
/// made, its size, and its pixels.
fn encoded(pictures: &[(Key, Picture)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (key, picture) in pictures {
        let path: Vec<u16> = key.path.as_os_str().encode_wide().collect();
        bytes.extend((path.len() as u32).to_le_bytes());
        path.iter().for_each(|unit| bytes.extend(unit.to_le_bytes()));
        match key.written.and_then(|written| written.duration_since(UNIX_EPOCH).ok()) {
            Some(since) => {
                bytes.push(1);
                bytes.extend(since.as_secs().to_le_bytes());
                bytes.extend(since.subsec_nanos().to_le_bytes());
            }
            None => bytes.push(0),
        }
        bytes.extend(key.side.to_le_bytes());
        bytes.push(match key.made {
            Made::Fit => 0,
            Made::Icon => 1,
            Made::Thumbnail => 2,
        });
        bytes.extend(picture.size.0.to_le_bytes());
        bytes.extend(picture.size.1.to_le_bytes());
        bytes.extend(picture.pixels.iter());
    }
    bytes
}

/// The pictures `bytes` tell (see `encoded`): none where they do not read whole.
fn decoded(mut bytes: &[u8]) -> Option<Vec<(Key, Picture)>> {
    fn take<'a>(bytes: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
        let (taken, rest) = bytes.split_at_checked(n)?;
        *bytes = rest;
        Some(taken)
    }
    fn number(bytes: &mut &[u8]) -> Option<u32> {
        Some(u32::from_le_bytes(take(bytes, 4)?.try_into().ok()?))
    }
    let mut pictures = Vec::new();
    while !bytes.is_empty() {
        let units = number(&mut bytes)? as usize;
        let path: Vec<u16> = take(&mut bytes, units.checked_mul(2)?)?.chunks_exact(2).map(|unit| u16::from_le_bytes([unit[0], unit[1]])).collect();
        let written = match take(&mut bytes, 1)?[0] {
            1 => {
                let seconds = u64::from_le_bytes(take(&mut bytes, 8)?.try_into().ok()?);
                let nanos = number(&mut bytes)?;
                Some(UNIX_EPOCH.checked_add(Duration::new(seconds, nanos))?)
            }
            _ => None,
        };
        let side = number(&mut bytes)?;
        let made = match take(&mut bytes, 1)?[0] {
            0 => Made::Fit,
            1 => Made::Icon,
            2 => Made::Thumbnail,
            _ => return None,
        };
        let size = (number(&mut bytes)?, number(&mut bytes)?);
        let pixels = take(&mut bytes, (size.0 as usize).checked_mul(size.1 as usize)?.checked_mul(4)?)?.to_vec();
        let key = Key { path: PathBuf::from(OsString::from_wide(&path)), written, side, made };
        let number = super::numbered(&key);
        pictures.push((key, Picture { key: number, size, pixels: Arc::new(pixels) }));
    }
    Some(pictures)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(key: &Key, side: u32) -> Picture {
        Picture { key: super::super::numbered(key), size: (side, side), pixels: Arc::new((0..side * side * 4).map(|at| at as u8).collect()) }
    }

    /// Kept and read back, each picture is as it was, known by the same number (what is drawn of it on the card is
    /// made once, as before), a path of any characters, a time to the nanosecond.
    #[test]
    fn pictures_kept_are_read_back_as_they_were() {
        let dir = crate::settings::local_dir().join("pictures-kept");
        let written = UNIX_EPOCH + Duration::new(1_796_000_000, 123_456_789);
        let keys = [
            Key { path: PathBuf::from(r"D:\照片\a b.png"), written: Some(written), side: 48, made: Made::Icon },
            Key { path: PathBuf::from("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), written: None, side: 96, made: Made::Fit },
        ];
        let pictures: Vec<(Key, Picture)> = keys.iter().map(|key| (key.clone(), picture(key, 4))).collect();
        save(&dir, &pictures).unwrap();
        let read = load(&dir);
        assert_eq!(read.len(), 2);
        for ((key, kept), (read_key, read)) in pictures.iter().zip(&read) {
            assert_eq!(key, read_key);
            assert_eq!((kept.key, kept.size, &kept.pixels), (read.key, read.size, &read.pixels));
        }
        // (What another made, or a file cut short, reads as nothing kept.)
        std::fs::write(dir.join(FILE), b"glance pictures 0\n").unwrap();
        assert!(load(&dir).is_empty());
        let mut cut = BEGINS.to_vec();
        cut.extend(miniz_oxide::deflate::compress_to_vec(&encoded(&pictures)[..30], 1));
        std::fs::write(dir.join(FILE), cut).unwrap();
        assert!(load(&dir).is_empty());
    }

    /// Those asked for last are kept first, none past the most, none larger than quick look's are made for a moment.
    #[test]
    fn the_last_asked_for_are_kept() {
        let key = |name: &str, side: u32| Key { path: PathBuf::from(format!(r"C:\{name}")), written: None, side, made: Made::Icon };
        let (a, b, c, large) = (key("a", 48), key("b", 48), key("c", 48), key("large", 512));
        let made = vec![(1, a.clone(), picture(&a, 2)), (3, b.clone(), picture(&b, 2)), (2, c.clone(), picture(&c, 2)), (4, large.clone(), picture(&large, 2))];
        let kept: Vec<Key> = chosen(made, 2).into_iter().map(|(key, _)| key).collect();
        assert_eq!(kept, [b, c]);
    }
}
