---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 8
status: implemented
---

# On-screen setup checklist implementation plan

> **For agentic workers:** implement the tasks in order. Each task ends with its tests passing and a commit. Steps
> use checkbox (`- [ ]`) syntax.

**Goal:** While Wi-Fi, ChatGPT or Port OS setup is unfinished, the Echo screen shows one setup card. The card has
three rows built from the Settings components, and each row opens its existing flow.

**Architecture:**

- The bridge computes three step states and presents a new `UiState::Setup`.
- The page draws it in the side slot (`signinSlot`) with Settings row and button parts.
- Taps send `UiAction::SetupWifi`, `SetupChatgpt` or `SetupPortos`, which the bridge routes to existing flows:
  Settings Wi-Fi, OpenAI screen sign-in, and the Port OS link operation.

**Tech stack:** Rust (echo-screen-contract, echo-bridge), TypeScript (web/screen), JSON Schema (schemas/screen).

**Spec:** [docs/design/2026-12-08-setup-checklist.md](2026-12-08-setup-checklist.md)

## Global constraints

- Reuse the Settings parts (`accountRow`, `.settings-item-header`, `.settings-actions` and the pill buttons in
  `web/screen/src/screen.css`). No new button styles or a bespoke card look.
- Wi-Fi uses the existing Settings Wi-Fi form (`web/screen/src/settings/wifi/read.ts` `mountWifi`) and its on-screen
  keyboard (`settings/keyboard.ts`).
- The ChatGPT and Port OS buttons are disabled until Wi-Fi is done.
- Port OS counts as done when it is linked or when Port OS is not configured.
- Wi-Fi is `unavailable` when this bridge cannot manage device Wi-Fi (no device Wi-Fi socket; Settings reports
  `wifi-unsupported`, as on a PC-hosted bridge). The page then omits the Wi-Fi row, and the account buttons are not
  gated on it. It counts as done for completion.
- `Setup` is shown only while some step is todo. Running flows take the slot while they run: `open_ai_relink`,
  `open_ai_signin`, `link_code`, `approval`, `error`, `connect` and `connect_done`. Conversation states (`listening`,
  `thinking`, `speaking`) take the screen as today.
- After all steps are done the card never shows. A later ChatGPT sign-out shows today's `open_ai_relink` card.
- Tests: the smallest tests with equal coverage, with fake clocks and renders and no sleeps. Every file stays under the
  repo's 500-line limit.
- Public repo: no personal data. A Wi-Fi network name is never put in the contract or traces.

## Review focus

1. **Wi-Fi drops after setup.** The card must not reappear, because setup is complete once all three steps were done.
   Persist completion as a one-way `setup_complete` flag in bridge state. Pin this with a bridge test.
2. **Sign-in cancelled from the setup card.** The screen returns to `Setup`, not to a bare `open_ai_relink`. Bridge
   test.
