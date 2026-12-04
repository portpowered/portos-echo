// Gates that CI runs as parallel part jobs. Every part runs one slice of the gate's Make target,
// and together the parts run all of it. The job named after the gate is the required check: it
// runs after its parts and passes only when every part passed, so a failed or cancelled part
// fails the gate instead of skipping it.

pub(super) const CHECKOUT: &str = "      - uses: actions/checkout@11d5960a326750d5838078e36cf38b85af677262\n        with:\n          fetch-depth: 0\n          persist-credentials: false\n";
pub(super) const SCREEN: &str = "      - uses: actions/cache@0057852bfaa89a56745cba8c7296529d2fc39830\n        with:\n          path: |\n            ~/.npm\n          key: screen-${{ runner.os }}-${{ hashFiles('web/screen/package-lock.json') }}\n      - name: Provision locked screen npm cache\n        run: npm --prefix web/screen ci --offline=false\n";
// Only the jobs that run the page cache the browser and the .deb files of its host packages, so a
// job that never installs Chromium cannot save an entry without it. An older entry still restores
// when the lockfile changes. The script installs cached packages with dpkg, fetches only what is
// still missing with bounded retries, and the step's own timeout keeps a stalled mirror from
// using up the job's budget.
pub(super) const CHROMIUM: &str = "      - uses: actions/cache@0057852bfaa89a56745cba8c7296529d2fc39830\n        with:\n          path: |\n            ~/.cache/ms-playwright\n            .cache/screen-apt\n          key: screen-chromium-${{ runner.os }}-${{ hashFiles('web/screen/package-lock.json') }}\n          restore-keys: screen-chromium-${{ runner.os }}-\n      - name: Provision pinned screen Chromium\n        timeout-minutes: 6\n        run: sh scripts/screen-chromium.sh\n";
// The host packages' .deb files are cached and installed with dpkg, skipping the apt lists and
// the mirrors, which sometimes crawl at about 50 kB/s. A missing or partial cache falls back to
// apt, whose -f also repairs anything a partial dpkg install left unconfigured.
pub(super) const HOST: &str = "      - uses: actions/cache@0057852bfaa89a56745cba8c7296529d2fc39830\n        with:\n          path: .cache/apt-archives\n          key: sim-apt-${{ runner.os }}-v1\n      - name: Host build dependencies\n        run: |\n          mkdir -p .cache/apt-archives/partial\n          if ! { sudo dpkg -i .cache/apt-archives/*.deb && dpkg -s libopus-dev zlib1g-dev >/dev/null; }; then\n            sudo apt-get update\n            sudo apt-get install -f -y -o Dir::Cache::archives=\"$PWD/.cache/apt-archives\" -o APT::Keep-Downloaded-Packages=true libopus-dev zlib1g-dev\n          fi\n          sudo chown -R \"$(id -u):$(id -g)\" .cache/apt-archives\n      - uses: actions/cache@0057852bfaa89a56745cba8c7296529d2fc39830\n        with:\n          path: .cache/hassmic-host\n          key: hassmic-host-vendored-${{ runner.os }}-${{ hashFiles('third_party/hassmic/**', 'third_party/hassmic-stubs/**', 'hassmic.pin', 'crates/**', 'scripts/hassmic-host.sh', '.cargo/config.toml', 'Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml') }}\n";
pub(super) const CODEX: &str = "      - name: Select the newest stable Codex release\n        id: codex\n        env:\n          GH_TOKEN: ${{ github.token }}\n        run: sh scripts/codex-app-server.sh --resolve >> \"$GITHUB_OUTPUT\"\n      - uses: actions/cache@0057852bfaa89a56745cba8c7296529d2fc39830\n        with:\n          path: ~/.cache/portos-echo/codex\n          key: codex-${{ runner.os }}-${{ steps.codex.outputs.tag }}\n      - name: Provision verified Codex\n        env:\n          GH_TOKEN: ${{ github.token }}\n          CODEX_RELEASE: ${{ steps.codex.outputs.tag }}\n        run: sh scripts/codex-app-server.sh\n";
pub(super) const NAMESPACE: &str = "      - name: Enable isolated Codex network namespace\n        run: sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0\n";
pub(super) const SANDBOX: &str = "      - name: Chromium sandbox user namespaces\n        run: sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0\n";
const EVIDENCE: &str = "      - name: Publish screen screenshot evidence\n        if: always()\n        id: screen-evidence\n        uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02\n        with:\n          name: screen-evidence-${{ github.sha }}\n          path: |\n            web/screen/test-results/screenshots/**\n            web/screen/test-results/summary.txt\n          if-no-files-found: error\n";
// The full-stack A2UI test keeps its own synthetic screenshots, never device images.
pub(super) const E2E_EVIDENCE: &str = "      - name: Publish e2e screenshot evidence
        if: always()
        uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02
        with:
          name: e2e-a2ui-evidence-${{ github.sha }}
          path: web/screen/test-results/screenshots/e2e/**
          if-no-files-found: error
";
// The captions full-stack test drives the built page in Chromium inside test-sim-bridge and keeps
// its synthetic screenshots, never device images.
const CAPTIONS_EVIDENCE: &str = "      - name: Publish captions e2e screenshot evidence
        if: always() && matrix.part == 'test-sim-bridge'
        uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02
        with:
          name: e2e-captions-evidence-${{ github.sha }}
          path: web/screen/test-results/e2e-captions/**
          if-no-files-found: error
";
const PYTHON: &str = "      - uses: actions/setup-python@a26af69be951a213d495a4c3e4e4022e16d87065\n        with:\n          python-version: '3.12'\n";
const ARMV7_STAGE: &str = "      - name: Record ARMv7 build identity
        run: |
          stage=\"$RUNNER_TEMP/echo-armv7-prebuilt\"
          install -D -m 755 target/armv7-linux-androideabi/release/echo-bridge \"$stage/echo-bridge\"
          git rev-parse HEAD > \"$stage/source\"
          sha256sum \"$stage/echo-bridge\" | cut -d ' ' -f 1 > \"$stage/sha256\"
      - uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02
        with:
          name: prepared-echo-bridge-armv7-${{ github.sha }}
          path: ${{ runner.temp }}/echo-armv7-prebuilt/
          if-no-files-found: error
          retention-days: 1
";
pub(super) const ARMV7_DOWNLOAD: &str =
    "      - uses: actions/download-artifact@d3f86a106a0bac45b974a628896c90dbdf5c8093
        with:
          name: prepared-echo-bridge-armv7-${{ github.sha }}
          path: ${{ runner.temp }}/echo-armv7-prebuilt
";

// The Make target of each split gate must be exactly its parts, so `make <gate>` runs what the
// parts run in CI. The *_SHARD and part variables are empty unless a part names its partition.
pub(super) const MAKE_SPLITS: [&str; 11] = [
    "NEXTEST_SHARD = $(if $(NEXTEST_PARTITION),--partition $(NEXTEST_PARTITION) --no-tests=pass)\n",
    "SCENARIO_SHARD = $(if $(SCENARIO_PARTITION),--partition $(SCENARIO_PARTITION))\n",
    "test-unit: test-unit-rust test-unit-python test-unit-screen\n",
    "test-unit-rust:\n\tcargo nextest run --workspace --all-targets --locked $(ECHO_FEATURE_ARGS) --config-file .github/nextest.toml --profile ci $(NEXTEST_SHARD)\n\tif [ -z \"$(NEXTEST_PARTITION)\" ] || [ \"$(NEXTEST_PARTITION)\" = count:1/4 ]; then $(MAKE) test-alloc; fi\n\n",
    "test-alloc:\n\tcargo nextest run --locked -p echo-bridge --test world_alloc_t3 $(ECHO_FEATURE_ARGS) --run-ignored only --config-file .github/nextest.toml --profile ci --success-output immediate\n\n",
    "test-sim-suites: test-sim-scenarios test-sim-bridge test-sim-components\n",
    "sim-prereqs:\n\tcargo build --locked -p echo-bridge -p echo-muse-bridge -p echo-lab --bins $(ECHO_FEATURE_ARGS)\n\tsh scripts/hassmic-host.sh stage \"$${CARGO_TARGET_DIR:-target}/debug/echo-bridge\"\n",
    "test-sim-scenarios: sim-prereqs\n\t\"$${CARGO_TARGET_DIR:-target}/debug/echo-lab\" validate\n\t\"$${CARGO_TARGET_DIR:-target}/debug/echo-lab\" run --all --driver sim $(SCENARIO_SHARD)\n\n",
    "test-sim-host: sim-prereqs\n\tcargo nextest run -p echo-lab --test sim_host --run-ignored only --locked --config-file .github/nextest.toml --profile ci --test-threads 2 --success-output immediate $(NEXTEST_SHARD)\n\tcargo nextest run -p echo-lab --bin echo-lab --run-ignored only --locked --config-file .github/nextest.toml --profile ci --test-threads 2 --success-output immediate $(NEXTEST_SHARD)\n\n",
    "build-host: build-host-workspace test-echo-install\n",
    "test-echo-install:\n\tpython tests/test_echo_install.py $(if $(ECHO_INSTALL_PART),--part $(ECHO_INSTALL_PART))\n",
];

// Split gates and their part job ids, in workflow order.
pub(super) const SPLIT: [(&str, &[&str]); 4] = [
    ("test-unit", &["test-unit-rust", "test-unit-screen"]),
    (
        "test-sim-suites",
        &["test-sim-scenarios-shards", "test-sim-suites-parts"],
    ),
    ("test-sim-host", &["test-sim-host-shards"]),
    ("build-host", &["build-host-workspace", "test-echo-install-parts"]),
];

// Defer the short gates until `build-host-workspace` ends, whatever its result.
pub(super) const DEFERRED: [&str; 8] = [
    "format",
    "lint-shape",
    "lint-rules",
    "lint-scripts-web",
    "lint-ci-parity",
    "test-contract",
    "test-concurrency",
    "e2e-a2ui",
];

pub(super) fn deferral(name: &str) -> &'static str {
    if name == "build-echo" {
        "    needs: [warm-embedded-armv7]\n    if: ${{ !cancelled() }}\n"
    } else if DEFERRED.contains(&name) {
        "    needs: [build-host-workspace]\n    if: ${{ !cancelled() }}\n"
    } else {
        ""
    }
}

pub(super) fn warm_builds() -> [(String, String); 2] {
    [("host", 30, "build-host", "host"), ("armv7", 45, "build-echo", "ARMv7")]
    .map(|(id, timeout, target, label)| {
        let name = format!("warm-embedded-{id}");
        let mut block = header(&name, &format!("Warm embedded {label} build"), timeout, None)
            + CHECKOUT
            + &format!(
                "      - uses: ./.github/actions/setup\n        with:\n          target: {target}\n          warm: 'true'\n"
            );
        if id == "armv7" {
            block.push_str(ARMV7_STAGE);
        }
        (name, block)
    })
}

pub(super) fn parts(gate: &str) -> Option<&'static [&'static str]> {
    SPLIT.iter().find(|(name, _)| *name == gate).map(|(_, parts)| *parts)
}

fn header(id: &str, name: &str, timeout: u32, matrix: Option<(&str, &str)>) -> String {
    let strategy = matrix.map_or_else(String::new, |(key, values)| {
        format!("    strategy:\n      fail-fast: false\n      matrix:\n        {key}: [{values}]\n")
    });
    let warm_host = match id {
        "test-unit-rust"
        | "test-unit-screen"
        | "test-sim-scenarios-shards"
        | "test-sim-suites-parts"
        | "test-sim-host-shards"
        | "build-host-workspace" => "    needs: [warm-embedded-host]\n",
        _ => "",
    };
    format!(
        "  {id}:\n    name: {name}\n{warm_host}    runs-on: ubuntu-latest\n    timeout-minutes: {timeout}\n{strategy}    steps:\n"
    )
}

pub(super) fn setup(target: &str, sim: bool) -> String {
    let sim = if sim { "          sim: 'true'\n" } else { "" };
    format!("{CHECKOUT}      - uses: ./.github/actions/setup\n        with:\n          target: {target}\n{sim}")
}

fn step(name: &str, run: &str) -> String {
    format!("      - name: {name}\n        run: {run}\n")
}

// A matrix job named `<label> K/N` with one entry per partition K from 1 to N.
fn sharded(id: &str, label: &str, count: u32, timeout: u32) -> String {
    let values: Vec<_> = (1..=count).map(|shard| shard.to_string()).collect();
    let name = format!("{label} ${{{{ matrix.shard }}}}/{count}");
    header(id, &name, timeout, Some(("shard", &values.join(", "))))
}

// One canonical part job per id; every partition from 1 to N appears exactly once.
pub(super) fn part(id: &str) -> String {
    match id {
        "test-unit-rust" => {
            let run = "      - name: test-unit-rust\n        env:\n          GH_TOKEN: ${{ github.token }}\n          CODEX_RELEASE: ${{ steps.codex.outputs.tag }}\n          ECHO_CODEX_OFFLINE: '1'\n        run: make test-unit-rust NEXTEST_PARTITION=count:${{ matrix.shard }}/4\n";
            sharded(id, id, 4, 15) + &setup(id, false) + CODEX + NAMESPACE + run
        }
        "test-unit-screen" => {
            let run = "make test-unit-python test-unit-screen";
            header(id, id, 15, None) + &setup(id, false) + SCREEN + CHROMIUM + SANDBOX + &step(id, run) + EVIDENCE
        }
        "test-sim-scenarios-shards" => {
            let run = "make test-sim-scenarios SCENARIO_PARTITION=${{ matrix.shard }}/2";
            sharded(id, "test-sim-scenarios", 2, 15) + &setup("test-sim-suites", true) + &step("test-sim-suites", run)
        }
        "test-sim-suites-parts" => {
            let parts = "test-sim-bridge, test-sim-components";
            let block = header(id, "${{ matrix.part }}", 15, Some(("part", parts)));
            let page = [SCREEN, CHROMIUM, SANDBOX].concat();
            block
                + &setup("test-sim-suites", true)
                + &page
                + &step("test-sim-suites", "make ${{ matrix.part }}")
                + CAPTIONS_EVIDENCE
        }
        "test-sim-host-shards" => {
            let run = "make test-sim-host NEXTEST_PARTITION=count:${{ matrix.shard }}/3";
            sharded(id, "test-sim-host", 3, 15) + &setup("test-sim-host", true) + &step("test-sim-host", run)
        }
        "build-host-workspace" => {
            header(id, id, 10, None) + &setup("build-host", false) + &step(id, "make build-host-workspace")
        }
        "test-echo-install-parts" => {
            let run = "make test-echo-install ECHO_INSTALL_PART=${{ matrix.shard }}/2";
            sharded(id, "test-echo-install", 2, 10) + CHECKOUT + PYTHON + &step("test-echo-install", run)
        }
        _ => String::new(),
    }
}

// The required check: it fails unless every part job succeeded.
pub(super) fn gate(name: &str, parts: &[&str]) -> String {
    let needs = parts.join(", ");
    let checks: Vec<_> = parts
        .iter()
        .map(|part| format!("test '${{{{ needs.{part}.result }}}}' = success"))
        .collect();
    format!(
        "  {name}:\n    name: {name}\n    needs: [{needs}]\n    if: always()\n    runs-on: ubuntu-latest\n    timeout-minutes: 5\n    steps:\n{}",
        step(name, &checks.join(" && "))
    )
}
