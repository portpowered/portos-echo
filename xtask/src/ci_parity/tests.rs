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
            "make test-unit-python test-unit-screen",
            "make test-unit-screen",
        ),
        (
            "build-host-workspace",
            "make build-host-workspace",
            "make build-host-workspace || true",
        ),
        (
            "test-echo-install-parts",
            "ECHO_INSTALL_PART=${{ matrix.shard }}/2",
            "ECHO_INSTALL_PART=1/2",
        ),
    ] {
        let block = shards::part(part);
        assert_job_rejected(&workflow, &block, &block.replace(from, to), part);
    }
}
#[test]
fn sim_gates_run_their_whole_make_target_in_one_job() {
    let (_, workflow) = fixture();
    for gate in ["test-sim-suites", "test-sim-host"] {
        assert!(shards::parts(gate).is_none(), "{gate}");
        assert!(!workflow.contains(&format!("needs.{gate}")), "{gate}");
    }
    for (gate, from, to) in [
        ("test-sim-suites", "make -k test-sim-suites", "make test-sim-scenarios"),
        (
            "test-sim-suites",
            "make -k test-sim-suites",
            "make -k test-sim-suites || true",
        ),
        ("test-sim-suites", "        run: sh scripts/screen-chromium.sh\n", ""),
        (
            "test-sim-suites",
            "name: e2e-captions-evidence-",
            "name: other-evidence-",
        ),
        ("test-sim-suites", "needs: [warm-embedded-host]", "needs: [changes]"),
        (
            "test-sim-host",
            "make test-sim-host",
            "make test-sim-host NEXTEST_PARTITION=count:1/2",
        ),
        ("test-sim-host", "make test-sim-host", "make test-sim-host || true"),
        (
            "test-sim-host",
            "    timeout-minutes: 20\n",
            "    timeout-minutes: 15\n",
        ),
    ] {
        let block = shards::single(gate).unwrap();
        assert_job_rejected(&workflow, &block, &block.replace(from, to), gate);
    }
}
#[test]
fn single_sim_gates_build_only_known_names() {
    assert!(shards::single("test-sim-scenarios").is_none());
    assert!(shards::single("test-unit").is_none());
    assert!(
        shards::single("test-sim-host")
            .unwrap()
            .contains("    name: test-sim-host\n")
    );
}
#[test]
fn make_targets_of_split_gates_equal_their_parts() {
    let (makefile, workflow) = fixture();
    for rule in shards::MAKE_SPLITS {
        let unsharded = rule
            .replace(" $(NEXTEST_SHARD)", "")
            .replace(" $(SCENARIO_SHARD)", "")
            .replace(" $(if $(ECHO_INSTALL_PART),--part $(ECHO_INSTALL_PART))", "");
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
            "build-host: build-host-workspace test-echo-install",
            "build-host: build-host-workspace",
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
fn codex_provisioning_cannot_be_removed_or_made_optional() {
    let (_, workflow) = fixture();
    let block = shards::part("test-unit-rust");
    for replacement in ["", "        run: sh scripts/codex-app-server.sh || true\n"] {
        let changed = block.replace("        run: sh scripts/codex-app-server.sh\n", replacement);
        assert_job_rejected(&workflow, &block, &changed, "test-unit-rust");
    }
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
fn codex_credentials_are_step_scoped_and_rust_make_reuses_the_pinned_release() {
    let (makefile, workflow) = fixture();
    assert_eq!(evaluate(&makefile, &workflow), Ok(()));
    let block = shards::part("test-unit-rust");
    let token = "          GH_TOKEN: ${{ github.token }}\n";
    let provision = "      - name: Provision verified Codex\n        env:\n";
    let make = "      - name: test-unit-rust\n        env:\n";
    let make_env = format!("{make}{token}          ECHO_CODEX_OFFLINE: '1'\n");
    let override_pin = "          CODEX_RELEASE: rust-v0.0.1\n";
    let pinned_key = "key: codex-${{ runner.os }}-${{ hashFiles('codex.release') }}";
    let without_make_token = block.replace(&format!("{make}{token}"), make);
    for changed in [
        block.replace(&format!("{provision}{token}"), provision),
        without_make_token.clone(),
        without_make_token.replace(
            "    steps:\n",
            "    env:\n      GH_TOKEN: ${{ github.token }}\n    steps:\n",
        ),
        block.replace(&make_env, &make_env.replace("          ECHO_CODEX_OFFLINE: '1'\n", "")),
        block.replace(&make_env, &format!("{make_env}{override_pin}")),
        block.replace(
            &format!("{provision}{token}"),
            &format!("{provision}{token}{override_pin}"),
        ),
        block.replace(pinned_key, "key: codex-${{ runner.os }}"),
    ] {
        assert_job_rejected(&workflow, &block, &changed, "test-unit-rust");
    }

    let sim = shared::expected_sim_action();
    let setup = include_str!("../../../.github/actions/setup/action.yml");
    let provision = "    - name: Provision verified Codex\n      env:\n";
    let token = "        GH_TOKEN: ${{ github.token }}\n";
    let without_token = sim.replace(&format!("{provision}{token}"), provision);
    for changed in [
        without_token.clone(),
        without_token.replace("  steps:\n", "  env:\n    GH_TOKEN: ${{ github.token }}\n  steps:\n"),
    ] {
        let error = shared::check_setup(&changed, setup).unwrap_err();
        assert!(error.contains("unsupported shared simulation provisioning"), "{error}");
    }
}
#[test]
fn echo_gate_requires_exact_provisioning_build_and_publication() {
    let (makefile, workflow) = fixture();
    let echo = job("build-echo", "build-echo");
    for changed in [
        String::new(),
        format!("{echo}{echo}"),
        echo.replace("    name: build-echo", "    if: false\n    name: build-echo"),
        echo.replace("run: make build-echo", "run: make build-echo || true"),
        echo.replace("armv7-linux-androideabi", "aarch64-linux-android"),
        echo.replace("    needs: [changes, warm-embedded-armv7]\n", ""),
        echo.replace("prepared-echo-bridge-armv7-${{ github.sha }}", "stale-echo-bridge"),
        echo.replace("          if-no-files-found: error\n", ""),
        echo.replace("crates/echo-bridge/Cargo.toml", "crates/other/Cargo.toml"),
        echo.replace("target/armv7-linux-androideabi/release/echo-bridge", "target/stale"),
    ] {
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
        (makefile.replace("lint-shape ", ""), "missing gate lint-shape"),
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
            makefile.replace("test-unit test-contract", "test-contract test-unit"),
            "gate order differs",
        ),
    ] {
        assert_failure(&input, &workflow, diagnostic);
    }
    let missing = workflow.replace(&job("lint-shape", "lint-shape"), "");
    assert_failure(&makefile, &missing, "missing gate lint-shape");
    let duplicate = format!("{workflow}{}", job("format", "fmt-check"));
    assert_failure(&makefile, &duplicate, "duplicate gate format");
    let extra = format!("{workflow}{}", job("extra", "extra"));
    assert_failure(&makefile, &extra, "unsupported gate extra");
    // The owner suspended coverage on 2026-11-18; it is no longer a CI gate.
    assert_failure(
        &makefile.replacen("build-host", "coverage build-host", 1),
        &workflow,
        "extra or unsupported gate coverage",
    );
    let reordered = workflow.replace(
        &(job("test-unit", "test-unit") + &job("test-contract", "test-contract")),
        &(job("test-contract", "test-contract") + &job("test-unit", "test-unit")),
    );
    assert_failure(&makefile, &reordered, "gate order differs");
}
#[test]
fn unsupported_yaml_and_shell_fail_closed() {
    let (makefile, workflow) = fixture();
    for input in [
        workflow.replace("run: make fmt-check", "run: make fmt-check || true"),
        workflow.replace("    name: format", "    if: false\n    name: format"),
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
            "run: make test-unit-python test-unit-screen\n",
            "run: make test-unit-python test-unit-screen || true\n",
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
        "      run: sh scripts/codex-app-server.sh\n",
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
fn deferred_gates_still_run_after_any_result_of_their_anchor() {
    let (_, workflow) = fixture();
    for name in shards::DEFERRED {
        let block = job(name, GATES.iter().find(|(gate, _)| *gate == name).unwrap().1);
        let needs = block.lines().find(|line| line.starts_with("    needs: ")).unwrap();
        let condition = block.lines().find(|line| line.starts_with("    if: ")).unwrap();
        for (from, to) in [
            (format!("{condition}\n"), String::new()),
            ("!cancelled()".into(), "success()".into()),
            ("build-host-workspace]".into(), "test-unit]".into()),
            (format!("{needs}\n"), String::new()),
        ] {
            assert_job_rejected(&workflow, &block, &block.replace(&from, &to), name);
        }
    }
    let lint = job("lint-rust", "lint-rust");
    let deferred = lint.replace(
        "    runs-on:",
        "    needs: [build-host-workspace]\n    if: ${{ !cancelled() }}\n    runs-on:",
    );
    assert_job_rejected(&workflow, &lint, &deferred, "lint-rust");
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
    let [host, armv7] = shards::warm_builds().map(|(_, block)| block);
    let mut code_jobs = vec![host, shards::part("test-echo-install-parts")];
    for name in shards::DEFERRED_CODE.iter().chain(&["lint-rust"]) {
        code_jobs.push(gate_job(name));
    }
    for block in &code_jobs {
        assert!(block.contains(skip), "{block}");
        assert!(evaluate(&makefile, &workflow.replace(block, &block.replace(skip, "true"))).is_err());
    }
    // The ARMv7 build and its gate skip on their own, narrower filter.
    let armv7_skip = "needs.changes.outputs.armv7 != 'false'";
    for block in [armv7, gate_job("build-echo")] {
        assert!(block.contains(armv7_skip) && !block.contains(skip), "{block}");
        for weaker in ["true", skip] {
            let changed = workflow.replace(&block, &block.replace(armv7_skip, weaker));
            assert!(evaluate(&makefile, &changed).is_err());
        }
    }
    for name in [
        "format",
        "lint-docs",
        "lint-deps",
        "lint-rules",
        "lint-shape",
        "lint-ci-parity",
    ] {
        assert!(!gate_job(name).contains("changes"), "{name} always runs");
    }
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
