---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 3
status: superseded by in-process Codex (B1); the standalone build is retired
---

# Codex Android ARM build

> **Retired (B1 story 003, 2026-12-03).** Codex now runs inside `echo-bridge`, and releases ship no
> `codex-app-server`. `scripts/build-codex-armv7.sh` and `make build-codex-armv7` are gone, and the ARMv7
> workflow builds and inspects `echo-bridge` alone. The pagable layout patch below still applies to the embedded
> build through `scripts/prepare-codex-embed-armv7.sh`. The rest of this record is history.

The owner's W2d decision authorizes building OpenAI Codex for the W4 deployment.
No release is pinned (owner, 2026-11-21): the build takes the newest stable
`rust-v*` release of `openai/codex` when it runs, never older than the floor in
[codex.release](../../codex.release). `CODEX_RELEASE=rust-vX.Y.Z` names another
release to reproduce an old build. `scripts/codex_release.py` selects the
release and its tag commit from GitHub; the helper fetches exactly that commit
and stops on any other source identity. The build prints the release and
commit it built, with the binary's size and SHA-256.
This target builds the standalone
`codex-app-server`, without changing repository crates or runtime behavior.
The [research brief](../spikes/codex-app-server.md) describes an older main;
the selected release wins. The Android
helper selects Rust 1.100.0 and NDK 27.3.13750724, API 24.

**Pinned again (owner, 2026-12-04).** [codex.release](../../codex.release) now names
the exact release, its commit and its published digests, and the build takes that
release. `.github/workflows/codex-bump.yml` proposes newer releases as a pull
request. The no-pin wording above is history.

## Source preparation

A release cannot be patched with fixed line numbers when the release is not
fixed. `third_party/codex/prepare_source.py` therefore finds each place by its
content and stops the build when an anchor is gone, so a release that moved
the code fails loudly instead of building something unreviewed. The rules of
the original authorizations are unchanged: external locked dependencies are
preserved, mode constants are only widened losslessly, and no filesystem
behaviour changes.

- **Lock versions** (was patch 0001). A release tag sets the workspace version
  in `Cargo.toml` and leaves the lock's local packages at 0.0.0. The step sets
  only those local entries to the workspace version so Cargo can run with
  `--locked`. It fails if any external version, checksum, feature or dependency
  would change. The helper then checks every source-less lock entry again.
- **OpenSSL** (was patch 0002). The build has no Android static `OPENSSL_DIR`
  and `openssl-sys` cannot cross-compile through pkg-config. The step enables
  the existing `vendored` feature for ARMv7 Android only, as explicitly
  authorized. The locked `openssl-src` supplies the source. NDK tools are on
  PATH and `ANDROID_NDK_ROOT` selects the NDK for OpenSSL's Android
  configuration. Dynamic OpenSSL and every SONAME outside the explicit Android
  system list are rejected. No TLS validation bypass is allowed.
- **Mode width** (was patch 0004, coordinator mailbox answer 2, 2026-11-16).
  In `exec-server/src/no_follow/unix.rs` every bare libc `S_IF*` constant is
  wrapped in `u32::from`, widening ARM32 Android's `u16` to rustix
  `Stat.st_mode`'s `u32`. Every mask, comparison, symlink rejection and removal
  decision is preserved; the step fails when the file holds no such constant.
  Narrowing, casts that could truncate, branches, features, dependencies and
  other behavior changes still require a new decision.
- **pagable** (patch 0003, coordinator mailbox answer 1, 2026-11-16). For
  locked `pagable` 0.4.1 only: ARM32's layout is ten words, while the existing
  non-ARM32 (including wasm32) assertion retains twelve. Neither assertion is
  removed and no runtime code changes. The helper downloads the crate outside
  git, checks the checksum from the release's lockfile, and applies the patch
  there. Cargo's `paths` override selects that private copy without changing
  the lockfile, version, dependencies or shared registry cache. GNU tar is
  required to unpack the crate. A release that locks another `pagable` version
  stops the build.
