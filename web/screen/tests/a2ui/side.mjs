// A2UI surfaces on the side (owner 2026-12-05; design
// 2026-12-02-a2ui-screen.md, 4.3): a short card takes the pack's right-side
// card slot beside the full-size face; one that overflows the slot moves to
// the whole screen. Its parts enter one by one, top to bottom; on an update
// only the new parts enter. A face (an emote) no longer hides the card. The
// skill's Top items recipe is rendered as written at the Echo's 960x600.
// Entry is checked by each part's animation timing, never by waiting.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { manifest, send } from "../packs/page.mjs";
import { a2ui, open, until } from "./catalog.mjs";

// The pack layout of the generated default pack: a full-page stage and the
// card slots in the right 40%, the clock and date centred at the bottom.
const SIDE_PACK = {
    ...manifest,
    character: {
        ...manifest.character,
        emotes: {
            ...manifest.character.emotes,
            happy: manifest.character.emotes.wave,
        },
    },
    layout: {
        safe_area: { x: 0, y: 0, width: 100, height: 100 },
        slots: {
            clock: { x: 50, y: 86.5 },
            date: { x: 50, y: 94 },
            status: { x: 60, y: 17 },
            link_code: { x: 60, y: 24.5 },
            approval: { x: 60, y: 24.5 },
            error: { x: 60, y: 24.5 },
        },
        stage: { anchor: { x: 50, y: 50 }, scale: 2, background: "#101827" },
    },
};

// The skill's Top items recipe, read from its source as the runner reads it
// (synchronously: a top-level await lets the shared browser close first).
const skill = readFileSync(
    new URL(
        "../../../../crates/echo-bridge/src/bridge_a2ui/skill.rs",
        import.meta.url,
    ),
    "utf8",
);
const TOP = skill
    .replaceAll("\r\n", "\n")
    .split('pub(crate) const RECIPES: &str = r#"')[1]
    .split('"#;')[0]
    .split("```json\n")
    .slice(1)
    .map((block) => JSON.parse(block.split("\n```")[0]))
    .find((messages) => messages[0].createSurface.surfaceId === "top")[0];

const ITEMS = [
    { title: "Haircut booking", detail: "Salon · 9:41 AM" },
    { title: "Yoga lessons", detail: "Studio · Yesterday" },
    { title: "Gym membership", detail: "Front desk · Mon" },
    { title: "Bike repair", detail: "Workshop · Sun" },
    { title: "Library hold", detail: "Library · Sat" },
];

/** The recipe with `items`, asking for `placement` (none: as written). */
function top(items, placement) {
    const message = structuredClone(TOP);
    message.createSurface.dataModel.items = items;
    if (placement === null) delete message.createSurface.metadata;
    else if (placement)
        message.createSurface.metadata.extensions.echo_placement = placement;
    return message;
}

async function sidePage(t, pack = SIDE_PACK, width = 960) {
    const page = await open(t, { pack });
    await page.setViewportSize({ width, height: 600 });
    // The Echo's settings gear, top right, which a side surface stays under.
    await page.evaluate(() => {
        const gear = document.createElement("button");
        gear.className = "corner-control";
        document.body.append(gear);
    });
    await page.locator(".pack-stage").waitFor();
    await page.locator(".pack-clock").waitFor();
    return page;
}

const reports = (page, name) =>
    page.evaluate(
        (name) =>
            window.posts
                .filter((m) => m.action?.name === name)
                .map((m) => m.action.context),
        name,
    );

/** The room under the last tile once every part has entered: the card's
 *  12 px padding and 2 px border. */
async function under(page) {
    await page.evaluate(() => {
        for (const animation of document.getAnimations()) animation.finish();
    });
    return (await look(page)).under;
}

/** The placements reported, without what the page measured. */
const placements = async (page) =>
    (await reports(page, "echo.placed")).map((report) => report.placement);

async function rendered(page, count = 1) {
    await until(
        page,
        (count) =>
            window.posts.filter((m) => m.action?.name === "echo.rendered")
                .length >= count,
        count,
    );
}

/** Boxes, sizes and each tile's entry delay, rounded to CSS px. */
const look = (page) =>
    page.evaluate(() => {
        const box = (node) => {
            if (!node) return null;
            const { x, y, width, height } = node.getBoundingClientRect();
            return [x, y, width, height].map(Math.round);
        };
        const surface = document.querySelector(".pack-surface");
        const view = surface.querySelector("a2ui-surface");
        const tiles = [...surface.querySelectorAll("a2ui-card")];
        const delay = (node) =>
            node.getAnimations().map((a) => a.effect.getTiming().delay);
        const font = (selector) => {
            const node = surface.querySelector(selector);
            const style = getComputedStyle(node);
            return [style.fontSize, style.fontWeight];
        };
        return {
            placed: surface.dataset.placed,
            hidden: surface.hidden,
            side: document
                .querySelector(".screen-presentation")
                .classList.contains("surface-side"),
            surface: box(surface),
            stage: box(document.querySelector(".pack-stage")),
            tiles: tiles.map(box),
            // Each tile title's lines, and the room under the last tile.
            lines: [
                ...surface.querySelectorAll("a2ui-card .a2ui-text-strong"),
            ].map((title) =>
                Math.round(
                    title.getBoundingClientRect().height /
                        Number.parseFloat(getComputedStyle(title).lineHeight),
                ),
            ),
            under: Math.round(
                surface.getBoundingClientRect().bottom -
                    (tiles.at(-1)?.getBoundingClientRect().bottom ?? 0),
            ),
            fits: view.scrollHeight <= view.clientHeight,
            header: delay(surface.querySelector(".a2ui-text-h3, h3")),
            entries: tiles.map(delay),
            fonts: [
                font("h3"),
                font(".a2ui-text-strong"),
                font(".a2ui-text-caption"),
            ],
            clock: getComputedStyle(document.querySelector(".pack-clock"))
                .visibility,
        };
    });

