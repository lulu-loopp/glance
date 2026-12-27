//! What Glance keeps in files of its own and writes again whole, read back: a file that is there and cannot be read is
//! never taken for one that is not, for what is written next would be written over it.

use std::io::{Error, ErrorKind, Result};
use std::path::Path;
use std::time::Duration;

use serde::de::DeserializeOwned;

/// What the file at `path` keeps, as `understood` reads its bytes. None: there is none, or it was not to be understood
/// and is put aside now, as its name with `.unread` after it. An error: what is there cannot be read now, or not be put
/// aside (another program holds it), so that what it keeps is not known and nothing is to be written over it.
pub fn read<T>(path: &Path, understood: impl FnOnce(&[u8]) -> Option<T>) -> Result<Option<T>> {
    let bytes = match std::fs::read(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        read => read?,
    };
    let kept = understood(&bytes);
    if kept.is_none() {
        let mut aside = path.as_os_str().to_owned();
        aside.push(".unread");
        std::fs::rename(path, aside)?;
    }
    Ok(kept)
}

/// The same of a file of JSON.
pub fn json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    read(path, |bytes| serde_json::from_slice(bytes).ok())
}

/// What `read` reads, tried again each second till it can be: for a thread that can do nothing without it. `refused` is
/// told once why it could not at first.
pub fn waited<T>(mut read: impl FnMut() -> Result<T>, refused: impl FnOnce(Error)) -> T {
    let mut refused = Some(refused);
    loop {
        match read() {
            Ok(kept) => return kept,
            Err(error) => {
                if let Some(refused) = refused.take() {
                    refused(error);
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_cannot_be_read_is_not_taken_for_nothing() {
        let folder = std::env::temp_dir().join(format!("glance-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("list.json");
        assert_eq!(json::<Vec<u8>>(&file).unwrap(), None);
        std::fs::write(&file, "[1, 2]").unwrap();
        assert_eq!(json(&file).unwrap(), Some(vec![1u8, 2]));

        // Not to be understood, it is put aside as it is.
        std::fs::write(&file, "[1, 2").unwrap();
        assert_eq!(json::<Vec<u8>>(&file).unwrap(), None);
        assert!(!file.exists());
        assert_eq!(std::fs::read(folder.join("list.json.unread")).unwrap(), b"[1, 2");

        // Not to be read (a folder in its place), it is an error, and waited for.
        std::fs::create_dir(&file).unwrap();
        assert!(json::<Vec<u8>>(&file).is_err() && file.is_dir());
        let mut told = 0;
        let there = file.clone();
        let kept = waited(
            || {
                let read = json::<Vec<u8>>(&there);
                if read.is_err() {
                    std::fs::remove_dir(&there)?;
                    std::fs::write(&there, "[3]")?;
                }
                read
            },
            |_| told += 1,
        );
        assert_eq!((kept, told), (Some(vec![3]), 1));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
