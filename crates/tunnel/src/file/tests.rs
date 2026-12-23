use secrecy::ExposeSecret;
use tempfile::TempDir;

use super::*;

#[test]
fn a_secret_never_outgrows_its_first_buffer() {
    let limit = 1000;
    let first_buffer = Vec::<u8>::with_capacity(limit + 1).capacity();
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("key");

    std::fs::write(&path, vec![b'k'; limit]).unwrap();
    let secret = read_secret(&path, limit).unwrap();
    assert_eq!(secret.expose_secret().len(), limit);
    assert_eq!(secret.expose_secret().capacity(), first_buffer);

    std::fs::write(&path, vec![b'k'; limit + 1]).unwrap();
    let too_large = read_secret(&path, limit).err().unwrap();
    assert_eq!(too_large.kind(), io::ErrorKind::FileTooLarge);
}

#[test]
fn only_regular_files_are_read() {
    let device = Path::new("/dev/null");
    let refused = [
        read_text(device, 10).map(drop),
        read_secret(device, 10).map(drop),
    ];
    for refused in refused {
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }
}
