use std::{env, error::Error, ffi::OsStr, fs, io::Write, path::Path};

#[path = "build/android.rs"]
mod android;
#[path = "build/boards.rs"]
mod boards;
#[path = "build/entry.rs"]
mod entry;
#[path = "build/notices.rs"]
mod notices;

const HOST: &[&str] = &["audio_file.c", "wake_none.c", "sound_none.c", "whisper_none.c"];
const ANDROID: &[&str] = &["audio_android.c", "wake_pryon.c", "sound_pryon.c", "whisper_pryon.c"];
const LOCAL: &[&str] = &["bluetooth.c", "minimp3.c", "services.c", "random.c"];

fn main() -> Result<(), Box<dyn Error>> {
    let manifest = env::var("CARGO_MANIFEST_DIR")?;
    let workspace = Path::new(&manifest).join("../..");
    let vendor = workspace.join("third_party/hassmic");
    let local = workspace.join("third_party/hassmic-stubs");
    let out = env::var("OUT_DIR")?;
    let out = Path::new(&out);
    let target = env::var("TARGET")?;
    let linux = env::var("CARGO_CFG_TARGET_OS")? == "linux";
    // One Android build for every Echo in boards::BOARDS (athena, cronos, and the untested checkers
    // and crown): the same backends, the board chosen at start from ro.product.device.
    let echo = target == "armv7-linux-androideabi";
    if !(linux || echo) {
        return Err(format!("hassmic does not support {target}").into());
    }

    let pin_path = workspace.join("hassmic.pin");
    for path in [&vendor, &local, &pin_path] {
        writeln!(std::io::stdout(), "cargo:rerun-if-changed={}", path.display())?;
    }
    let pin = fs::read_to_string(pin_path)?;
    let commit = pin
        .lines()
        .find_map(|line| line.strip_prefix("commit="))
        .ok_or("missing hassmic pin")?;
    let build_id = commit.get(..7).ok_or("invalid hassmic pin")?;
    let version = fs::read_to_string(vendor.join("version"))?;
    let version = version.trim();
    writeln!(std::io::stdout(), "cargo:rustc-env=HASSMIC_VERSION={version}")?;
    let version = format!("\"{version}\"");
    let build_id = format!("\"{build_id}\"");
    let mut build = cc::Build::new();
    build
        .include(vendor.join("src/include"))
        .include(vendor.join("src/hassmic"))
        .define("VERSION", version.as_str())
        .define("BUILD", build_id.as_str())
        .flag("-std=gnu11")
        .opt_level(2);

    let main = entry::source(&vendor, out)?;
    let boards = boards::boards(&vendor, out)?;
    notices::write(&vendor, &local, out)?;
    // The satellite's own main is renamed; `echo_hassmic_main`, the entry Rust calls, is the board
    // selection's (build/boards.rs), which picks `board` and then calls it.
    build
        .clone()
        .file(main)
        .files(boards)
        .define("main", "echo_hassmic_satellite")
        .try_compile("echo_hassmic_entry")?;
    compile_satellite(&mut build, &vendor, &local, out, if echo { HOST } else { ANDROID })?;
    if echo {
        android::wifi_dex(Path::new(&manifest), out)?;
        android::screen_ui(&vendor, Path::new(&manifest), out)?;
        android::link(&vendor, out)?;
    } else {
        for library in ["pthread", "m", "dl"] {
            writeln!(std::io::stdout(), "cargo:rustc-link-lib={library}")?;
        }
    }
    Ok(())
}

fn compile_satellite(
    build: &mut cc::Build,
    vendor: &Path,
    local: &Path,
    out: &Path,
    other_backend: &[&str],
) -> Result<(), Box<dyn Error>> {
    let screen = entry::screen(vendor, out)?;
    let audio = entry::audio(vendor, out)?;
    let manifest = fs::read_to_string(vendor.join("sources.sha256"))?;
    for line in manifest.lines() {
        let (_, paths) = line.split_once("  ").ok_or("invalid hassmic inventory row")?;
        let path = Path::new(paths.split_once("  ").map_or(paths, |(_, stored)| stored));
        if path.extension() == Some(OsStr::new("c")) {
            let basename = path
                .file_name()
                .and_then(OsStr::to_str)
                .ok_or("missing hassmic filename")?;
            // src/ui is the screen UI's own library (libhmui.so), never the satellite's. The
            // boards under devices/ are compiled once each, renamed, by boards::boards.
            if !path.starts_with("src/ui")
                && !path.starts_with("devices")
                && !["main.c", "proto_wyoming.c"].contains(&basename)
                && !other_backend.contains(&basename)
            {
                build.file(match basename {
                    "screen.c" => screen.clone(),
                    "audio_android.c" => audio.clone(),
                    _ => vendor.join(path),
                });
            }
        }
    }
    build
        .files(LOCAL.iter().map(|file| local.join(file)))
        .try_compile("echo_hassmic")?;
    Ok(())
}
