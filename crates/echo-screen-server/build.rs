use std::{env, fs, io::Write, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut output = std::io::stdout();
    writeln!(output, "cargo::rustc-check-cfg=cfg(echo_screen_embedded)")?;
    writeln!(output, "cargo::rerun-if-env-changed=ECHO_SCREEN_BUNDLE")?;
    if let Some(source) = env::var_os("ECHO_SCREEN_BUNDLE") {
        let source = PathBuf::from(source);
        let destination = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing build output")?);
        // The VRM character's chunk (vrm.js) is built next to the page bundle and ships with it.
        let vrm = source.with_file_name("vrm.js");
        for (from, name) in [(&source, "screen.js"), (&vrm, "vrm.js")] {
            let bytes = fs::read(from).map_err(|error| format!("{}: {error}", from.display()))?;
            if bytes.is_empty() {
                return Err(format!("compiled {name} is empty").into());
            }
            fs::write(destination.join(name), bytes)?;
            writeln!(output, "cargo::rerun-if-changed={}", from.display())?;
        }
        writeln!(output, "cargo::rustc-cfg=echo_screen_embedded")?;
    }
    Ok(())
}
