import { test } from "node:test";
import assert from "node:assert/strict";
import { packPage, send, loaded, end, visible } from "./fixture.mjs";

const all = (page) =>
    page.evaluate(() => window.stageReports.map((report) => report.body));
const reports = async (page) =>
    (await all(page)).filter(({ event }) => event !== "layers");
// The visible clip presents its next frame at a point in its clip.
const presents = (page, at) =>
    page.evaluate((at) => {
        const video = document.querySelector(
            "video:not([hidden]):not([data-leaving])",
        );
        video.currentTime = at;
        video.firstFrame();
    }, at);

test("signed out without a clip filters the rest still and signing in restores the stage", async (t) => {
    const page = await packPage(t);
    const stage = page.locator(".pack-stage");
    await stage.waitFor();
    const filter = () =>
        stage.evaluate((node) => getComputedStyle(node).filter);
    await send(page, 1, {
        state: "open_ai_relink",
        message: "Sign in to ChatGPT.",
        starting: false,
        muted: false,
    });
    assert.equal(await stage.locator("img").isVisible(), true);
    assert.equal(await filter(), "grayscale(1) brightness(0.55)");
    await send(page, 2, { state: "ready", message: "Ready" });
    await loaded(page);
    assert.equal(await visible(page), "idle.webm");
    assert.equal(await filter(), "none");
});

