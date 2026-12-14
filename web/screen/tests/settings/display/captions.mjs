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

function withCaptions(screen) {
    const data = v2Snapshot();
    data.settings.screen = screen;
    return data;
}

const restarting =
    "Saved. The bridge will restart after the current reply finishes.";

async function patches(page) {
    return (await calls(page))
        .filter(({ method }) => method === "PATCH")
        .map(({ body }) => JSON.parse(body));
}

test("settings V2 caption toggles send only the changed screen leaves", async (t) => {
    const page = await open(
        t,
        withCaptions({
            captions: true,
            caption_readings: "auto",
            clock: true,
        }),
        200,
        { context: { viewport: { width: 960, height: 600 } } },
    );
    await openSection(page, "Captions");
    const shown = page.getByRole("checkbox", { name: "Show captions" });
    const readings = page.getByRole("combobox", { name: "Caption readings" });
    const save = page.getByRole("button", {
        name: "Save captions",
        exact: true,
    });
    const status = page.getByRole("status");
    assert.equal(await shown.isChecked(), true);
    assert.equal(await readings.inputValue(), "auto");
    assert.deepEqual(await readings.locator("option").allTextContents(), [
        "Auto",
        "Off",
    ]);
    await save.tap();
    assert.equal(await status.textContent(), "No settings changed");

    await shown.uncheck();
    await response(page, { version: 2, restart_pending: true });
    await save.tap();
    assert.equal(await status.textContent(), restarting);
    await readings.selectOption("off");
    await save.tap();
    assert.equal(await status.textContent(), restarting);
    await readings.scrollIntoViewIfNeeded();
    const box = await readings.boundingBox();
    assert.ok(box.width >= 64 && box.height >= 64 && box.y + box.height <= 600);
    assert.deepEqual(await patches(page), [
        { version: 2, settings: { screen: { captions: false } } },
        { version: 2, settings: { screen: { caption_readings: "off" } } },
    ]);
    await save.tap();
    assert.equal(await status.textContent(), "No settings changed");
    assert.equal((await patches(page)).length, 2);
});

test("settings V2 shows saved caption values and keeps an edit after a failed save", async (t) => {
    const page = await open(
        t,
        withCaptions({
            captions: false,
            caption_readings: "off",
            clock: true,
        }),
    );
    await openSection(page, "Captions");
    const shown = page.getByRole("checkbox", { name: "Show captions" });
    const readings = page.getByRole("combobox", { name: "Caption readings" });
    assert.equal(await shown.isChecked(), false);
    assert.equal(await readings.inputValue(), "off");
    await shown.check();
    const error = "Could not save file; previous file retained";
    await response(page, { version: 2, message: error }, 500);
    await page.getByRole("button", { name: "Save captions" }).tap();
    assert.equal(await page.getByRole("status").textContent(), error);
    assert.equal(await shown.isChecked(), true);
    assert.deepEqual(await patches(page), [
        { version: 2, settings: { screen: { captions: true } } },
    ]);
});

test("settings V2 omits captions without a screen value and refuses invalid ones", async (t) => {
    const page = await open(t, v2Snapshot());
    await section(page, "Conversation").waitFor({ state: "attached" });
    assert.equal(await section(page, "Captions").count(), 0);
    for (const screen of [
        { captions: "true", caption_readings: "auto", clock: true },
        { captions: true, caption_readings: "on", clock: true },
        { captions: true, clock: true },
        { captions: true, caption_readings: "auto" },
        { captions: true, caption_readings: "auto", clock: "true" },
        {
            captions: true,
            caption_readings: "auto",
            clock: true,
            caption_linger_ms: 1,
        },
    ]) {
        const page = await open(t, withCaptions(screen));
        assert.equal(
            await page.locator(".settings-panel [role=status]").textContent(),
            "Settings response could not be read",
            JSON.stringify(screen),
        );
        assert.equal(await section(page, "Captions").count(), 0);
    }
});
