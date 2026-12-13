// Gates that CI runs as parallel part jobs. Every part runs one slice of the gate's Make target,
// and together the parts run all of it. The job named after the gate is the required check: it
// runs after its parts and passes only when every part passed, so a failed or cancelled part
// fails the gate instead of skipping it. The sim gates run as one job each instead: their setup
// costs more than splitting saves (owner, 2026-12-04, B1: fewer job minutes over more parallelism).

pub(super) const CHECKOUT: &str = "      - uses: actions/checkout@11d5960a326750d5838078e36cf38b85af677262\n        with:\n          fetch-depth: 0\n          persist-credentials: false\n";
pub(super) const SCREEN: &str = "      - uses: actions/cache@0057852bfaa89a56745cba8c7296529d2fc39830\n        with:\n          path: |\n            ~/.npm\n          key: screen-${{ runner.os }}-${{ hashFiles('web/screen/package-lock.json') }}\n      - name: Provision locked screen npm cache\n        run: npm --prefix web/screen ci --offline=false\n";
// Only the jobs that run the page cache the browser and the .deb files of its host packages, so a
// job that never installs Chromium cannot save an entry without it. An older entry still restores
// when the lockfile changes. The script installs cached packages with dpkg, fetches only what is
// still missing with bounded retries, and the step's own timeout keeps a stalled mirror from
// using up the job's budget.
// Only main saves the entry (about 290 MB): a pull request restores main's and never evicts it.
pub(super) const CHROMIUM: &str = "      - uses: actions/cache/restore@0057852bfaa89a56745cba8c7296529d2fc39830\n        id: chromium-cache\n        with:\n          path: |\n            ~/.cache/ms-playwright\n            .cache/screen-apt\n          key: screen-chromium-${{ runner.os }}-${{ hashFiles('web/screen/package-lock.json') }}\n          restore-keys: screen-chromium-${{ runner.os }}-\n      - name: Provision pinned screen Chromium\n        timeout-minutes: 6\n        run: sh scripts/screen-chromium.sh\n      - uses: actions/cache/save@0057852bfaa89a56745cba8c7296529d2fc39830\n        if: github.ref == 'refs/heads/main' && steps.chromium-cache.outputs.cache-hit != 'true'\n        with:\n          path: |\n            ~/.cache/ms-playwright\n            .cache/screen-apt\n          key: ${{ steps.chromium-cache.outputs.cache-primary-key }}\n";
// The host packages' .deb files are cached and installed with dpkg, skipping the apt lists and
// the mirrors, which sometimes crawl at about 50 kB/s. A missing or partial cache falls back to
// apt, whose -f also repairs anything a partial dpkg install left unconfigured.
// Both entries are small (under 100 MB), so pull requests save them too: the hassmic key hashes
// crates/**, which most pull requests change, so main's entry rarely fits a branch.
pub(super) const HOST: &str = "      - uses: actions/cache@0057852bfaa89a56745cba8c7296529d2fc39830\n        with:\n          path: .cache/apt-archives\n          key: sim-apt-${{ runner.os }}-v1\n      - name: Host build dependencies\n        run: |\n          mkdir -p .cache/apt-archives/partial\n          if ! { sudo dpkg -i .cache/apt-archives/*.deb && dpkg -s libopus-dev zlib1g-dev >/dev/null; }; then\n            sudo apt-get update\n            sudo apt-get install -f -y -o Dir::Cache::archives=\"$PWD/.cache/apt-archives\" -o APT::Keep-Downloaded-Packages=true libopus-dev zlib1g-dev\n          fi\n          sudo chown -R \"$(id -u):$(id -g)\" .cache/apt-archives\n      - uses: actions/cache@0057852bfaa89a56745cba8c7296529d2fc39830\n        with:\n          path: .cache/hassmic-host\n          key: hassmic-host-vendored-${{ runner.os }}-${{ hashFiles('third_party/hassmic/**', 'third_party/hassmic-stubs/**', 'hassmic.pin', 'crates/**', 'scripts/hassmic-host.sh', '.cargo/config.toml', 'Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml') }}\n";
// The embedded Codex app server runs its sandbox in an unprivileged user namespace.
pub(super) const NAMESPACE: &str = "      - name: Enable isolated Codex network namespace\n        run: sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0\n";
pub(super) const SANDBOX: &str = "      - name: Chromium sandbox user namespaces\n        run: sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0\n";
const EVIDENCE: &str = "      - name: Publish screen screenshot evidence\n        if: always()\n        id: screen-evidence\n        uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02\n        with:\n          name: screen-evidence-${{ github.sha }}\n          path: |\n            web/screen/test-results/screenshots/**\n            web/screen/test-results/summary.txt\n          if-no-files-found: error\n";
// The generated screen packs, cached under the key their builder prints: a hash of the packs'
// sources, the generators' Python and the encoder, which the setup step provisions first. A hit
// skips every pack build in the job; a miss builds them once for all its tests.
const PACKS: &str = "      - name: Screen fixture pack key
        id: screen-packs
        run: echo \"key=$(python3 -B scripts/screen_fixture_packs.py --key)\" >> \"$GITHUB_OUTPUT\"
      - uses: actions/cache@0057852bfaa89a56745cba8c7296529d2fc39830
        with:
          path: .cache/screen-packs
          key: screen-packs-${{ runner.os }}-${{ steps.screen-packs.outputs.key }}