3. **The page loses its bridge connection while `Setup` shows.** The existing `offline()` handling ("Waiting for
   bridge") must clear the card like the sign-in card. Page test.
4. **Port OS link fails or expires.** The screen returns to `Setup` with Port OS still todo. Bridge test.
5. **Muted microphone.** Setup still renders. Mute has its own indicator, and the card ignores it. Page test.

---

### Task 1: Contract

**Files:**

- Modify: `crates/echo-screen-contract/src/lib.rs` (`UiState`, `UiAction`, tests)
- Regenerate: `schemas/screen/ui_state.json`, `ui_action.json` and `screen_frame.json` with the repo's schema
  generator (find it via `git grep -n "ui_state.json"`). Never hand-edit generated files.
- Modify: `web/screen/src/model.ts` (types and the validation table)

**Produces:**

- `UiState::Setup { wifi: Step, chatgpt: Step, portos: Step }`.
- `#[serde(rename_all = "snake_case")] pub enum Step { Todo, Done, Unavailable }`. Only `wifi` uses
  `Unavailable`.
- `UiAction::SetupWifi`, `UiAction::SetupChatgpt` and `UiAction::SetupPortos`. The wire forms are `{"state":"setup",
  "wifi":"todo",...}` and `{"action":"setup_wifi"}`.

- [ ] Write the contract round-trip tests for `Setup` and the three actions, plus a `rejects` case for an unknown step
  value.
- [ ] Implement the contract, regenerate the schemas, and update `model.ts`.
- [ ] Run `cargo test -p echo-screen-contract` and the web model tests. Commit.

### Task 2: Bridge setup state

**Files:**

- Create: a focused module for setup step computation next to the presentation, such as
  `crates/echo-bridge/src/bridge_mcp/bridge_setup.rs`.
- Modify: `crates/echo-bridge/src/bridge_mcp/bridge_presentation.rs`, where `Setup` is chosen.
- Read only: `device_wifi/status_cache.rs` (Wi-Fi status), the openai account health, and the Port OS link state.

**Consumes:** Task 1 types.

**Produces:** `fn steps(wifi: WifiLink, signed_in: bool, portos: PortosLink) -> Option<[Step; 3]>`. It returns
`None` once all steps are done or `setup_complete` is set. `PortosLink` is `Linked | Unlinked | NotConfigured`.
`WifiLink` is `Connected | Disconnected | Unsupported`.

- [ ] Write the failing tests:
  - the step table, including NotConfigured counting as done;
  - `None` after completion, even when Wi-Fi drops later (Review focus 1);
  - the presentation picks `Setup` while idle and incomplete;
  - a running sign-in, link code or approval takes precedence;
  - after a sign-in cancel or a link failure, the screen returns to `Setup` (Review focus 2 and 4).
- [ ] Implement the module. Persist `setup_complete` with the bridge's existing state persistence. Wire it into the
  presentation.
- [ ] Run the targeted `cargo test -p echo-bridge` filters. Commit.

### Task 3: Bridge actions

**Files:**

- Modify: the screen action handler where `UiAction::Relink` is handled today (find it via `git grep -n
  "UiAction::Relink" crates/echo-bridge/src`).

**Consumes:** Task 1 actions and Task 2 state.

- [ ] Write the failing tests:
  - `SetupChatgpt` starts the same flow as `Relink` (`open_ai_relink` → `open_ai_signin`);
  - `SetupPortos` starts the Port OS link operation used by Settings "Link Port OS" and shows `link_code`;
  - both are refused, as no-ops with a fixed trace reason, while Wi-Fi is todo;
  - `SetupWifi` presents no bridge change. The page opens Settings at Wi-Fi locally, so the bridge only traces it.
- [ ] Implement. Run the targeted tests. Commit.

### Task 4: Page card

**Files:**

- Create: `web/screen/src/setup.ts` (card render).
- Modify:
  - `web/screen/src/page.ts`: the `setup` case, which places the card with `signinSlot`/`lay`/`theme` as the sign-in
    card does;
  - `web/screen/src/settings/view.ts`: an exported way to open Settings directly at the Wi-Fi section.
- If a Settings helper must be shared, lift it into `web/screen/src/settings/forms.ts` rather than copying it.
- Test: extend the existing `web/screen/tests` files: page or recovery tests, and `a2ui/side.mjs` for placement.

**Consumes:** Task 1 `model.ts` types.

- [ ] Write the failing tests:
  - three rows rendered with the Settings classes (`.settings-item-header`, `.settings-actions`) and no new button
    classes;
  - a done row shows a check and no button;
  - with `wifi: unavailable` the Wi-Fi row is absent and the account buttons are enabled;
  - ChatGPT and Port OS buttons are disabled while Wi-Fi is todo;
  - each button sends its action;
  - Wi-Fi opens Settings at the Wi-Fi section and Back returns to the card;
  - `offline()` clears the card (Review focus 3);
  - the card renders while muted (Review focus 5).
- [ ] Implement. Keep the layout clean: a title "Set up your Echo", then the three rows, aligned like Settings rows.
- [ ] Run web lint and the screen tests. Commit.

### Task 5: Docs and PR

- [ ] Set the design doc status to implemented. Add a row to `docs/program/decisions.md`. Update `docs/quickstart.md`
  and the OOBE doc's outdated part 1 note on the signed-out screen.
- [ ] Rebase onto origin/main, push, and open a PR. Watch hosted CI with `gh run watch <id> --interval 120
  --exit-status` until it is green.
