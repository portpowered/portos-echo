---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 8
status: implemented
---

# On-screen setup checklist

## Intent

A new Echo should finish setting itself up on its own screen, without the PC. While anything required is missing,
the screen shows one setup card with three steps: **Wi-Fi**, **ChatGPT** and **Port OS**. Each step is done in
place. When all three are done, the card goes away and the Echo works as normal. This follows proposals 2, 5 and 7
of [the OOBE review](2026-12-06-oobe.md) (owner, 2026-12-08).

## Goals

- **One card, three rows.** The card sits in the side area, where the sign-in card already goes (`signinSlot`). Each
  row shows the step's name, its state (to do or done, with a check) and one button.
- **Built from the Settings components.** Rows and buttons reuse the Settings page's existing parts
  (`accountRow`, `.settings-item-header`, `.settings-actions` and the pill buttons in `screen.css`). No bespoke
  buttons or a new visual style. The layout stays clean: an aligned title, rows and buttons.
- **Wi-Fi first.** The Wi-Fi button opens the existing Settings Wi-Fi form (`mountWifi`) with its scan list and
  on-screen keyboard. Back returns to the card. ChatGPT and Port OS stay disabled until Wi-Fi is connected, because
  both need the network.
- **ChatGPT is a QR.** The button starts the existing screen sign-in (`open_ai_relink` → `open_ai_signin`, the QR
  card from #580). Cancel returns to the card.
- **Port OS is a QR.** The button starts the existing Port OS link operation (the Settings "Link Port OS" path) and
  shows the `link_code` QR card. Cancel returns to the card.
- **Things just work afterwards.** Each completed step gets its check right away. The connect chime (#584) plays on
  sign-in and on a new link. The disabled avatar (#583) shows until ChatGPT is signed in.

## Non-goals

- A phone hotspot or captive setup page for Wi-Fi (owner chose the on-screen keyboard).
- `verification_uri_complete` for the Port OS QR. It needs a portos-rs change, so the phone still types the code.
- Changing `echo-setup`'s PC flow. It keeps working and can later point at the screen.

## Anti-goals

- A second look for setup that drifts from Settings.
- Setup blocking a working Echo: an Echo with all three steps done never shows the card.

## Approaches

| Approach | Trade-off | Picked |
| --- | --- | --- |
| Bridge emits one `setup` UiState carrying the three step states; the page renders the card from Settings parts | One small contract change. The bridge already knows Wi-Fi, ChatGPT and Port OS state, and the page only draws | Yes |
| The page infers the steps from separate signals (Wi-Fi poll, relink state, link state) | No contract change, but three sources race and the page guesses | No |
| Open Settings itself on first run | No new card, but Settings is a dense page, not a guided start | No |

The owner chose the on-screen keyboard for Wi-Fi over a phone hotspot QR (2026-12-08).

## Design

- **Contract.** Add a `setup` UiState: `{ wifi: done|todo, chatgpt: done|todo, portos: done|todo }`, plus actions
  `setup_wifi`, `setup_chatgpt` and `setup_portos` (`crates/echo-screen-contract`, `schemas/screen`,
  `web/screen/src/model.ts`).
- **Bridge.** Show `setup` while any step is todo and nothing more urgent is on screen. Sign-in, link-code, approval
  and error states take the slot while they run; then `setup` returns until all steps are done.
  - Wi-Fi is done when the device reports a connected network. Bridges without device Wi-Fi omit the row.
  - ChatGPT is done when the account is signed in or the bridge uses API-key mode.
  - Port OS is done when the endpoint is linked or Port OS is not configured.
  - This replaces the standalone "Sign in to ChatGPT" relink card when setup is showing.
- **Screen.** Render the card in the side slot, with rows from the Settings components. Gate the ChatGPT and Port OS
  buttons on Wi-Fi. Pressing Wi-Fi opens Settings at the Wi-Fi section.
- **Tests.** The smallest tests with equal coverage, using fake clocks and renders:
  - the bridge chooses `setup` and its steps;
  - the page renders the three rows with the Settings classes;
  - the gating works;
  - each button sends its action.

## Calls made by the coordinator

- Port OS counts as done when it is not configured, so an Echo set up without Port OS is not stuck on the card.
- The ChatGPT and Port OS rows are disabled until Wi-Fi is connected.
- The card replaces the separate signed-out relink card while setup is incomplete. After setup, a later sign-out
  shows the relink card as today.

## Left to the builder

The exact wording, the bridge module that owns `setup`, how Wi-Fi state reaches the presentation, and which of the
Settings helpers to lift into a shared module if one is needed.
