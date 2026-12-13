.DEFAULT_GOAL := ci
SHELL := sh
.SHELLFLAGS := -ec
COVERAGE_BASE ?= origin/main
# Select the bridge feature for the Rust quality and simulation entry points.
ECHO_FEATURE_ARGS = $(if $(strip $(ECHO_CARGO_FEATURES)),--features "$(ECHO_CARGO_FEATURES)")
# Audit each shipped graph independently. On Windows only echo-setup ships.
ECHO_DENY_TARGETS = $(or $(strip $(ECHO_DENY_TARGET)),x86_64-unknown-linux-gnu armv7-linux-androideabi x86_64-pc-windows-gnu x86_64-pc-windows-msvc)

.PHONY: fmt-check lint-shape lint lint-rust lint-deps lint-rules lint-scripts-web lint-docs lint-docs-online lint-ci-parity lint-self-tests checks checks-npm test-unit test-contract test-sim test-sim-suites test-sim-host test-concurrency coverage deps-fresh build-host ci
.NOTPARALLEL: lint ci

fmt-check:
	cargo fmt --check
	git ls-files -z -- '*.sh' ':(exclude)factory/' | xargs -0 shfmt -d -i 2 -ci --
	if [ -f web/screen/package.json ]; then cd web/screen && npm ci && npx --offline prettier --check .; fi

lint-shape:
	cargo xtask lint-shape

lint: fmt-check lint-rust lint-deps lint-rules lint-shape lint-scripts-web lint-docs lint-ci-parity lint-self-tests

# The short gates, which CI runs as its one `checks` job. Each runs even when another fails, side by side;
# the two that install the page's npm packages run one after the other.
checks:
	$(MAKE) -k -j4 -O lint-shape lint-deps lint-rules lint-docs lint-ci-parity lint-self-tests checks-npm

checks-npm:
	status=0; $(MAKE) fmt-check || status=1; $(MAKE) lint-scripts-web || status=1; exit $$status

lint-rust:
	cargo clippy --workspace --all-targets --locked $(ECHO_FEATURE_ARGS) -- -D warnings

lint-deps:
	cargo xtask lint-deps
	for target in $(ECHO_DENY_TARGETS); do cargo deny --offline --locked --target "$$target" $(ECHO_FEATURE_ARGS) check || exit "$$?"; done

lint-rules:
	cargo xtask lint-rules && python scripts/lint_secrets.py && python scripts/lint_codex_pin.py

lint-scripts-web:
	sh scripts/lint-scripts-web.sh

lint-docs:
	sh scripts/lint-docs.sh

lint-docs-online:
	sh scripts/lint-docs.sh --online

lint-ci-parity:
	cargo xtask ci-parity

lint-self-tests:
	sh scripts/test-lint-scripts-web.sh
	python scripts/test_lint_docs.py
	python scripts/e2e/test_captions_t5_check.py
	python scripts/e2e/test_a2ui_t5_check.py
	python scripts/test_coverage_profiles.py
	python scripts/test_build_echo.py
	python -B scripts/test_lint_codex_pin.py
	python -B scripts/test_codex_bump.py
	sh scripts/sync-portos-tokens.sh --check

# NEXTEST_PARTITION=count:K/N runs one shard of a nextest invocation below; the shards together run
# every test. CI runs every nextest target unsharded; unset, a target runs all of them.
NEXTEST_PARTITION ?=
NEXTEST_SHARD = $(if $(NEXTEST_PARTITION),--partition $(NEXTEST_PARTITION) --no-tests=pass)
# SCENARIO_PARTITION=K/N runs every Nth T3 scenario of `run --all`; the shards together run each once.
SCENARIO_PARTITION ?=
SCENARIO_SHARD = $(if $(SCENARIO_PARTITION),--partition $(SCENARIO_PARTITION))

.PHONY: test-unit-rust build-unit-rust test-unit-python test-unit-screen test-alloc
test-unit: test-unit-rust test-unit-python test-unit-screen

