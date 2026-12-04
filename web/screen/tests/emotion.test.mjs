import { test } from "node:test";
import assert from "node:assert/strict";
import { pageFor, emit, bounds, calls } from "./browser.mjs";
import { snapshot } from "./support/snapshot.mjs";
import { states, frame } from "./fixtures.mjs";

// Owner, 2026-12-04: an emote is never a text face. Without a pack clip the
// screen keeps the face it showed, and the emotion's name and frames never
// reach the page as text.
test("F12 F18: Emotion draws no text, runs no timer; a tap dismisses it and awaits the replacement", async (t) => {
    const page = await pageFor(t);
    await emit(page, frame(1, states[9]));
    const section = page.locator("[data-ui-state=emotion]");
    assert.equal(await section.count(), 1);
    assert.equal((await section.innerText()).trim(), "");
    assert.equal(await page.locator("section h1, section p").count(), 0);
    assert.equal(await page.evaluate(() => window.timers.size), 0);
    await snapshot(page, "emotion");
    await bounds(page);
    await page.getByRole("button", { name: "Dismiss" }).click();
    assert.equal((await calls(page))[0].body, '{"action":"dismiss"}');
    assert.equal(await section.count(), 1);
    await emit(page, frame(2));
    assert.equal(await page.locator("[data-ui-state=ready]").count(), 1);
});

test("F13: any frames or duration stay off the page and teardown leaves no timer", async (t) => {
    const page = await pageFor(t);
    let seq = 0;
    for (const [frames, duration] of [
        [[], "80"],
        [["only"], "80"],
        [["first", "second"], "0"],
        [["first", "second"], "18446744073709551615"],
    ]) {
        await emit(
            page,
            frame(
                ++seq,
                `{"state":"emotion","name":"edge","frames":${JSON.stringify(frames)},"frame_ms":${duration}}`,
            ),
        );
        await page.clock.runFor(160);
        const shown = await page.locator("main").innerText();
        for (const value of ["edge", ...frames])
            assert.ok(!shown.includes(value), `${value} on the page`);
        assert.equal(await page.evaluate(() => window.timers.size), 0);
    }
    await page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
    assert.equal(await page.evaluate(() => window.timers.size), 0);
});
