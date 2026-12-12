---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 12
status: active; every change follows these rules
---

# Standing rules

Every change in this repository follows these rules, whoever writes it: the coordinator or a factory worker.
Where a rule can be checked by a machine, Phase F turns it into a required CI check (plan section 11). Until that
check exists, the coordinator checks it by hand.

## Order of work

1. **Gates before code.** No crate and no product code until milestone M0 passes: every Phase F gate
   runs in CI and has been seen to fail on a seeded violation.
2. **Contracts before implementations.** `echo-contracts`, `echo-screen-contract` and `echo-agent-api` change only in a
   change of their
   own, made by the coordinator, never as a side effect of a feature.
3. **Simulated before physical.** A milestone is attempted on the Echo only after its scenario passes with
   `--driver sim` against `hassmic-host` (and `--driver cloud` where it involves a service).

## Code

- **Strict from the first commit.** There is no baseline file. Adding one, an `#[allow]`, a `// NOLINT` or a
  lowered threshold is a rule violation unless `docs/program/decisions.md` records why.
- **Rust:** `unsafe` only in crates `lanes.toml` marks `ffi`, each block with a `// SAFETY:` comment. No `unwrap`,
  `expect`,
  `panic!`, `todo!`, `dbg!` or `println!` outside tests and `xtask`. Functions of at most 60 lines.
- **Shape:** files of at most 500 lines; at most 10 files per module directory, tests included; the crate set
  equals the list in `lanes.toml`. Each crate stays within the Rust line and unit-test time caps in
  `crate-budgets.toml` ([ADR 0055](../adr/0055-crate-budgets.md)).
