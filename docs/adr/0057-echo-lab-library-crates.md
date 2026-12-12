---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 12
status: accepted
---

# Split echo-lab into library crates

## Context

`echo-lab` had 46,300 Rust lines in `src` on 2026-12-11 (main `7f8e4303`), more than twice the 20,000-line cap
in [ADR 0055](0055-crate-budgets.md), which holds it by a ratchet. `lab_run/sim` alone had 28,811 lines, so one
move cannot bring the crate under the cap. Every change to the lab rebuilds the whole binary's test target, and,
through `echo-bridge`'s dev-dependency on the lab's library, `echo-bridge`'s integration tests too.

`echo-lab` is one binary, the scenario, probe and calibration CLI ([ADR 0003](0003-echo-lab-schema-validation.md)).
Its library target held only `lab_mcp`, the Port OS authorization fake that `echo-bridge`'s grant tests use.

## The module graph

Measured on main `7f8e4303`, reading `crate::`, `super::` and `self::` paths and `use` trees lexically outside
`#[cfg(test)]` items, as `cargo xtask lint-shape` reads them:

- The binary's top-level modules are acyclic: `lab_calibrate` uses `lab_probe` and `lab_gate`; `lab_run` uses
  `lab_gate` and `lab_validate`. `lab_mcp`, in the library, uses no other module.
- Inside `lab_run`, 12 of its parts, 36,763 lines, are one strongly connected component: the run vocabulary and
  dispatcher (`lab_run`'s own files), `device`, and `sim` with its `admission`, `m2`, `m3`, `m4`, `process`,
  `production`, `session`, `suite` and `world`. Only the sim's `observers`, `selectors` and `trace`, and its `m7`
  and `mcp` milestones, sit outside it.
- The component has five sources:
  - `lab_run/mod.rs` mixes layers. It declares `Step` and `Driver`, which every driver implements, and it also
    dispatches to every driver.
  - `Options` holds two device types: the wake clip (`device::pcm::Clip`) and the on-device launcher
    (`device::onboard::Launcher`). It also asks the sim suite which prebuilt bridge a scenario runs
    (`sim::suite::scenario_bridge`).
  - The report checks the M6 measurement with `sim::m4::emotion::validate_measurement`.
  - `sim/mod.rs` parses steps for every driver, including the device driver. That parsing names the admission
    and session scenario ids.
  - The sim's shared pieces live inside milestones: the Codex fixture root, tone and provider and the playout
    collection in `m2::codex`, and the Wyoming and Live wire relay in `m4::wire`. `world`, `production`, `m3`,
    `m4`, `mcp`, `session` and `admission` all reach into them.

## Decision

- **Library crates, one binary.** Parts of `echo-lab` move into `echo-lab-*` library crates. The `echo-lab`
  binary links them and dispatches as before. No new binary or child process; the fixture binaries
  (`echo-lab-fake-adb`, `echo-lab-fake-run`) stay where they are.
- **Behaviour, CLI, output formats and reports stay identical.** A split moves code; it does not change what it
  does.
- **Old paths keep working.** Where another crate uses a moved item through `echo_lab::`, `echo-lab`'s library
  re-exports it, as it re-exports `echo_lab_mcp` as `echo_lab::lab_mcp`.
- **Bottom-up, one pull request at a time,** in the order below. Each pull request moves one layer, lowers the
  `echo-lab` ratchet in `crate-budgets.toml` to its count on its own head rebased onto main, adds the crate to
  `lanes.toml` and updates the docs. The entry goes in the pull request that brings `echo-lab` within the cap.
- **No cycles, between crates or between modules.** A cycle is broken in the order of
  [ADR 0056](0056-echo-bridge-library-crates.md): move the item down; split a module that mixes layers; invert
  with a port the lower layer owns; pass a function in last, with a comment saying why.
- **Tests move with their code.** A test that needs a layer above its code stays in the higher crate. A
  `#[cfg(test)]` behaviour switch is never turned into a cargo feature: a dev-dependency's feature is also on for
  the dependent's integration tests and changes what they test. A `fake` feature may only add test items.
- **What a move must carry along.**
  - An item that crosses a crate boundary becomes `pub`, and pedantic clippy then asks for `# Errors` sections and
    `#[must_use]`; each pull request adds them.
  - Code that passes `env!("CARGO_MANIFEST_DIR")` or `include_str!`s a Python helper keeps the path it had: the
    helper moves with its code, or the path still names `crates/echo-lab`. Example: the wake clip hands the lab's
    manifest directory to `wake_clip.py`. The Makefile's Python test directories (`sim/host_tests`,
    `device/clip_tests`) and `echo-bridge-world`'s `lab_sim_script.rs`, which names `sim/host_tests/owner.py`, follow
    the files.
  - The sim's T3 tests are `#[ignore]`d and run in `make test-sim-host` through `--bin echo-lab`, and in
    `targeted.yml` through `-p echo-lab --bin echo-lab`. A pull request that moves one adds the new crate's lib
    target there, so every one still runs. `cargo xtask ci-parity` holds the `test-sim-host` recipe's text
    (`xtask/src/ci_parity/shards.rs`), so the same pull request updates it.
  - A crate whose tests exceed the 30 s default gets a `[test_seconds]` entry, and `echo-lab`'s 650 s goes down by
    what moved.
