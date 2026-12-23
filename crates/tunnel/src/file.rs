use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

/// Refuses pipes and devices, which could block or never end.
pub fn read_text(path: &Path, limit: u64) -> io::Result<String> {
    if !path.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::new();
    let read = File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if u64::try_from(read).is_ok_and(|read| read <= limit) {
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    } else {
        Err(io::ErrorKind::FileTooLarge.into())
    }
}
