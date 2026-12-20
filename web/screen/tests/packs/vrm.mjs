// A VRM pack on the page: vrm.js loads only for it, the generated figure
// draws under the page's fake clock at the frame caps, and an emotion frame
// fetches its emote and plays it (software WebGL is fine).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { manifest, packPage, send } from "./fixture.mjs";
import { vrmModel } from "../support/vrm-model.mjs";

// Read when a test needs it: a top-level await here would hold up the suite.
const chunk = () => readFile(new URL("../../dist/vrm.js", import.meta.url));
const model = [...vrmModel()];
const pack = {
    format: 1,
    name: "sample",
    version: "1.0.0",
    character: { rest: "rest.png", vrm: "model.vrm" },
    layout: manifest.layout,
};
const wave = {
    format: 1,
    name: "wave",
    description: "A wave.",
    duration_ms: 1200,
    loop: true,
    keyframes: [
        { t_ms: 0 },
        {
            t_ms: 400,
            bones: { rightUpperArm: [0, 0, -60], rightLowerArm: [0, 30, 0] },
            expressions: { happy: 0.8, blink: 0.2 },
            hands: { right: "open" },
            look: { yaw: 5, pitch: 3 },
        },
        { t_ms: 1200 },
    ],
};

async function vrmPage(t, bytes = model, manifest = pack, setup) {
    const errors = [];
    const chunks = [];
    const page = await packPage(t, manifest, true, async (page) => {
        await page.route("**/scene.css?*", (route) =>
            route.fulfill({
                body: ".pack-clock { color: #ffffff; }",
                contentType: "text/css",
            }),
        );
        page.on("pageerror", (error) => errors.push(error.message));
        await page.route("**/vrm.js", async (route) => {
            chunks.push(new URL(route.request().url()).pathname);
            return route.fulfill({
                body: await chunk(),
                contentType: "text/javascript",
            });
        });
        await page.evaluate(
            ({ bytes, wave }) => {
                window.modelBytes = bytes;
                window.emoteDefinitions = { wave };
            },
            { bytes, wave },
        );
        if (setup) await page.evaluate(setup);
    });
    return { page, errors, chunks };
}
const frames = (page) =>
    page.evaluate(() =>
        Number(document.querySelector(".pack-vrm")?.dataset.frames ?? 0),
    );
const stage = (page) =>
    page.evaluate(() => {
        const canvas = document.querySelector(".pack-stage > .pack-vrm");
        const still = document.querySelector(".pack-stage > img");
        return {
            canvas: canvas ? !canvas.hidden : null,
            still: !still.hidden,
            reports: window.stageReports.map(({ body }) =>
                [body.event, body.reason].filter(Boolean).join(":"),
            ),
        };
    });
// The model loads and the emote arrives in real time; the page's clock is
// moved on a frame at a time until `done` holds, a bounded number of times.
async function until(page, done) {
    for (let i = 0; i < 500; i++) {
        if (await page.evaluate(done)) return;
        await page.clock.runFor(16);
    }
    assert.fail(`never: ${done}`);
}
// Frames drawn over one second of the page's clock.
async function rate(page) {
    const before = await frames(page);
    await page.clock.runFor(1000);
    return (await frames(page)) - before;
}

test("scenic VRM keeps the landscape fixed and fits both the still and live figure beside cards", async (t) => {
    const { page, errors } = await vrmPage(t, model, {
        ...pack,
        layout: {
            ...manifest.layout,
            css: "scene.css",
            safe_area: { x: 0, y: 0, width: 100, height: 100 },
            stage: {
                scale: 2,
                anchor: { x: 30, y: 50 },
                background: "#303030",
            },
        },
    });
    await send(page, 1, { state: "ready", message: "Ready" });
    await until(
        page,
        () => document.querySelector(".pack-vrm")?.hidden === false,
    );
    const boxes = (mode) =>
        page.evaluate((mode) => {
            const host = document.querySelector(".screen-pack");
            host.classList.toggle("surface-open", !!mode);
            host.classList.toggle("surface-side", mode === "side");
            const scene = host.querySelector(".pack-stage");
            const figure = host.querySelector(".pack-figure");
            const still = figure.querySelector("img");
            const canvas = figure.querySelector("canvas");
            const width = canvas.clientWidth;
            still.hidden = false;
            const rect = scene.getBoundingClientRect();
            const result = [
                rect.x,
                rect.width,
                width,
                still.clientWidth,
                figure.getBoundingClientRect().x,
                getComputedStyle(scene).backgroundSize,
            ];
            still.hidden = true;
            return result;
        }, mode);
    assert.deepEqual(await boxes(""), [0, 1280, 768, 768, 0, "cover"]);
    assert.deepEqual(await boxes("side"), [0, 1280, 576, 576, 0, "cover"]);
    assert.deepEqual(await boxes("full"), [12, 144, 144, 144, 12, "cover"]);
    await page.setViewportSize({ width: 600, height: 800 });
    assert.deepEqual(await boxes(""), [0, 600, 600, 600, 0, "cover"]);
    assert.deepEqual(errors, []);
});