// Device, 2026-12-05: a face the bridge held for 8 s never showed, and
// nothing said what the stage did instead. The page now says it. Then the
// stage said it held the face while the screen showed an older clip's
// frame: a paused clip, and a canvas over it, never showed on the device,
// while playing clips did. A held face now plays on, looping around its
// peak, and the other clip lets go of its media.
test("pack page: a held face loops around its peak while the other clip is unloaded, and the stage reports what it asked for, held and gave up on", async (t) => {
    const page = await packPage(t);
    await page.locator(".screen-pack").waitFor();
    await page.evaluate(() => {
        window.clipDuration = 1.75;
        // A new clip cuts in, and an unloaded clip has no source.
        HTMLVideoElement.prototype.animate = undefined;
        HTMLVideoElement.prototype.removeAttribute = function (name) {
            if (name === "src") delete this.dataset.src;
            Element.prototype.removeAttribute.call(this, name);
        };
    });
    const face = page.locator(".pack-stage video:not([hidden])");
    await send(page, 1, { state: "thinking" });
    await loaded(page);
    await page.evaluate(() => {
        document.querySelector(".pack-stage video").dataset.mark = "thinking";
    });
    await send(page, 2, {
        state: "emotion",
        name: "wave",
        frame_ms: 0,
        frames: [],
    });
    await loaded(page);
    // The face reaches its midpoint, 875 ms in, and plays on: past 1025 ms
    // it goes back to 725 ms.
    await presents(page, 0.5);
    await presents(page, 0.9);
    await presents(page, 1.05);
    assert.equal(await face.evaluate((video) => video.currentTime), 0.725);
    await presents(page, 1.0);
    assert.equal(await face.evaluate((video) => video.currentTime), 1.0);
    assert.equal(await page.locator(".pack-stage canvas").isVisible(), false);
    assert.deepEqual(
        await page.evaluate(() =>
            [...document.querySelectorAll(".pack-stage video")].map(
                (video) => !!video.dataset.src,
            ),
        ),
        [false, true],
        "the thinking clip is unloaded",
    );
    // The face falls back from its peak when the state moves on.
    await send(page, 3, { state: "speaking" });
    await loaded(page);
    assert.equal(await visible(page), "wave.webm");
    // The fall plays in a new element where the thinking clip's was.
    assert.equal(await page.locator("[data-mark]").count(), 0);
    // The loop has stopped: the hidden face is not sent back.
    await page.evaluate(() => {
        const held = document.querySelectorAll(".pack-stage video")[1];
        held.currentTime = 1.1;
        held.firstFrame?.();
    });
    assert.equal(
        await page.evaluate(
            () => document.querySelectorAll(".pack-stage video")[1].currentTime,
        ),
        1.1,
    );
    // Then the speaking clip will not play.
    await page.evaluate(() => {
        window.rejectPlay = true;
    });
    await end(page);
    await loaded(page);
    await page.locator(".screen-pack").waitFor({ state: "detached" });
    const shown = { clip: "wave.webm", frame: "emotion", showing: "emotion" };
    const gone = { hidden: true, display: "none", visibility: "visible" };
    const speaking = {
        clip: "speaking.webm",
        frame: "speaking",
        showing: "speaking",
    };
    assert.deepEqual(await reports(page), [
        {
            event: "revealed",
            clip: "thinking.webm",
            frame: "thinking",
            showing: "thinking",
        },
        { event: "requested", part: "rise", ...shown },
        { event: "revealed", part: "rise", ...shown },
        {
            event: "held",
            at_ms: 875,
            time_ms: 900,
            ready_state: 0,
            paused: true,
            mode: "loop",
            from_ms: 725,
            to_ms: 1025,
            pose: { ...gone, opacity: 100 },
            face: {
                clip: "wave.webm",
                hidden: false,
                display: "block",
                visibility: "visible",
                opacity: 100,
            },
            other: { ...gone, opacity: 100 },
            ...shown,
        },
        { event: "requested", part: "fall", ...shown, frame: "speaking" },
        { event: "revealed", part: "fall", ...shown, frame: "speaking" },
        { event: "revealed", ...speaking },
        { event: "failed", reason: "play", detail: "Error", ...speaking },
    ]);
    // The hold and the failure say what paints at the face's centre, then
    // every picture in the document; on the hold, the thinking clip's
    // element has let go of its clip. A reveal says nothing more.
    const layers = (await all(page)).filter(({ event }) => event === "layers");
    assert.deepEqual(
        layers.map(({ clip, probe }) => `${probe} ${clip}`),
        [
            "point wave.webm",
            "media wave.webm",
            "point speaking.webm",
            "media speaking.webm",
        ],
    );
    const [point, pictures] = layers;
    assert.ok(
        point.layers.some(
            ({ tag, file, display }) =>
                tag === "video" && file === "wave.webm" && display === "block",
        ),
        JSON.stringify(point),
    );
    assert.deepEqual(
        pictures.layers
            .filter(({ tag }) => tag === "video")
            .map(({ file, display, time_ms }) => [
                file ?? null,
                display,
                time_ms,
            ]),
        [
            [null, "none", 0],
            ["wave.webm", "block", 900],
        ],
    );
    assert.equal(point.page_id, pictures.page_id);
    assert.equal(point.visibility_state, "visible");
    // Beside the paired actions URL, with the same pairing.
    const url = new URL(await page.evaluate(() => window.stageReports[0].url));
    assert.equal(
        url.pathname + url.search,
        "/_screen/stage?token=synthetic-screen-pair",
    );
});

// Device, 2026-12-05: idle.webm was revealed again, in a new element, with
// two layers rows, on every replay of its loop, every 5.3 s.
test("pack page: a minute of the idle loop traces one reveal and keeps its two elements", async (t) => {
    const page = await packPage(t);
    await page.locator(".screen-pack").waitFor();
    await page.evaluate(() => {
        window.clipDuration = 5.3;
    });
    await send(page, 1, { state: "ready", message: "Ready" });
    await loaded(page);
    // The first replay fills the stage's other element.
    await page.clock.runFor(5300);
    await end(page);
    await loaded(page);
    await page.evaluate(() => {
        for (const video of document.querySelectorAll(".pack-stage video"))
            video.dataset.mark = "";
    });
    for (let played = 2 * 5300; played <= 60_000; played += 5300) {
        await page.clock.runFor(5300);
        await end(page);
        await loaded(page);
        assert.equal(await visible(page), "idle.webm");
    }
    assert.equal(await page.locator(".pack-stage video[data-mark]").count(), 2);
    assert.deepEqual(await all(page), [
        {
            event: "revealed",
            clip: "idle.webm",
            frame: "ready",
            showing: "idle",
        },
    ]);
});
