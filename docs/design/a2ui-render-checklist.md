---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 5
status: reviewer checklist for A2UI renders (design 2026-12-02-a2ui-screen.md, 4.3)
---

# The A2UI render checklist

A reviewer ticks this list against a render of an A2UI surface at the Echo's 960×600, once per component and
placement, and once per recipe on the device. It goes with the look rubric (`look-rubric.md`), which the render
snapshots check by numbers. The tests named after each check assert it; the rest need a person's eyes.

## The checks

1. **Placement.** A side card starts at x 432 (45% of the width) and is 516 px wide; it moves to the whole screen
   only when it is too tall for the slot. Gallery, WebVideo and Map always take the whole screen. *(side.mjs)*
2. **Nothing clipped.** Every part sits inside the card's content box; no tile, control or line is cut.
   *(side.mjs, look check)*
3. **Clear of the ✕ and the title row.** Only the title shares the ✕'s row; nothing else meets the ✕ at
   [890, 102, 44, 44]. *(side.mjs)*
4. **Long text.** A long line wraps, a long word breaks, and text in a row, a tab title or a long title ends in "…".
   Nothing runs out of the card sideways. *(side.mjs, look check)*
5. **Tap targets.** Every button, tab, chip, field and slider is at least 44×44 px; a tick box or a radio is
   touched through its 44 px tall label. *(side.mjs)*
6. **Readable from a few feet away.** Body text is at least 20 px, titles 28 px; text contrast is at least 4.5:1.
   *(look check)*
7. **Pictures.** A picture is held to the height the slot leaves it and centred across the card.
8. **Spacing.** Parts are evenly spaced; tiles sit the same distance apart; nothing hugs the card's edge.
9. **Card height.** The card is as tall as its content, with no empty band under the last part.
10. **Motion.** Parts enter one by one, top to bottom; an update moves what stays and fades what goes; the face
    slides left beside a side card, to the badge for the whole screen, and back on close, never jumping.
    *(side.mjs, with the paused clock)*

## Components

Tick each check above; write the numbers of any that fail. Side renders are in the render snapshots'
`a2ui-side-content` and `a2ui-side-controls` sheets; full-screen media in the A2UI end-to-end test's references.

| Component | Side | Full |
| --- | --- | --- |
| Text | | |
| Image | | |
| Icon | | |
| Video | | |
| AudioPlayer | | |
| Row | | |
| Column | | |
| List | | |
| Card | | |
| Divider | | |
| Tabs | | |
| Modal | | |
| Button | | |
| TextField | | |
| CheckBox | | |
| ChoicePicker | | |
| Slider | | |
| DateTimeInput | | |
| Gallery | n/a | |
| WebVideo | n/a | |
| Map | n/a | |

## Recipes

The echo-screen skill's recipes (`crates/echo-bridge/src/bridge_a2ui/skill.rs`), local render and on the device.

| Recipe | Placement | Local render | Device |
| --- | --- | --- | --- |
| Top items | side | | |
| Email list | full | | |
| One email | full | | |
| A page | full | | |
| Agenda | full | | |
| Gallery | full | | |
| WebVideo | full | | |
| Map | full | | |
