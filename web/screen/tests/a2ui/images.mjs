// Pictures in A2UI lists (owner 2026-12-05, "Up next"; design
// 2026-12-02-a2ui-screen.md, 4.3): an item that pairs one Image with words,
// whatever its shape (a Row or a Column, in a Card, a Button or a List's
// template), draws as one row: the picture a 288x162 thumbnail at the left,
// the words on its right, on the side and the whole screen. A side card with
// two or more such items takes the right column's whole height and scrolls
// inside, its title row fixed; a picture that fails keeps its box, an item
// with no picture has no box and no gap, and a data-model update brings new
// pictures in like any other row. `echo.rendered` says what the surface is
// made of, never a value. A check-mark Icon draws nothing and takes no room.
// Pictures are data: URLs; the clock is paused, so nothing waits on time.
import { test } from "node:test";
import assert from "node:assert/strict";
import { a2ui, until } from "./catalog.mjs";
import { rendered, sidePage } from "./side.mjs";
import {
    BASIC,
    COMPOSED_FIXTURES,
    PLACES,
    SIX,
    TEMPLATED,
    componentSurface,
} from "../render-snapshots/fixtures/components.mjs";

/** Waits until every picture on the surface has loaded or failed. */
const settled = (page) =>
    until(page, () =>
        [...document.querySelectorAll(".pack-surface img")].every(
            (img) =>
                !img.getAttribute("src") ||
                (img.complete &&
                    (img.naturalWidth > 0 || img.hasAttribute("data-broken"))),
        ),
    );

/** Each shown picture's box and state, and each row's layout around it. */
const pictures = (page) =>
    page.evaluate(() => {
        for (const animation of document.getAnimations()) animation.finish();
        const box = (node) => {
            const { x, y, width, height } = node.getBoundingClientRect();
            return [x, y, width, height].map(Math.round);
        };
        const surface = document.querySelector(".pack-surface");
        const shown = [...surface.querySelectorAll("a2ui-image")].filter(
            (image) => image.getClientRects().length,
        );
        return {
            placed: surface.dataset.placed,
            images: shown.map((image) => {
                const img = image.querySelector("img");
                return {
                    size: box(image).slice(2),
                    broken: img.hasAttribute("data-broken"),
                    visible: getComputedStyle(img).visibility === "visible",
                };
            }),
            rows: [...surface.querySelectorAll("a2ui-basic-row")].map((row) => {
                const [x, , , height] = box(row);
                const first = [...row.children].find(
                    (child) => child.getClientRects().length,
                );
                // The first part starts at the row's start.
                return { height, start: box(first)[0] - x };
            }),
            buttons: [...surface.querySelectorAll(".a2ui-button")].map(
                (button) => box(button)[2],
            ),
            width: box(surface.querySelector("a2ui-surface"))[2],
        };
    });

const THUMB = { size: [288, 162], broken: false, visible: true };
const FAILED = { size: [288, 162], broken: true, visible: false };
const LIST = "List with thumbnails";
const PICKS = "Picks with pictures";
const SIX_PICKS = "Six picks with pictures";
const TEMPLATE = "Templated list with pictures";

test("a2ui images: pictures in lists are fixed 16:9 thumbnails, side and full; a failed one keeps its box, a missing one leaves no gap", async (t) => {
    const page = await sidePage(t);
    let open;
    const show = async (name, placement) => {
        const message = componentSurface(name, placement);
        if (open) await a2ui(page, { deleteSurface: { surfaceId: open } });
        open = message.createSurface.surfaceId;
        await a2ui(page, message);
        await until(
            page,
            (id) =>
                document.querySelector(".pack-surface")?.dataset.surfaceId ===
                    id &&
                window.posts.some(
                    (m) =>
                        m.action?.name === "echo.placed" &&
                        m.action.surfaceId === id,
                ),
            open,
        );
        await settled(page);
        return pictures(page);
    };
    for (const placement of ["side", "full"]) {
        const seen = await show(LIST, placement);
        assert.equal(seen.placed, placement, LIST);
        assert.deepEqual(seen.images, [THUMB, THUMB, FAILED], LIST);
        for (const row of seen.rows) {
            assert.equal(row.height, 162, `${LIST} ${placement}`);
            assert.equal(row.start, 0);
        }
    }
    const pick = await show(PICKS, "side");
    assert.equal(pick.placed, "side");
    assert.deepEqual(pick.images, [THUMB, THUMB, FAILED]);
    assert.ok(pick.rows.every((row) => row.height === 162));
    // A pick runs across the card.
    assert.deepEqual(pick.buttons, Array(3).fill(pick.width));
    const tiles = await show(TEMPLATE, "side");
    assert.equal(tiles.placed, "side");
    // Three items, the last with no picture: its row starts with its words.
    assert.deepEqual(tiles.images, [THUMB, FAILED]);
    assert.deepEqual(
        tiles.rows.map((row) => row.start),
        [0, 0, 0],
    );
});

