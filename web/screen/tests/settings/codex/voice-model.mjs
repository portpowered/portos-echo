import { test } from "node:test";
import assert from "node:assert/strict";
import { response } from "../page.mjs";
import { calls, open, section, v2Snapshot } from "../page-v2.mjs";

const gptLive = {
    protocol: "live",
    realtime_model: "gpt-realtime-2.1",
    realtime_voice: "marin",
    vision_stream: false,
};

function withLive(live) {
    const data = v2Snapshot();
    data.settings.live = live;
    return data;
}

async function patches(page) {
    return (await calls(page))
        .filter(({ method }) => method === "PATCH")
        .map(({ body }) => JSON.parse(body));
}

test("settings V2 voice model switches to Realtime with camera vision and reports the restart", async (t) => {
    const page = await open(t, withLive({ ...gptLive }));
    await section(page, "Voice model").tap();
    const protocol = page.getByRole("combobox", { name: "Voice model" });
    const model = page.getByRole("textbox", { name: "Realtime model" });
    const voice = page.getByRole("textbox", { name: "Realtime voice" });
    const vision = page.getByRole("checkbox", { name: "Camera vision" });
    const save = page.getByRole("button", { name: "Save voice model" });
    const status = page.getByRole("status");
    const hint = page.locator(".settings-hint", { hasText: "Realtime" });
    assert.equal(await protocol.inputValue(), "live");
    assert.deepEqual(await protocol.locator("option").allTextContents(), [
        "GPT-Live",
        "Realtime",
    ]);
    assert.equal(
        await hint.first().textContent(),
        "Uses your ChatGPT account's voice. Model, voice and camera vision need Realtime.",
    );
    assert.equal(await model.inputValue(), "gpt-realtime-2.1");
    assert.equal(await voice.inputValue(), "marin");
    for (const control of [model, voice, vision])
        assert.equal(await control.isDisabled(), true);
    await save.tap();
    assert.equal(await status.textContent(), "No settings changed");

    await protocol.selectOption("realtime");
    assert.equal(await vision.isDisabled(), false);
    assert.equal(
        await hint.first().textContent(),
        "Needed for camera vision. Speaks in the Realtime voice below.",
    );
    await vision.check();
    await response(page, { version: 2, restart_pending: true });
    await save.tap();
    const saved =
        "Saved. The bridge will restart after the current reply finishes.";
    assert.equal(await status.textContent(), saved);
    await page.evaluate(() => {
        Object.assign(window.settingsV2Body.settings.live, {
            protocol: "realtime",
            vision_stream: true,
        });
        window.settingsV2Body.restart_pending = true;
    });
    await page.clock.runFor(500);
    assert.equal(await status.textContent(), saved);
    await page.evaluate(() => {
        window.settingsV2Body.restart_pending = false;
    });
    await page.clock.runFor(500);
    assert.equal(
        await status.textContent(),
        "Bridge restarted. Saved settings are active.",
    );
    await save.tap();
    assert.equal(await status.textContent(), "No settings changed");

    // Back to GPT-Live: only the protocol is sent, and the Realtime rows stay
    // disabled after the request re-enables the panel's inputs.
    await voice.fill("cedar");
    await protocol.selectOption("live");
    await response(page, { version: 2, restart_pending: true });
    await save.tap();
    assert.equal(await status.textContent(), saved);
    assert.equal(await vision.isDisabled(), true);
    assert.equal(await vision.isChecked(), true);
    assert.deepEqual(await patches(page), [
        {
            version: 2,
            settings: { live: { protocol: "realtime", vision_stream: true } },
        },
        { version: 2, settings: { live: { protocol: "live" } } },
    ]);
});

test("settings V2 omits the voice model without a live value and refuses invalid ones", async (t) => {
    const page = await open(t, v2Snapshot());
    await section(page, "OpenAI").waitFor();
    assert.equal(await section(page, "Voice model").count(), 0);
    for (const live of [
        { ...gptLive, protocol: "v2" },
        { ...gptLive, vision_stream: "true" },
        { ...gptLive, realtime_voice: 7 },
        { protocol: "live", realtime_model: "gpt-realtime-2.1" },
        { ...gptLive, mode: "api_key" },
    ]) {
        const page = await open(t, withLive(live));
        assert.equal(
            await page.locator(".settings-panel [role=status]").textContent(),
            "Settings response could not be read",
            JSON.stringify(live),
        );
        assert.equal(await section(page, "Voice model").count(), 0);
    }
});
