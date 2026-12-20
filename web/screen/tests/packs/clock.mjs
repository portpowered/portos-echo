// The clock and date can be turned off in Settings for recordings (owner
// 2026-12-04): the bridge marks every frame, and the page then shows neither
// the pack's clock and date nor its own clock, in any state. Turned back on,
// they show the current time at once. The page's clock is paused.
import { test } from "node:test";
import assert from "node:assert/strict";
import { emit } from "../browser.mjs";
import { packPage } from "./fixture.mjs";

const ready = '{"state":"ready","message":"Ready"}';
const frame = (seq, state, hidden) =>
    `{"seq":${seq},"state":${state}${hidden ? ',"hide_clock":true' : ""}}`;

/** Each selector's computed display and text. */
const parts = (page, selectors) =>
    page.evaluate(
        (selectors) =>
            selectors.map((selector) => {
                const node = document.querySelector(selector);
                if (!node) return null;
                return [getComputedStyle(node).display, node.textContent];
            }),
        selectors,
    );

test("clock setting: a pack's clock and date stay off in every state until turned back on", async (t) => {
    const page = await packPage(t);
    await page.locator(".pack-clock").waitFor();
    const selectors = [".pack-clock", ".pack-date"];
    await emit(page, frame(1, ready, false));
    assert.deepEqual(await parts(page, selectors), [
        ["block", "12:00 AM"],
        ["block", "1/1/1970"],
    ]);
    await emit(page, frame(2, ready, true));
    assert.deepEqual(
        (await parts(page, selectors)).map(([display]) => display),
        ["none", "none"],
    );
    await emit(page, frame(3, '{"state":"listening"}', true));
    await emit(page, frame(4, '{"state":"speaking"}', true));
    assert.deepEqual(
        (await parts(page, selectors)).map(([display]) => display),
        ["none", "none"],
    );
    await page.clock.runFor(120_000);
    await emit(page, frame(5, ready, false));
    assert.deepEqual(await parts(page, selectors), [
        ["block", "12:02 AM"],
        ["block", "1/1/1970"],
    ]);
});

test("clock setting: the page's own clock stays off when no pack is active", async (t) => {
    const page = await packPage(t);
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
    await emit(page, frame(1, ready, true));
    await page.locator(".home-clock").waitFor({ state: "attached" });
    assert.deepEqual(await parts(page, [".home-clock"]), [
        ["none", "12:00 AM1/1/1970"],
    ]);
    await page.clock.runFor(120_000);
    await emit(page, frame(2, ready, false));
    assert.deepEqual(await parts(page, [".home-clock"]), [
        ["block", "12:02 AM1/1/1970"],
    ]);
});

// A pack whose layout places no clock or date (a VRM pack has no layout at
// all) shows them in the bottom right corner, on the gear's right edge: the
// time over the date, both clear of the face on the left. That holds on the
// Show 5 (960x480) and the Show 8 (1280x800) and as the time changes.
test("pack clock: with no clock or date slot they sit in the bottom right", async (t) => {
    const page = await packPage(t, {
        format: 1,
        name: "sample",
        version: "1.0.0",
        character: { rest: "rest.png" },
    });
    await page.locator(".pack-clock").waitFor();
    await emit(page, frame(1, ready, false));
    const corner = () =>
        page.evaluate(() =>
            [".pack-clock", ".pack-date"].map((selector) => {
                const node = document.querySelector(selector);
                const box = node.getBoundingClientRect();
                return [
                    node.textContent,
                    Math.round(innerWidth - box.right),
                    Math.round(innerHeight - box.bottom),
                    Math.round(box.height),
                    box.left > innerWidth / 2,
                ];
            }),
        );
    for (const [width, height] of [
        [960, 480],
        [1280, 800],
    ]) {
        await page.setViewportSize({ width, height });
        const [clock, date] = await corner();
        // Text, right gap, bottom gap, height, wholly in the right half.
        assert.deepEqual(date, ["1/1/1970", 12, 12, date[3], true]);
        assert.deepEqual(clock, ["12:00 AM", 12, 12 + date[3], clock[3], true]);
    }
    await page.clock.runFor(60_000);
    const [clock, date] = await corner();
    assert.deepEqual(clock.slice(0, 3), ["12:01 AM", 12, 12 + date[3]]);
});
