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

const gptLive = {
    protocol: "live",
    live_voice: "marin",
    speech_eagerness: "medium",
    realtime_model: "gpt-realtime-2.1",
    realtime_voice: "marin",
    realtime_effort: "minimal",
    vision_stream: false,
};
const realtimeVoices = [
    "Alloy",
    "Ash",
    "Ballad",
    "Cedar",
    "Coral",
    "Echo",
    "Marin",
    "Sage",
    "Shimmer",
    "Verse",
];
const restarting =
    "Saved. The bridge will restart after the current reply finishes.";

function withLive(live, edit = () => {}) {
    const data = v2Snapshot();
    data.settings.live = live;
    edit(data);
    return data;
}

async function patches(page) {
    return (await calls(page))
        .filter(({ method }) => method === "PATCH")
        .map(({ body }) => JSON.parse(body).settings);
}

function controls(page) {
    const form = page.getByRole("form", { name: "Voice" });
    return {
        form,
        protocol: form.getByRole("combobox", { name: "Voice model" }),
        voice: form.getByRole("combobox", { name: "Voice", exact: true }),
        model: form.getByRole("textbox", { name: "Realtime model" }),
        effort: form.getByRole("combobox", { name: "Thinking effort" }),
        vision: form.getByRole("checkbox", { name: "Camera vision" }),
        hint: form.locator(".settings-hint").first(),
        save: form.getByRole("button", { name: "Save voice" }),
        status: page.getByRole("status"),
    };
}

async function labels(select) {
    return select.locator("option").allTextContents();
}

// Owner, 2026-12-08: the voice sits with the voice model in the Voice
// row, and its choices follow the model: the account's voices for
// GPT-Live, the Realtime API's voices for Realtime.
test("settings V2 voice: choices follow the voice model and each pick saves to its owner", async (t) => {
    const page = await open(t, withLive({ ...gptLive }));
    const summary = await openSection(page, "Voice");
    assert.equal(
        await summary.locator(".settings-summary-value").textContent(),
        "GPT-Live · Maple",
    );
    const c = controls(page);
    assert.equal(await page.getByLabel("ChatGPT voice").count(), 0);
    assert.equal(await c.protocol.inputValue(), "live");
    assert.deepEqual(await labels(c.protocol), ["GPT-Live", "Realtime"]);
    assert.deepEqual(await labels(c.voice), ["Cove", "Maple", "Ember"]);
    assert.equal(await c.voice.inputValue(), "maple");
    assert.equal(
        await c.hint.textContent(),
        "GPT-Live speaks in your ChatGPT voice. Changing it here changes it in ChatGPT everywhere.",
    );
    for (const control of [c.model, c.effort, c.vision])
        assert.equal(await control.isVisible(), false);
    await c.save.tap();
    assert.equal(await c.status.textContent(), "No settings changed");

    await c.voice.selectOption("cove");
    await response(page, { version: 2, restart_pending: false });
    await c.save.tap();
    assert.equal(
        await c.status.textContent(),
        "Saved. Changes apply to the next conversation.",
    );

    await c.protocol.selectOption("realtime");
    assert.deepEqual(await labels(c.voice), realtimeVoices);
    assert.equal(await c.voice.inputValue(), "marin");
    assert.equal(await c.model.inputValue(), "gpt-realtime-2.1");
    assert.deepEqual(await labels(c.effort), [
        "Minimal",
        "Low",
        "Medium",
        "High",
        "Extra high",
    ]);
    assert.equal(await c.effort.inputValue(), "minimal");
    assert.equal(
        await c.hint.textContent(),
        "Realtime speaks in the voice picked here and is needed for camera vision.",
    );
    await c.voice.selectOption("cedar");
    await c.effort.selectOption("low");
    await c.vision.check();
    // Switching away and back keeps each model's pick.
    await c.protocol.selectOption("live");
    assert.equal(await c.voice.inputValue(), "cove");
    await c.protocol.selectOption("realtime");
    assert.equal(await c.voice.inputValue(), "cedar");
    await response(page, { version: 2, restart_pending: true });
    await c.save.tap();
    assert.equal(await c.status.textContent(), restarting);

    await c.protocol.selectOption("live");
    await response(page, { version: 2, restart_pending: true });
    await c.save.tap();
    assert.equal(await c.status.textContent(), restarting);
    assert.equal(await c.vision.isVisible(), false);
    assert.deepEqual(await patches(page), [
        { codex: { voice: "cove" } },
        {
            live: {
                protocol: "realtime",
                realtime_voice: "cedar",
                realtime_effort: "low",
                vision_stream: true,
            },
        },
        { live: { protocol: "live" } },
    ]);
});

test("settings V2 voice: an unreadable ChatGPT voice is shown, not offered; Realtime still is", async (t) => {
    const page = await open(
        t,
        withLive({ ...gptLive, realtime_voice: "juniper" }, (data) => {
            data.settings.codex.voice = "default";
            data.allowed_voices = ["default"];
        }),
    );
    await openSection(page, "Voice");
    const c = controls(page);
    assert.deepEqual(await labels(c.voice), ["Unavailable"]);
    assert.equal(await c.voice.isDisabled(), true);
    assert.equal(
        await c.hint.textContent(),
        "Your ChatGPT voice can't be read right now. Sign in to ChatGPT, then open Settings again.",
    );
    // Loading Settings re-enabled every input; this one stays off.
    await c.save.tap();
    assert.equal(await c.status.textContent(), "No settings changed");

    // A voice saved before the list changed is still offered.
    await c.protocol.selectOption("realtime");
    assert.equal(await c.voice.isDisabled(), false);
    assert.deepEqual(await labels(c.voice), [...realtimeVoices, "Juniper"]);
    assert.equal(await c.voice.inputValue(), "juniper");
    await c.voice.selectOption("sage");
    await response(page, { version: 2, restart_pending: true });
    await c.save.tap();
    assert.deepEqual(await patches(page), [
        { live: { protocol: "realtime", realtime_voice: "sage" } },
    ]);
});

test("settings V2 omits the voice form without a live value and refuses invalid ones", async (t) => {
    const page = await open(t, v2Snapshot());
    assert.equal(await section(page, "Voice").count(), 0);
    await openSection(page, "Conversation");
    assert.equal(await page.getByRole("form", { name: "Voice" }).count(), 0);
    assert.equal(
        await page.getByLabel("ChatGPT voice", { exact: true }).inputValue(),
        "maple",
    );
    for (const live of [
        { ...gptLive, protocol: "v2" },
        { ...gptLive, vision_stream: "true" },
        { ...gptLive, realtime_voice: 7 },
        { ...gptLive, realtime_effort: "none" },
        { protocol: "live", realtime_model: "gpt-realtime-2.1" },
        { ...gptLive, mode: "api_key" },
    ]) {
        const page = await open(t, withLive(live));
        assert.equal(
            await page.locator(".settings-panel [role=status]").textContent(),
            "Settings response could not be read",
            JSON.stringify(live),
        );
        assert.equal(
            await page.getByRole("form", { name: "Voice" }).count(),
            0,
        );
    }
});