";
// The full-stack A2UI test, which test-unit-screen runs after the page tests, keeps its own
// synthetic screenshots, never device images.
const E2E_EVIDENCE: &str = "      - name: Publish e2e screenshot evidence
        if: always()
        uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02
        with:
          name: e2e-a2ui-evidence-${{ github.sha }}
          path: web/screen/test-results/screenshots/e2e/**
          if-no-files-found: error
";
// The captions full-stack test drives the built page in Chromium inside test-sim-suites (its
// test-sim-bridge part) and keeps its synthetic screenshots, never device images.
const CAPTIONS_EVIDENCE: &str = "      - name: Publish captions e2e screenshot evidence
        if: always()
        uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02
        with:
          name: e2e-captions-evidence-${{ github.sha }}
          path: web/screen/test-results/e2e-captions/**
          if-no-files-found: error
";
// build-echo compiles the ARMv7 bridge in its warm setup, stages it with its commit and digest, and
// `make build-echo` verifies and installs the staged copy, all in one job.
const ARMV7_STAGE: &str = "      - name: Record ARMv7 build identity
        run: |
          stage=\"$RUNNER_TEMP/echo-armv7-prebuilt\"
          install -D -m 755 target/armv7-linux-androideabi/ci/echo-bridge \"$stage/echo-bridge\"
          git rev-parse HEAD > \"$stage/source\"
          sha256sum \"$stage/echo-bridge\" | cut -d ' ' -f 1 > \"$stage/sha256\"
      - name: build-echo
        env:
          ECHO_ARMV7_PREBUILT_DIR: ${{ runner.temp }}/echo-armv7-prebuilt
          ECHO_CARGO_PROFILE: ci
        run: make build-echo
      - name: Publish Echo bridge
        if: hashFiles('crates/echo-bridge/Cargo.toml') != ''
        uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02
        with:
          name: echo-bridge-armv7-android-ci-${{ github.sha }}
          path: target/armv7-linux-androideabi/ci/echo-bridge
          if-no-files-found: error
";

// The Make target of each split gate must be exactly its parts, so `make <gate>` runs what the
// parts run in CI. The *_SHARD and part variables are empty unless a part names its partition.
pub(super) const MAKE_SPLITS: [&str; 15] = [
    // The short gates side by side, the two that install the page's npm packages one after the other.
    "checks:\n\t$(MAKE) -k -j4 -O lint-shape lint-deps lint-rules lint-docs lint-ci-parity lint-self-tests checks-npm\n\n",
    "checks-npm:\n\tstatus=0; $(MAKE) fmt-check || status=1; $(MAKE) lint-scripts-web || status=1; exit $$status\n",
    "NEXTEST_SHARD = $(if $(NEXTEST_PARTITION),--partition $(NEXTEST_PARTITION) --no-tests=pass)\n",
    "SCENARIO_SHARD = $(if $(SCENARIO_PARTITION),--partition $(SCENARIO_PARTITION))\n",
    "test-unit: test-unit-rust test-unit-python test-unit-screen\n",
    "UNIT_NEXTEST = cargo nextest run --workspace --tests --benches --examples --locked $(ECHO_FEATURE_ARGS) --config-file .github/nextest.toml --profile ci\n",
    "test-unit-rust:\n\tstatus=0; $(UNIT_NEXTEST) $(NEXTEST_SHARD) || status=$$?; cargo xtask test-budget \"$${CARGO_TARGET_DIR:-target}/nextest/ci/junit.xml\" $$status $(UNIT_NEXTEST) || [ $$status -ne 0 ] || status=1; exit $$status\n\tif [ -z \"$(NEXTEST_PARTITION)\" ] || [ \"$(NEXTEST_PARTITION)\" = count:1/4 ]; then $(MAKE) test-alloc; fi\n\n",
    "test-alloc:\n\tcargo nextest run --locked -p echo-bridge --test world_alloc_t3 $(ECHO_FEATURE_ARGS) --run-ignored only --config-file .github/nextest.toml --profile ci --success-output immediate\n\n",
    // The two scenario partitions, bridge and component parts run side by side; `-k` runs each after
    // another fails.
    "test-sim-suites:\n\t$(MAKE) -k -j4 sim-scenarios-1 sim-scenarios-2 test-sim-bridge test-sim-components\n",
    "sim-scenarios-1 sim-scenarios-2: sim-prereqs\n\t\"$(SIM_BIN_DIR)/echo-lab\" validate\n\t\"$(SIM_BIN_DIR)/echo-lab\" run --all --driver sim --partition $(@:sim-scenarios-%=%)/2\n",
    "SIM_BINS := echo-bridge echo-lab echo-lab-sim-bridge echo-lab-sim-script\nSIM_BIN_DIR = $${CARGO_TARGET_DIR:-target}/sim-bin\nsim-prereqs:\n\tcargo build --locked --workspace $(SIM_BINS:%=--bin %) $(ECHO_FEATURE_ARGS)\n\tsh scripts/hassmic-host.sh stage \"$${CARGO_TARGET_DIR:-target}/debug/echo-bridge\"\n\tmkdir -p \"$(SIM_BIN_DIR)\" && for bin in $(SIM_BINS); do ln -f \"$${CARGO_TARGET_DIR:-target}/debug/$$bin\" \"$(SIM_BIN_DIR)/$$bin\"; done\n",
    "test-sim-scenarios: sim-prereqs\n\t\"$(SIM_BIN_DIR)/echo-lab\" validate\n\t\"$(SIM_BIN_DIR)/echo-lab\" run --all --driver sim $(SCENARIO_SHARD)\n\n",
    "test-sim-host: sim-prereqs\n\tcargo nextest run --locked --workspace --test sim_host --bin echo-lab --run-ignored only $(ECHO_FEATURE_ARGS) --config-file .github/nextest.toml --profile ci --test-threads num-cpus --success-output immediate $(NEXTEST_SHARD)\n\tcargo nextest run --locked -p echo-lab-sim-kit --lib --run-ignored only --config-file .github/nextest.toml --profile ci --test-threads num-cpus --success-output immediate $(NEXTEST_SHARD)\n\tcargo nextest run --locked -p echo-lab-call --lib --run-ignored only --config-file .github/nextest.toml --profile ci --test-threads num-cpus --success-output immediate $(NEXTEST_SHARD)\n\n",
    "build-host: build-host-workspace test-echo-install\n",
    "test-echo-install:\n\tpython tests/test_echo_install.py\n",
];

// Split gates and their part job ids, in workflow order. build-host has one part, which runs the
// whole gate: the installer tests take about two minutes, too little to pay for their own runners.
pub(super) const SPLIT: [(&str, &[&str]); 2] = [
    ("test-unit", &["test-unit-rust", "test-unit-screen"]),
    ("build-host", &["build-host-workspace"]),
];

// A pull request that changes only `docs/` skips the Rust, simulation and Echo jobs. A skipped job
// reports as passing, and each split gate passes when its parts were skipped for that reason. A
// failed `changes` job leaves `code` empty: the code jobs are then skipped or fail, and so do the
// split gates. Pushes to main always run everything.
// A pull request whose files all match `ARMV7_FREE` also skips the ARMv7 build and `build-echo`.
// The pattern names only paths that no input of the ARMv7 echo-bridge lives under: documentation,
// the coordinator's factory, the Android screen app, release metadata, the page's browser tests,
// root Markdown, and the Python and shell tests. Any other path, the workflow included, builds it.
pub(super) const CHANGES: &str = "  changes:
    name: changes
    runs-on: ubuntu-latest
    timeout-minutes: 5
    outputs:
      code: ${{ steps.filter.outputs.code }}
      armv7: ${{ steps.filter.outputs.armv7 }}
    steps:
      - uses: actions/checkout@11d5960a326750d5838078e36cf38b85af677262
        with:
          fetch-depth: 2
          persist-credentials: false
      - name: Changed paths
        id: filter
        env:
          EVENT: ${{ github.event_name }}
          ARMV7_FREE: '^(docs|factory|apps|release|web/screen/tests)/|^tests/[^/]*\\.(py|sh)$|^scripts/test_[^/]*\\.py$|^[^/]*\\.md$'
        run: |
          code=true
          armv7=true
          if [ \"$EVENT\" = pull_request ] && files=$(git diff --name-only HEAD^1 HEAD); then
            if ! printf '%s\\n' \"$files\" | grep -qv '^docs/'; then
              code=false
            fi
            if ! printf '%s\\n' \"$files\" | grep -Eqv \"$ARMV7_FREE\"; then
              armv7=false
            fi
          fi
          printf 'code=%s\\narmv7=%s\\n' \"$code\" \"$armv7\" >> \"$GITHUB_OUTPUT\"
";
const FILTERED: &str = "    needs: [changes]\n    if: needs.changes.outputs.code != 'false'\n";
const ARMV7_FILTERED: &str = "    needs: [changes]\n    if: needs.changes.outputs.armv7 != 'false'\n";
// The warm host build runs only on main, which saves its cache; elsewhere the setup action would idle.
const WARM_HOST: &str =
    "    needs: [changes]\n    if: needs.changes.outputs.code != 'false' && github.ref == 'refs/heads/main'\n";

// Every gate job starts at once: with the short gates in one job, the first wave fits the runners.
pub(super) fn deferral(name: &str) -> &'static str {
    if name == "lint-rust" { FILTERED } else { "" }
}

// The setup action compiles the embedded build of `target` and, on main, saves its cache.
fn warm(target: &str) -> String {
    format!(
        "{CHECKOUT}      - uses: ./.github/actions/setup\n        with:\n          target: {target}\n          warm: 'true'\n"
    )
}

pub(super) fn warm_host() -> (String, String) {
    let name = "warm-embedded-host";
    let block = header(name, "Warm embedded host build", 30) + &warm("build-host");
    (name.to_string(), block)
}

pub(super) fn parts(gate: &str) -> Option<&'static [&'static str]> {
    SPLIT.iter().find(|(name, _)| *name == gate).map(|(_, parts)| *parts)
}

fn header(id: &str, name: &str, timeout: u32) -> String {
    let needs = match id {
        // Host jobs start with `changes` on main too: waiting for the warm build held them 4 to 13 min
        // and saved each under 0.5 min. They restore main's newest entry, as on a pull request.
        "test-unit-rust" | "test-unit-screen" | "test-sim-suites" | "test-sim-host" | "build-host-workspace" => {
            FILTERED
        }
        "warm-embedded-host" => WARM_HOST,
        "build-echo" => ARMV7_FILTERED,
        _ => "",
    };
    format!(
        "  {id}:\n    name: {name}\n{needs}    runs-on: ubuntu-latest\n    timeout-minutes: {timeout}\n    steps:\n"
    )
}

pub(super) fn setup(target: &str, sim: bool) -> String {
    let sim = if sim { "          sim: 'true'\n" } else { "" };
    format!("{CHECKOUT}      - uses: ./.github/actions/setup\n        with:\n          target: {target}\n{sim}")
}

fn step(name: &str, run: &str) -> String {
    format!("      - name: {name}\n        run: {run}\n")
}

// One canonical part job per id; every partition from 1 to N appears exactly once. A job builds its
// test binaries once, so a gate is split only where its tests, not its build, take the time.
pub(super) fn part(id: &str) -> String {
    match id {
        "test-unit-rust" => header(id, id, 20) + &setup(id, false) + NAMESPACE + &step(id, "make test-unit-rust"),
        "test-unit-screen" => {
            // The Python tests, mostly single-threaded ffmpeg, run beside npm test instead of before it.
            let run = step(id, "make -j2 test-unit-python test-unit-screen SCREEN_PROVISIONED=1");
            let page = [SCREEN, CHROMIUM, SANDBOX, PACKS].concat();
            header(id, id, 20) + &setup(id, false) + &page + &run + EVIDENCE + E2E_EVIDENCE
        }
        // The workspace build, then the installer tests, which use the setup action's Python 3.12
        // and none of the built binaries.
        "build-host-workspace" => {
            header(id, id, 15) + &setup("build-host", false) + &step("build-host", "make build-host")
        }
        _ => String::new(),
    }
}

// The sim gates and build-echo, each one job that runs the whole Make target after one shared
// setup. `-k` keeps test-sim-suites running its bridge and component parts after a scenario fails.
// build-echo's timeout fits a cold ARMv7 build.
pub(super) fn single(gate: &str) -> Option<String> {
    match gate {
        "test-sim-suites" => {
            let page = [SCREEN, CHROMIUM, SANDBOX].concat();
            let run = step(gate, "make -k test-sim-suites");
            Some(header(gate, gate, 25) + &setup(gate, true) + &page + &run + CAPTIONS_EVIDENCE)
        }
        "test-sim-host" => Some(header(gate, gate, 20) + &setup(gate, true) + &step(gate, "make test-sim-host")),
        "build-echo" => Some(header(gate, gate, 45) + &warm(gate) + ARMV7_STAGE),
        _ => None,
    }
}

// The required check: it fails unless every part job succeeded, or the change touched only `docs/`.
pub(super) fn gate(name: &str, parts: &[&str]) -> String {
    let needs = parts.join(", ");
    let checks: Vec<_> = parts
        .iter()
        .map(|part| format!("test '${{{{ needs.{part}.result }}}}' = success"))
        .collect();
    let run = format!(
        "{} || test '${{{{ needs.changes.outputs.code }}}}' = false",
        checks.join(" && ")
    );
    format!(
        "  {name}:\n    name: {name}\n    needs: [changes, {needs}]\n    if: always()\n    runs-on: ubuntu-latest\n    timeout-minutes: 5\n    steps:\n{}",
        step(name, &run)
    )
}
