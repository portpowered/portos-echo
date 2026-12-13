use super::*;

fn fixture() -> (String, String) {
    let makefile = format!(
        "ci: {}\n{}",
        GATES.iter().map(|(_, t)| *t).collect::<Vec<_>>().join(" "),
        shards::MAKE_SPLITS.concat()
    );
    let jobs: String = canonical().into_iter().map(|(_, block)| block).collect();
    (makefile, format!("{PREFIX}{jobs}"))
}
fn assert_failure(makefile: &str, workflow: &str, reason: &str) {
    let error = evaluate(makefile, workflow).unwrap_err();
    assert!(error.contains(reason), "{error}");
}
fn assert_job_rejected(workflow: &str, block: &str, changed: &str, name: &str) {
    let (makefile, _) = fixture();
    assert_eq!(workflow.matches(block).count(), 1, "{name}");
    let error = evaluate(&makefile, &workflow.replace(block, changed)).unwrap_err();
    assert!(error.contains(name), "{name}: {error}");
}
#[test]
fn workflow_contexts_rejects_job_env_and_preserves_step_scope() {
    let fixed = include_str!("../../../.github/workflows/build-codex-armv7.yml");
    for newline in ["\n", "\r\n"] {
        assert_eq!(workflow_contexts("arm.yml", &fixed.replace('\n', newline)), Ok(()));
        for expression in [
            "${{ runner.temp }}",
            "${{runner.temp}}",
            "${{ runner . temp }}",
            "${{ runner['temp'] }}",
        ] {
            for key in ["CODEX_ARMV7_WORK_DIR", "CODEX_ARMV7_OUTPUT_DIR"] {
                let yaml = format!("jobs:\n  build:\n    env:\n      {key}: {expression}\n").replace('\n', newline);
                assert_eq!(
                    workflow_contexts("arm.yml", &yaml),
                    Err("arm.yml:4: runner context is unavailable in job-level env".into())
                );
            }
        }
    }
    let allowed = "jobs:\n  build:\n    env:\n      TEXT: runner.temp\n      QUOTED: ${{ 'runner.temp' }}\n      OTHER: ${{ github . runner . temp }}\n      # COMMENT: ${{ runner.temp }}\n      SAFE: literal # ${{ runner.temp }}\n    steps:\n      - run: |\n          env:\n            TEXT: ${{ runner.temp }}\n        env:\n          DIR: ${{ runner.temp }}\n        with:\n          path: ${{ runner.temp }}/output\n  next:\n    steps:\n      - run: true\n        env:\n          DIR: ${{ runner.temp }}\n";
    assert_eq!(workflow_contexts("arm.yml", allowed), Ok(()));
    let invalid = format!("{allowed}    env:\n      DIR: ${{{{ runner.temp }}}}\n");
    assert!(
        workflow_contexts("arm.yml", &invalid)
            .unwrap_err()
            .contains("runner context is unavailable")
    );
}
#[test]
fn matching_ordered_gates_pass() {
    let (makefile, workflow) = fixture();
    assert_eq!(evaluate(&makefile, &workflow), Ok(()));
}
#[test]
fn split_gates_require_every_part_and_fail_when_any_part_fails() {
    let (_, workflow) = fixture();
    for (gate, parts) in shards::SPLIT {
        let block = job(gate, gate);
        for part in parts {
            let needs = format!("needs: [changes, {}]", parts.join(", "));
            let fewer = parts
                .iter()
                .filter(|p| *p != part)
                .copied()
                .collect::<Vec<_>>()
                .join(", ");
            let check = format!("test '${{{{ needs.{part}.result }}}}' = success");
            for changed in [
                block.replace(&needs, &format!("needs: [changes, {fewer}]")),
                block.replace(&check, "true"),
            ] {
                assert_job_rejected(&workflow, &block, &changed, gate);
            }
            assert_job_rejected(&workflow, &shards::part(part), "", part);
        }
        for (from, to) in [
            ("    if: always()\n", ""),
            ("    if: always()\n", "    if: success()\n"),
            ("= success", "!= failure"),
            ("= success", "= success || true"),
            ("needs: [changes, ", "needs: ["),
            ("outputs.code }}' = false", "outputs.code }}' != true"),
        ] {
            assert_job_rejected(&workflow, &block, &block.replace(from, to), gate);
        }
    }
}
#[test]
fn shards_cover_every_partition_exactly_once() {
    let (_, workflow) = fixture();
    for (part, from, to) in [
        (
            "test-unit-rust",
            "run: make test-unit-rust\n",
            "run: make test-unit-rust || true\n",
        ),
        (
            "test-unit-screen",
            "make -j2 test-unit-python test-unit-screen",
            "make test-unit-screen",
        ),
        // One job runs all of build-host: the workspace build and the installer tests.
        ("build-host-workspace", "make build-host\n", "make build-host || true\n"),
        ("build-host-workspace", "make build-host\n", "make test-echo-install\n"),
        ("build-host-workspace", "timeout-minutes: 15", "timeout-minutes: 10"),
    ] {
        let block = shards::part(part);
        assert_job_rejected(&workflow, &block, &block.replace(from, to), part);
    }
    assert!(!workflow.contains("matrix") && !workflow.contains("test-echo-install-parts"));
}
#[test]
fn sim_gates_run_their_whole_make_target_in_one_job() {
    let (_, workflow) = fixture();
    assert!(shards::single("test-sim-scenarios").is_none());
    let (suites, host) = ("test-sim-suites", "test-sim-host");
    for (gate, from, to) in [
        (suites, "make -k test-sim-suites", "make test-sim-scenarios"),
        (suites, "-k test-sim-suites", "-k test-sim-suites || true"),
        (suites, "        run: sh scripts/screen-chromium.sh\n", ""),
        (suites, "name: e2e-captions-evidence-", "name: other-evidence-"),
        // Host jobs start with `changes` on main too, never waiting for the warm host build.
        (suites, "needs: [changes]", "needs: [changes, warm-embedded-host]"),
        (suites, "    needs: [changes]\n", ""),
        (suites, "    if: needs.changes.outputs.code != 'false'\n", ""),
        (host, "run: make test-sim-host", "run: make test-sim-host || true"),
        (host, "    timeout-minutes: 20\n", "    timeout-minutes: 15\n"),
    ] {
        assert!(shards::parts(gate).is_none() && !workflow.contains(&format!("needs.{gate}")));
        let block = shards::single(gate).unwrap();
        assert_job_rejected(&workflow, &block, &block.replace(from, to), gate);
    }
}
#[test]
fn make_targets_of_split_gates_equal_their_parts() {
    let (makefile, workflow) = fixture();
    for rule in shards::MAKE_SPLITS {
        let unsharded = rule.replace(" $(NEXTEST_SHARD)", "").replace(" $(SCENARIO_SHARD)", "");
        for changed in [String::new(), format!("{rule}{rule}"), unsharded]
            .into_iter()
            .filter(|changed| changed != rule)
        {
            assert_failure(
                &makefile.replace(rule, &changed),
                &workflow,
                "Makefile: split gate differs",
            );
        }
    }
    for (from, to) in [
        (
            "test-unit: test-unit-rust test-unit-python test-unit-screen",
            "test-unit: test-unit-rust",
        ),
        (
            "lint-ci-parity lint-self-tests checks-npm",
            "lint-self-tests checks-npm",
        ),
        ("$(MAKE) -k -j4 -O lint-shape", "$(MAKE) -j4 -O lint-shape"),
        ("|| status=1; exit $$status\n", "|| status=1; exit 0\n"),
        (
            "build-host: build-host-workspace test-echo-install",
            "build-host: build-host-workspace",
        ),
        (
            "python tests/test_echo_install.py\n",
            "python tests/test_echo_install.py --part 1/2\n",
        ),
        (
            "--partition $(NEXTEST_PARTITION) --no-tests=pass",
            "--partition $(NEXTEST_PARTITION)",
        ),
    ] {
        assert_failure(&makefile.replace(from, to), &workflow, "Makefile: split gate differs");
    }
}
#[test]
fn codex_namespace_cannot_be_removed_or_made_optional() {
    let (_, workflow) = fixture();
    let block = shards::part("test-unit-rust");
    let namespace = "        run: sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0\n";
    for replacement in [String::new(), format!("{namespace}        if: false\n")] {
        assert_job_rejected(
            &workflow,
            &block,
            &block.replace(namespace, &replacement),
            "test-unit-rust",
        );
    }
    for gate in ["test-sim-suites", "test-sim-host"] {
        let block = shards::single(gate).unwrap();
        assert_job_rejected(&workflow, &block, &block.replace("          sim: 'true'\n", ""), gate);
    }
}
#[test]
fn rust_and_sim_jobs_use_the_embedded_codex_without_credentials() {
    let (makefile, workflow) = fixture();
    assert_eq!(evaluate(&makefile, &workflow), Ok(()));
    let block = shards::part("test-unit-rust");
    let sim = shared::expected_sim_action();
    for text in [&block, &sim] {
        assert!(
            !text.contains("GH_TOKEN") && !text.contains("codex-app-server"),
            "{text}"
        );
    }
    let make = "      - name: test-unit-rust\n";
    let standalone = "      - name: Provision verified Codex\n        run: sh scripts/codex-app-server.sh\n";
    for changed in [
        block.replace(make, &(standalone.to_owned() + make)),
        block.replace(
            make,
            &(make.to_owned() + "        env:\n          GH_TOKEN: ${{ github.token }}\n"),
        ),
        block.replace(
            "    steps:\n",
            "    env:\n      GH_TOKEN: ${{ github.token }}\n    steps:\n",
        ),
    ] {
        assert_job_rejected(&workflow, &block, &changed, "test-unit-rust");
    }
    let setup = include_str!("../../../.github/actions/setup/action.yml");
    let namespace = "    - name: Enable isolated Codex network namespace\n";
    let standalone =
        "    - name: Provision verified Codex\n      shell: sh\n      run: sh scripts/codex-app-server.sh\n";
    let error = shared::check_setup(&sim.replace(namespace, &(standalone.to_owned() + namespace)), setup).unwrap_err();
    assert!(error.contains("unsupported shared simulation provisioning"), "{error}");
}
#[test]
fn echo_gate_requires_exact_provisioning_build_and_publication() {
    let (makefile, workflow) = fixture();
    let echo = job("build-echo", "build-echo");
    // One job compiles, stages, verifies and publishes the ARMv7 bridge: no warm job, no hand-off.
    assert!(!workflow.contains("warm-embedded-armv7") && !workflow.contains("download-artifact"));
    assert!(!workflow.contains("prepared-echo-bridge") && echo.contains("    needs: [changes]\n"));
    for changed in [
        String::new(),
        format!("{echo}{echo}"),
        echo.replace("    name: build-echo", "    if: false\n    name: build-echo"),
        echo.replace("run: make build-echo", "run: make build-echo || true"),
        echo.replace("armv7-linux-androideabi", "aarch64-linux-android"),
        echo.replace("    needs: [changes]\n", ""),
        echo.replace("needs: [changes]", "needs: [changes, warm-embedded-armv7]"),
        echo.replace("          warm: 'true'\n", ""),
        echo.replace("    timeout-minutes: 45\n", "    timeout-minutes: 10\n"),
        echo.replace("git rev-parse HEAD", "echo stale"),
        echo.replace("          if-no-files-found: error\n", ""),
        echo.replace("crates/echo-bridge/Cargo.toml", "crates/other/Cargo.toml"),
        echo.replace("target/armv7-linux-androideabi/ci/echo-bridge", "target/stale"),
        echo.replace("          ECHO_CARGO_PROFILE: ci\n", ""),
        echo.replace("ECHO_CARGO_PROFILE: ci", "ECHO_CARGO_PROFILE: release"),
    ] {
        assert_ne!(changed, echo);
        assert!(evaluate(&makefile, &workflow.replace(&echo, &changed)).is_err());
    }
    assert!(evaluate(&makefile.replace(" build-echo", ""), &workflow).is_err());
    let reordered = workflow.replace(
        &(job("build-host", "build-host") + &echo),
        &(echo + &job("build-host", "build-host")),
    );
    assert!(evaluate(&makefile, &reordered).is_err());
    let sim = shared::expected_sim_action();
    let setup = include_str!("../../../.github/actions/setup/action.yml");
    for (from, to) in [
        ("        rustup target add armv7-linux-androideabi\n", ""),
        ("scripts/prepare-codex-embed-armv7.sh", "scripts/other.sh"),
        ("        export ECHO_CODEX_ARMV7_WORK_DIR\n", ""),
    ] {
        let error = shared::check_setup(&sim, &setup.replace(from, to)).unwrap_err();
        assert!(error.contains("unsupported shared Android provisioning"), "{error}");
    }
}
#[test]
fn missing_extra_duplicate_and_reordered_gates_fail() {
    let (makefile, workflow) = fixture();
    for (input, diagnostic) in [
        (makefile.replacen("lint-rust ", "", 1), "missing gate lint-rust"),
        (format!("{makefile}ci: other\n"), "exactly one"),
        (
            makefile.replacen("build-host", "build-host surprise", 1),
            "extra or unsupported gate surprise",
        ),
        (
            makefile.replacen("build-host", "build-host build-host", 1),
            "duplicate gate build-host",
        ),
        (
            makefile.replace("test-unit test-sim-suites", "test-sim-suites test-unit"),
            "gate order differs",
        ),
        // test-unit-rust runs every test of these two Make targets, so they are not gates.
        (
            makefile.replacen("test-unit", "test-unit test-contract", 1),
            "extra or unsupported gate test-contract",
        ),
        (
            makefile.replacen("build-host", "test-concurrency build-host", 1),
            "extra or unsupported gate test-concurrency",
        ),
    ] {
        assert_failure(&input, &workflow, diagnostic);
    }
    let missing = workflow.replace(&job("lint-rust", "lint-rust"), "");
    assert_failure(&makefile, &missing, "missing gate lint-rust");
    let duplicate = format!("{workflow}{}", job("checks", "checks"));
    assert_failure(&makefile, &duplicate, "duplicate gate checks");
    let extra = format!("{workflow}{}", job("extra", "extra"));
    assert_failure(&makefile, &extra, "unsupported gate extra");
    // The owner suspended coverage on 2026-11-18; it is no longer a CI gate.
    assert_failure(
        &makefile.replacen("build-host", "coverage build-host", 1),
        &workflow,
        "extra or unsupported gate coverage",
    );
    let reordered = workflow.replace(
        &(job("test-unit", "test-unit") + &job("test-sim-suites", "test-sim-suites")),
        &(job("test-sim-suites", "test-sim-suites") + &job("test-unit", "test-unit")),
    );
    assert_failure(&makefile, &reordered, "gate order differs");
}
#[test]
fn unsupported_yaml_and_shell_fail_closed() {
    let (makefile, workflow) = fixture();
    for input in [
        workflow.replace("run: make checks", "run: make checks || true"),
        workflow.replace("    name: checks", "    if: false\n    name: checks"),
        workflow.replace("name: CI", "name: Other"),
        String::new(),
    ] {
        assert!(evaluate(&makefile, &input).is_err());
    }
    assert_failure("ci: $(GATES)", &workflow, "missing gate");
}
#[test]
fn screen_provisioning_requires_exact_steps_and_unconditional_gates() {
    let (makefile, workflow) = fixture();
    for fragment in [
        "            ~/.npm\n",
        "            ~/.cache/ms-playwright\n",
        "          key: screen-${{ runner.os }}-${{ hashFiles('web/screen/package-lock.json') }}\n",
        "      - name: Provision locked screen npm cache\n",
        "        run: npm --prefix web/screen ci --offline=false\n",
        "            .cache/screen-apt\n",
        "          key: screen-chromium-${{ runner.os }}-${{ hashFiles('web/screen/package-lock.json') }}\n",
        "          restore-keys: screen-chromium-${{ runner.os }}-\n",
        "      - name: Provision pinned screen Chromium\n",
        "        timeout-minutes: 6\n",
        "        run: sh scripts/screen-chromium.sh\n",
        "      - name: Chromium sandbox user namespaces\n",
        "        uses: actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02\n",
        "          name: screen-evidence-${{ github.sha }}\n",
        "            web/screen/test-results/screenshots/**\n",
        "            web/screen/test-results/summary.txt\n",
        "          if-no-files-found: error\n",
    ] {
        for replacement in [String::new(), format!("{fragment}        if: false\n")] {
            assert!(evaluate(&makefile, &workflow.replace(fragment, &replacement)).is_err());
        }
    }
    for (from, to) in [
        (
            "hashFiles('web/screen/package-lock.json')",
            "hashFiles('web/screen/package.json')",
        ),
        (
            "npm --prefix web/screen ci --offline=false",
            "npm --prefix web/screen install",
        ),
        (
            "run: sh scripts/screen-chromium.sh\n",
            "run: sh scripts/screen-chromium.sh || true\n",
        ),
        ("timeout-minutes: 6\n", "timeout-minutes: 60\n"),
        ("screen-chromium-${{ runner.os }}-${{", "screen-${{ runner.os }}-${{"),
        (
            "run: make -j2 test-unit-python test-unit-screen SCREEN_PROVISIONED=1\n",
            "run: make -j2 test-unit-python test-unit-screen SCREEN_PROVISIONED=1 || true\n",
        ),
    ] {
        assert!(evaluate(&makefile, &workflow.replace(from, to)).is_err());
    }
}
#[test]
fn shared_sim_provisioning_requires_each_exact_host_step() {
    let sim = shared::expected_sim_action();
    let setup = include_str!("../../../.github/actions/setup/action.yml");
    assert_eq!(shared::check_setup(&sim, setup), Ok(()));
    for fragment in [
        "    - name: Host build dependencies\n",
        "        path: .cache/apt-archives\n",
        "        sudo apt-get update\n",
        "        if ! { sudo dpkg -i .cache/apt-archives/*.deb && dpkg -s libopus-dev zlib1g-dev >/dev/null; }; then\n",
        "        sudo apt-get install -f -y -o Dir::Cache::archives=\"$PWD/.cache/apt-archives\" -o APT::Keep-Downloaded-Packages=true libopus-dev zlib1g-dev\n",
        "        path: .cache/hassmic-host\n",
        "        key: hassmic-host-vendored-${{ runner.os }}-${{ hashFiles('third_party/hassmic/**', 'third_party/hassmic-stubs/**', 'hassmic.pin', 'crates/**', 'scripts/hassmic-host.sh', '.cargo/config.toml', 'Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml') }}\n",
        "      run: sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0\n",
    ] {
        assert_eq!(sim.matches(fragment).count(), 1, "{fragment}");
        for replacement in [String::new(), format!("{fragment}      if: false\n")] {
            let error = shared::check_setup(&sim.replace(fragment, &replacement), setup).unwrap_err();
            assert!(error.contains("unsupported shared simulation provisioning"), "{error}");
        }
    }
    for (from, to) in [
        ("libopus-dev", "libopus0"),
        ("zlib1g-dev", "zlib1g"),
        ("0057852bfaa89a56745cba8c7296529d2fc39830", "v4"),
        ("path: .cache/hassmic-host", "path: .cache"),
        ("'third_party/hassmic/**', ", ""),
    ] {
        assert!(shared::check_setup(&sim.replace(from, to), setup).is_err());
    }
    let caller = "      if: inputs.sim == 'true'\n";
    for changed in [
        setup.replace(caller, ""),
        setup.replace(caller, "      if: true\n"),
        format!("{setup}# inputs.sim\n"),
    ] {
        let error = shared::check_setup(&sim, &changed).unwrap_err();
        assert!(error.contains("unsupported shared simulation caller"), "{error}");
    }
}
#[test]
fn short_gates_start_at_once_in_one_job() {
    let (_, workflow) = fixture();
    for name in ["checks", "lint-rust"] {
        let block = gate_job(name);
        let deferred = block.replace(
            "    runs-on:",
            "    needs: [build-host-workspace]\n    if: ${{ !cancelled() }}\n    runs-on:",
        );
        assert_job_rejected(&workflow, &block, &deferred, name);
    }
    let checks = gate_job("checks");
    for (from, to) in [
        ("run: make checks\n", "run: make lint-docs\n"),
        ("    timeout-minutes: 15\n", "    timeout-minutes: 10\n"),
        ("        run: npm --prefix web/screen ci --offline=false\n", ""),
    ] {
        assert_job_rejected(&workflow, &checks, &checks.replace(from, to), "checks");
    }
}
fn gate_job(name: &str) -> String {
    job(name, GATES.iter().find(|(gate, _)| *gate == name).unwrap().1)
}
#[test]
fn documentation_only_changes_skip_code_jobs_and_superseded_runs_cancel() {
    let (makefile, workflow) = fixture();
    for (from, to) in [
        ("grep -qv '^docs/'", "grep -qv '^'"),
        ("[ \"$EVENT\" = pull_request ] && ", ""),
        ("code=true\n", "code=false\n"),
        ("armv7=true\n", "armv7=false\n"),
        ("|^[^/]*\\.md$", "|\\.rs$"),
        ("      armv7: ${{ steps.filter.outputs.armv7 }}\n", ""),
    ] {
        let changed = shards::CHANGES.replace(from, to);
        assert_job_rejected(&workflow, shards::CHANGES, &changed, "changes");
    }
    let skip = "needs.changes.outputs.code != 'false'";
    let (_, host) = shards::warm_host();
    // Only main runs the warm host build, which saves its cache; a pull request's would idle.
    let main_only = " && github.ref == 'refs/heads/main'";
    assert!(evaluate(&makefile, &workflow.replace(&host, &host.replace(main_only, ""))).is_err());
    let mut code_jobs = vec![host, gate_job("lint-rust")];
    code_jobs.extend(["test-sim-suites", "test-sim-host"].map(|gate| shards::single(gate).unwrap()));
    code_jobs.extend(["test-unit-rust", "test-unit-screen", "build-host-workspace"].map(shards::part));
    for block in &code_jobs {
        // No code job waits for another, so main's host jobs never wait for the warm host build.
        assert!(block.contains("    needs: [changes]\n"), "{block}");
        assert!(block.contains(skip), "{block}");
        assert!(evaluate(&makefile, &workflow.replace(block, &block.replace(skip, "true"))).is_err());
    }
    // The ARMv7 build, in its gate's job, skips on its own, narrower filter.
    let armv7_skip = "needs.changes.outputs.armv7 != 'false'";
    let echo = gate_job("build-echo");
    assert!(echo.contains(armv7_skip) && !echo.contains(skip), "{echo}");
    for weaker in ["true", skip] {
        let changed = workflow.replace(&echo, &echo.replace(armv7_skip, weaker));
        assert!(evaluate(&makefile, &changed).is_err());
    }
    assert!(!gate_job("checks").contains("changes"), "checks always runs");
    for (from, to) in [
        (
            "  cancel-in-progress: ${{ github.event_name == 'pull_request' }}\n",
            "  cancel-in-progress: true\n",
        ),
        (
            "ci-${{ github.event.pull_request.number || github.sha }}",
            "ci-${{ github.ref }}",
        ),
    ] {
        assert_failure(&makefile, &workflow.replace(from, to), "unsupported workflow header");
    }
}