test("pack page: a VRM pack draws its character at the frame caps and plays an emote", async (t) => {
    const { page, errors, chunks } = await vrmPage(t);
    await send(page, 1, { state: "ready", message: "Ready" });
    // The rest still stays until the first frame is drawn.
    await until(
        page,
        () => document.querySelector(".pack-vrm")?.hidden === false,
    );
    assert.deepEqual(await stage(page), {
        canvas: true,
        still: false,
        reports: ["revealed"],
    });
    assert.deepEqual(chunks, ["/vrm.js"]);
    const idle = await rate(page);
    assert.ok(idle >= 18 && idle <= 22, `idle ${idle} fps`);
    await send(page, 2, { state: "speaking" });
    await page.clock.runFor(200);
    const speaking = await rate(page);
    assert.ok(speaking >= 28 && speaking <= 32, `speaking ${speaking} fps`);
    // Back at rest, an emotion frame is the character's own: it fetches the
    // emote with the page's pairing and plays it at the active rate.
    await send(page, 3, { state: "ready", message: "Ready" });
    await page.clock.runFor(600);
    await send(page, 4, {
        state: "emotion",
        name: "wave",
        frames: [],
        frame_ms: 0,
    });
    await until(page, () => window.emoteRequests.length === 1);
    const url = new URL(await page.evaluate(() => window.emoteRequests[0]));
    assert.equal(url.pathname, "/emotes/v1/wave");
    assert.equal(url.searchParams.get("token"), "synthetic-screen-pair");
    assert.equal(await page.locator(".details").textContent(), "");
    await page.clock.runFor(100);
    // Its first drawn frame reaches the bridge's trace, timed from the ask.
    const drawn = () =>
        page.evaluate(() =>
            window.stageReports
                .map(({ body }) => body)
                .filter((body) => body.emote)
                .map(({ event, emote, at_ms }) => [event, emote, at_ms < 1000]),
        );
    assert.deepEqual(await drawn(), [["revealed", "wave", true]]);
    const playing = await rate(page);
    assert.ok(playing >= 28 && playing <= 32, `emote ${playing} fps`);
    // An emote the library lacks leaves the state pose, at rest again, once
    // the wave it replaced has blended out (300 ms, still at the active rate).
    await send(page, 5, {
        state: "emotion",
        name: "shrug",
        frames: [],
        frame_ms: 0,
    });
    await until(page, () => window.emoteRequests.length === 2);
    await page.clock.runFor(400);
    const ended = await rate(page);
    assert.ok(ended >= 18 && ended <= 22, `ended ${ended} fps`);
    // Nothing was drawn for it.
    assert.deepEqual(await drawn(), [["revealed", "wave", true]]);
    // No ChatGPT yet: she sleeps, greyed like a clip pack.
    await send(page, 6, {
        state: "setup",
        wifi: "done",
        chatgpt: "todo",
        portos: "todo",
    });
    await page.clock.runFor(3000);
    const sleeping = await rate(page);
    assert.ok(sleeping >= 8 && sleeping <= 11, `sleeping ${sleeping} fps`);
    assert.equal(
        await page.evaluate(
            () => document.querySelector(".pack-stage").style.filter,
        ),
        "grayscale(1) brightness(0.55)",
    );
    assert.deepEqual(errors, []);
});

// The Echo Show 5 2nd gen reports 1 GB (owner, 2026-12-19): half the frame
// rate, images no longer than 1024 pixels, and no decoded copies kept.
test("pack page: a 1 GB Echo draws its VRM lean", async (t) => {
    const atlas = [...vrmModel("1.0", { textures: [[2048, 1024]] })];
    const { page, errors } = await vrmPage(t, atlas, pack, () => {
        Object.defineProperty(Navigator.prototype, "deviceMemory", {
            get: () => 1,
        });
        // Each texture's level-0 size as the GPU gets it, and every bitmap.
        window.uploads = [];
        const storage = WebGL2RenderingContext.prototype.texStorage2D;
        WebGL2RenderingContext.prototype.texStorage2D = function (...args) {
            window.uploads.push([args[3], args[4]]);
            return storage.apply(this, args);
        };
        window.bitmaps = [];
        const decode = window.createImageBitmap;
        window.createImageBitmap = async (...args) => {
            const bitmap = await decode(...args);
            window.bitmaps.push(bitmap);
            return bitmap;
        };
    });
    await send(page, 1, { state: "ready", message: "Ready" });
    await until(
        page,
        () => document.querySelector(".pack-vrm")?.hidden === false,
    );
    assert.equal(
        await page.evaluate(
            () => document.querySelector(".pack-vrm").dataset.budget,
        ),
        "lean",
    );
    const sizes = await page.evaluate(() => window.uploads);
    assert.ok(
        sizes.some(([w, h]) => w === 1024 && h === 512),
        JSON.stringify(sizes),
    );
    assert.ok(sizes.every(([w, h]) => Math.max(w, h) <= 1024));
    // The decoded image and its scaled copy are both closed.
    assert.deepEqual(
        await page.evaluate(() => window.bitmaps.map((b) => b.width)),
        [0, 0],
    );
    const idle = await rate(page);
    assert.ok(idle >= 9 && idle <= 11, `idle ${idle} fps`);
    await send(page, 2, { state: "speaking" });
    await page.clock.runFor(200);
    const speaking = await rate(page);
    assert.ok(speaking >= 14 && speaking <= 16, `speaking ${speaking} fps`);
    await send(page, 3, {
        state: "setup",
        wifi: "done",
        chatgpt: "todo",
        portos: "todo",
    });
    await page.clock.runFor(3000);
    const sleeping = await rate(page);
    assert.ok(sleeping >= 4 && sleeping <= 6, `sleeping ${sleeping} fps`);
    assert.deepEqual(errors, []);
});