- **The lint.** `module-layers.toml` gets no `[echo-lab]` section. The lint reads a crate's library root, and
  `echo-lab`'s modules are in its binary root. Its top-level modules have no upward reference. The cycles are
  inside `lab_run`, below the lint's grain, and each pull request turns a layer of them into a crate, where Cargo
  refuses a cycle.

## Target layers

Bottom first. Sizes are `src` lines on main `7f8e4303` before the small moves below; each crate stays within the
20,000-line cap.

| Layer | Crate | Contents | About |
| --- | --- | --- | --- |
| 0 | `echo-lab-mcp` | `lab_mcp`: the strict Port OS authorization fake for M5 and `echo-bridge`'s grant tests | 2.5k |
| 1 | `echo-lab-core` | The run vocabulary (`Step`, `Driver`, `McpAction`, `EndpointAction`, `combine`) and the step loop (`dispatch`), `Options` with the wake clip, the launcher and the bridge choice, the scenario ids that choice reads (`scenario_ids`), the report and its talkback, child control (`run_command`), oracles, JPEG check, lease, scenario schema (`lab_validate`), firmware gate (`lab_gate`) | 3k |
| 2 | `echo-lab-sim-kit` | The sim's building blocks: step parsing and the default `Sim` driver (`sim/mod.rs`), `process`, `observers`, `selectors`, `trace`, `production`, `world`, the shared Codex fixture (root, tone, provider, playout collection) and the wire relay (`m4::wire`) | 7k |
| 3 | `echo-lab-device` | The device drivers (`lab_run/device`, the Ring bench driver `run_device`), `lab_probe`, `lab_calibrate` | 11.5k |
| 3 | `echo-lab-call` | The M2 Live connect and M3 full-duplex milestones (`sim/m2`, `sim/m3`) | 5.5k |
| 3 | `echo-lab-agent` | The M4 spoof tool and M6 emotion milestones (`sim/m4`), M5 (`sim/mcp`) and M7 Muse (`sim/m7`) | 6.5k |
| 4 | `echo-lab` | `main`, `lab_check`, the run dispatcher, the `--all` suite, the session scenarios and admission | 8k |

How each upward reference is broken:

