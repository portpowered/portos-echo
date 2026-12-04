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
// Codex comes from the release codex.release pins. The pin keys the cache, and no step overrides it.
// Only main saves the cache (about 260 MB); other branches restore main's entry.
pub(super) const CODEX: &str = "      - uses: actions/cache/restore@0057852bfaa89a56745cba8c7296529d2fc39830\n        id: codex-cache\n        with:\n          path: ~/.cache/portos-echo/codex\n          key: codex-${{ runner.os }}-${{ hashFiles('codex.release') }}\n      - name: Provision verified Codex\n        env:\n          GH_TOKEN: ${{ github.token }}\n        run: sh scripts/codex-app-server.sh\n      - uses: actions/cache/save@0057852bfaa89a56745cba8c7296529d2fc39830\n        if: github.ref == 'refs/heads/main' && steps.codex-cache.outputs.cache-hit != 'true'\n        with:\n          path: ~/.cache/portos-echo/codex\n          key: ${{ steps.codex-cache.outputs.cache-primary-key }}\n";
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
    "test-unit-rust:\n\tcargo nextest run --workspace --tests --benches --examples --locked $(ECHO_FEATURE_ARGS) --config-file .github/nextest.toml --profile ci $(NEXTEST_SHARD)\n\tif [ -z \"$(NEXTEST_PARTITION)\" ] || [ \"$(NEXTEST_PARTITION)\" = count:1/4 ]; then $(MAKE) test-alloc; fi\n\n",
    "test-alloc:\n\tcargo nextest run --locked -p echo-bridge --test world_alloc_t3 $(ECHO_FEATURE_ARGS) --run-ignored only --config-file .github/nextest.toml --profile ci --success-output immediate\n\n",
    "test-sim-suites: test-sim-scenarios test-sim-bridge test-sim-components\n",
    "sim-prereqs:\n\tcargo build --locked -p echo-bridge -p echo-lab --bins $(ECHO_FEATURE_ARGS)\n\tsh scripts/hassmic-host.sh stage \"$${CARGO_TARGET_DIR:-target}/debug/echo-bridge\"\n",
    "test-sim-scenarios: sim-prereqs\n\t\"$${CARGO_TARGET_DIR:-target}/debug/echo-lab\" validate\n\t\"$${CARGO_TARGET_DIR:-target}/debug/echo-lab\" run --all --driver sim $(SCENARIO_SHARD)\n\n",
    "test-sim-host: sim-prereqs\n\tcargo nextest run -p echo-lab --test sim_host --run-ignored only --locked --config-file .github/nextest.toml --profile ci --test-threads 2 --success-output immediate $(NEXTEST_SHARD)\n\tcargo nextest run -p echo-lab --bin echo-lab --run-ignored only --locked --config-file .github/nextest.toml --profile ci --test-threads 2 --success-output immediate $(NEXTEST_SHARD)\n\n",
    "build-host: build-host-workspace test-echo-install\n",
    "test-echo-install:\n\tpython tests/test_echo_install.py $(if $(ECHO_INSTALL_PART),--part $(ECHO_INSTALL_PART))\n",
];

// Split gates and their part job ids, in workflow order.
pub(super) const SPLIT: [(&str, &[&str]); 2] = [
    ("test-unit", &["test-unit-rust", "test-unit-screen"]),
    ("build-host", &["build-host-workspace", "test-echo-install-parts"]),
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

// Defer the short gates until `build-host-workspace` ends, whatever its result.
pub(super) const DEFERRED: [&str; 7] = [
    "format",
    "lint-shape",
    "lint-rules",
    "lint-scripts-web",
    "lint-ci-parity",
    "test-contract",
    "test-concurrency",
];
// Deferred gates that test code, which a documentation-only change skips.
pub(super) const DEFERRED_CODE: [&str; 2] = ["test-contract", "test-concurrency"];

pub(super) fn deferral(name: &str) -> &'static str {
    if name == "build-echo" {
        "    needs: [changes, warm-embedded-armv7]\n    if: ${{ !cancelled() && needs.changes.outputs.armv7 != 'false' }}\n"
    } else if name == "lint-rust" {
        FILTERED
    } else if DEFERRED_CODE.contains(&name) {
        "    needs: [changes, build-host-workspace]\n    if: ${{ !cancelled() && needs.changes.outputs.code != 'false' }}\n"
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
    let needs = match id {
        "test-unit-rust" | "test-unit-screen" | "test-sim-suites" | "test-sim-host" | "build-host-workspace" => {
            "    needs: [warm-embedded-host]\n"
        }
        "warm-embedded-host" | "test-echo-install-parts" => FILTERED,
        "warm-embedded-armv7" => ARMV7_FILTERED,
        _ => "",
    };
    format!(
        "  {id}:\n    name: {name}\n{needs}    runs-on: ubuntu-latest\n    timeout-minutes: {timeout}\n{strategy}    steps:\n"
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

// One canonical part job per id; every partition from 1 to N appears exactly once. A job builds its
// test binaries once, so a gate is split only where its tests, not its build, take the time.
pub(super) fn part(id: &str) -> String {
    match id {
        "test-unit-rust" => {
            let run = "      - name: test-unit-rust\n        env:\n          GH_TOKEN: ${{ github.token }}\n          ECHO_CODEX_OFFLINE: '1'\n        run: make test-unit-rust\n";
            header(id, id, 20, None) + &setup(id, false) + CODEX + NAMESPACE + run
        }
        "test-unit-screen" => {
            let run = step(id, "make test-unit-python test-unit-screen");
            let page = [SCREEN, CHROMIUM, SANDBOX, PACKS].concat();
            header(id, id, 20, None) + &setup(id, false) + &page + &run + EVIDENCE + E2E_EVIDENCE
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

// The sim gates, each one job that runs the whole Make target after one shared setup. `-k` keeps
// test-sim-suites running its bridge and component parts after a scenario fails.
pub(super) fn single(gate: &str) -> Option<String> {
    match gate {
        "test-sim-suites" => {
            let page = [SCREEN, CHROMIUM, SANDBOX].concat();
            let run = step(gate, "make -k test-sim-suites");
            Some(header(gate, gate, 25, None) + &setup(gate, true) + &page + &run + CAPTIONS_EVIDENCE)
        }
        "test-sim-host" => Some(header(gate, gate, 20, None) + &setup(gate, true) + &step(gate, "make test-sim-host")),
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