# The unit selection. `cargo xtask test-budget` re-runs a crate over its test-seconds cap once with this
# same command, unsharded and filtered to that crate, and fails only if it is over again (ADR 0055).
UNIT_NEXTEST = cargo nextest run --workspace --tests --benches --examples --locked $(ECHO_FEATURE_ARGS) --config-file .github/nextest.toml --profile ci
test-unit-rust:
	status=0; $(UNIT_NEXTEST) $(NEXTEST_SHARD) || status=$$?; cargo xtask test-budget "$${CARGO_TARGET_DIR:-target}/nextest/ci/junit.xml" $$status $(UNIT_NEXTEST) || [ $$status -ne 0 ] || status=1; exit $$status
	if [ -z "$(NEXTEST_PARTITION)" ] || [ "$(NEXTEST_PARTITION)" = count:1/4 ]; then $(MAKE) test-alloc; fi

# The unit and sim tests' binaries, compiled and not run. Main's warm host build runs this before it
# saves its cache, so a pull request's test jobs recompile only what the pull request changed.
build-unit-rust:
	cargo test --workspace --tests --benches --examples --locked $(ECHO_FEATURE_ARGS) --no-run

test-alloc:
	cargo nextest run --locked -p echo-bridge --test world_alloc_t3 $(ECHO_FEATURE_ARGS) --run-ignored only --config-file .github/nextest.toml --profile ci --success-output immediate

# The Python suites are independent, so they run side by side, longest first; each one's
# output is printed together when it ends.
PYTHON_UNIT := companion-holds companion-masks screen-pack-css codex-release sim-host screenpacks-carry dots-faces companion-shown clips package-cache package-screen camera-t5
.PHONY: $(addprefix test-python-,$(PYTHON_UNIT))
test-unit-python:
	$(MAKE) --no-print-directory -j$$(nproc) --output-sync=target $(addprefix test-python-,$(PYTHON_UNIT))

test-python-companion-holds:
	python -B tests/test_companion_holds.py
test-python-companion-masks:
	python -B tests/test_companion_screen_pack.py CompanionMasks
test-python-screen-pack-css:
	python -B tests/test_screen_pack_css.py
test-python-codex-release:
	python -B -m unittest discover -v -s scripts -p test_codex_release.py
test-python-sim-host:
	python -m unittest discover -s crates/echo-lab/src/lab_run/sim/host_tests
test-python-screenpacks-carry:
	python -B tests/test_screenpacks_carry.py
test-python-dots-faces:
	python -B tests/test_dots_faces.py
test-python-companion-shown:
	python -B tests/test_companion_shown.py
test-python-clips:
	python -m unittest discover -s crates/echo-lab-core/src/run_options/clip_tests
test-python-package-cache:
	python -B -m unittest discover -v -s scripts -p test_package_cache.py
test-python-package-screen:
	python -B -m unittest discover -v -s scripts -p test_package_screen.py
test-python-camera-t5:
	python -B -m unittest discover -v -s scripts/e2e -p test_camera_t5.py

# `npm test` runs the A2UI e2e tests too, beside the page tests, once its bridge build ends. CI
# installs the page's packages in a step of its own and passes SCREEN_PROVISIONED=1.
test-unit-screen:
	if [ -f web/screen/package.json ]; then cd web/screen && $(if $(SCREEN_PROVISIONED),,npm ci &&) npm test; fi

# The standalone Codex app server, for local use only: tests and the Echo use the embedded one.
.PHONY: codex-app-server
codex-app-server:
	sh scripts/codex-app-server.sh

test-contract:
	cargo test --offline --locked -p echo-contracts --lib --test contracts_wyoming --test contracts_events -- --nocapture
	cargo test --offline --locked -p echo-screen-contract --test screen_wire --test screen_a2ui -- --nocapture