| From → to: items | Fix |
| --- | --- |
| everything → `lab_run`: `Step`, `Driver`, `McpAction`, `McpControl`, `EndpointAction`, `combine` | Split: the vocabulary moves from `lab_run/mod.rs` to core; the dispatcher (`load`, `say`, `driver`, `execute`, `run`) stays in `echo-lab` |
| report tests → `lab_run`: `dispatch` | Move (step 3): the step loop reads only the vocabulary and the report, so it goes to core with them; the report's link-count tests run it there |
| `Options` → device: `pcm::Clip`, `onboard::Launcher` | Move: they are option values. The clip and the launcher's description and validation (`Launcher::select`) move to core. `Remote`, which runs the launcher over adb, and the clip's playback stay in the device crate. Step 3: the launcher's command rendering (`prefix`, `command`) moves too, as inherent methods stay with their type, and its fields become `pub` for `Remote`. `wake_clip.py` and its Python tests (`run_options/clip_tests`) move with the clip; the clip hands core's directory to it, which names the same repository for its `git worktree list` |
| `Options` → suite: `scenario_bridge` | Move: choosing a scenario's prebuilt bridge reads only the scenario and the running executable, and goes to core's options |
| bridge choice → admission, session, production: `admission::ID`, the session wake, timer, loop, watch-file, presence, audio and photo-edit ids, `wifi::ID` | Move (step 3): `default_bridge` names them, so their values move to core's `scenario_ids`; each module's `ID` constant names its value there |
| report → M4: `emotion::validate_measurement` | Move: the M6 measurement's shape check (screen-contract types only) goes to core's report |
| step parsing → admission, session: `admission::ID`, `session::wake::ID`, `session::wake_live::ID` | Move: the scenario ids that parsing admits are core's `scenario_ids` since step 3; admission and session read them there |
| world, production, M3, M4, M5, session, admission → M2: `codex::config::{Root, embedded_environment}`, `codex::tone::packet`, `codex::provider::Provider`, `codex::{collect_playout, collect_playout_for, collect_run_playout}` | Split: the shared Codex fixture moves to the kit; the M2 journey, lifecycle, timing and wake tests stay in `echo-lab-call` |
| M2, M3, M7, session → M4: `wire::{Relay, Timing, frame, audible_pcm}` | Move: the wire relay is shared; it goes to the kit |
| `production::restart` → sim: `say` | Move with the step parsing: `sim/mod.rs` goes to the kit whole, its tests with it |
| `run_oracles` tests → sim: `parse` | Test-only: the test that parses MCP actions through the sim's parser moves with the parser (step 3: into `sim/mod.rs`) |
| `sim::process` → core: `run_command::ReapChild` implemented for Tokio's `Child` | Orphan rule (step 3): neither type is `echo-lab`'s, so `process.rs` wraps Tokio's child in a local `Reaped` type that implements the trait |
| codex fixture → M2: `config::{configure, disable_earcon, child_count, add_retired_keys}` | Split (step 4): only `Root` and `embedded_environment` are shared, so they go to the kit's `codex::config`; the M2 bridge configuration stays in M2's `config.rs`, which names them from the kit |
| playout collection → M2: `oracle::collect_observations` | Move (step 4): it is the playout collection's receipt parser, so it goes to the kit's `codex` with it, its test too |
| wire tests → M4: `world::fixture` | Move (step 4): the finite utterance is what the relay's waveform observer matches, so it goes to the kit's `wire`; `m4::world` re-exports it |
| mute test → `lab_run`: `completed` | Move (step 4): it reads only the report, so it goes to core's `run_report` |
| M2, M3, M4, M7, M5 tests → kit: `#[cfg(test)]` hooks (`Process::observe_collection`, the provider's TLS, retained, fault and quiet-edge starts and its maintenance and next-capture controls, `Relay::wait_for_pcm`) | Plain items (step 4): a `#[cfg(test)]` item is absent from a dependent's test build, and a feature is barred above. They act only when called, so a run is unchanged. The provider's controls return an error instead of unwrapping. The provider's test print helper becomes a private test function in both the kit's driver tests and M2's lifecycle tests |
| kit tests → `echo-lab` test support: `tests/sim_support/owners.rs` | Path (step 4): the kit's `process` includes the same file, which now includes `host_owner.rs` relatively; that names `crates/echo-lab`'s Python owner, so it resolves from either crate. `echo-lab`'s `sim::process` re-exports the kit's and adds the owners for its own tests |
| device tests → `lab_run`: `load` | Split (step 5): one on-device test checked both the dispatcher's loading of M1 and M4 (milestone, tier, speech as text) and the configured driver's bridge. The loading half needs the dispatcher, so it goes to `echo-lab`'s `lab_run::device_tests`; the bridge half, which reads the driver's private state, stays in the device crate. One test becomes two |
| device → `lab_run`: `Step`, `Driver`, `McpAction`, `combine`, `run_command`, `run_jpeg`, `run_lease`, `run_options`, `run_oracles`, `run_report`, `lab_gate`, `lab_validate`, the sim kit | None upward (step 5): `lab_run` only re-exported core's and the kit's items. The device crate's root imports them at the same names, so the drivers' `super::` and `crate::` paths still resolve; `pub(in crate::lab_run)` becomes `pub(crate)` |
| calibration tests → `echo-lab`: the `echo-lab-fake-adb` fixture binary | Path (step 5): Cargo sets `CARGO_BIN_EXE_*` only inside the binary's own package, and the fixture binaries stay in `echo-lab`. The calibration tests already ran only in `echo-lab`'s `tests/probe_cli.rs`, which includes the probe and calibration sources by path; it now names `crates/echo-lab-device`, so they run there as before |
| M3 native tests → `lab_run`: `load` | Split (step 6): the three native M3 T3 tests loaded their steps with the dispatcher. They now build them from the scenario as the dispatcher's sim path does (each `say` through M3's `utterance`, every other step through the kit's `parse_step`, then the budgets), and `echo-lab`'s `lab_run::call_tests` checks that `load` gives the same steps. One test is added. The tests keep `CutOrder`'s `#[cfg(test)]` orders, which a test in `echo-lab` could not name |
| M2, M3 → M4: `wire::{Relay, Timing, frame, audible_pcm}` | None upward (step 6): `m4` only re-exported the kit's wire relay, so the call crate names the kit's |
| M2, M3 → `lab_run`, `sim`: `Driver`, `Step`, `run_options`, `run_report`, `run_oracles`, `lab_validate`, `controlled`, `observers`, `parse`, `process`, `production`, `selectors`, `trace`, `world` | None upward (step 6): these were core's and the kit's items. The call crate's root imports them at the same names, so the milestones' `super::super::` paths still resolve, and its `process` includes the shared test owners by path, as the kit's does |
| `host.py` → M2, M3: `host_playback.py`, `host_input.py` | Path (step 6): they are the Python host's helpers, which it loads from beside itself, so they stay in `crates/echo-lab` with it. M3's `provider.py`, which `m3::live` starts, moves with it and reads frames with M4's `tools_provider.py` from `crates/echo-lab` by path |
| session, admission, M4, M5 → M2, M3: `m3::{live, wire::Ledger, CutOrder, configure, fixture, FIRST, SECOND}`, `m2::codex::{config, tone, provider, collect_playout, collect_run_playout}` | Downward (step 6): `sim` re-exports `echo_lab_call::{m2, m3}`, so the paths hold. The `m2::codex` names are the kit's, which it keeps re-exporting; step 7 names them from the kit, so `echo-lab-agent` does not depend on `echo-lab-call` |

A pull request that finds an edge this table misses follows the same order of preference and adds its row.

## Pull request order

One open pull request at a time, each rebased onto main before it merges:

1. `echo-lab-mcp`: move `lab_mcp` (this decision's first change). It is already its own library target and uses
   no other module, so it moves as it is: `echo-lab` goes from 46,300 to 43,799 `src` lines, and `echo-lab-mcp`
   has 2,505. `echo-lab`'s library re-exports it. `echo-lab-mcp` takes the
   `echo-mcp-auth` dev-dependency, which only its tests used, and lint-deps R7 bars `echo-core-api` from every
   `echo-lab*` crate.
2. `echo-bridge`'s grant tests name `echo_lab_mcp` and drop the `echo-lab` dev-dependency, so a lab change no
   longer rebuilds `echo-bridge`'s test targets. It is separate because the bridge split is changing
   `echo-bridge` at the same time.
3. `echo-lab-core` (done; it went before step 2, which waits for the bridge split), with the vocabulary,
   `Options`, report and scenario id rows of the table and the rows marked step 3: `echo-lab` goes
   from 43,799 to 40,875 `src` lines, and `echo-lab-core` has 3,127. The old paths stay as `use` and
   `pub use` of core's items in `lab_run`, `onboard` and `main`. `lab_gate` still reads
   `crates/echo-lab/data/probed-builds.txt`, and the schema test still reads `crates/echo-lab/tests/lab_m4.yaml`.
4. `echo-lab-sim-kit` (done), with the Codex fixture, wire relay and `say` rows and the rows marked step 4:
   `echo-lab` goes from 40,875 to 33,937 `src` lines, `echo-lab-sim-kit` has 7,181 and `echo-lab-core` grows
   to 3,143. `sim` re-exports the kit's items at their old paths, as do `m2::codex` and `m4`. The sim's Python
   host and its tests stay in `crates/echo-lab`, since `echo-bridge`'s scripts and tests name them there; the
   kit reaches them by path, and `provider.py` moves with the provider. `make test-sim-host` also runs the
   kit's ignored T3 test.
5. `echo-lab-device` (done), with the rows marked step 5: `echo-lab` goes from 33,985 to 22,474 `src` lines,
   and `echo-lab-device` has 11,582. `lab_run` names `device` and `run_device` from it and `main` names
   `lab_probe` and `lab_calibrate`. The probe's schema and pinned digests stay in `crates/echo-lab/data`, where
   `echo-lab`'s probe tests also read the schema. The probe manifest's `source` names the device crate's version,
   which is `echo-lab`'s 0.1.0; `tests/probe_cli.rs` compares it with `echo-lab`'s, so the two cannot drift
   apart unseen. No device test is ignored, so `make test-sim-host` does not change.
6. `echo-lab-call` (done), with the rows marked step 6: `echo-lab` goes from 22,474 to 15,916 `src` lines,
   within the cap, so its `[ratchet.echo-lab]` entry in `crate-budgets.toml` goes, as ADR 0055 asks (the lint
   fails on an entry within the cap); `echo-lab-call` has 6,656. `sim` re-exports `m2` and `m3` from it. M3's
   `provider.py` moves with `m3::live` and imports M4's `tools_provider.py` from `crates/echo-lab` by path; the
   Python host's helpers stay beside `host.py`. `make test-sim-host`, the coverage recipe and `targeted.yml`'s M2
   witnesses run the call crate's lib target, whose test paths now start at `m2::`.
7. `echo-lab-agent`.

## Consequences

- A change in a moved crate rebuilds that crate's tests and the crates above it, not the whole lab.
- After step 2, a lab change does not rebuild `echo-bridge`'s tests.
- `cargo test -p echo-lab-mcp --lib` runs the authorization fake's T3 witnesses, which ran in `echo-lab`'s lib
  target.
- `cargo test -p echo-lab-core --lib` runs the vocabulary, options, report, child control and schema tests,
  which ran in `echo-lab`'s bin target.
- `cargo test -p echo-lab-sim-kit --lib` runs the step parsing, process, selector, production, Codex fixture and
  wire relay tests, which ran in `echo-lab`'s bin target.
- `cargo test -p echo-lab-device --lib` runs the configured device journey, wake clip, on-device bridge, bench
  driver and probe tests, which ran in `echo-lab`'s bin target. The calibration tests still run in `echo-lab`'s
  `probe_cli` test.
- `cargo test -p echo-lab-call --lib` runs the M2 credential, Codex lifecycle, timing and wake tests and the M3
  oracle, wire and lifecycle tests, which ran in `echo-lab`'s bin target; its T3 cases are `#[ignore]`d as before.
- `echo-lab` is within the 20,000-line cap and has no ratchet entry.

## Packages covered

- `echo-lab`
- `echo-lab-call`
- `echo-lab-core`
- `echo-lab-device`
- `echo-lab-mcp`
- `echo-lab-sim-kit`
