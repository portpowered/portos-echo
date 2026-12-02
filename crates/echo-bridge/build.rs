use std::{
    env, fs,
    io::{self, Read, Write},
    path::PathBuf,
};

use sha2::{Digest, Sha256};

#[path = "src/screen_apk/format.rs"]
mod format;

fn main() -> io::Result<()> {
    let mut cargo = io::stdout().lock();
    writeln!(cargo, "cargo:rerun-if-env-changed=ECHO_SCREEN_APK")?;
    let out_dir = env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("missing Cargo output path"))?;
    let output = PathBuf::from(out_dir).join("screen-apk.bin");
    let Some(input) = env::var_os("ECHO_SCREEN_APK") else {
        return fs::write(output, []);
    };
    let input = PathBuf::from(input);
    let input = if input.is_absolute() {
        input
    } else {
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").ok_or_else(|| io::Error::other("missing crate path"))?)
            .join("../..")
            .join(input)
    };
    writeln!(cargo, "cargo:rerun-if-changed={}", input.display())?;
    let mut apk = Vec::new();
    if !fs::metadata(&input)?.is_file() {
        return Err(io::Error::other("ECHO_SCREEN_APK must be a regular file"));
    }
    let file = fs::File::open(input)?;
    file.take(u64::from(format::APK_LIMIT) + 1).read_to_end(&mut apk)?;
    let size = u32::try_from(apk.len()).map_err(io::Error::other)?;
    if size == 0 || size > format::APK_LIMIT {
        return Err(io::Error::other("ECHO_SCREEN_APK has an invalid length"));
    }
    let mut output = fs::File::create(output)?;
    output.write_all(&format::tag())?;
    output.write_all(&Sha256::digest(&apk))?;
    output.write_all(&size.to_le_bytes())?;
    output.write_all(&apk)
}
