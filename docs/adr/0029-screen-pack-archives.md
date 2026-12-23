---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 23
status: accepted; operator-authorized screen-pack archive dependencies
---

# Screen-pack archive decoding

The bridge installs downloadable data packs without adding code or art to hassmic.
The operator approved `tar` and `flate2` with its Rust backend for this lane,
including their resolved closure. Keep installation in `echo-screen-server`;
the offline configuration crate gains no runtime or network dependencies.

Use `tar` 0.4.46 with default features disabled and `flate2` 1.1.11 with default
features disabled and `rust_backend` enabled. The new resolved packages are:

| Package | Version | License |
| --- | --- | --- |
| tar | 0.4.46 | MIT OR Apache-2.0 |
| filetime | 0.2.30 | MIT OR Apache-2.0 |
| flate2 | 1.1.11 | MIT OR Apache-2.0 |
| crc32fast | 1.5.5 | MIT OR Apache-2.0 |
| miniz_oxide | 0.9.1 | MIT OR Zlib OR Apache-2.0 |
| adler2 | 2.0.1 | 0BSD OR MIT OR Apache-2.0 |
| simd-adler32 | 0.3.10 | MIT |

`cfg-if` and `libc` are already locked transitive dependencies. `reqwest`,
`sha2`, `tempfile`, `tokio`, `serde` and `serde_json` are existing workspace
dependencies reused by the pack owner. No unrelated package version moves.
No native zlib or new native build tool is introduced. Existing license and
advisory checks remain authoritative; no exception or baseline is added.

Digest verification precedes archive parsing and extracted writes. Read raw tar
entries to reject links, special files, GNU/PAX extensions and sparse metadata.
Bound compressed transfer, decompressed bytes including padding, expanded file
payload, file count and clip size. Validate each entry's normalized path,
role-specific extension and size limits before it is written into a hidden
`.pack-stage-*` directory. Entries stream to that stage, so a large model or clip
is never held in memory whole. The manifest and conservative CSS are validated
before the stage is published; a refused archive removes the whole stage.
The blocking validation owner cooperatively cancels and is joined at shutdown;
publication rechecks the screen lifetime and revocation gate.

Publication survives a power cut. Every extracted file and stage directory is
synced before the rename, the pack root is synced after it, and the pin marker
`.{id}.sha256` is written last. Installing an already-installed identity again
compares the installed files with the verified archive: a same-pin copy whose
bytes differ is replaced, and an unmarked copy is adopted only when its bytes
already match. The worker removes `.pack-stage-*`, `.pack-download-*` and
`.pack-pin-*` leftovers when it starts. A download fails after 30 s without a
byte or after 20 minutes in all; hashing and extraction have their own
5-minute budget.

HTTPS uses only the configured PEM roots, without proxies, retries or an HTTP
downgrade. Failed jobs produce fixed diagnostics, retain installed identities
and leave the screen listener alive. No real account or hardware is involved.
The retained settings writer, authenticated catalog/media routes and reload
integration remain in the same behavior story; the archive owner introduces no
second settings writer.