test("a2ui images: a data-model update brings new pictured rows in, and takes them out", async (t) => {
    const page = await sidePage(t);
    const message = componentSurface(TEMPLATE);
    const id = message.createSurface.surfaceId;
    message.createSurface.dataModel.items = PLACES.slice(0, 1);
    await a2ui(page, message);
    await rendered(page);
    await settled(page);
    assert.deepEqual((await pictures(page)).images, [THUMB]);
    await a2ui(page, {
        updateDataModel: {
            surfaceId: id,
            path: "/items",
            value: PLACES.slice(0, 2),
        },
    });
    // The new tile enters like any other list change.
    await until(page, () => {
        const tiles = document.querySelectorAll(".pack-surface a2ui-card");
        return tiles.length === 2 && tiles[1].getAnimations().length > 0;
    });
    await settled(page);
    assert.deepEqual((await pictures(page)).images, [THUMB, THUMB]);
    await a2ui(page, {
        updateDataModel: {
            surfaceId: id,
            path: "/items",
            value: PLACES.slice(1, 2),
        },
    });
    await until(
        page,
        () => document.querySelectorAll(".pack-surface a2ui-card").length === 1,
    );
    await settled(page);
    const left = await pictures(page);
    assert.deepEqual(left.images, [THUMB]);
    assert.equal(
        await page.locator(".pack-surface img").getAttribute("src"),
        PLACES[1].image,
    );
});

test("a2ui images: a check-mark Icon draws no glyph and leaves no gap", async (t) => {
    const page = await sidePage(t);
    const CIRCLE =
        "M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm-2 15l-5-5 1.41-1.41L10 14.17l7.59-7.59L19 8l-8 8z";
    // The catalog's one check name, and check outlines as an svgPath.
    const names = [
        "check",
        { svgPath: CIRCLE },
        { svgPath: "M9 16.17L4.83 12l-1.42 1.41L9 19 21 7l-1.41-1.41z" },
    ];
    const components = [
        {
            id: "root",
            component: "Column",
            children: names.map((_, i) => `r${i}`),
        },
        ...names.flatMap((name, i) => [
            { id: `r${i}`, component: "Row", children: [`i${i}`, `t${i}`] },
            { id: `i${i}`, component: "Icon", name },
            { id: `t${i}`, component: "Text", text: `Item ${i + 1}` },
        ]),
    ];
    await a2ui(page, {
        createSurface: {
            surfaceId: "checks",
            catalogId: BASIC,
            metadata: { extensions: { echo_placement: "side" } },
            components,
        },
    });
    await rendered(page);
    const seen = await page.evaluate(() =>
        [...document.querySelectorAll(".pack-surface a2ui-basic-row")].map(
            (row) => {
                const icon = row.querySelector("echo-icon");
                const words = row.querySelector(".a2ui-text");
                return {
                    glyphs: icon.querySelectorAll("svg, path, span").length,
                    boxes: icon.getClientRects().length,
                    start: Math.round(
                        words.getBoundingClientRect().x -
                            row.getBoundingClientRect().x,
                    ),
                };
            },
        ),
    );
    assert.deepEqual(seen, Array(3).fill({ glyphs: 0, boxes: 0, start: 0 }));
});

test("a2ui images: a templated list bound with A2UI 1.0 `path` draws its words and pictures", async (t) => {
    const page = await sidePage(t);
    await a2ui(page, componentSurface(TEMPLATE));
    await rendered(page);
    await settled(page);
    const words = await page.locator(".pack-surface a2ui-card").allInnerTexts();
    assert.deepEqual(
        words.map((line) => line.replace(/\s+/g, " ").trim()),
        TEMPLATED.map((place) => `${place.name} ${place.detail}`),
    );
    assert.deepEqual(
        await page
            .locator(".pack-surface a2ui-card img[src]")
            .evaluateAll((all) => all.map((img) => img.getAttribute("src"))),
        TEMPLATED.slice(0, 2).map((place) => place.image),
    );
});

