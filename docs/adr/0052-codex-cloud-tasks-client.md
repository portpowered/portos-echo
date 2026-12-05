---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 4
status: accepted
---

# Codex Cloud tasks through codex-cloud-tasks-client

## Status

Accepted. The [cloud workers design](../design/2026-12-02-cloud-workers.md) (section 4) names the dependency;
the owner set the scope to dispatch only on 2026-12-05.

## Context

A voice request can start a Codex Cloud task under the signed-in `ChatGPT` account, then list and read it in a
later session. The tasks run in an environment the user created on chatgpt.com. The pinned Codex release ships
the client for the `/backend-api/wham/…` task endpoints as `codex-cloud-tasks-client`, built on
`codex-backend-client`, which the embedded app server already brings into `Cargo.lock`.

## Decision

`echo-codex-embed` adds `codex-cloud-tasks-client 0.174.0` behind its `embedded` feature, read from the prepared
source like the other Codex crates (`make prepare-codex-embed`). It is the only new package in `Cargo.lock`.
`echo-codex-embed` also names `codex-backend-client`, `codex-login`, `codex-model-provider`, `codex-api`, `http`,
`chrono` and `anyhow` directly; all were already locked.

- The bridge sees the Echo-owned `CloudTasks` trait and plain structs. Upstream types stay inside
  `echo-codex-embed`, and no value it returns carries a token, an account ID or a raw backend body.
- Task reads use `HttpClient::get_task_summary` and `get_task_text`, which parse the task details.
- Create and list call `codex-backend-client` directly with upstream's request body. Upstream's `HttpClient`
  appends both calls' IDs to `error.log` in the process directory and reads `CODEX_STARTING_DIFF` for create.
- The environments list is one authenticated `GET /wham/environments`, as upstream's private `env_detect` makes it.
- The client builds its own `AuthManager` over the app server's Codex home with
  `AuthManager::shared_for_auxiliary_client`, on first use. It never logs in, logs out or writes auth.

Turned down:

- Running `codex cloud` as a child process: the owner's single-binary rule.
- A new app-server method: the pinned app server has no cloud-task methods, and patching upstream is not ours.
- Writing our own WHAM client: the task details format is upstream's and changes with it.

Owner (2026-11-21): no version pins. The Codex crates follow `codex.release`.

## Packages covered

`codex-cloud-tasks-client`.
