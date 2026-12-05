import { test } from "node:test";
import assert from "node:assert/strict";
import { packPage, send, loaded } from "./page.mjs";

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
// nothing said what the stage did instead. The page now says it.
test("pack page: the stage reports the face it is asked for, shows and holds, and a clip it gives up on", async (t) => {
    const page = await packPage(t);
    await page.locator(".screen-pack").waitFor();
    await page.evaluate(() => {
        window.clipDuration = 1.75;
    });
    await send(page, 1, { state: "thinking" });
    await loaded(page);
    await send(page, 2, {
        state: "emotion",
        name: "wave",
        frame_ms: 0,
        frames: [],
    });
    await loaded(page);
    // The face stops on its midpoint, 875 ms in, and stays there.
    await presents(page, 0.5);
    await presents(page, 0.9);
    // The face falls back when the state moves on; this clip will not play.
    await page.evaluate(() => {
        window.rejectPlay = true;
    });
    await send(page, 3, { state: "speaking" });
    await loaded(page);
    await page.locator(".screen-pack").waitFor({ state: "detached" });
    const face = { clip: "wave.webm", frame: "emotion", showing: "emotion" };
    assert.deepEqual(await reports(page), [
        {
            event: "revealed",
            clip: "thinking.webm",
            frame: "thinking",
            showing: "thinking",
        },
        { event: "requested", part: "rise", ...face },
        { event: "revealed", part: "rise", ...face },
        { event: "held", at_ms: 875, ...face },
        { event: "requested", part: "fall", ...face, frame: "speaking" },
        { event: "revealed", part: "fall", ...face, frame: "speaking" },
        {
            event: "failed",
            reason: "play",
            detail: "Error",
            ...face,
            frame: "speaking",
        },
    ]);
    // Beside the paired actions URL, with the same pairing.
    const url = new URL(await page.evaluate(() => window.stageReports[0].url));
    assert.equal(
        url.pathname + url.search,
        "/_screen/stage?token=synthetic-screen-pair",
    );
});
