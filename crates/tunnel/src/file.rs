#[cfg(test)]
mod tests;

use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

use secrecy::{ExposeSecretMut, SecretBox};

pub fn read_text(path: &Path, limit: u64) -> io::Result<String> {
    let mut bytes = Vec::new();
    let read = open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if u64::try_from(read).is_ok_and(|read| read <= limit) {
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    } else {
        Err(io::ErrorKind::FileTooLarge.into())
    }
}

/// Wiped on drop. The buffer never grows, because that would leave a copy of
/// what was read so far in freed memory.
pub fn read_secret(path: &Path, limit: usize) -> io::Result<SecretBox<Vec<u8>>> {
    let mut secret = SecretBox::new(Box::new(Vec::with_capacity(limit + 1)));
    let bytes = secret.expose_secret_mut();
    let at_most = u64::try_from(bytes.capacity()).unwrap_or(u64::MAX);
    if open(path)?.take(at_most).read_to_end(bytes)? <= limit {
        Ok(secret)
    } else {
        Err(io::ErrorKind::FileTooLarge.into())
    }
}

/// Refuses pipes and devices, which could block or never end.
fn open(path: &Path) -> io::Result<File> {
    if path.metadata()?.is_file() {
        File::open(path)
    } else {
        Err(io::ErrorKind::InvalidInput.into())
    }
}
