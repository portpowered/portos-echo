// Pictures in A2UI lists (owner 2026-12-05; design 2026-12-02-a2ui-screen.md,
// 4.3): an Image the surface has, in a Row, a Button or a templated Card, is a
// thumbnail in a fixed box, on the side and the whole screen; a picture that
// fails keeps its box, an item with no picture has no box and no gap, and a
// data-model update brings new pictures in like any other row. A check-mark
// Icon draws nothing and takes no room. Pictures are data: URLs; the clock is
// paused, so nothing waits on time.
import { test } from "node:test";
import assert from "node:assert/strict";
import { a2ui, until } from "./catalog.mjs";
import { rendered, sidePage } from "./side.mjs";
import {
    BASIC,
    LIST_FIXTURES,
    PLACES,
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
                const [x, y, , height] = box(row);
                const first = [...row.children].find(
                    (child) => child.getClientRects().length,
                );
                const [fx, fy, , fh] = box(first);
                return {
                    height,
                    // The first part starts at the row's start and sits centred.
                    start: fx - x,
                    centred: Math.abs(fy + fh / 2 - (y + height / 2)) <= 1,
                };
            }),
            buttons: [...surface.querySelectorAll(".a2ui-button")].map(
                (button) => box(button)[2],
            ),
            width: box(surface.querySelector("a2ui-surface"))[2],
        };
    });

const THUMB = { size: [96, 96], broken: false, visible: true };
const FAILED = { size: [96, 96], broken: true, visible: false };

test("a2ui images: pictures in lists are fixed 96 px thumbnails, side and full; a failed one keeps its box, a missing one leaves no gap", async (t) => {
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
    const [list, picks, templated] = LIST_FIXTURES;
    for (const placement of ["side", "full"]) {
        const seen = await show(list, placement);
        assert.equal(seen.placed, placement, list);
        assert.deepEqual(seen.images, [THUMB, THUMB, FAILED], list);
        for (const row of seen.rows) {
            assert.ok(row.height >= 96 && row.centred, `${list} ${placement}`);
            assert.equal(row.start, 0);
        }
    }
    const pick = await show(picks, "side");
    assert.equal(pick.placed, "side");
    assert.deepEqual(pick.images, [THUMB, THUMB, FAILED]);
    assert.ok(pick.rows.every((row) => row.centred && row.height >= 44));
    // A pick runs across the card.
    assert.deepEqual(pick.buttons, Array(3).fill(pick.width));
    const tiles = await show(templated, "side");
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
    const message = componentSurface(LIST_FIXTURES[2]);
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
    await a2ui(page, componentSurface(LIST_FIXTURES[2]));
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

test("a2ui images: an Image in a card's Column is its header, across the card, 180 px tall on the side and 220 px on the whole screen", async (t) => {
    const page = await sidePage(t);
    const card = (placement) => ({
        createSurface: {
            surfaceId: placement,
            catalogId: BASIC,
            metadata: { extensions: { echo_placement: placement } },
            components: [
                { id: "root", component: "List", children: ["card"] },
                { id: "card", component: "Card", child: "column" },
                {
                    id: "column",
                    component: "Column",
                    children: ["image", "name"],
                },
                { id: "image", component: "Image", url: PLACES[0].image },
                { id: "name", component: "Text", text: PLACES[0].name },
            ],
        },
    });
    const header = () =>
        page.evaluate(() => {
            for (const animation of document.getAnimations())
                animation.finish();
            const image = document.querySelector(".pack-surface a2ui-image");
            const column = image.parentElement.getBoundingClientRect();
            const box = image.getBoundingClientRect();
            return {
                across: Math.round(box.width) === Math.round(column.width),
                height: Math.round(box.height),
                corners: getComputedStyle(image).borderRadius,
            };
        });
    await a2ui(page, card("side"));
    await rendered(page);
    assert.deepEqual(await header(), {
        across: true,
        height: 180,
        corners: "10px 10px 0px 0px",
    });
    await a2ui(page, { deleteSurface: { surfaceId: "side" } });
    await a2ui(page, card("full"));
    await rendered(page, 2);
    assert.deepEqual(await header(), {
        across: true,
        height: 220,
        corners: "10px 10px 0px 0px",
    });
});
