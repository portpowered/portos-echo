// The clock and date can be turned off for recordings (owner 2026-12-04).
// The bridge applies the change at once, with no restart.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
    response,
    calls,
    open,
    openSection,
    section,
    v2Snapshot,
} from "../../support/settings.mjs";

function withClock(clock) {
    const data = v2Snapshot();
    data.settings.screen = { captions: true, caption_readings: "auto", clock };
    return data;
}

async function patches(page) {
    return (await calls(page))
        .filter(({ method }) => method === "PATCH")
        .map(({ body }) => JSON.parse(body));
}

test("settings V2 clock toggle saves only the clock and applies at once", async (t) => {
    const page = await open(t, withClock(true), 200, {
        context: { viewport: { width: 960, height: 600 } },
    });
    await openSection(page, "Clock and date");
    const shown = page.getByRole("checkbox", { name: "Show clock and date" });
    const save = page.getByRole("button", { name: "Save clock", exact: true });
    const status = page.getByRole("status");
    assert.equal(await shown.isChecked(), true);
    await save.tap();
    assert.equal(await status.textContent(), "No settings changed");

    await shown.uncheck();
    await response(page, { version: 2, restart_pending: false });
    await save.tap();
    assert.equal(await status.textContent(), "Saved. The clock changes now.");
    await shown.scrollIntoViewIfNeeded();
    const box = await shown.boundingBox();
    assert.ok(box.y + box.height <= 600);
    assert.deepEqual(await patches(page), [
        { version: 2, settings: { screen: { clock: false } } },
    ]);
    await save.tap();
    assert.equal(await status.textContent(), "No settings changed");
    assert.equal((await patches(page)).length, 1);
});

test("settings V2 shows a clock that is off and keeps an edit after a failed save", async (t) => {
    const page = await open(t, withClock(false));
    await openSection(page, "Clock and date");
    const shown = page.getByRole("checkbox", { name: "Show clock and date" });
    assert.equal(await shown.isChecked(), false);
    await shown.check();
    const error = "Could not save file; previous file retained";
    await response(page, { version: 2, message: error }, 500);
    await page.getByRole("button", { name: "Save clock" }).tap();
    assert.equal(await page.getByRole("status").textContent(), error);
    assert.equal(await shown.isChecked(), true);
    assert.deepEqual(await patches(page), [
        { version: 2, settings: { screen: { clock: true } } },
    ]);
});

test("settings V2 has no clock section without a screen value", async (t) => {
    const page = await open(t, v2Snapshot());
    await section(page, "Conversation").waitFor({ state: "attached" });
    assert.equal(await section(page, "Clock and date").count(), 0);
});