- **mxc-sdk host gate** (new 2026-11-21; needs the coordinator's sign-off as a
  second external-crate compile fix). Releases from the floor onward lock
  `mxc-sdk` from the `microsoft/mxc` git repository. Its engine module `run` is
  compiled only for Windows, Linux and macOS, but `dispatch.rs` names
  `run::log_policy_hash` without that condition, so the crate does not compile
  for Android. The step copies Cargo's own locked checkout outside git, puts
  the crate's existing host condition on those statements, and selects the
  copy through the same private `paths` override. The statements sit behind
  the crate's host check, which already returns an error on Android, so no
  reachable behaviour changes. The lockfile, revision and dependencies are
  untouched. The step does nothing for a release that does not lock `mxc-sdk`
  or no longer needs the gate, and stops the build when the code no longer has
  the shape described here.

The pre-approved upstream closure includes OpenSSL, aws-lc, portable-pty,
bundled SQLite and compression libraries. No package enters this repository's
Cargo.lock. Other build failures remain blockers; behavioral portability
changes require a new decision.

## Operator procedure

Provision Rust 1.100.0 with target `armv7-linux-androideabi`, the Linux NDK,
Git, curl, cmake, make, Perl, pkg-config, Python 3, file and GNU coreutils.
Run in a native Linux worktree. On pe-ci source `/opt/pe-ci-env.sh` first.
Select distinct new or empty absolute directories outside the repository,
with existing parents:

~~~sh
export CODEX_ARMV7_WORK_DIR=/var/tmp/codex-arm-build-1
export CODEX_ARMV7_OUTPUT_DIR=/var/tmp/codex-arm-output-1
python3 third_party/codex/test_build.py
make build-codex-armv7
~~~

The target runs at niceness 10 with exactly four Cargo workers and its own
target directory, without the quality lock. Source is shallow-fetched and
prepared as described above. Staging and directory claims
isolate invocations. A complete verified bundle is renamed into place on
success. Failure leaves source/build diagnostics in the work directory and
removes only invocation-owned staging and empty claim directories. Existing
nonempty output is refused and preserved. Do not reuse a failed work directory:
select another clean pair. SIGKILL cannot run cleanup; inspect and remove only
the abandoned invocation's claim directories before attempting reuse.

The coordinator's reproducibility correction (2026-11-17) authorizes build
configuration changes and two replacement clean builds. Rust source paths
under the external work directory (including generated files and private
pagable) and Cargo home are remapped to `/codex-armv7/work` and
`/codex-armv7/cargo`. Encoded compiler arguments preserve paths with spaces
and existing caller flags. This removes those Rust compile-time path inputs;
it does not establish equal executable sizes or hash reproducibility.
Native OpenSSL engine/module directory literals remain build-specific.
The replacement evidence pair must each hold `/var/tmp/pe-ci.lock` for the
whole build, with four workers and nice 10. This operational restriction
applies to that pair; the helper remains independent of the shared lock.

The bundle contains stripped `codex-app-server`, `cacert.pem`, upstream
`LICENSE` and complete `NOTICE` (including OpenAI Codex, Copyright 2025 OpenAI
and upstream attributions). Codex is Apache-2.0. The CA bundle retains its
Mozilla/MPL-2.0 attribution and is downloaded from
`https://curl.se/ca/cacert-2026-11-05.pem`, verified against
SHA-256 `427c064216761a1e72a8b30f0d954d08cb6e4435a82091fb865afd20c8497285`.
Updating the CA bundle requires review. No downloaded checksum is trusted.

For the coordinator's future deployment, place the bundle under
`/data/local/echo/codex/` and configure
`CODEX_CA_CERTIFICATE=/data/local/echo/codex/cacert.pem` and
`SSL_CERT_FILE=/data/local/echo/codex/cacert.pem`. In Codex,
`CODEX_CA_CERTIFICATE` takes precedence over nonempty `SSL_CERT_FILE`.
This lane does not install or execute Android code, contact providers,
or prove on-device TLS, memory use or account compatibility.

The dedicated dispatch/weekly workflow uploads the verified bundle. The
large upstream build stays outside `make ci`. Repeat the procedure with a
second clean directory pair and post both byte counts and hashes in the PR;
the coordinator amended C-4 on 2026-11-17 to require both successful clean
builds, both sizes and hashes, the measured difference and differing sections.
Equal size is no longer required. State plainly when not byte-reproducible;
further reproducibility work belongs to a separate lane.
Review owns hosted workflow execution, terminal CI, merge, clean-room checks,
W2d integration and the coordinator's T5 execution/RSS measurement.
Rollback removes this opt-in target, workflow and helper; external outputs
remain operator-owned.
