// A script character on the page (Port OS's character pack format, as
// Claudia's pack uses it): its entry loads once, the rest still stands where
// the first frame will be, and the screen's states, emotes and voice reach it
// through the pack's maps. A synthetic entry records what it is asked to do;
// no character art is used.
import { test } from "node:test";
import assert from "node:assert/strict";
import { packPage, send } from "./fixture.mjs";

const pack = {
    format: 1,
    name: "claudia",
    version: "0.1.0",
    character: { rest: "poster.png", script: "character.json" },
};
const definition = {
    format: 1,
    name: "Claudia",
    kind: "script",
    entry: "character.js",
    frame: {
        width: 1122,
        height: 1402,
        crop: { x: 180, y: 20, width: 760, height: 1013 },
        framing: { chin: 0.48, bottom: 1 },
    },
    states: {
        idle: "Idling",
        asleep: "Sleeping",
        waking: "Waking",
        listening: "Listening",
        thinking: "Thinking",
        speaking: "Speaking",
        error: "Broken",
        setup: "Idling",
    },
    gestures: { happy: "Celebrating", nod: "Nod" },
};
// Interface 1: define({interface, mount}); mount returns the character.
const entry = `window.portosCharacter.define({ interface: 1, mount(o) {
    const canvas = document.createElement("canvas");
    o.stage.append(canvas);
    window.drawn = { calls: [], fit: o.fit(576, 480), ready: o.ready, failed: o.failed,
        portrait: o.asset("portrait.png"), entries: (window.drawn?.entries ?? 0) + 1 };
    const call = (...args) => window.drawn.calls.push(args);
    return {
        setState: (animation, options) => call("state", animation, options?.via ?? null),
        setMouth: (level) => call("mouth", level),
        gesture: (animation) => call("gesture", animation),
        destroy: () => call("destroy"),
    };
} });`;

async function scriptPage(t) {
    const scripts = [];
    const page = await packPage(t, pack, true, async (page) => {
        await page.route("**/character.js?*", (route) => {
            scripts.push(new URL(route.request().url()).pathname);
            return route.fulfill({
                body: entry,
                contentType: "text/javascript",
            });
        });
        await page.evaluate((definition) => {
            window.characterDefinition = definition;
        }, definition);
        await page.setViewportSize({ width: 960, height: 480 });
    });
    return { page, scripts };
}
async function until(page, done) {
    for (let i = 0; i < 200; i++) {
        if (await page.evaluate(done)) return;
        await page.clock.runFor(16);
    }
    assert.fail(`never: ${done}`);
}
const calls = (page) =>
    page.evaluate(() => {
        const result = window.drawn.calls;
        window.drawn.calls = [];
        return result;
    });
const still = (page) =>
    page.evaluate(() => {
        const image = document.querySelector(".pack-character > img");
        const box = image.getBoundingClientRect();
        return [box.x, box.y, box.width, box.height]
            .map(Math.round)
            .concat(image.hidden);
    });

test("pack page: a script character loads its entry once and stands left of the cards", async (t) => {
    const { page, scripts } = await scriptPage(t);
    await send(page, 1, { state: "ready", message: "Ready" });
    await until(page, () => !!window.drawn);
    // 960 x 480 is wide: the viewport is the left 576 px, and her face
    // (down to the chin) fits its height, so the art is scaled to it.
    assert.deepEqual(await still(page), [9, 0, 559, 745, false]);
    const mounted = await page.evaluate(() => ({
        fit: Object.values(window.drawn.fit).map((n) => Math.round(n * 1000)),
        portrait: new URL(window.drawn.portrait).pathname,
    }));
    assert.deepEqual(mounted, {
        fit: [735, -123664, -14702],
        portrait: "/screen-packs/v1/sample@1.0.0/portrait.png",
    });
    // The still stays until her first frame is drawn.
    await page.evaluate(() => window.drawn.ready());
    assert.equal(
        await page.evaluate(
            () => document.querySelector(".pack-character > img").hidden,
        ),
        true,
    );
    assert.deepEqual(await calls(page), [["state", "Idling", null]]);
    const reports = await page.evaluate(() =>
        window.stageReports.map(({ body }) => body.event),
    );
    assert.deepEqual(reports, ["revealed"]);
    // A reloaded pack mounts the loaded definition again.
    await page.evaluate(() =>
        window.streams[0].dispatchEvent(
            new MessageEvent("screen-pack-reload", {
                data: JSON.stringify({ version: 1, revision: 1 }),
            }),
        ),
    );
    await until(page, () => window.drawn.entries === 2);
    assert.deepEqual(scripts, ["/screen-packs/v1/sample@1.0.0/character.js"]);
    await page.setViewportSize({ width: 600, height: 800 });
    // The stage places her still when its ResizeObserver hears the new
    // size, which happens at the page's next layout, not on the fake clock.
    await until(
        page,
        () =>
            document.querySelector(".pack-character > img").style.width ===
            "600px",
    );
    // Narrow, she has the whole page and her crop fills its width.
    await page.evaluate(() => {
        document.querySelector(".pack-character > img").hidden = false;
    });
    assert.deepEqual(await still(page), [0, 0, 600, 800, false]);
});

