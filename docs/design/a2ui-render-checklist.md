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
4. **Long text.** A long line wraps, a long word breaks, and a tab title or a long title ends in "…". A Row whose
   parts do not fit wraps; only one part too long for a line of its own ends in "…" (a tile's row keeps one line).
   Nothing runs out of the card sideways. *(side.mjs, look check)*
5. **Tap targets.** Every button, tab, chip, field and slider is at least 44×44 px; a tick box or a radio is 24 px,
   centred on its 44 px tall label row, and touched through it; audio has a 52 px play and pause button.
   *(side.mjs)*
6. **Readable from a few feet away.** Titles are 28 px; labels 24 px bold and options, fields and body text 24 px,
   as the Top items tiles' title; only a caption (a time, a count) is 20 px, as a tile's detail line. Text contrast
   is at least 4.5:1. Judge sizes on a full-size render: a scaled-down picture makes 20 px look like 13. *(look check)*
7. **Pictures and icons.** A picture is held to the height the slot leaves it and centred across the card. An icon
   is a glyph or nothing; never its name in words, and never a check mark on a list row or a card. *(side.mjs,
   images.mjs)*
8. **Spacing.** Parts are evenly spaced; tiles sit the same distance apart; nothing hugs the card's edge.
9. **Card height.** The card is as tall as its content, with no empty band under the last part.
10. **Motion.** Parts enter one by one, top to bottom; an update moves what stays and fades what goes; the face
    visibly slides left beside a side card (by its artwork, even when its stage fills the page), to the badge for the
    whole screen, and back on close, never jumping. *(side.mjs, with the paused clock)*
11. **Native controls.** A date or a time reads as words or "Pick a date" / "Pick a time", never "mm/dd/yyyy" or
    "--:-- --"; audio shows its own play button, seek bar and time, not the browser's small controls. *(side.mjs)*
12. **Pictures in a list.** A picture appears only where the surface has an `Image`. An item of one picture and
    words, in any shape (Row or Column, in a Card, a Button or a template, words first or last), is one row: a
    288 x 162 thumbnail at the left with 12 px corners, a 22 px regular title of up to three lines and a muted
    caption on its right, no box around it, 12 px between rows; an icon or an avatar stays small. One that fails
    keeps its empty box, an item without one has no box and no gap. A side list of two or more runs from under the
    gear to above the clock when it is drawn, or to the bottom when it is not, and scrolls inside, the title row
    fixed, the last pick reachable, and its foot fades while more is below. *(images.mjs)*

## Components

Tick each check above; write the numbers of any that fail. Side renders are in the render snapshots'
`a2ui-side-content`, `a2ui-side-controls` and `a2ui-side-lists` sheets; full-screen media in the A2UI end-to-end
test's references.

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
| List with thumbnails | | |
| Picks with pictures | | |
| Six picks with pictures | | |
| Templated list with pictures | | |
| Columns with pictures | | |
| Cards with pictures | | |
| Rows with one text | | |
| Pictures by variant | | |

## Recipes

The echo-screen skill's recipes (`crates/echo-bridge-endpoint/src/bridge_a2ui/skill.rs`), local render and on the device.

| Recipe | Placement | Local render | Device |
| --- | --- | --- | --- |
| Top items | side | | |
| Pictures in a list | side | | |
| Email list | full | | |
| One email | full | | |
| A page | full | | |
| Agenda | full | | |
| Gallery | full | | |
| WebVideo | full | | |
| Map | full | | |