- **Layering:** `echo-contracts`, `echo-config` and `echo-screen-contract` have no network, hardware or
  async-runtime dependencies. `echo-wyoming`, `echo-audio` and `echo-live` never depend on `agent-*` or `mcp-*`.
  Inside a crate that `module-layers.toml` lists, a top-level module references only modules in lower layers; the
  upward references listed there may only go away ([ADR 0056](../adr/0056-echo-bridge-library-crates.md)).
  Port OS OAuth types live only in `echo-mcp-auth`; the ChatGPT sign-in runs only through the Codex app server.
  Only `echo-mcp-auth` may depend on OAuth packages (`oauth2`, `openidconnect`).
  [Single-binary plan section 2.4](../design/2026-11-22-single-binary-plan.md#24-world-state-and-subsystems)
  adds three rules to `lint-deps`. R5 bars `echo-sub-*` from depending on other subsystems or any service.
  R6 bars `echo-svc-*` from depending on any subsystem or another service. Both rules compare canonical package
  names and skip equal-name edges. R7 bars `echo-core-api` from depending on either family, the named external
  I/O packages, and the known workspace I/O implementations listed in `lint_deps.rs`. Review checks the purity
  of new API dependencies and that only the session controller composes the implementations through the API.
  R5–R7 check direct normal, dev and build declarations. Build dependencies are direct edges too.
  R1–R4 still check direct normal and build declarations.
- **No C of ours.** The Echo runs echo-dot-assist's `hassmic` at a pinned commit. A change it needs goes upstream
  as a pull request, never as a patch carried here.
- **Scripts and the screen page:** `shellcheck` and `shfmt` for `scripts/`; `prettier`, `eslint` and
  `tsc --noEmit` for `web/screen/`.
- **Dependencies:** `cargo-deny` checks licenses and advisories. A new direct dependency is named in the pull
  request body with why it is needed; it needs no ADR (owner, 2026-12-10). Code taken from echo-dot-assist (MIT)
  keeps its notice.

## Tests

- **Hosted evidence is the lane gate.** Required hosted CI checks on the pushed final head are the quality
  gate. Run focused changed-path signs of life and keep clean architecture under these standing rules;
  do not run or queue a full local `make ci`. Lanes dispatch focused or repeated Linux witnesses themselves
  with `targeted.yml`, never park for the coordinator to run a Linux test. No soak, native-load or flake
  cohort is required for any story. Linux is the only supported platform for building, testing and running Echo.
  Windows support is retired by the owner decision of 2026-11-18; only the owner changes required checks.
  One intermittent hosted failure permits `gh run rerun <id> --failed` once; file a persistent flake as its
  own lane. Required red checks still block merge; nextest retries remain zero. pe-ci stays coordinator-scheduled
  for T5 and rare work hosted runners cannot support. Release T6 and milestone T5 definitions stay in force.
- **Fake clocks and deterministic renders; the smallest test.** Owner (2026-12-04): tests validate with fake
  clocks and renders as much as possible, never real sleeps or the equivalent. Time-dependent logic runs under a
  paused or injected clock (`tokio::time::pause`/`advance`, an injected `Schedule`, Playwright's `page.clock`,
  Node's mock timers); a picture is checked by rendering the frame of a given time, not by recording real
  playback. No real sleep, wall-clock wait or per-second timing budget decides a pass, and a cost is checked by
  what can be counted. Where a smaller test gives the same logical coverage as an e2e, sim or integration test,
  the smaller test carries it and the larger one is removed. Waiting on readiness for a real process or socket
  is not a sleep.
- **Behavior, not presence.** Assert values: the call count is 1, the delegation id matches, the spoken reply
  contains the phrase. `len(x) > 0` and "no error" are not acceptance.
- **Tiers are enforced.** T0–T2 never touch the network. T3 uses only local fakes. T4 uses the Port OS pilot with
  simulator devices and a test principal. T5 is the operator-run hardware bench (plan section 8.1).
- **One scenario, many drivers.** A milestone's scenario file is the same for `sim`, `cloud` and `device`; only the
  driver changes.
  Owner exception (2026-12-04, B5): `--driver sim` runs at most 3 cycles of a `restart` step; `device` runs the
  declared count (M1: 10) (`decisions.md`).
- **Component T3 tests may run without echo-lab.** A crate's own socket or process tests (a fake peer, a mock
  OAuth server, the pinned `hassmic-host`) live in the crate and run under `make test-unit` or `make test-sim`. Each
  is named or documented as T3, uses only 127.0.0.1 and local processes, waits on readiness rather than fixed sleeps,
  and stays inside nextest's 30 s timeout with no retries. A T3 case that drives a real bridge or whole scenarios may
  have a longer wall-clock liveness bound, but only through a commented override in `.github/nextest.toml`, and only
  while its timing verdicts stay on a stepped or paused clock (`sim_host`, `bridge_t3` `codex_operator::`). They
  prove a piece; they never stand in for a milestone scenario, which always runs through `echo-lab run` with one
  file for every driver. Network-free tests stay T1/T2.
- **Coverage floors are suspended.** The owner removed the `coverage` CI job on 2026-11-18 (`decisions.md`). No
  change is required to meet a floor; `make coverage` still runs by hand.

## Secrets and privacy

- No credential in the repository, in logs, in traces or in test fixtures. `gitleaks` runs in CI.
- Types that hold secrets wrap them in `Secret<T>`, which implements neither `Debug` nor `Display`.
- No microphone audio is kept by default. Bench recordings stay in the operator's artifact directory, never in
  git.
- No device serial numbers, account ids, home network details or personal names in the repository. This
  repository is public.

## Hardware

- Only the coordinator runs against the Echo, the Ring or real accounts, and only when the operator has started a
  T5 run (`docs/program/coordinator.md`). Factory workers run tiers T0–T4 only.
- Installing or uninstalling hassmic on the Echo writes `/system`; it needs the owner's go-ahead each time.
- Never change partitions, the bootloader or firmware without the operator's explicit go-ahead.
- The `device` driver does not run against a firmware build that has not been probed (`docs/program/baselines.md`
  lists the probed builds).

## Pull requests

- One change per pull request, named for the plan item it delivers.
- The description says what was run and what it printed. Evidence of a CI run goes in a comment, not a commit.
- Merge with `gh pr merge --squash` only when every required check is green. Never `--admin`.
- Generated files are regenerated, never hand-merged.
- The workspace lists crates by glob (`members = ["xtask", "crates/*"]`). A new crate adds only its directory; never
  edit `members` in `Cargo.toml`.

## Documents

- Documents in `docs/` start with frontmatter: `author`, `owner`, `last modified`, `status`.
- A change that adds a page under `docs/` (an ADR, a spike report) also adds that page's own link to `docs/README.md`
  in the same change, since the docs index gate requires it. A factory lane may make that one-line index edit even
  though `docs/README.md` is not in its payload's paths; nothing else outside its paths.
- ADR numbers are unique. A new ADR takes the highest number in `docs/adr/` plus one, checked again at the lane's
  final rebase onto `origin/main`; on a clash, the lane renumbers its own ADR and its index link.
- `docs/program/plan.md` wins over the drafts in `docs/design/`. Update the plan in the same change that departs
  from it.
- Every owner request and decision goes into `docs/program/decisions.md` in the change that acts on it.
