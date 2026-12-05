---
author: Port OS Team
owner: Port OS Team
last modified: 2026, december, 4
status: rubric for the connections design's look check (section 4.9)
---

# The look rubric

The connections design (`2026-12-02-mcp-connections.md`, section 4.9) asks that every new screen looks good, not
only works. The render-snapshot harness checks the numbers (`web/screen/tests/render-snapshots/look.mjs`); a person
reviews each contact sheet against this rubric before its reference is committed.

## The automatic checks

`checkLook(page)` returns one finding per problem on a rendered 960×600 page:

- **overlap**: text, a QR code or a card meets the face, the clock or the captions strip's band (the bottom 120 px).
- **clipped / overflow**: text is cut mid-glyph or runs out of its box. A box that scrolls, or a line that ends in an
  ellipsis, is fine.
- **font-size**: body text under 20 px, a label under 16 px.
- **contrast**: text under 4.5:1 against what is drawn behind it; a control's icon glyph (the gear) under 3:1.
- **scroll-x**: the page or a panel scrolls sideways.
- **qr**: a QR without a 4-module quiet zone, with modules under 4 px, or with modules other than its URL's.

`connections.test.mjs` fails on any finding, except on the Companion's sign-in screens, which it reports.
`render.test.mjs` only reports the findings for its older states.

## The rubric

Write one line per item when you review a sheet.

1. **One focal point.** The eye lands on one thing first: the title, the QR, or the face.
2. **Three sizes at most.** A screen uses at most three type sizes. A page's third heading level is bold body text.
3. **The grid.** Spacing comes from the surface's padding and the column and list gaps, not from one-off offsets.
4. **Aligned rows.** Repeated rows (emails, events) line up: times in one column, titles in another.
5. **Useful truncation.** A cut line keeps the useful part first: sender and subject before the snippet, the event
   title before its details.
6. **The pack's colours.** Background, text and borders come from the active pack, not from a fixed palette.
7. **Made for this screen.** Nothing looks like a desktop web page shrunk onto a small screen: no small print, no
   sidebars, no dense tables.

## A good sheet and a bad one

**Good.** An inbox with "Inbox" large on the left and "2 unread" small on the right of the same line. Below it,
each email is two lines: the sender in bold with the time right-aligned, then the subject on one line that ends in
"…". A thin divider separates the emails. The last visible row is cut by the scroll edge, which shows there is
more. The face sits as a badge top left, and the panel uses the pack's dark background.

**Bad.** The same inbox where a long subject pushes the time off the right edge and the panel scrolls sideways.
The times are 11 px grey italics that cannot be read at arm's length. The sender, the subject and a three-line
snippet each have their own size, so the screen uses five sizes. A white panel ignores the pack's dark stage, and
the last email runs under the captions strip.
