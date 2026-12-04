---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 4
status: accepted
---

# QR codes on the screen page with qrcode-generator

## Status

Accepted. The [connections plan](../superpowers/plans/2026-12-02-mcp-connections.md) (Task 6) signs off the
dependency; it names this record ADR 0043, a number another record took first.

## Context

"Connect Notion" ends on the user's phone: the screen shows the sign-in's authorization URL as a QR code
([connections design](../design/2026-12-02-mcp-connections.md), section 4.5), and the Port OS relink reuses the
same component. The URL carries the sign-in's `state`, so it is drawn only as a code, never as text, and it never
leaves the page. The page is bundled into one `screen.js` for the Echo's WebView and must not fetch anything.
A real authorization URL runs to about 600 bytes, so the encoder needs byte mode up to version 17 and beyond.

## Decision

`web/screen` adds one runtime dependency, `qrcode-generator` (MIT, by Kazuhiko Arase). `connect.ts` asks it for
the module matrix (`qrcode(0, "L")`: automatic version, error correction L) and draws the matrix itself as one
SVG path inside a 4-module quiet zone. It never uses the library's HTML or image output, so nothing reaches the
DOM as markup. Text is encoded as UTF-8 bytes instead of the library's default low byte per character.

Why this package:

- MIT licensed with no dependencies of its own; one file of about 50 kB before bundling.
- Gives the module matrix (`getModuleCount`, `isDark`), so the page draws crisp SVG at any size and tests compare
  the drawn code with the library's own matrix without a decoder.
- Types ship with the package, and it supports every version and error correction level.

Turned down:

- `qrcode` (node-qrcode): larger, with dependencies (`pngjs`, `dijkstrajs`, `yargs` for its command line) that
  the page does not need.
- `qr-code-styling` and other styled generators: canvas or image output and a much larger bundle.
- Writing our own encoder: Reed-Solomon codes, masking and version tables are easy to get subtly wrong, and a
  wrong code fails only on someone's phone.
- Drawing the code on the bridge: the screen contract would carry an image or a matrix instead of the URL, and
  every client would need it; the page already holds the URL to encode.

Owner (2026-11-21): no version pins. `package.json` names a lower bound (`>=2.0.4`) and `package-lock.json`
records the version built.

## Packages covered

None in `Cargo.lock`. npm: `qrcode-generator` in `web/screen/package-lock.json`.
