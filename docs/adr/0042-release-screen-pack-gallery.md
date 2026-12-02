---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 02
status: accepted; C1 release gallery
---

# Release screen-pack gallery

The existing tag workflow publishes `screenpacks.json` and a PNG for each
shipped pack alongside the archives. The index records exact archive identities,
digests, and first-party license. Generation checks those digests against
`SHA256SUMS` and copies each manifest's rest still from its archive. Gallery
artifacts stage together outside the checksum membership used by the installer.

The bridge uses the repository's public GitHub HTTPS release URLs and checks
redirects to the same release asset or GitHub's release asset hosts. It holds a
bounded snapshot and projects only the fields needed to browse. A paired
browser reads previews from the bridge using the displayed revision and pack
identity. Missing catalogs, offline reads and rejected previews have fixed
messages. Offline Wi-Fi navigation opens the existing settings section.

The installed pack controls and Advanced URL and SHA-256 installation stay
available through the existing settings owner and verified installer.

A paired install sends the exact pack identity and the displayed snapshot
revision. The bridge resolves the archive URL and digest from its own
snapshot. The existing serial worker verifies the digest and archive identity
before publication. It sends the exact selection to the existing settings
writer, which saves and publishes the look together. A job receipt reports
the committed identity or a fixed failure reason. Closing Settings ends
browser polling while the admitted job stays subject to pairing and shutdown.

## Deferred

C1-INTEGRATION owns the C1 installer, embedded APK, quick start, screen World
transition and device phase. The existing release owner publishes the first tag
containing the gallery.
