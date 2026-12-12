// A2UI surfaces on the side (owner 2026-12-05; design
// 2026-12-02-a2ui-screen.md, 4.3): a short card runs from 45% of the width
// to the right-edge column, over the face, which stays as it is, with its
// close button in its header row, under the gear; one that overflows the
// slot moves to the whole screen. Its parts enter one by one, top to bottom; on an update
// only the new parts enter. A face (an emote) no longer hides the card. The
// skill's Top items recipe is rendered as written at the Echo's 960x600.
// Entry is checked by each part's animation timing, never by waiting.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { manifest, send } from "../packs/fixture.mjs";
import { a2ui, open, until } from "./fixture.mjs";
import { EMBED, MAPS, embedRoute, mapsRoute } from "../support/google.mjs";
import {
    BASIC_COMPONENTS,
    COMPOSED_FIXTURES,
    LIST_FIXTURES,
    MEDIA_COMPONENTS,
    componentSurface,
} from "../render-snapshots/fixtures/components.mjs";

// The pack layout of the generated default pack: a full-page stage and the
// card slots in the right 40%, the clock and date centred at the bottom.
export const SIDE_PACK = {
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
        "../../../../crates/echo-bridge-endpoint/src/bridge_a2ui/skill.rs",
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

/** The side page at `width`. A `held` pack's still does not decode until
 *  the test calls `window.finishDecode()`, so its stage is not up yet. */
export async function sidePage(
    t,
    pack = SIDE_PACK,
    width = 960,
    captions = true,
    key = undefined,
    held = false,
) {
    const hold = (page) => page.evaluate(() => (window.pauseDecode = true));
    const page = await open(t, { pack, key, before: held ? hold : undefined });
    await page.setViewportSize({ width, height: 600 });
    // The Echo's settings gear, top right, in the column the close button
    // shares; and the bridge's Settings saying whether captions are on.
    await page.evaluate((captions) => {
        const gear = document.createElement("button");
        gear.className = "corner-control";
        document.body.append(gear);
        const base = window.fetch;
        window.fetch = async (url, options) =>
            new URL(url).pathname === "/settings/v2"
                ? {
                      status: 200,
                      json: async () => ({
                          restart_pending: false,
                          settings: { screen: { captions } },
                      }),
                  }
                : base(url, options);
    }, captions);
    if (held) {
        await until(page, () => !!window.finishDecode);
        return page;
    }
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

export async function rendered(page, count = 1) {
    await until(
        page,
        (count) =>
            window.posts.filter((m) => m.action?.name === "echo.rendered")
                .length >= count,
        count,
    );
}

/** `look` once every animation has finished: where things rest. */
async function rested(page) {
    await page.evaluate(() => {
        for (const animation of document.getAnimations()) animation.finish();
    });
    return look(page);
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
            gear: box(document.querySelector(".corner-control")),
            close: box(surface.querySelector(".surface-close")),
            // The slot's bottom: the card's top plus its greatest height.
            slotBottom: Math.round(
                surface.getBoundingClientRect().top +
                    Number.parseFloat(surface.style.maxHeight),
            ),
            parts: [
                ...surface.querySelectorAll("a2ui-card, h3, .a2ui-text"),
            ].map(box),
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
            words: Math.round(
                Math.max(
                    ...[...surface.querySelectorAll(".a2ui-text")].map(
                        (text) => text.getBoundingClientRect().bottom,
                    ),
                ),
            ),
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

/** True when two [x, y, width, height] boxes overlap. */
const meet = ([ax, ay, aw, ah], [bx, by, bw, bh]) =>
    ax < bx + bw && bx < ax + aw && ay < by + bh && by < ay + ah;
const stageBox = (page) =>
    page.evaluate(() => {
        const { x, y, width, height } = document
            .querySelector(".pack-stage")
            .getBoundingClientRect();
        return [x, y, width, height].map(Math.round);
    });

test("a2ui side: the Top items recipe lies in the side slot over the unchanged face, the close button in its header row under the gear, tiles in one by one", async (t) => {
    const page = await sidePage(t);
    const face = await stageBox(page);
    const items = structuredClone(ITEMS.slice(0, 3));
    items[0].title = LONG;
    await a2ui(page, top(items));
    await rendered(page);
    const shown = await look(page);
    assert.deepEqual(await reports(page, "echo.placed"), [
        { placement: "side", surface_w: 516, surface_h: shown.surface[3] },
    ]);
    assert.equal(shown.placed, "side");
    assert.equal(shown.side, true);
    // The slot runs from 45% of the width (432) to the right edge of the
    // gear's column (876..948), from under the gear's row (12 + 72 + 12);
    // the card takes its whole width. The card is as tall as its tiles,
    // inside its 12 px padding and 2 px border, and no taller than the
    // slot, which ends 106 px above the bottom with captions on: its words
    // end above the 120 px captions band.
    assert.deepEqual(shown.gear, [876, 12, 72, 72]);
    const [x, y, width] = shown.surface;
    assert.ok(Math.abs(x - 432) <= 1, `card x ${x}`);
    assert.equal(y, 96);
    assert.equal(x + width, 876 + 72);
    assert.equal(shown.slotBottom, 600 - 106);
    assert.ok(shown.words <= 480, `words end at ${shown.words}`);
    assert.equal(await under(page), 14);
    assert.ok(shown.surface[3] < 398, `card height ${shown.surface[3]}`);
    // The close button: 44 px, in the card's header row, centred under the
    // gear; once every part has entered, it meets none, and every part
    // starts below it.
    assert.deepEqual(shown.close, [890, 102, 44, 44]);
    const centre = ([x, , width]) => x + width / 2;
    assert.ok(Math.abs(centre(shown.close) - centre(shown.gear)) <= 1);
    await under(page);
    const { parts } = await look(page);
    // The title shares the button's row, its words left of the button;
    // every other part starts below the row. The parts in page order: the
    // title's text, its heading, then the tiles and their words.
    const [title, heading, ...below] = parts;
    assert.ok(meet(title, shown.close), `title row ${title}`);
    assert.equal(meet(shown.close, heading), false);
    assert.ok(heading[0] + heading[2] <= shown.close[0], `title ${heading}`);
    for (const part of below) assert.equal(meet(shown.close, part), false);
    const first = Math.min(...below.map(([, top]) => top));
    assert.ok(shown.close[1] + shown.close[3] <= first, `first part ${first}`);
    // The face is exactly where, and as large as, it was with no card: its
    // stage fills this page and no picture is drawn in it, so nothing marks
    // a face to slide (a drawn one slides: below).
    assert.deepEqual(shown.stage, face);
    // With three tiles a long title takes two lines, then ends in "…".
    assert.equal(shown.lines[0], 2);
    // Three tiles, a two-line one taller than a one-line one, nothing cut off.
    assert.equal(shown.tiles.length, 3);
    assert.equal(shown.lines[1], 1);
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
    // In a longer list every title keeps one line; the card still fits,
    // its words above the captions band.
    assert.deepEqual(shown.lines, [1, 1, 1, 1, 1]);
    assert.ok(shown.words <= 480, `words end at ${shown.words}`);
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

// Three emails as the Echo shows them (u25, 2026-12-05): titles of about 40
// characters, which take two lines in a short list, and a long meta line.
const REAL = [
    {
        title: "Your weekly digest from the design team!",
        detail: "Gmail · design-team@example.com · Thursday 9:41 AM",
    },
    {
        title: "Reminder: dentist appointment tomorrow",
        detail: "Gmail · Riverside Dental Clinic · Yesterday 4:12 PM",
    },
    {
        title: "Invoice 2024-118 for the garden service",
        detail: "Gmail · Green Thumb Landscaping Co. · Monday",
    },
];

/** The card's content box and its last part's bottom, once all is in. */
const inside = (page) =>
    page.evaluate(() => {
        for (const animation of document.getAnimations()) animation.finish();
        const surface = document.querySelector(".pack-surface");
        const style = getComputedStyle(surface);
        const box = surface.getBoundingClientRect();
        const px = (name) => Number.parseFloat(style.getPropertyValue(name));
        const parts = surface.querySelectorAll("a2ui-card, h3, .a2ui-text");
        return {
            top: Math.round(
                box.top + px("border-top-width") + px("padding-top"),
            ),
            bottom: Math.round(
                box.bottom - px("border-bottom-width") - px("padding-bottom"),
            ),
            card: Math.round(box.bottom),
            last: Math.round(
                Math.max(
                    ...[...parts].map(
                        (part) => part.getBoundingClientRect().bottom,
                    ),
                ),
            ),
        };
    });

test("a2ui side: three real-length emails stay on the side with captions on", async (t) => {
    const page = await sidePage(t);
    const message = top(REAL);
    message.createSurface.dataModel.title = "Gmail · Top priorities";
    await a2ui(page, message);
    await rendered(page);
    assert.deepEqual(await placements(page), ["side"]);
    const shown = await look(page);
    assert.deepEqual(shown.lines, [2, 2, 2]);
    assert.equal(shown.fits, true);
    const box = await inside(page);
    assert.ok(box.last <= box.bottom, `last part ${box.last} in ${box.bottom}`);
});

test("a2ui side: on the whole screen the card ends above the captions band and its last part is inside it", async (t) => {
    const page = await sidePage(t);
    const message = top(REAL, "full");
    message.createSurface.dataModel.title = "Gmail · Top priorities";
    await a2ui(page, message);
    await rendered(page);
    assert.deepEqual(await placements(page), ["full"]);
    const box = await inside(page);
    assert.equal(box.card, 600 - 106);
    assert.ok(box.last <= box.bottom, `last part ${box.last} in ${box.bottom}`);
    assert.ok(box.bottom <= 480, `content ends at ${box.bottom}`);
});

test("a2ui side: a picture is held to the slot and centred across the card", async (t) => {
    const page = await sidePage(t);
    const picture =
        "data:image/svg+xml," +
        encodeURIComponent(
            '<svg xmlns="http://www.w3.org/2000/svg" width="400" height="400"/>',
        );
    await a2ui(page, {
        createSurface: {
            surfaceId: "pic",
            catalogId:
                "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
            metadata: { extensions: { echo_placement: "side" } },
            components: [
                { id: "root", component: "Column", children: ["t", "i"] },
                { id: "t", component: "Text", variant: "h3", text: "A field" },
                { id: "i", component: "Image", url: picture, fit: "contain" },
            ],
        },
    });
    await rendered(page);
    assert.deepEqual(await placements(page), ["side"]);
    const [card, image] = await page.evaluate(() => {
        for (const animation of document.getAnimations()) animation.finish();
        return [".pack-surface", ".pack-surface img"].map((selector) => {
            const box = document
                .querySelector(selector)
                .getBoundingClientRect();
            return [box.x, box.y, box.width, box.bottom].map(Math.round);
        });
    });
    // Shorter than its 400 px, inside the card's padding, its middle the
    // card's middle.
    assert.ok(image[3] - image[1] < 400, `${image}`);
    assert.ok(image[3] <= card[3] - 14, `${image} in ${card}`);
    assert.ok(
        Math.abs(image[0] + image[2] / 2 - (card[0] + card[2] / 2)) <= 1,
        `${image} in ${card}`,
    );
});

test("a2ui side: with captions off the slot runs down to a 12 px gap above the bottom", async (t) => {
    const page = await sidePage(t, SIDE_PACK, 960, false);
    await a2ui(page, top(ITEMS));
    await rendered(page);
    const shown = await look(page);
    assert.equal(shown.placed, "side");
    assert.equal(shown.slotBottom, 600 - 12);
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
    const shown = await rested(page);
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
    const whole = await rested(page);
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

test("a2ui side: an update glides: a removed tile folds away in place, the tiles that stay move, the card's height follows", async (t) => {
    const page = await sidePage(t);
    await a2ui(page, top(ITEMS));
    await rendered(page);
    const tiles = () =>
        page.evaluate(() => {
            for (const animation of document.getAnimations())
                animation.finish();
            const surface = document.querySelector(".pack-surface");
            return {
                card: surface.getBoundingClientRect().height,
                tiles: [...surface.querySelectorAll("a2ui-card")].map(
                    (tile) => tile.getBoundingClientRect().y,
                ),
            };
        });
    const old = await tiles();
    // Three tiles, the first with a long title: it takes two lines, and a
    // short list sits less close, so the two below it move down; the fourth
    // and the fifth go; the card gets shorter.
    await a2ui(page, {
        updateDataModel: {
            surfaceId: "top",
            path: "/",
            value: {
                title: "Top emails",
                items: [{ ...ITEMS[0], title: LONG }, ...ITEMS.slice(1, 3)],
            },
        },
    });
    await until(page, () => !!document.querySelector(".surface-leaving"));
    // Half way (the clock is paused; each animation is set to 120 ms).
    const mid = await page.evaluate(() => {
        for (const animation of document.getAnimations()) {
            animation.pause();
            animation.currentTime = 120;
        }
        const surface = document.querySelector(".pack-surface");
        const leaving = surface.querySelector(".surface-leaving");
        return {
            card: surface.getBoundingClientRect().height,
            tiles: [...surface.querySelectorAll("a2ui-card")].map(
                (tile) => tile.getBoundingClientRect().y,
            ),
            leaving: [
                leaving.isConnected,
                leaving.textContent.includes("Bike repair"),
                Number(getComputedStyle(leaving).opacity),
            ],
        };
    });
    const end = await tiles();
    // The removed tile is still drawn, half faded, in the middle; gone after.
    assert.equal(mid.leaving[0], true);
    assert.equal(mid.leaving[1], true);
    assert.ok(mid.leaving[2] > 0 && mid.leaving[2] < 1, `${mid.leaving}`);
    assert.equal(
        await page.locator(".pack-surface .surface-leaving").count(),
        0,
    );
    // A tile that stays is between its old and its new place.
    assert.equal(end.tiles.length, 3);
    for (const i of [1, 2])
        assert.ok(
            old.tiles[i] < mid.tiles[i] && mid.tiles[i] < end.tiles[i],
            `tile ${i}: ${old.tiles[i]} ${mid.tiles[i]} ${end.tiles[i]}`,
        );
    // The card's height is between its old and its new height.
    const [low, high] = [old.card, end.card].sort((a, b) => a - b);
    assert.ok(high - low >= 2, `card ${old.card} to ${end.card}`);
    assert.ok(low < mid.card && mid.card < high, `card mid ${mid.card}`);
});

test("a2ui side: with reduced motion the parts appear and change at once", async (t) => {
    const page = await sidePage(t);
    await page.emulateMedia({ reducedMotion: "reduce" });
    await a2ui(page, top(ITEMS.slice(0, 4)));
    await rendered(page);
    assert.equal(await page.evaluate(() => document.getAnimations().length), 0);
    await a2ui(page, {
        updateDataModel: {
            surfaceId: "top",
            path: "/",
            value: { title: "Top emails", items: ITEMS.slice(0, 3) },
        },
    });
    await until(
        page,
        () => document.querySelectorAll(".pack-surface a2ui-card").length === 3,
    );
    assert.deepEqual(
        await page.evaluate(() => [
            document.getAnimations().length,
            document.querySelectorAll(".surface-leaving").length,
        ]),
        [0, 0],
    );
});

// A face half the page wide, centred: [240, 150, 480, 300] at 960x600.
const SMALL_FACE = {
    ...SIDE_PACK,
    layout: {
        ...SIDE_PACK.layout,
        stage: { ...SIDE_PACK.layout.stage, scale: 1 },
    },
};

/** The stage's box half way through its glide (paused at 140 of 280 ms),
 *  and where it rests after. */
const glided = (page) =>
    page.evaluate(() => {
        const stage = document.querySelector(".pack-stage");
        const box = () => {
            const { x, y, width, height } = stage.getBoundingClientRect();
            return [x, y, width, height].map(Math.round);
        };
        const moves = stage
            .getAnimations()
            .filter((animation) => animation.id === "surface-face");
        for (const animation of moves) {
            animation.pause();
            animation.currentTime = 140;
        }
        const mid = box();
        for (const animation of document.getAnimations()) animation.finish();
        return { moves: moves.length, mid, end: box() };
    });

test("a2ui side: the face glides left at its own size beside a side card, to the badge and back", async (t) => {
    const page = await sidePage(t, SMALL_FACE);
    const face = await stageBox(page);
    assert.deepEqual(face, [240, 150, 480, 300]);
    // Open: its centre would go to the middle of the 432 px left of the
    // card (216), but its left edge stops at the page's: x 240 to 0.
    await a2ui(page, top(ITEMS.slice(0, 3)));
    await rendered(page);
    const open = await glided(page);
    assert.equal(open.moves, 1);
    assert.ok(0 < open.mid[0] && open.mid[0] < 240, `mid ${open.mid}`);
    assert.deepEqual(open.mid.slice(1), face.slice(1));
    assert.deepEqual(open.end, [0, 150, 480, 300]);
    // A card that replaces it on the side leaves the face where it is.
    const next = top(ITEMS.slice(1, 4));
    next.createSurface.surfaceId = "next";
    await a2ui(page, next);
    await rendered(page, 2);
    assert.deepEqual(await glided(page), {
        moves: 0,
        mid: [0, 150, 480, 300],
        end: [0, 150, 480, 300],
    });
    // A whole-screen card: the face glides from beside the card to the badge.
    const full = top(ITEMS.slice(0, 3), "full");
    full.createSurface.surfaceId = "all";
    await a2ui(page, full);
    await rendered(page, 3);
    const badge = await glided(page);
    assert.equal(badge.moves, 1);
    assert.ok(144 < badge.mid[2] && badge.mid[2] < 480, `mid ${badge.mid}`);
    assert.deepEqual(badge.end, [12, 12, 144, 90]);
    // Closed: back to where it was with no card.
    await page.locator(".pack-surface .surface-close").click();
    await page.locator(".pack-surface").waitFor({ state: "detached" });
    const back = await glided(page);
    assert.equal(back.moves, 1);
    assert.ok(144 < back.mid[2] && back.mid[2] < 480, `mid ${back.mid}`);
    assert.deepEqual(back.end, face);
});

test("a2ui side: with reduced motion the face moves at once", async (t) => {
    const page = await sidePage(t, SMALL_FACE);
    await page.emulateMedia({ reducedMotion: "reduce" });
    await a2ui(page, top(ITEMS.slice(0, 3)));
    await rendered(page);
    assert.deepEqual(await glided(page), {
        moves: 0,
        mid: [0, 150, 480, 300],
        end: [0, 150, 480, 300],
    });
});

test("a2ui side: a face drawn in a page-filling picture slides left by its artwork, and back", async (t) => {
    // The default pack's stage fills the page and its picture fills the
    // stage; the face is what is drawn on it: here x 384 to 576 of 960.
    const page = await sidePage(t);
    await page.evaluate(async () => {
        const canvas = Object.assign(document.createElement("canvas"), {
            width: 960,
            height: 600,
        });
        const context = canvas.getContext("2d");
        context.fillStyle = "#ffffff";
        context.fillRect(384, 240, 192, 120);
        const still = document.querySelector(
            ".pack-stage > img:not(.pack-mouth)",
        );
        const loaded = new Promise((resolve) => (still.onload = resolve));
        still.setAttribute("src", canvas.toDataURL());
        await loaded;
        still.hidden = false;
    });
    assert.deepEqual(await stageBox(page), [0, 0, 960, 600]);
    // Its centre (480) goes to the middle of the 432 px left of the card.
    await a2ui(page, top(ITEMS.slice(0, 3)));
    await rendered(page);
    const open = await glided(page);
    assert.equal(open.moves, 1);
    assert.ok(-264 < open.mid[0] && open.mid[0] < 0, `mid ${open.mid}`);
    assert.deepEqual(open.end, [-264, 0, 960, 600]);
    await page.locator(".pack-surface .surface-close").click();
    await page.locator(".pack-surface").waitFor({ state: "detached" });
    const back = await glided(page);
    assert.equal(back.moves, 1);
    assert.deepEqual(back.end, [0, 0, 960, 600]);
});

// After a screen reload the bridge replays the open surface, and it can come
// before the pack's stage is up: with no stage there is no side slot, so it
// takes the whole screen. Once the stage mounts it moves to the side slot,
// without waiting for its next update or a resize.
test("a2ui side: a surface replayed before the pack's stage moves to the side slot once the stage mounts", async (t) => {
    const page = await sidePage(t, SIDE_PACK, 960, true, undefined, true);
    await a2ui(page, top(ITEMS.slice(0, 3)));
    await rendered(page);
    assert.equal(await page.locator(".pack-stage").count(), 0);
    assert.equal(
        await page.locator(".pack-surface").getAttribute("data-placed"),
        "full",
    );
    const missed = await reports(page, "echo.placed");
    assert.deepEqual(
        missed.map(({ placement, slot_miss }) => [placement, slot_miss]),
        [["no_slot", "no_stage"]],
    );
    await page.evaluate(() => window.finishDecode());
    await until(page, () => !!document.querySelector(".pack-stage"));
    const shown = await rested(page);
    assert.equal(shown.placed, "side");
    assert.equal(shown.side, true);
    assert.deepEqual(shown.surface.slice(0, 3), [432, 96, 516]);
    assert.deepEqual(await placements(page), ["no_slot", "side"]);
});

test("a2ui side: full stays whole-screen", async (t) => {
    const page = await sidePage(t);
    await a2ui(page, top(ITEMS.slice(0, 3), "full"));
    await rendered(page);
    assert.deepEqual(await placements(page), ["full"]);
});

// The Echo's dots pack names its card slots at 70%: 276 px of the 960, too
// narrow for a card (no_slot on the device, 2026-12-05). An A2UI side card
// starts at 45% whatever the pack's card slot.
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

test("a2ui side: a pack card slot at 70% still starts the side card at 45%", async (t) => {
    const page = await sidePage(t, SLOT_AT_70);
    await a2ui(page, top(ITEMS.slice(0, 3)));
    await rendered(page);
    assert.deepEqual(await placements(page), ["side"]);
    const shown = await look(page);
    assert.deepEqual(shown.surface.slice(0, 3), [432, 96, 516]);
});

test("a2ui side: with no slot the card takes the whole screen, never nothing, and says why", async (t) => {
    // 500 px wide: from 45% (225) to the gear column's edge (488) is 263 px,
    // narrower than a card.
    const page = await sidePage(t, SIDE_PACK, 500);
    await a2ui(page, top(ITEMS.slice(0, 3)));
    await rendered(page);
    const shown = await rested(page);
    assert.deepEqual(await reports(page, "echo.placed"), [
        {
            placement: "no_slot",
            slot_miss: "narrow",
            area_w: 500,
            area_h: 600,
            left: 225,
            surface_w: shown.surface[2],
            surface_h: shown.surface[3],
        },
    ]);
    assert.equal(shown.placed, "full");
    assert.equal(shown.hidden, false);
    assert.deepEqual(shown.surface.slice(0, 3), [12, 114, 476]);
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

// Every component of the screen's catalogs on the side (owner 2026-12-05):
// a basic component's card is placed on the side at 45%, its parts enter,
// and once they rest every part lies inside the card's content box (or is
// cut by an ellipsis inside it), nothing but the title meets the close
// button, and every control is at least 44 px each way (a tick box or a
// radio through its label). A list with pictures, in any of its shapes,
// scrolls inside its card instead (images.mjs), so its parts need only lie
// within the card's width.
// Gallery, WebVideo and Map take the whole screen.
// One page shows each in turn, as screen_render replaces a surface.
test("a2ui side: every catalog component fits the side card, clear of the close button, with 44 px controls", async (t) => {
    const page = await sidePage(t, SIDE_PACK, 960, true, "maps-key");
    await page.route(EMBED + "/**", embedRoute("playing"));
    await page.route(MAPS + "/**", mapsRoute());
    let open;
    for (const name of [
        ...BASIC_COMPONENTS,
        ...LIST_FIXTURES,
        ...COMPOSED_FIXTURES,
        ...MEDIA_COMPONENTS,
    ]) {
        const message = componentSurface(name);
        const id = message.createSurface.surfaceId;
        if (open) await a2ui(page, { deleteSurface: { surfaceId: open } });
        await a2ui(page, message);
        open = id;
        await until(
            page,
            (id) =>
                window.posts.some(
                    (m) =>
                        m.action?.name === "echo.placed" &&
                        m.action.surfaceId === id,
                ),
            id,
        );
        const scrolls = [...LIST_FIXTURES, ...COMPOSED_FIXTURES].includes(name);
        const seen = await page.evaluate((scrolls) => {
            const surface = document.querySelector(".pack-surface");
            const entering = surface.getAnimations({ subtree: true }).length;
            for (const animation of document.getAnimations())
                animation.finish();
            const box = (node) => {
                const { x, y, width, height } = node.getBoundingClientRect();
                return [x, y, width, height].map(Math.round);
            };
            const style = getComputedStyle(surface);
            const [x, y, width, height] = box(surface);
            const px = (side) =>
                Number.parseFloat(style[`padding${side}`]) +
                Number.parseFloat(style[`border${side}Width`]);
            const content = [
                x + px("Left"),
                y + px("Top"),
                x + width - px("Right"),
                y + height - px("Bottom"),
            ];
            const close = box(surface.querySelector(".surface-close"));
            const meet = (a, b) =>
                a[0] < b[0] + b[2] &&
                b[0] < a[0] + a[2] &&
                a[1] < b[1] + b[3] &&
                b[1] < a[1] + a[3];
            const view = surface.querySelector("a2ui-surface");
            const title = view.querySelector(".a2ui-text-h3");
            const outside = [];
            const covered = [];
            const small = [];
            for (const node of view.querySelectorAll("*")) {
                if (!node.getClientRects().length) continue;
                const at = box(node);
                if (!at[2] || !at[3]) continue;
                const label = `${node.tagName.toLowerCase()}.${node.className}`;
                // An ellipsis or a clip inside the card holds what it cuts.
                let clipped = false;
                for (
                    let up = node.parentElement;
                    up !== view;
                    up = up.parentElement
                )
                    if (getComputedStyle(up).overflowX !== "visible")
                        clipped = true;
                if (
                    !clipped &&
                    (at[0] < content[0] - 1 ||
                        at[0] + at[2] > content[2] + 1 ||
                        (!scrolls &&
                            (at[1] < content[1] - 1 ||
                                at[1] + at[3] > content[3] + 1)))
                )
                    outside.push(label);
                const leaf =
                    !node.children.length ||
                    /^(BUTTON|INPUT|TEXTAREA|IMG|VIDEO|AUDIO|IFRAME)$/.test(
                        node.tagName,
                    );
                if (leaf && !title?.contains(node) && meet(at, close))
                    covered.push(label);
                if (!/^(BUTTON|INPUT|TEXTAREA|AUDIO)$/.test(node.tagName))
                    continue;
                const target = /^(checkbox|radio)$/.test(node.type)
                    ? box(node.closest("label"))
                    : at;
                if (target[2] < 44 || target[3] < 44) small.push(label);
            }
            // Words cut short with "…": one long part of a Row at most.
            const cut = [...view.querySelectorAll(".a2ui-text")].filter(
                (node) => node.scrollWidth > node.clientWidth + 1,
            ).length;
            return {
                placed: surface.dataset.placed,
                left: x,
                width,
                entering,
                fits: view.scrollHeight <= view.clientHeight + 1,
                outside,
                covered,
                small,
                cut,
                icons: [...view.querySelectorAll("echo-icon")].map(
                    (icon) => icon.querySelectorAll("svg path").length,
                ),
                // What the card says: never an icon's name, never a native
                // "mm/dd/yyyy".
                words: view.innerText,
            };
        }, scrolls);
        if (MEDIA_COMPONENTS.includes(name)) {
            assert.equal(seen.placed, "full", name);
            continue;
        }
        assert.deepEqual(
            {
                placed: seen.placed,
                left: seen.left,
                width: seen.width,
                fits: seen.fits,
                outside: seen.outside,
                covered: seen.covered,
                small: seen.small,
            },
            {
                placed: "side",
                left: 432,
                width: 516,
                fits: scrolls ? seen.fits : true,
                outside: [],
                covered: [],
                small: [],
            },
            name,
        );
        assert.ok(seen.entering > 0, `${name}: its parts enter`);
        assert.ok(seen.cut <= 1, `${name}: ${seen.cut} parts cut short`);
        assert.doesNotMatch(seen.words, /calendar_today|mm\/dd|--:--/, name);
        if (name === "Icon") assert.deepEqual(seen.icons, [1, 1, 0]);
        if (name === "DateTimeInput")
            assert.match(seen.words, /Pick a date\s+Pick a time/);
    }
});

// ChatGPT's sign-in (owner 2026-12-07) is a side card of the page's own, laid
// as an A2UI side card is: first its prompt, then its code.
const RELINK = {
    state: "open_ai_relink",
    message: "Sign in to ChatGPT.",
    starting: false,
    muted: false,
};
const SIGNIN = {
    state: "open_ai_signin",
    attempt_id: "attempt-1",
    user_code: "DEMO-CODE",
    verification_uri: "https://example.invalid/verify",
    expires_at_unix: 1_800_000_300,
    muted: false,
};
const signinCard = (page) =>
    page.evaluate(() => {
        const box = (node) => {
            const { x, y, width, height } = node.getBoundingClientRect();
            return [x, y, width, height].map(Math.round);
        };
        const card = document.querySelector(".signin-card");
        return {
            card: box(card),
            gear: box(document.querySelector(".corner-control")),
            clock: getComputedStyle(document.querySelector(".pack-clock"))
                .visibility,
        };
    });

test("a2ui side: ChatGPT's sign-in card takes the side slot, the face glides beside it, stays as the prompt becomes the code, and glides back", async (t) => {
    const page = await sidePage(t, SMALL_FACE);
    const face = await stageBox(page);
    await send(page, 1, RELINK);
    await page.locator("[data-ui-state=open_ai_relink]").waitFor();
    const open = await glided(page);
    assert.equal(open.moves, 1);
    assert.deepEqual(open.end, [0, 150, 480, 300]);
    const prompt = await signinCard(page);
    assert.deepEqual(prompt.card.slice(0, 3), [432, 96, 516]);
    assert.equal(meet(prompt.card, prompt.gear), false);
    await send(page, 2, SIGNIN);
    await page.locator("[data-ui-state=open_ai_signin]").waitFor();
    assert.deepEqual(await glided(page), {
        moves: 0,
        mid: [0, 150, 480, 300],
        end: [0, 150, 480, 300],
    });
    // The card keeps clear of the gear; the clock it meets steps aside, as
    // under any side card, and is back when the card goes.
    const code = await signinCard(page);
    assert.deepEqual(code.card, [432, 96, 516, 492]);
    assert.equal(meet(code.card, code.gear), false);
    assert.equal(code.clock, "hidden");
    await send(page, 3, { state: "ready", message: "Ready" });
    await page.locator("[data-ui-state=ready]").waitFor();
    const back = await glided(page);
    assert.equal(back.moves, 1);
    assert.deepEqual(back.end, face);
    assert.equal(await page.locator(".signin-card").count(), 0);
    assert.equal(
        await page
            .locator(".pack-clock")
            .evaluate((node) => getComputedStyle(node).visibility),
        "visible",
    );
});

test("a2ui side: an open side surface steps aside for ChatGPT's sign-in card and comes back after it", async (t) => {
    const page = await sidePage(t, SMALL_FACE);
    await a2ui(page, top(ITEMS.slice(0, 3)));
    await rendered(page);
    await glided(page);
    await send(page, 1, RELINK);
    await page.locator("[data-ui-state=open_ai_relink]").waitFor();
    assert.equal((await rested(page)).hidden, true);
    assert.deepEqual((await glided(page)).end, [0, 150, 480, 300]);
    assert.deepEqual((await signinCard(page)).card.slice(0, 3), [432, 96, 516]);
    // A surface that opens under the sign-in waits; the face stays.
    const next = top(ITEMS.slice(1, 4));
    next.createSurface.surfaceId = "next";
    await a2ui(page, next);
    await rendered(page, 2);
    assert.equal((await rested(page)).hidden, true);
    assert.deepEqual((await glided(page)).end, [0, 150, 480, 300]);
    await send(page, 2, { state: "ready", message: "Ready" });
    await page.locator("[data-ui-state=ready]").waitFor();
    const back = await rested(page);
    assert.equal(back.hidden, false);
    assert.equal(back.placed, "side");
    assert.equal(back.side, true);
    assert.deepEqual(back.stage, [0, 150, 480, 300]);
});
