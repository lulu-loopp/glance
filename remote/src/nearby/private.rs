//! What is kept beside the configuration (the keys) and what came: written so that it is there through a power cut, and a
//! file that is there and cannot be read never taken for one that is not. (The user's own folders are already closed to
//! the machine's other users.)

use std::io::{ErrorKind, Result, Write};
use std::path::Path;

/// `folder` made, with those it is in, where it is not there.
pub fn folder(folder: &Path) -> Result<()> {
    std::fs::create_dir_all(folder)
}

/// `bytes` written as the file `path`, there whole or not at all, through a power cut too.
pub fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    // (Written beside it and put in its place whole, on the disk before that. NTFS writes its names down in the order
    // they were given.)
    let mut beside = path.as_os_str().to_owned();
    beside.push(format!(".{}", super::random(8)));
    let written = created(Path::new(&beside)).and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all())).and_then(|()| std::fs::rename(&beside, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    written
}

/// What is kept in the file `path`, where there is one: none was ever kept, or it is gone. One that is there and cannot be
/// read is an error, told with where it is: another is not to be made in its place.
pub fn kept(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(kept) => Ok(Some(kept)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(std::io::Error::new(error.kind(), format!("{} cannot be read: {error}", path.display()))),
    }
}

/// The file `path` made to be written, where nothing has its name yet.
pub fn created(path: &Path) -> Result<std::fs::File> {
    std::fs::File::create_new(path)
}
