---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 24
status: accepted; the tools are on by default since B2's second pull request, and the Echo declares Codex's defaults since its third
---

# ADR 0049 B2 exec role for Codex's shell and file tools

## Context

Single-binary phase B2 gives the delegated Codex thread the tools Codex has on x86_64 Linux (plan sections 2.1, 4.1
and 4.2). Codex's own sandbox needs Landlock and seccomp helpers the Echo's kernel and SELinux policy do not offer,
and the core runs as `nobody` (9999) with `private/` beside it. The owner decided on 2026-12-01 that the tools run
as Android's `shell` uid with internet access, and on 2026-12-02 that there are no separate binaries.

## Decision

- **One switch.** `[codex.exec]` in `bridge.toml` sets `listen` (loopback, nonzero port), `token_file` and
  `workspace`. Absent, or with `enabled = false`, nothing changes: no environment, no exec role, the shell
  switches stay off.
- **On by default.** The Echo example sets the table, so a fresh install writes it. An update appends it to an
  installed `private/bridge.toml` that has no `[codex.exec]`: text is appended, the owner's keys are never
  rewritten or reordered, and a table that is present, `enabled = false` included, is left alone. A handback to
  the legacy layout drops the table, which that layout cannot run.
- **A role of the one binary.** `echo-bridge exec --listen ADDR --token-sha256 HEX --workspace DIR` serves Codex's
  exec-server (`codex-exec-server`, already in the lock through the embedded app server) over loopback WebSocket.
  The core registers it as the remote environment `echo` with the bearer token, and a thread with the workspace
  selects it, turns on `features.shell_tool`, `features.unified_exec` and `features.view_image`, and runs under the
  external sandbox policy with network enabled. `view_image` reads through the environment, so as the exec uid.
  `approvalPolicy` stays `never`.
- **Supervision.** `echo-bridge boot` starts the exec role after the core whenever the core's installed config sets
  `[codex.exec]`, restarts it on its own backoff, never charges the binary's fallback count for it, and stops it with
  the core. A failed start is logged and retried, never fatal.
- **Identity and limits.** The launcher, still root, checks the installed paths (`private/exec-token.txt`,
  `home/workspace`), creates the 64-hex token (9999:9999 0600) if missing, sets the home to 0710 and creates the
  workspace 0700 owned by 2000:2000. It then drops to uid 2000, gids 2000 and groups 2000, 3003 (`inet`) and 9999
  (traverse into the home only). The role refuses root on Android, requires a workspace it owns closed to others,
  sets `no_new_privs`, umask 077 and `TMPDIR`/`HOME` inside the workspace, and sets hard and soft limits: CPU 600 s,
  address space 2 GiB, 512 processes, file size 64 MiB. The exec role receives only the token's SHA-256.
- **The boundary is the uid.** `private/` and the rest of the home stay the core's (0700 and 0710), so tools cannot
  read secrets or write outside the workspace; apply_patch outside the workspace fails on file permissions.
  Connection keys (`ECHO_MCP_*`) stay in the core's environment: `shell_environment_policy` drops them from commands.
- **Install and handback.** The installer accepts a 0710 home. A handback copies the home without `workspace`, which
  holds tool output of any shape and owner.
- **Notes.** Before the uid drop the launcher copies `home/notes` into `home/workspace/notes` once, when the
  workspace has no `notes`: regular files and directories only, no links or hard-linked files, at most 4 levels,
  64 KiB a file, 1024 files and 16 MiB, staged and renamed into place, owned by the exec uid. A failure is
  logged and never stops the role. Since the notes tools retired (B6), `echo-bridge install --update` makes the
  same copy after it writes `[codex.exec]`, because the supervisor still runs the previous release until the next
  update. `home/notes` itself stays in place.

## Deferred and not changed

- **No SELinux domain yet.** The role runs in the launcher's domain. A confined domain for `echo-bridge install`'s
  rule list needs device facts this repository does not have (the `shell` domain's transitions and what Magisk
  allows); it follows after the on-device check.
- **Firewall: adb stays root-only.** Since the A2UI screen opened egress ([ADR 0039](0039-a2-boot-supervision.md)),
  every uid reaches `wlan0`, so the tools reach the internet. Loopback is open except the two adb ports: the boot
  firewall drops loopback TCP to 5555 and to 5037 (where root adbd listens on the Echo) from every uid but 0, so the
  role cannot reach adbd for a root shell. Other loopback services stay reachable and must keep authenticating.
- **Known gaps.** RLIMIT_CPU counts the server's own CPU time, so the supervisor restarts the role after 600
  CPU-seconds. A command that starts its own session can outlive the role's process group until the subreaper reaps
  it. If Magisk grants `su` to uid 2000, a tool could become root; the on-device check must confirm it does not.

## Consequences

The notes tools retired in B6; `home.agent_tools` still accepts `notes` as a no-op.
`echo-bridge codex tools --json` reads the
declarations under the Echo example with the exec role registered. A T3 test compares them with Codex's own
defaults under the same hosts and exec role: they declare the same tools, and neither declares code mode's `exec`
or `wait`, the one difference from Codex on x86_64 Linux. Subagents, goals and asking the user keep Codex's
defaults; `update_plan` is off in both.

An updated config carries `[codex.exec]`, which binaries before the exec role reject as an unknown key, so a
rollback must land on a retained slot that has the exec role.
