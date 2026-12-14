---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 13
status: implemented
---

# Settings page structure

The owner, 2026-12-13: Settings holds a lot and it is hard to find things; the sections that open by default are
not easy to use. Structure it the way video games structure their settings: separate sections for the Port OS
components, separate levels for the presentation layers, the ChatGPT link apart from the ChatGPT configuration,
and the voice instructions at the bottom.

This is a page-structure change in `web/screen/src/settings/`. The settings contract (`settings_v1`, Settings V2)
and the bridge's settings handlers are unchanged: every control sends the same request it sent before.

## 1. Inventory (before)

One scrolling column under the title. Rows marked *open* were expanded on every visit.

| Section (order) | Controls and status rows | Reads / writes | Open by default |
| --- | --- | --- | --- |
| Wi-Fi | current network, Scan again, network list with Join (password form) and Forget | `/_screen/wifi` status, scan, join, forget | no (opens itself on an outage) |
| Accounts | **OpenAI (GPT Live)**: link status, Link / Remove (confirms), API key form in `api_key` mode, operation status, sign-in code and QR popup | `GET /settings/v2/openai`, `POST /settings/v2/openai`, `PUT` key | *open* |
| | **Port OS**: link status, relink advice, Link / Relink / Remove (confirms), operation status, sign-in code and QR popup, endpoint pairing status | `POST /settings/v2/portos`, progress reads of `GET /settings/v2` | *open* |
| | Port OS endpoint: Name in Port OS, Connect this Echo to Port OS, Save | `PATCH portos.endpoint_name`, `portos.endpoint_enabled` | *open* |
| Presentation | Load / Refresh packs, Screen pack select, carousel of installed packs, Use screen pack, download jobs | `GET /_screen/packs`, `POST /selection` | *open* |
| | Screen packs gallery: search, release cards, Install | `/_screen/pack-gallery/v1` | no |
| | Advanced: Pack HTTPS URL, Pack SHA-256, Download pack | `POST /_screen/packs/install` | no |
| ChatGPT | Voice: voice model (GPT-Live / Realtime), voice, Realtime model, thinking effort, camera vision, Save voice | `PATCH live.*`, `codex.voice` | no |
| | Follow-up listening, follow-up window, daily request cap, web search, delegated model, effort and speed, local agent tools, Save settings | `PATCH voice.*`, `agent.daily_request_cap`, `codex.*`, `home.agent_tools` | no |
| Port OS permissions | granted scopes, server name and URL, requested scopes, allowed tools, Save | `PATCH portos.scopes`, `portos.allow_tools` | no |
| Captions | Show captions, caption readings, Save | `PATCH screen.captions`, `screen.caption_readings` | no |
| Clock | Show clock and date, Save | `PATCH screen.clock` | no |
| Muse | connection status, Test connection, Unpair Muse (no confirmation) | `POST /settings/v2/muse`, `PATCH muse.clear` | no |
| Voice instructions | `voice.md` text editor, Save | `PUT /prompts/voice` | *open* |
| Runner instructions | `runner.md` text editor, Save | `PUT /prompts/runner` | *open* |
| (end) | warnings, Version | snapshot | shown |

A V1 bridge (no `/settings/v2`) showed: the conversation form (with tool calls per task), Presentation, both
instruction editors, Port OS link status, Version and Relink.

What made it hard: three different kinds of thing (sign-ins, configuration, editors) shared one column; two
32 KiB text editors and the pack carousel were open on every visit; ChatGPT sign-in sat in Accounts while its
configuration sat four sections lower; the Port OS endpoint was inside the sign-in row while its permissions were a
separate section further down; nothing showed a section's current value without opening it. Muse unpair and Wi-Fi
forget acted at once.

There are no settings for sound, face or animation, or the camera view in the contract today, so this change adds
no tab for them.

## 2. Principles from game and 10-foot UI guidance

