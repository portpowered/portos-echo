import { test } from "node:test";
import assert from "node:assert/strict";
import { packPage, send, loaded, end, visible } from "./page.mjs";

const reports = (page) =>
    page.evaluate(() => window.stageReports.map((report) => report.body));
// The visible clip presents its next frame at a point in its clip.
const presents = (page, at) =>
    page.evaluate((at) => {
        const video = document.querySelector(
            "video:not([hidden]):not([data-leaving])",
        );
        video.currentTime = at;
        video.firstFrame();
    }, at);

// Device, 2026-12-05: a face the bridge held for 8 s never showed, and
// nothing said what the stage did instead. The page now says it. Then the
// stage said it held the face while the screen showed the idle clip: the
// paused, seeked clip never repainted. The held face now stands as a drawn
// frame on the pose canvas.
test("pack page: a held face stands on the pose canvas, and the stage reports what it asked for, drew and gave up on", async (t) => {
    const page = await packPage(t);
    await page.locator(".screen-pack").waitFor();
    await page.evaluate(() => {
        window.clipDuration = 1.75;
        // Every clip has a 64×32 frame ready; a new clip cuts in.
        Object.defineProperty(HTMLMediaElement.prototype, "readyState", {
            get: () => 4,
        });
        Object.defineProperty(HTMLVideoElement.prototype, "videoWidth", {
            get: () => 64,
        });
        Object.defineProperty(HTMLVideoElement.prototype, "videoHeight", {
            get: () => 32,
        });
        HTMLVideoElement.prototype.animate = undefined;
    });
    const pose = page.locator(".pack-stage canvas.pack-pose");
    await send(page, 1, { state: "thinking" });
    await loaded(page);
    await send(page, 2, {
        state: "emotion",
        name: "wave",
        frame_ms: 0,
        frames: [],
    });
    await loaded(page);
    assert.equal(await pose.isVisible(), false);
    // The face reaches its midpoint, 875 ms in: the frame then presented is
    // drawn and stands in the clip's place.
    await presents(page, 0.5);
    await presents(page, 0.9);
    assert.equal(await pose.isVisible(), true);
    assert.deepEqual(
        await pose.evaluate((node) => [node.width, node.height]),
        [64, 32],
    );
    assert.equal(
        await page.locator(".pack-stage video:not([hidden])").count(),
        0,
    );
    // The face falls back from the frame it held when the state moves on.
    await send(page, 3, { state: "speaking" });
    await loaded(page);
    assert.equal(await pose.isVisible(), false);
    assert.equal(await visible(page), "wave.webm");
    // Then the speaking clip will not play.
    await page.evaluate(() => {
        window.rejectPlay = true;
    });
    await end(page);
    await loaded(page);
    await page.locator(".screen-pack").waitFor({ state: "detached" });
    const face = { clip: "wave.webm", frame: "emotion", showing: "emotion" };
    const drawn = { hidden: false, display: "block", visibility: "visible" };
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
        { event: "requested", part: "rise", ...face },
        { event: "revealed", part: "rise", ...face },
        {
            event: "held",
            at_ms: 875,
            time_ms: 900,
            ready_state: 4,
            paused: true,
            frozen: true,
            pose: { ...drawn, opacity: 100 },
            face: { clip: "wave.webm", ...gone, opacity: 100 },
            other: { clip: "thinking.webm", ...gone, opacity: 100 },
            ...face,
        },
        { event: "requested", part: "fall", ...face, frame: "speaking" },
        { event: "revealed", part: "fall", ...face, frame: "speaking" },
        { event: "revealed", ...speaking },
        { event: "failed", reason: "play", detail: "Error", ...speaking },
    ]);
    // Beside the paired actions URL, with the same pairing.
    const url = new URL(await page.evaluate(() => window.stageReports[0].url));
    assert.equal(
        url.pathname + url.search,
        "/_screen/stage?token=synthetic-screen-pair",
    );
});
