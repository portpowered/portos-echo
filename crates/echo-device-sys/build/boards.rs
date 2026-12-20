use std::{
    error::Error,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

/// Every Echo the Android build runs on, by `ro.product.device`, each with its
/// vendored `devices/<codename>/board.c`. The host build stands in for the first.
/// checkers and crown (Echo Show 5 and 8, 1st gen) are untested here: upstream's
/// boards, which the installer takes only with `--untested-board` (docs/devices.md).
pub const BOARDS: &[&str] = &["athena", "cronos", "checkers", "crown"];

/// The one definition each vendored `board.c` makes.
const DEFINITION: &str = "const struct board board = {";

/// One binary for every board: an `OUT_DIR` copy of each vendored `board.c`
/// whose definition is named `echo_board_<codename>`, and the selection unit
/// that defines `board` itself (see `SELECT`). Renaming the copy rather than
/// compiling with `-Dboard=…` keeps the `struct board` tag, which that macro
/// would rename too, so every unit agrees on the type.
pub fn boards(vendor: &Path, out: &Path) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let mut files = Vec::new();
    let mut declarations = String::new();
    let mut entries = String::new();
    for codename in BOARDS {
        let mut source = fs::read_to_string(vendor.join(format!("devices/{codename}/board.c")))?;
        if source.matches(DEFINITION).count() != 1 {
            return Err(format!("hassmic {codename} board.c no longer contains exactly one `{DEFINITION}`").into());
        }
        let renamed = format!("const struct board echo_board_{codename} = {{");
        source = source.replacen(DEFINITION, &renamed, 1);
        let path = out.join(format!("hassmic_board_{codename}.c"));
        fs::write(&path, source)?;
        files.push(path);
        writeln!(declarations, "extern const struct board echo_board_{codename};")?;
        writeln!(entries, "    {{ \"{codename}\", &echo_board_{codename} }},")?;
    }
    let host = BOARDS.first().ok_or("no hassmic board")?;
    let select = SELECT
        .replace("@DECLARATIONS@", declarations.trim_end())
        .replace("@ENTRIES@", entries.trim_end())
        .replace("@HOST@", host)
        .replace("@NAMES@", &BOARDS.join(", "));
    let path = out.join("hassmic_board_select.c");
    fs::write(&path, select)?;
    files.push(path);
    Ok(files)
}

const SELECT: &str = r#"/* One echo-bridge for every Echo it supports (ADR 0034).  Each devices/<codename>/board.c is compiled from a copy whose
 * definition is named echo_board_<codename> (build/boards.rs); `board`, the one the satellite reads, is chosen here from
 * ro.product.device before the satellite's own entry runs.  A device with no board of its own is refused, never given
 * another's.
 *
 * board.h declares `extern const struct board board`, and every reader keeps that view.  The object behind it is the
 * writable echo_board_chosen; `board` is its ELF alias, declared exactly as board.h declares it, so every declaration of
 * `board` in the program agrees with the header.  It is written once, through echo_board_chosen's own non-const name
 * (never through a const lvalue), by echo_hassmic_main before it calls the satellite, whose first statement reads
 * board.keypad; no satellite thread exists yet, and nothing writes it afterwards.  A refusal copies nothing. */
#include "board.h"
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#ifdef __ANDROID__
#include <sys/system_properties.h>
#endif

@DECLARATIONS@

static const struct echo_board_entry { const char *device; const struct board *board; } echo_boards[] = {
@ENTRIES@
};

static struct board echo_board_chosen;
extern const struct board board __attribute__((alias("echo_board_chosen")));

/* 0: `board` is now the one for this ro.product.device value, compared whole; -1: this build has none for it */
int echo_hassmic_board_select(const char *device)
{
    for (size_t i = 0; device && i < sizeof echo_boards / sizeof echo_boards[0]; i++) {
        if (!strcmp(device, echo_boards[i].device)) {
            echo_board_chosen = *echo_boards[i].board;
            return 0;
        }
    }
    return -1;
}

int echo_hassmic_satellite(int argc, char **argv);  /* the satellite's own entry, renamed by the build */

int echo_hassmic_main(int argc, char **argv)
{
#ifdef __ANDROID__
    char device[PROP_VALUE_MAX] = "";
    __system_property_get("ro.product.device", device);
#else
    const char *device = "@HOST@";                  /* the file-audio host build stands in for it, as before */
#endif
    if (echo_hassmic_board_select(device)) {
        fprintf(stderr, "hassmic: no board for ro.product.device \"%s\" in this build (it has @NAMES@)\n", device);
        return 1;
    }
    return echo_hassmic_satellite(argc, argv);
}
"#;
