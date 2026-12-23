---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 23
status: accepted
---

# Native camera shutter boundary

## Context

The non-root bridge owns the physical shutter decision for snapshots. The
screen app owns Android Camera2 and sends one image over the paired screen
listener.

## Decision

The local `echo-camera` crate owns read-only Android evdev calls. It selects a
named switch device with the camera lens-cover capability. Linux host builds
use the bridge's unavailable path. On Android, an unreadable device, failed
ioctl or lost event history makes the shutter unknown. A new request gets a
fresh reading and its own event queue.

Linux 4.4 evdev can flush queued switch events on the descriptor used for a
state query. The boundary uses a separate descriptor to retain close and reopen
transitions. The ioctl on the borrowed live descriptor encodes the writable
array's exact length. Only successful results within that array are read.
Input events use the Android ABI's native timeval size and fixed-width event
fields. Readiness registration owns a duplicate descriptor that refers to the
same event queue throughout registration. The boundary uses the already locked
libc and Tokio versions.

The bridge runs as Android `nobody` with supplementary groups `3990,inet,input`.
The shutter's evdev node under `/dev/input` is `root:input` mode 0660, so the
bridge needs group `input` (AID_INPUT, 1004) to open it. Without it every
snapshot is `CAMERA_ERROR`, and the bridge records `endpoint.camera_error` with
the fixed reason `shutter input unavailable`.

Trade-off: group `input` can read every input device on the Echo, the touch
screen and keys included, not only the shutter switch. We accept it. The bridge
is the trusted on-device process, it reads only the one switch device it
selects, and Android offers no per-node ACL for this node.

The private screen exchange authenticates each operation with HMAC-SHA256 and
the existing pairing digest. Its scoped dependencies already appear in the
workspace lockfile.

### Still budget (2026-12-23)

A capture event's `remainingMs` is what is left of the bridge's capture deadline, at most 10 s on both sides of the
exchange (`STILL_BUDGET_MAX`, `CameraWire.MAX_STILL_MS`). The app names the most it accepts on attach in
`X-Echo-Camera-Still-Max-Ms`, outside the attach proof so an older bridge still verifies it. An app that names none
is sent at most 3000 ms, the bound it enforces. The value only moves a time budget within the bridge's cap.

Later on 2026-12-23 `remainingMs` became that deadline less 500 ms, kept for the event's delivery and the result's
upload (`RESULT_RESERVE`). The bridge's reply to the attach may also carry `X-Echo-Camera-Warm`. That names the still
camera, whose characteristics the app then reads ahead of its first still, and only while the camera may open (the
bridge's mute gate). Like the still budget header it is outside every proof: an older app ignores it, and a changed
value can only start a read of static camera facts, never a frame. The app reads it only after the stream's signed
`ready` event.

## Packages covered

- `echo-camera` (new local workspace package)