const LONG = "Quarterly planning notes for the whole neighbourhood association";

test("a2ui side: the Top items recipe sits in the side slot beside the full-size face, tiles in one by one", async (t) => {
    const page = await sidePage(t);
    const items = structuredClone(ITEMS.slice(0, 3));
    items[0].title = LONG;
    await a2ui(page, top(items));
    await rendered(page);
    const shown = await look(page);
    assert.deepEqual(await reports(page, "echo.placed"), [
        { placement: "side", surface_w: 372, surface_h: shown.surface[3] },
    ]);
    assert.equal(shown.placed, "side");
    assert.equal(shown.side, true);
    // The slot: from the card slot's 60% to the right edge, from under the
    // gear (12 + 72); the card is as tall as its tiles, inside its 12 px
    // padding and 2 px border, and no taller than the slot, which ends
    // 106 px above the bottom (398 px).
    assert.deepEqual(shown.surface.slice(0, 3), [576, 96, 372]);
    assert.equal(await under(page), 14);
    assert.ok(shown.surface[3] < 398, `card height ${shown.surface[3]}`);
    // With three tiles a long title takes two lines, then ends in "…".
    assert.deepEqual(shown.lines, [2, 1, 1]);
    // The face keeps its stage shape left of the slot, far larger than the
    // badge, and clear of the card.
    const [x, , width, height] = shown.stage;
    assert.deepEqual([x, width, height], [12, 552, 345]);
    assert.ok(x + width <= 576 - 12);
    // Three tiles, the two-line one taller, nothing cut off.
    assert.equal(shown.tiles.length, 3);
    assert.equal(shown.tiles[1][3], shown.tiles[2][3]);
    assert.ok(shown.tiles[0][3] > shown.tiles[1][3]);
    assert.equal(shown.fits, true);
    assert.deepEqual(shown.fonts, [
        ["28px", "700"],
        ["24px", "700"],
        ["20px", "400"],
    ]);
    // The header enters first, then each tile 70 ms after the one above.
    assert.deepEqual(shown.header, [0]);
    assert.deepEqual(shown.entries, [[70], [140], [210]]);
    // The card reaches the clock's corner only when it meets it: here the
    // clock is centred at the bottom, under the face, and stays.
    assert.equal(shown.clock, "visible");
});

test("a2ui side: five tiles still fit the side slot at 960x600, a long title keeps one line and ends in an ellipsis", async (t) => {
    const page = await sidePage(t);
    const items = structuredClone(ITEMS);
    items[0].title = LONG;
    await a2ui(page, top(items));
    await rendered(page);
    assert.deepEqual(await placements(page), ["side"]);
    const shown = await look(page);
    assert.equal(shown.tiles.length, 5);
    assert.equal(shown.fits, true);
    // In a longer list every title keeps one line; the card still fits.
    assert.deepEqual(shown.lines, [1, 1, 1, 1, 1]);
    assert.equal(await under(page), 14);
    assert.deepEqual(
        await page.evaluate(() => {
            const title = document.querySelector(
                ".pack-surface .a2ui-text-strong",
            );
            return [
                getComputedStyle(title).textOverflow,
                title.scrollWidth > title.clientWidth,
            ];
        }),
        ["ellipsis", true],
    );
});

test("a2ui side: frame first, the fill brings in only the new parts", async (t) => {
    const page = await sidePage(t);
    // The skill's frame: the recipe with a loading title and no items yet.
    const frame = top([]);
    frame.createSurface.dataModel.title = "Checking your email…";
    await a2ui(page, frame);
    await rendered(page);
    // The frame's one part, its title, entered; let it finish.
    assert.equal(
        await page.evaluate(() => {
            const all = document.getAnimations();
            for (const animation of all) animation.finish();
            return all.length;
        }),
        1,
    );
    await a2ui(page, {
        updateDataModel: {
            surfaceId: "top",
            path: "/",
            value: { title: "Top emails", items: ITEMS.slice(0, 3) },
        },
    });
    await until(page, () =>
        [...document.querySelectorAll(".pack-surface a2ui-card")].some(
            (tile) => tile.getAnimations().length,
        ),
    );
    const shown = await look(page);
    // The title changes in place; the three tiles enter one after another.
    assert.equal(
        (await page.locator(".pack-surface h3").textContent()).trim(),
        "Top emails",
    );
    assert.deepEqual(shown.header, []);
    assert.deepEqual(shown.entries, [[0], [70], [140]]);
    assert.equal(shown.placed, "side");
    assert.equal(await page.locator(".pack-surface").count(), 1);
    assert.equal((await reports(page, "echo.rendered")).length, 1);
    assert.deepEqual(await placements(page), ["side"]);
});