test("pack page: a VRM model that cannot load leaves the rest still", async (t) => {
    const { page, errors } = await vrmPage(t, null);
    await send(page, 1, { state: "ready", message: "Ready" });
    await until(page, () => window.stageReports.length > 0);
    assert.deepEqual(await stage(page), {
        canvas: false,
        still: true,
        reports: ["failed:model"],
    });
    // A clip pack after it never loads vrm.js again; this one drops its canvas.
    await page.evaluate(() => {
        window.packData = {
            format: 1,
            character: { rest: "rest.png" },
        };
        window.packRevision = 1;
        window.streams[0].dispatchEvent(
            new MessageEvent("screen-pack-reload", {
                data: JSON.stringify({ version: 1, revision: 1 }),
            }),
        );
    });
    await until(page, () => !document.querySelector(".pack-vrm"));
    assert.deepEqual(errors, []);
});

test("pack page: a VRM pack without a layout fills the page; a layout still places it", async (t) => {
    const box = (page) =>
        page.evaluate(() => {
            const stage = document
                .querySelector(".pack-stage")
                .getBoundingClientRect();
            return [stage.width / innerWidth, stage.height / innerHeight];
        });
    const bare = await vrmPage(t, model, { ...pack, layout: undefined });
    await send(bare.page, 1, { state: "ready", message: "Ready" });
    await until(
        bare.page,
        () => document.querySelector(".pack-stage") !== null,
    );
    assert.deepEqual(await box(bare.page), [1, 1]);
    const placed = await vrmPage(t);
    await send(placed.page, 1, { state: "ready", message: "Ready" });
    await until(
        placed.page,
        () => document.querySelector(".pack-stage") !== null,
    );
    // Scale 1 is half of the layout's 80% safe area.
    assert.deepEqual(await box(placed.page), [0.4, 0.4]);
});

// The device's stream during a story (2026-12-08): each event a clear and
// its line as two messages 50 ms apart, the frames moving between speaking
// and connected. The strip shows each line whole, in view, over the figure.
test("pack page: captions show over a VRM character while it speaks", async (t) => {
    const { page, errors } = await vrmPage(t, model, {
        ...pack,
        layout: undefined,
    });
    const caption = (body, at) =>
        page.evaluate(
            (data) =>
                window.streams
                    .find((stream) => stream.url.includes("captions=1"))
                    .dispatchEvent(new MessageEvent("caption", { data })),
            JSON.stringify({ sent_ms: at, at_ms: at, body }),
        );
    const line = (line, text) => ({
        kind: "line",
        line,
        lang: "und",
        segments: [{ kind: "text", text }],
        done: true,
    });
    const strip = () =>
        page.evaluate(() => {
            const node = document.querySelector(".caption-strip");
            // The fade runs on the compositor's own clock: end it, then read
            // where it settles.
            for (const fade of node.getAnimations()) fade.finish();
            const box = node.getBoundingClientRect();
            return {
                text: node.textContent,
                opacity: getComputedStyle(node).opacity,
                inView:
                    box.height > 0 &&
                    box.top >= 0 &&
                    box.bottom <= innerHeight &&
                    box.left >= 0 &&
                    box.right <= innerWidth,
            };
        });
    await send(page, 1, { state: "ready", message: "Ready" });
    await until(
        page,
        () => document.querySelector(".pack-vrm")?.hidden === false,
    );
    const story = [
        "One day, he found a lost scarf in the park.",
        "He carried it around like a banner until a little girl spotted it and laughed.",
    ];
    for (const [index, text] of story.entries()) {
        const at = 1_304_053 + index * 2600;
        await send(page, 2 + index * 2, { state: "speaking" });
        if (index) await caption({ kind: "clear" }, at);
        await page.clock.runFor(50);
        await caption(line(56 + index, text), at);
        await send(page, 3 + index * 2, { state: "connected" });
        await page.clock.runFor(600);
        assert.deepEqual(await strip(), { text, opacity: "1", inView: true });
        await page.clock.runFor(1950);
    }
    assert.deepEqual(errors, []);
});
