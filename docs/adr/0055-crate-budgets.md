---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 11
status: accepted
---

# Size and test-time caps for workspace crates

## Context

A crate is one compilation unit. Cargo compiles a crate's front end on one thread, so a change anywhere in a
crate rebuilds all of it, its unit-test target included. On 2026-12-11 a one-line change in
`echo-bridge/src/bridge_voice` rebuilt 81 s of test binaries on a hosted runner. Of that, 80 s was the
`echo_bridge` lib test target, which has 120,422 Rust lines. Every pull request that touches the bridge pays
this before a single test runs, and it was the largest piece of the about 6 min PR CI time left after the cache
work.

The owner asked for a lint that keeps any one crate from taking too long to build or test: "we should consider a
per crate size limit/unit test time such that we force via lints a mechanism to ensure that indvidiual crates
never take too long to test or buiild, due to them being packages of compilation".

Compile time on shared runners varies too much to gate on directly. A timing gate that trips at random is a
flake. Line counts are deterministic and track compile time closely enough.

## Decision

- **One config file.** `crate-budgets.toml` at the repository root holds every per-crate budget.
- **A line cap.** `cargo xtask lint-shape`, already in `make lint`, counts tracked Rust lines per workspace crate.
  - `src` counts everything outside `tests/`, inline test modules included. `tests` counts `tests/`.
  - Vendored roots and files marked `@generated` in their first five lines are not counted.
  - A file in a nested crate counts toward the innermost crate.
  - The lint fails when a crate is over the cap of 20,000 lines for either part.
  - The cap comes from the measurement above: 80 s for 120,422 lines is about 0.67 s per thousand lines. At
    20,000 lines one crate's test target compiles in about 13 s, which leaves room for the 5 min target.
- **A ratchet.** Crates already over a cap when it landed (`echo-bridge`, and `echo-lab` for `src`) are listed at
  their count then.
  - A listed count is the crate's own cap. The crate split lowers it, and the entry goes once the crate is
    within the cap.
  - The lint fails on an entry that is within the cap or names no crate, so stale entries do not linger.
  - **A feature or fix may raise an entry by its own net lines.** A pull request that has to add code to a
    listed crate raises only that crate's entry, by the net lines its own diff adds there, and states the delta
    and the reason in its body. It measures on its final head after rebasing onto main. Anything else that raises
    an entry is a reviewed change to this file, against this ADR. The ratchet stops silent growth; it does not
    freeze the crate while the split runs.
  - A split pull request lowers an entry to the crate's count on its own head, rebased onto main just before it
    merges, so it never erases room that a just-merged fix used.
- **A unit-test time cap.** `make test-unit-rust` asks nextest for a JUnit report and then runs
  `cargo xtask test-budget`, which sums each crate's test seconds and prints the table, largest first, into the job
  summary every run.
  - The run fails when a crate is over its cap in the `[test_seconds]` table. A crate not listed gets `default`.
  - A timing gate that trips at random is a flake, so each cap is about twice the slowest of four main runs. The
    same crate varied up to 1.6 times between runs: `echo-bridge` took 229 to 361 s.
  - `default` is 30 s, twice the largest crate it covers (`echo-screen-server`, 13 s).
  - A stale entry, one that names no crate in the report, fails the run.
  - The 30 s terminate for one test in `.github/nextest.toml` stays.
- **No compile-time gate.** The line cap is the enforcement.

## Consequences

- A crate that grows past 20,000 lines must be split before it can merge.
- A crate whose tests grow past their cap must make them cheaper (fake clocks, smaller tests) or split.
- Until the split brings them under the cap, a pull request that adds lines to `echo-bridge` or `echo-lab` raises
  their entry by exactly its own net lines and says why. The lint prints the count to use.

## Packages covered

None.