test("a2ui side: content that overflows the slot moves to the whole screen", async (t) => {
    const page = await sidePage(t);
    const many = Array.from({ length: 12 }, (_, i) => ({
        title: `Item ${i + 1}`,
        detail: "Note",
    }));
    await a2ui(page, top(many, null));
    await rendered(page);
    assert.deepEqual(await placements(page), ["overflow"]);
    const shown = await look(page);
    assert.equal(shown.placed, "full");
    assert.equal(shown.side, false);
    // The whole-screen rectangle under the badge, and the face is the badge.
    assert.deepEqual(shown.surface.slice(0, 2), [12, 114]);
    assert.deepEqual(shown.stage, [12, 12, 144, 90]);
});

test("a2ui side: a face no longer hides the card, on the side or over the badge", async (t) => {
    const page = await sidePage(t);
    await a2ui(page, top(ITEMS.slice(0, 3)));
    await rendered(page);
    const before = await look(page);
    await send(page, 1, {
        state: "emotion",
        name: "happy",
        frames: [],
        frame_ms: 80,
    });
    await page.locator("[data-ui-state=emotion]").waitFor();
    const side = await look(page);
    assert.equal(side.hidden, false);
    assert.equal(side.placed, "side");
    assert.deepEqual(side.stage, before.stage);
    // A whole-screen card keeps the badge, which shows the face.
    const full = top(ITEMS.slice(0, 3), "full");
    full.createSurface.surfaceId = "all";
    await a2ui(page, full);
    await rendered(page, 2);
    const whole = await look(page);
    assert.equal(whole.hidden, false);
    assert.equal(whole.placed, "full");
    assert.deepEqual(whole.stage, [12, 12, 144, 90]);
    // A native card still steps the surface aside.
    await send(page, 2, {
        state: "error",
        message: "Something went wrong",
        relink: false,
    });
    await page.locator("[data-ui-state=error]").waitFor();
    assert.equal((await look(page)).hidden, true);
});

test("a2ui side: with reduced motion the parts appear at once", async (t) => {
    const page = await sidePage(t);
    await page.emulateMedia({ reducedMotion: "reduce" });
    await a2ui(page, top(ITEMS.slice(0, 3)));
    await rendered(page);
    assert.equal(await page.evaluate(() => document.getAnimations().length), 0);
});

test("a2ui side: full stays whole-screen", async (t) => {
    const page = await sidePage(t);
    await a2ui(page, top(ITEMS.slice(0, 3), "full"));
    await rendered(page);
    assert.deepEqual(await placements(page), ["full"]);
});

// The Echo's dots pack names its card slots at 70%: 276 px of the 960, too
// narrow for a card (no_slot on the device, 2026-12-05). The side slot is at
// least the right 40%, and the face makes room.
const SLOT_AT_70 = {
    ...SIDE_PACK,
    layout: {
        ...SIDE_PACK.layout,
        slots: Object.fromEntries(
            Object.entries(SIDE_PACK.layout.slots).map(([name, slot]) => [
                name,
                name === "clock" || name === "date" ? slot : { ...slot, x: 70 },
            ]),
        ),
    },
};

test("a2ui side: a pack card slot at 70% still gives the side the right 40%", async (t) => {
    const page = await sidePage(t, SLOT_AT_70);
    await a2ui(page, top(ITEMS.slice(0, 3)));
    await rendered(page);
    assert.deepEqual(await placements(page), ["side"]);
    const shown = await look(page);
    assert.deepEqual(shown.surface.slice(0, 3), [576, 96, 372]);
    assert.ok(shown.stage[0] + shown.stage[2] <= 576 - 12);
});

test("a2ui side: with no slot the card takes the whole screen, never nothing, and says why", async (t) => {
    // 600 px wide: the right 40% is 228 px, narrower than a card.
    const page = await sidePage(t, SIDE_PACK, 600);
    await a2ui(page, top(ITEMS.slice(0, 3)));
    await rendered(page);
    const shown = await look(page);
    assert.deepEqual(await reports(page, "echo.placed"), [
        {
            placement: "no_slot",
            slot_miss: "narrow",
            area_w: 600,
            area_h: 600,
            left: 360,
            surface_w: shown.surface[2],
            surface_h: shown.surface[3],
        },
    ]);
    assert.equal(shown.placed, "full");
    assert.equal(shown.hidden, false);
    assert.deepEqual(shown.surface.slice(0, 3), [12, 114, 576]);
    assert.ok(shown.surface[3] > 0);
    assert.deepEqual(shown.stage, [12, 12, 144, 90]);
    assert.equal(
        await page.evaluate(
            () =>
                getComputedStyle(document.querySelector(".pack-surface"))
                    .visibility,
        ),
        "visible",
    );
});