test("a2ui images: an Icon name the catalog lacks draws nothing, the rest of the card draws, and the page counts it", async (t) => {
    const page = await sidePage(t);
    const names = ["checkCircle", "notAnIcon", "mail"];
    await a2ui(page, {
        createSurface: {
            surfaceId: "icons",
            catalogId: BASIC,
            metadata: { extensions: { echo_placement: "side" } },
            components: [
                {
                    id: "root",
                    component: "Column",
                    children: names.map((_, i) => `r${i}`),
                },
                ...names.flatMap((name, i) => [
                    {
                        id: `r${i}`,
                        component: "Row",
                        children: [`i${i}`, `t${i}`],
                    },
                    { id: `i${i}`, component: "Icon", name },
                    { id: `t${i}`, component: "Text", text: `Item ${i + 1}` },
                ]),
            ],
        },
    });
    await rendered(page);
    const seen = await page.evaluate(() => ({
        errors: window.posts.filter((m) => m.error).length,
        dropped: document.querySelector(".pack-surface").dataset.droppedIcons,
        glyphs: [...document.querySelectorAll(".pack-surface echo-icon")].map(
            (icon) => icon.querySelectorAll("path").length,
        ),
        starts: [
            ...document.querySelectorAll(".pack-surface a2ui-basic-row"),
        ].map((row) =>
            Math.round(
                row.querySelector(".a2ui-text").getBoundingClientRect().x -
                    row.getBoundingClientRect().x,
            ),
        ),
    }));
    assert.equal(seen.errors, 0);
    assert.equal(seen.dropped, "2");
    assert.deepEqual(seen.glyphs, [0, 0, 1]);
    assert.deepEqual(seen.starts.slice(0, 2), [0, 0]);
    assert.ok(seen.starts[2] > 0, "the mail icon keeps its place");
});

/** Each item drawn as a picture beside words: the picture's size, whether
 *  every word lies right of it, and how far below its top the words start. */
const picked = (page) =>
    page.evaluate(() => {
        for (const animation of document.getAnimations()) animation.finish();
        return [...document.querySelectorAll(".pack-surface [data-pick]")].map(
            (item) => {
                const picture = item
                    .querySelector("a2ui-image")
                    .getBoundingClientRect();
                const words = [...item.querySelectorAll(".a2ui-text")].map(
                    (text) => text.getBoundingClientRect(),
                );
                return {
                    size: [picture.width, picture.height].map(Math.round),
                    right: words.every((at) => at.left >= picture.right + 11),
                    below: Math.round(words[0].top - picture.top),
                };
            },
        );
    });

// As the model shaped them on the Echo (a Column of an Image and one long
// Text, a Card's Column with a header Image, a Row with the words first),
// and by Image variant: an icon or an avatar is no thumbnail.
const MARKED = {
    "Columns with pictures": 3,
    "Cards with pictures": 3,
    "Rows with one text": 3,
    "Pictures by variant": 4,
};

test("a2ui images: any shape of an item with a picture draws as one row, the picture 288x162 at the left and the words on its right", async (t) => {
    const page = await sidePage(t);
    for (const [index, name] of COMPOSED_FIXTURES.entries()) {
        const message = componentSurface(name);
        await a2ui(page, message);
        await rendered(page, index + 1);
        await settled(page);
        const rows = await picked(page);
        assert.equal(rows.length, MARKED[name], name);
        for (const row of rows)
            assert.deepEqual(
                row,
                { size: [288, 162], right: true, below: row.below },
                name,
            );
        assert.ok(
            rows.every((row) => row.below >= 0 && row.below <= 4),
            `${name}: the words start at the picture's top`,
        );
        const id = message.createSurface.surfaceId;
        await a2ui(page, { deleteSurface: { surfaceId: id } });
    }
});

test("a2ui images: echo.rendered says what the surface is made of, never a value", async (t) => {
    const page = await sidePage(t);
    await a2ui(page, componentSurface("Columns with pictures"));
    await rendered(page);
    const shape = await page.evaluate(
        () =>
            window.posts.find((m) => m.action?.name === "echo.rendered").action
                .context,
    );
    assert.deepEqual(shape, {
        types: { Column: 4, Image: 3, Text: 4 },
        tree: "Column(Text,Column(Image,Text)x3)",
        images: 3,
        picture_rows: 3,
        dropped_icons: 0,
    });
    assert.doesNotMatch(JSON.stringify(shape), /Noodle|example|data:|http/);
});