test("pack page: a script character follows the screen's states, emotes and voice", async (t) => {
    const { page } = await scriptPage(t);
    await send(page, 1, { state: "ready", message: "Ready" });
    await until(page, () => !!window.drawn);
    await calls(page);
    const step = async (seq, state, wait = 0) => {
        await send(page, seq, state);
        await page.clock.runFor(wait);
        return calls(page);
    };
    assert.deepEqual(await step(2, { state: "connected" }), [
        ["state", "Listening", null],
    ]);
    // Thinking shows once it has lasted, as every figure's does.
    assert.deepEqual(await step(3, { state: "thinking" }, 399), []);
    await page.clock.runFor(1);
    assert.deepEqual(await calls(page), [["state", "Thinking", null]]);
    assert.deepEqual(await step(5, { state: "speaking" }, 100), [
        ["state", "Speaking", null],
    ]);
    // The voice opens her mouth as far as each shape does.
    await page.evaluate(() => {
        const sent = Math.round(performance.now()) + 100000;
        window.streams[0].dispatchEvent(
            new MessageEvent("mouth", {
                data: JSON.stringify({
                    sent_ms: sent,
                    samples: [
                        [0, 80, "a"],
                        [20, 40, "none"],
                        [40, 0, "none"],
                    ].map(([after, open, vowel]) => ({
                        at_ms: sent + after,
                        open,
                        vowel,
                    })),
                }),
            }),
        );
    });
    await page.clock.runFor(60);
    const levels = (await calls(page)).map(([, level]) => level);
    assert.deepEqual(levels.slice(0, 3), [0.8, 0.35, 0]);
    // A mapped emote is her gesture; one she lacks draws nothing.
    const emotion = (name) => ({
        state: "emotion",
        name,
        frames: ["x"],
        frame_ms: 10,
    });
    assert.deepEqual(await step(6, emotion("happy")), [
        ["gesture", "Celebrating"],
    ]);
    assert.deepEqual(await step(7, emotion("unknown")), [["gesture", null]]);
    assert.deepEqual(
        await step(8, { state: "error", message: "", relink: false }),
        [["state", "Broken", null]],
    );
    // Until she can talk she sleeps, greyed; she wakes on the way back.
    const setup = {
        state: "setup",
        wifi: "todo",
        chatgpt: "todo",
        portos: "todo",
    };
    assert.deepEqual(await step(9, setup), [["state", "Sleeping", null]]);
    const filter = () =>
        page.evaluate(() => document.querySelector(".pack-stage").style.filter);
    assert.equal(await filter(), "grayscale(1) brightness(0.55)");
    assert.deepEqual(await step(10, { state: "ready", message: "" }), [
        ["state", "Idling", "Waking"],
    ]);
    assert.equal(await filter(), "");
});

test("pack page: a script character that fails keeps its still", async (t) => {
    const { page } = await scriptPage(t);
    await send(page, 1, { state: "ready", message: "Ready" });
    await until(page, () => !!window.drawn);
    await page.evaluate(() => window.drawn.failed("webgl"));
    const reports = await page.evaluate(() =>
        window.stageReports.map(({ body }) => `${body.event}:${body.reason}`),
    );
    assert.deepEqual(reports, ["failed:webgl"]);
    const image = await page.evaluate(
        () => document.querySelector(".pack-character > img").hidden,
    );
    assert.equal(image, false);
});
