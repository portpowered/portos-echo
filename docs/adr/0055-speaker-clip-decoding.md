---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 10
status: accepted
---

# PCM WAV and MP3 clip decoding

## Context

The bridge speaker accepts bounded clips and loops alongside the voice reply.
It needs PCM WAV for local audio including synthesized alarms, and MP3 for
compressed clips.

## Decision

Use the existing Symphonia 0.6.0 resolution with default features disabled and
the `wav`, `pcm` and `mp3` features enabled for the bridge. Decode outside the
speaker frame loop and normalize to 24 kHz mono PCM before admission.

## Packages covered

- `symphonia-codec-pcm` 0.6.0 (MPL-2.0) decodes PCM inside WAV. Apply the
  same exact-version license treatment used for the other Symphonia packages.