1. **A fixed category rail, account apart from configuration.** Games put categories (Display, Audio, Controls,
   Accessibility, Gameplay) on a stable rail with the active one marked, and keep account and online items in a
   tab of their own. Sources: Xbox Accessibility Guideline 114, UI context
   (<https://learn.microsoft.com/en-us/gaming/accessibility/xbox-accessibility-guidelines/114>); Kevin Giguere,
   "Create better game settings options", Game Developer
   (<https://gamedeveloper.com/design/create-better-game-settings-options-handy-checklist->); Apple Human Interface
   Guidelines, Settings (<https://developer.apple.com/design/human-interface-guidelines/settings>).
2. **Two levels at most.** Tab, then row, then at most one opened panel; Back goes up one level. Sources: Xbox
   Accessibility Guideline 112, UI navigation
   (<https://learn.microsoft.com/en-us/gaming/accessibility/xbox-accessibility-guidelines/112>); Nielsen Norman
   Group, Progressive Disclosure (<https://www.nngroup.com/articles/progressive-disclosure/>).
3. **Every row shows its current value.** A row's summary is its value, so a tab can be scanned without opening
   anything. Source: Android Developers, Customize your settings, dynamic summaries
   (<https://developer.android.com/develop/ui/views/components/settings/customize-your-settings>).
4. **A short description on the row itself, not a tooltip.** Consoles show help for the focused option in a fixed
   place; there is no hover on a touch screen. Sources: Xbox Accessibility Guideline 114; Microsoft, Designing for
   Xbox and TV (<https://learn.microsoft.com/en-us/windows/apps/design/devices/designing-for-tv>).
5. **Frequent first; rare, advanced and long-text items last, behind a disclosure.** No big editor opens by
   default. Sources: Nielsen Norman Group, Progressive Disclosure; Apple HIG, Settings.
6. **Confirm only destructive actions, and say what happens.** The prompt names the item and the consequence and
   uses a verb button beside Cancel; routine saves never ask. Sources: Nielsen Norman Group, Confirmation Dialogs
   (<https://www.nngroup.com/articles/confirmation-dialog/>); Apple HIG, Alerts
   (<https://developer.apple.com/design/human-interface-guidelines/alerts>).
7. **Size for distance.** Large, well-spaced targets (64 px rows here), large type, low density. Sources: Microsoft,
   Designing for Xbox and TV; Google Accessibility Help, Touch target size
   (<https://support.google.com/accessibility/android/answer/7101858>); Game Accessibility Guidelines
   (<https://gameaccessibilityguidelines.com/full-list/>).
8. **Return to where the user was.** Reopening Settings shows the tab last used. Source: Giguere, Game Developer.

Not taken: per-tab "reset to defaults" and presets. The bridge does not report its defaults, so a reset would need
a contract change; noted as a follow-up.

## 3. New structure

A vertical tab rail at the left of Settings (the Echo is 960 × 600: six 64 px tabs fit beside the content). Each
tab is a list of collapsed rows. A row shows its title, its current value at the right and a one-line description;
a tap opens it in place. Account rows show their status and their Link / Remove action without opening. Empty tabs
are not shown (a V1 bridge has no Port OS tab).

```text
Settings                                                  ✕
[Accounts]            ChatGPT ............ Linked  [Remove]
 Voice & Assistant      Sign in so the Echo can talk with your ChatGPT account.
 Display              Port OS ............ Linked  [Remove]
 Port OS                Link this Echo to your Port OS account.
 Device
 Instructions
```

- **Accounts**: sign-in only.
  - ChatGPT: status, Link / Remove (confirms), API key in `api_key` mode, sign-in code and QR popup.
  - Port OS: status, relink advice, Link / Relink / Remove (confirms), sign-in code and QR popup. On a V1 bridge,
    the link status and Relink.
- **Voice & Assistant**: the ChatGPT configuration.
  - Voice: voice model, voice; Realtime model, thinking effort, camera vision.
  - Conversation: follow-up listening and window, daily request cap (and tool calls per task on V1).
  - Tasks and search: web search, delegated model, effort and speed, local agent tools.
- **Display**: the presentation layers, one row each.
  - Screen pack: the character and layout (select, carousel, Use screen pack).
  - Pack gallery: browse and install packs from the latest release.
  - Captions: show captions, readings.
  - Clock and date.
  - Install from a link (advanced): pack URL and SHA-256.
- **Port OS**: its components.
  - Endpoint: name in Port OS, connect this Echo, pairing status.
  - Permissions: granted scopes, server, requested scopes, allowed tools.
  - Muse: connection, Test connection, Unpair (confirms).
- **Device**: Wi-Fi (Forget confirms), About (version).
- **Instructions**, last: voice instructions (`voice.md`), runner instructions (`runner.md`); each editor opens on
  tap.

Warnings from the bridge show above the tabs, on every tab. The status line, Back, Escape, the unsaved-changes
question and the on-screen keyboard behave as before: leaving with unsaved edits on any tab still asks.