/** The open card's box, the clock's, and whether the card scrolls. */
const column = (page) =>
    page.evaluate(() => {
        for (const animation of document.getAnimations()) animation.finish();
        const box = (node) => {
            if (!node?.getClientRects().length) return null;
            const { x, y, width, height } = node.getBoundingClientRect();
            return [x, y, width, height].map(Math.round);
        };
        const surface = document.querySelector(".pack-surface");
        const view = surface.querySelector("a2ui-surface");
        return {
            placed: surface.dataset.placed,
            card: box(surface),
            clock: box(document.querySelector(".pack-clock")),
            more: surface.hasAttribute("data-more"),
            scrolls: view.scrollHeight > view.clientHeight + 1,
            overflow: getComputedStyle(view).overflowY,
            // The captions strip lies over the card (z 3) while it is open.
            captions: getComputedStyle(document.querySelector(".caption-strip"))
                .zIndex,
        };
    });

test("a2ui images: a side list with pictures takes the right column's whole height, above a shown clock, to the bottom with none; captions lie over it", async (t) => {
    const page = await sidePage(t);
    await a2ui(page, componentSurface(PICKS));
    await rendered(page);
    const shown = await column(page);
    assert.equal(shown.placed, "side");
    // From under the gear's row down to a GAP above the clock, which stays.
    assert.deepEqual(shown.card.slice(0, 3), [432, 96, 516]);
    assert.equal(shown.card[1] + shown.card[3], shown.clock[1] - 12);
    await a2ui(page, { deleteSurface: { surfaceId: "picks-with-pictures" } });
    await page.evaluate(() =>
        document
            .querySelector(".pack-clock")
            .parentElement.classList.add("clock-off"),
    );
    await a2ui(page, componentSurface(PICKS));
    await rendered(page, 2);
    const hidden = await column(page);
    assert.equal(hidden.clock, null);
    // Captions are on: the card still runs to a GAP above the bottom.
    assert.deepEqual(hidden.card, [432, 96, 516, 600 - 12 - 96]);
    // Three 162 px picks are taller than the card: it scrolls.
    assert.deepEqual(
        [hidden.more, hidden.scrolls, hidden.captions],
        [true, true, "4"],
    );
    // A Column of an Image and a Text reaches the bottom the same way.
    await a2ui(page, { deleteSurface: { surfaceId: "picks-with-pictures" } });
    await a2ui(page, componentSurface("Columns with pictures"));
    await rendered(page, 3);
    assert.deepEqual((await column(page)).card, hidden.card);
});

test("a2ui images: six picks stay on the side and scroll inside the card, the title row fixed, the last pick reachable, the foot fading while more is below", async (t) => {
    const page = await sidePage(t);
    await a2ui(page, componentSurface(SIX_PICKS));
    await rendered(page);
    await settled(page);
    const before = await column(page);
    assert.equal(before.placed, "side");
    assert.deepEqual(before.card.slice(0, 3), [432, 96, 516]);
    assert.deepEqual(
        [before.scrolls, before.more, before.overflow],
        [true, true, "auto"],
    );
    assert.equal((await pictures(page)).images.length, SIX.length);
    const ends = () =>
        page.evaluate(() => {
            const surface = document.querySelector(".pack-surface");
            const view = surface.querySelector("a2ui-surface");
            const top = (node) => Math.round(node.getBoundingClientRect().top);
            const picks = view.querySelectorAll(".a2ui-button");
            const last = picks[picks.length - 1].getBoundingClientRect();
            const port = view.getBoundingClientRect();
            return {
                title: top(view.querySelector(".a2ui-text-h3")),
                view: top(view),
                last: last.top >= port.top && last.bottom <= port.bottom + 1,
                more: surface.hasAttribute("data-more"),
            };
        });
    const top = await ends(page);
    assert.equal(top.title, top.view);
    assert.equal(top.last, false);
    await page.evaluate(() => {
        const view = document.querySelector(".pack-surface a2ui-surface");
        view.scrollTop = view.scrollHeight;
    });
    await until(
        page,
        () => !document.querySelector(".pack-surface[data-more]"),
    );
    const end = await ends(page);
    // The title row stays where it was; the last pick is in full view.
    assert.deepEqual(end, { ...top, last: true, more: false });
});
