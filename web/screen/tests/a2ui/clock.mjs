// An open surface hides the clock and the date (owner 2026-12-04): the pack's
// clock and date, or the page's own clock when no pack is active, step aside
// while a surface is open and the surface takes their space. They come back at once, with the current time, when
// the surface closes. The page's clock is paused: time moves only here.
import { test } from "node:test";
import assert from "node:assert/strict";
import { send } from "../packs/fixture.mjs";
import { a2ui, open, until } from "./fixture.mjs";

const BASIC = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";
const note = {
    createSurface: {
        surfaceId: "note",
        catalogId: BASIC,
        // The whole screen; a side card hides them only when it meets them
        // (./side.mjs).
        metadata: { extensions: { echo_placement: "full" } },
        components: [{ id: "root", component: "Text", text: "A short note" }],
    },
};

/** Each selector's computed visibility, text and box, and the open surface's
 *  box and text colour. */
const look = (page, selectors) =>
    page.evaluate((selectors) => {
        const box = (node) => {
            if (!node) return null;
            const { x, y, width, height } = node.getBoundingClientRect();
            return { x, y, width, height };
        };
        const surface = document.querySelector(".pack-surface");
        return {
            parts: selectors.map((selector) => {
                const node = document.querySelector(selector);
                return [
                    getComputedStyle(node).visibility,
                    node.textContent.trim(),
                ];
            }),
            boxes: selectors.map((selector) =>
                box(document.querySelector(selector)),
            ),
            surface: box(surface),
            text: surface?.style.getPropertyValue("--a2ui-color-on-background"),
        };
    }, selectors);

const meets = (a, b) =>
    a.x < b.x + b.width &&
    b.x < a.x + a.width &&
    a.y < b.y + b.height &&
    b.y < a.y + a.height;

async function rendered(page) {
    await until(page, () =>
        window.posts.some((m) => m.action?.name === "echo.rendered"),
    );
}

async function close(page) {
    await page.getByRole("button", { name: "Close" }).click();
    await page.locator(".pack-surface").waitFor({ state: "detached" });
}

test("a2ui clock: a pack's clock and date hide while a surface is open and come back current", async (t) => {
    const page = await open(t);
    await page.locator(".pack-clock").waitFor();
    const parts = [".pack-clock", ".pack-date"];
    const rest = await look(page, parts);
    assert.deepEqual(rest.parts, [
        ["visible", "12:00 AM"],
        ["visible", "1/1/1970"],
    ]);
    const colour = await page.evaluate(
        () => getComputedStyle(document.querySelector(".pack-clock")).color,
    );
    await a2ui(page, note);
    await rendered(page);
    const shown = await look(page, parts);
    assert.deepEqual(
        shown.parts.map(([visibility]) => visibility),
        ["hidden", "hidden"],
    );
    // The sample pack's clock and date sit top left, under the badge: the
    // surface starts right under the badge, over their place.
    assert.deepEqual([shown.surface.x, shown.surface.y], [12, 114]);
    assert.deepEqual(
        rest.boxes.map((box) => meets(box, shown.surface)),
        [true, true],
    );
    // The surface still wears the clock's colour.
    assert.equal(shown.text, colour);
    // Two minutes pass while the surface is open.
    await page.clock.runFor(120_000);
    await close(page);
    assert.deepEqual((await look(page, parts)).parts, [
        ["visible", "12:02 AM"],
        ["visible", "1/1/1970"],
    ]);
});

test("a2ui clock: the page's own clock hides while a surface is open when no pack is active", async (t) => {
    const page = await open(t);
    await page.locator(".screen-pack").waitFor();
    await page.evaluate(() => {
        window.packActive = null;
        window.packRevision = 1;
        window.streams[0].dispatchEvent(
            new MessageEvent("screen-pack-reload", {
                data: JSON.stringify({ version: 1, revision: 1 }),
            }),
        );
    });
    await page.waitForFunction(() => !document.querySelector(".screen-pack"));
    await send(page, 1, { state: "ready", message: "Ready" });
    await page.locator(".home-clock").waitFor();
    const parts = [".home-clock"];
    const rest = await look(page, parts);
    assert.deepEqual(rest.parts, [["visible", "12:00 AM1/1/1970"]]);
    await a2ui(page, note);
    await rendered(page);
    const shown = await look(page, parts);
    assert.equal(shown.parts[0][0], "hidden");
    // The clock held the bottom edge; the surface stops above the captions
    // band there (106 px from the bottom while captions are on), and the
    // clock still steps aside.
    assert.equal(
        shown.surface.y + shown.surface.height,
        page.viewportSize().height - 106,
    );
    await page.clock.runFor(120_000);
    await close(page);
    assert.deepEqual((await look(page, parts)).parts, [
        ["visible", "12:02 AM1/1/1970"],
    ]);
});