# The A2UI screen feature end to end (docs/design/2026-12-02-a2ui-screen.md section 6.2): the real
# echo-bridge with this commit's page bundle, headless Chromium at 960x600, a loopback satellite and
# a fake Live and runner provider. Screenshots of synthetic content land in web/screen/test-results.
# CI runs these e2e tests inside test-unit-screen's `npm test`; the T5 checker tests below also run
# in lint-self-tests and test-unit-python there.
.PHONY: e2e-a2ui e2e-a2ui-tests
e2e-a2ui:
	cd web/screen && npm ci && npm run build
	ECHO_SCREEN_BUNDLE="$(CURDIR)/web/screen/dist/screen.js" cargo build --locked -p echo-bridge --bin echo-bridge --example live_remote --example screen_pack_fixture
	$(MAKE) e2e-a2ui-tests
	python -B -m unittest discover -v -s scripts/e2e -p 'test_*.py'

# The e2e tests alone, on a page bundle and bridge already built; the default pack is the shared
# generated one (scripts/screen_fixture_packs.py).
e2e-a2ui-tests:
	packs=$$(python3 -B scripts/screen_fixture_packs.py) && cd web/screen && E2E_SCREEN_PACK="$$packs/0.3.0/default@0.3.0" node --test --test-concurrency=$$(nproc) --test-timeout=120000 tests/e2e/*.test.mjs tests/e2e/catalog/*.test.mjs

# CI runs the two halves as parallel jobs; `make test-sim` still runs both.
test-sim: test-sim-suites test-sim-host

.PHONY: sim-prereqs
# The sim binaries build with the workspace's features, as the warm build cache holds them; a `-p`
# selection unifies features differently and recompiles about 180 dependencies. The scenarios run
# their own links of these production-feature binaries, since the test builds beside them relink
# target/debug with the test features.
SIM_BINS := echo-bridge echo-lab echo-lab-sim-bridge echo-lab-sim-script
SIM_BIN_DIR = $${CARGO_TARGET_DIR:-target}/sim-bin
sim-prereqs:
	cargo build --locked --workspace $(SIM_BINS:%=--bin %) $(ECHO_FEATURE_ARGS)
	sh scripts/hassmic-host.sh stage "$${CARGO_TARGET_DIR:-target}/debug/echo-bridge"
	mkdir -p "$(SIM_BIN_DIR)" && for bin in $(SIM_BINS); do ln -f "$${CARGO_TARGET_DIR:-target}/debug/$$bin" "$(SIM_BIN_DIR)/$$bin"; done

# CI runs `make -k test-sim-suites`, its parts side by side in one job after one shared setup. No sim
# verdict is a wall-clock budget (the M3 cut, send window and flush and the M4 p95 are evidence; the
# device holds them at T5), so the scenarios need no runner of their own: they run as two partitions
# that together run each T3 scenario once. Every part runs even when another fails, and a failure fails
# the target.
.PHONY: test-sim-scenarios test-sim-bridge test-sim-components sim-scenarios-1 sim-scenarios-2
test-sim-suites:
	$(MAKE) -k -j4 sim-scenarios-1 sim-scenarios-2 test-sim-bridge test-sim-components

test-sim-scenarios: sim-prereqs
	"$(SIM_BIN_DIR)/echo-lab" validate
	"$(SIM_BIN_DIR)/echo-lab" run --all --driver sim $(SCENARIO_SHARD)

sim-scenarios-1 sim-scenarios-2: sim-prereqs
	"$(SIM_BIN_DIR)/echo-lab" validate
	"$(SIM_BIN_DIR)/echo-lab" run --all --driver sim --partition $(@:sim-scenarios-%=%)/2

# Nextest builds the bridge executable with the integration tests.
test-sim-bridge: sim-prereqs screen-page
	cargo nextest run --locked --workspace --test bridge_t3 --run-ignored only $(ECHO_FEATURE_ARGS) --config-file .github/nextest.toml --profile ci --success-output immediate $(NEXTEST_SHARD)

# The captions full-stack test (design 2026-12-02-agent-captions, section 7.1). test-sim-bridge runs it too.
# The screen server reads this commit's page bundle from web/screen/dist; headless Chromium loads it.
.PHONY: e2e-captions screen-page
screen-page:
	cd web/screen && npm ci && npm run build

e2e-captions: screen-page
	cargo nextest run --locked --workspace --test bridge_t3 --run-ignored only $(ECHO_FEATURE_ARGS) --config-file .github/nextest.toml --profile ci --success-output immediate -E 'test(/^caption_e2e::/)'

test-sim-components: sim-prereqs
	sh tests/hassmic_host_smoke.sh
	cargo nextest run --locked --workspace --test wyoming_t3 --test satellite_t3 --test sim_bridge_cli --run-ignored only $(ECHO_FEATURE_ARGS) --config-file .github/nextest.toml --profile ci --success-output immediate

test-sim-host: sim-prereqs
	cargo nextest run --locked --workspace --test sim_host --bin echo-lab --run-ignored only $(ECHO_FEATURE_ARGS) --config-file .github/nextest.toml --profile ci --test-threads num-cpus --success-output immediate $(NEXTEST_SHARD)
	cargo nextest run --locked -p echo-lab-sim-kit --lib --run-ignored only --config-file .github/nextest.toml --profile ci --test-threads num-cpus --success-output immediate $(NEXTEST_SHARD)
	cargo nextest run --locked -p echo-lab-call --lib --run-ignored only --config-file .github/nextest.toml --profile ci --test-threads num-cpus --success-output immediate $(NEXTEST_SHARD)

.PHONY: hassmic-host capture-wyoming measure-barge-in
hassmic-host:
	sh scripts/hassmic-host.sh build

capture-wyoming: hassmic-host
	sh tests/hassmic_host_smoke.sh --capture

measure-barge-in: hassmic-host
	sh tests/hassmic_host_smoke.sh --measure-barge-in

test-concurrency:
	cargo test -p echo-audio --lib --locked loom -- --nocapture
	cargo test -p echo-wyoming --lib --locked loom_queue -- --nocapture

# Sources outside the workspace that LLVM still attributes lines to: dependency macro expansions (tokio's
# join!/select!) from the cargo registry or git checkouts, and the toolchain's own library. The default
# ignore regex stays off so that every workspace path, tests/ included, is counted. Any other outside path
# still fails coverage-check.
COVERAGE_DEPENDENCY_SOURCES := \.cargo.(registry|git).|\.rustup.toolchains.|.rustc.[0-9a-f]{40}.
COVERAGE_HOST_T3 := -p echo-wyoming --test wyoming_t3

coverage: hassmic-host
	cargo build --locked -p echo-bridge -p echo-bridge-world --bins
	if [ "$$(uname -s)" = Linux ]; then python scripts/test_coverage_profiles.py --instrumented; fi
	cargo +nightly-2026-11-05 llvm-cov clean --workspace
	mkdir -p target/llvm-cov
	cargo +nightly-2026-11-05 llvm-cov --workspace --all-targets --locked --branch --no-report
	cargo +nightly-2026-11-05 llvm-cov -p echo-bridge --test bridge_t3 --locked --branch --no-report -- --ignored --nocapture
	cargo +nightly-2026-11-05 llvm-cov $(COVERAGE_HOST_T3) --locked --branch --no-report -- --ignored --nocapture
	cargo +nightly-2026-11-05 llvm-cov -p echo-bridge-world --test sim_bridge_cli --locked --branch --no-report -- --ignored --nocapture
	cargo +nightly-2026-11-05 llvm-cov -p echo-lab --test sim_host --locked --branch --no-report -- --ignored --nocapture --test-threads=2
	cargo +nightly-2026-11-05 llvm-cov -p echo-lab --bin echo-lab --locked --branch --no-report -- --ignored --nocapture
	cargo +nightly-2026-11-05 llvm-cov -p echo-lab-sim-kit --lib --locked --branch --no-report -- --ignored --nocapture
	cargo +nightly-2026-11-05 llvm-cov -p echo-lab-call --lib --locked --branch --no-report -- --ignored --nocapture
	python tests/test_windows_profraw.py --writer target/llvm-cov-target/debug/echo-lab-fake-adb
	python tests/coverage_children.py
	python scripts/coverage_profiles.py
	cargo +nightly-2026-11-05 llvm-cov report --branch --no-default-ignore-filename-regex --ignore-filename-regex '$(COVERAGE_DEPENDENCY_SOURCES)' --fail-under-lines 80 --lcov --output-path target/llvm-cov/coverage.lcov
	cargo xtask coverage-check target/llvm-cov/coverage.lcov "$(COVERAGE_BASE)"

deps-fresh:
	cargo deny fetch
	$(MAKE) lint-deps

# CI's build-host-workspace job runs all of build-host: the workspace build, then the installer tests.
.PHONY: build-host-workspace
build-host: build-host-workspace test-echo-install

build-host-workspace:
	cargo build --workspace --locked $(ECHO_FEATURE_ARGS)
	git diff --exit-code HEAD -- Cargo.lock
	$(MAKE) check-echo-screen-apk ECHO_SCREEN_INSTALL_PREBUILT=1

.PHONY: test-echo-install
test-echo-install:
	python tests/test_echo_install.py

.PHONY: build-echo-screen test-echo-screen-jvm test-echo-screen-url
build-echo-screen:
	sh scripts/build-echo-screen.sh

test-echo-screen-jvm:
	sh tests/echo_screen_jvm.sh

test-echo-screen-url:
	cargo test --offline --locked -p echo-screen-server --lib page_url -- --nocapture

.PHONY: test-echo-screen-install check-echo-screen check-echo-screen-apk
test-echo-screen-install:
	if [ "$(ECHO_SCREEN_INSTALL_PREBUILT)" != 1 ]; then cargo build --offline --locked -p echo-lab --bin echo-lab-fake-adb; fi
	python tests/test_echo_screen_install.py

check-echo-screen: check-echo-screen-apk test-echo-screen-url

# CI's build-host-workspace runs only this part: test-unit-rust runs the URL tests with every other unit
# test, and test-echo-screen-url's `-p` build unifies features differently and recompiled 80 crates.
check-echo-screen-apk: build-echo-screen test-echo-screen-jvm test-echo-screen-install
	python tests/verify_echo_screen_apk.py

# Only the shipped binary, as the release dist builds it (scripts/package-dist.py), so CI's ARMv7
# features unify the same way. Every other ARMv7 crate is one of echo-bridge's dependencies.
ECHO_PACKAGES := echo-bridge

.PHONY: build-echo
build-echo:
	if [ -n "$${ECHO_ARMV7_PREBUILT_DIR:-}" ]; then \
		sh scripts/verify-echo-armv7-build.sh "$$ECHO_ARMV7_PREBUILT_DIR"; \
	else \
		sh scripts/build-echo.sh $(ECHO_PACKAGES); \
	fi

# test-contract and test-concurrency are not CI gates: test-unit-rust runs every test they run.
ci: checks lint-rust test-unit test-sim-suites test-sim-host build-host build-echo

.PHONY: prepare-codex-embed
prepare-codex-embed:
	python3 scripts/codex_release.py embed .

DIST_VERSION ?= 0.0.0-dev.$(shell git rev-parse --short=12 HEAD)
# Set to an absolute directory outside the checkout and home to reuse build outputs between dists.
DIST_CACHE_DIR ?=

.PHONY: dist test-release-screen
# The offline screen proof needs the embedded Codex path manifests.
test-release-screen: prepare-codex-embed
	python3 scripts/package-dist.py screen-proof

dist: test-release-screen
	python3 scripts/package-dist.py build --version "$(DIST_VERSION)" $(if $(DIST_CACHE_DIR),--cache-dir "$(DIST_CACHE_DIR)")
