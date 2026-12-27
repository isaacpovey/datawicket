//! Gives the app and the program that runs its scripts a text they only share when both were
//! built from the same source of this crate, and that program the bundle id its sandbox needs.

use std::{
    env, fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Path, PathBuf},
};

fn main() -> io::Result<()> {
    println!("cargo::rustc-env=SCRIPT_BUILD={}", hash_of_source()?);
    if env::var_os("CARGO_CFG_TARGET_OS").is_some_and(|system| system == "macos") {
        let list = Path::new(env!("CARGO_MANIFEST_DIR")).join("sandbox/Info.plist");
        println!("cargo::rerun-if-changed={}", list.display());
        println!("cargo::rerun-if-env-changed=DATAWICKET_SIGNED_RELEASE");
        // Both trials and releases use the release profile. Only the signing workflow
        // should ever claim the Developer ID helper's container.
        let list = if env::var_os("DATAWICKET_SIGNED_RELEASE").is_some() {
            let signed =
                Path::new(&env::var("OUT_DIR").map_err(io::Error::other)?).join("Info.plist");
            let template = fs::read_to_string(list)?;
            fs::write(
                &signed,
                template.replace(".script-development", ".script-runner"),
            )?;
            signed
        } else {
            list
        };
        println!(
            "cargo::rustc-link-arg=-Wl,-sectcreate,__TEXT,__info_plist,{}",
            list.display()
        );
    }
    Ok(())
}

fn hash_of_source() -> io::Result<u64> {
    println!("cargo::rerun-if-changed=src");
    let mut files = files_in(Path::new("src"))?;
    files.sort();
    let mut hasher = DefaultHasher::new();
    env::var_os("CARGO_PKG_VERSION").hash(&mut hasher);
    for file in files {
        fs::read(&file)?.hash(&mut hasher);
        file.hash(&mut hasher);
    }
    Ok(hasher.finish())
}

fn files_in(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            files.extend(files_in(&path)?);
        } else {
            files.push(path);
        }
    }
    Ok(files)
}
