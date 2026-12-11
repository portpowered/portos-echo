// The installed Companion without WebM: H.264 clips with the page's
// background, the held Link Code replays, and the still under reduced motion.
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdir } from "node:fs/promises";
import {
    armPlayback,
    checkHandoffs,
    playbackTrace,
} from "../companion-geometry.mjs";
import { activeVideo, playing } from "../pack-session.mjs";
import {
    id,
    installCompanion,
    openCompanion,
    presentations,
    useCompanion,
} from "./session.mjs";

const screenshots = "test-results/screenshots";
const viewport = { width: 960, height: 600 };

async function alternatePlayback(f) {
    const mp4 = await f.context.newPage();
    await mp4.addInitScript(() => {
        HTMLMediaElement.prototype.canPlayType = () => "";
    });
    await mp4.goto(f.page.url());
    await playing(mp4, "idle.mp4", id);
    const { pixel, pageColor } = await mp4
        .locator(activeVideo)
        .evaluate((video) => {
            const canvas = document.createElement("canvas");
            canvas.width = video.videoWidth;
            canvas.height = video.videoHeight;
            const context = canvas.getContext("2d");
            context.drawImage(video, 0, 0);
            return {
                pixel: [...context.getImageData(0, 0, 1, 1).data].slice(0, 3),
                pageColor: getComputedStyle(document.documentElement)
                    .backgroundColor,
            };
        });
    assert.equal(pageColor, "rgb(16, 24, 39)");
    assert.ok(
        pixel.every((value, i) => Math.abs(value - [16, 24, 39][i]) <= 4),
        pixel,
    );
    // Three replays, so the held clip is seen to play through once after
    // its first replay, which checkHandoffs does not time.
    const setup = ["setup-enter.mp4", ...Array(3).fill("setup.mp4")];
    const observer = await armPlayback(mp4, setup, 3);
    await f.update(
        presentations.find(([state]) => state.state === "link_code")[0],
    );
    const { rows } = await playbackTrace(observer);
    checkHandoffs(rows, setup, { held: ["setup.mp4"] });
    assert.ok(rows.every(({ art }) => art));
    await mp4.close();
    await f.page.emulateMedia({ reducedMotion: "reduce" });
    await f.update({ state: "listening" });
    const presentation = f.page.getByRole("region", {
        name: "Screen presentation",
    });
    assert.equal(await presentation.getAttribute("data-ui-state"), "listening");
    await f.page
        .locator(".pack-stage video:not([hidden])")
        .waitFor({ state: "detached" });
    const still = f.page.locator(".pack-stage > img:not(.pack-mouth)");
    assert.equal(await still.isVisible(), true);
    assert.deepEqual(
        await still.evaluate(async (img) => {
            await img.decode();
            return [
                img.naturalWidth,
                img.naturalHeight,
                new URL(img.src).pathname.split("/").at(-1),
            ];
        }),
        [768, 720, "rest.png"],
    );
    console.log(
        `B3 h264=decoded background=${pixel.join(",")} setup=entry->loop->replay reduced_motion=rest.png state=listening`,
    );
}

test("T3 Companion decodes her H.264 clips and rests on a still under reduced motion", async (t) => {
    const f = await openCompanion(t, viewport);
    const { page } = f;
    const navigations = [];
    page.on("framenavigated", (frame) => {
        if (frame === page.mainFrame()) navigations.push(frame.url());
    });
    await mkdir(screenshots, { recursive: true });
    await installCompanion(f);
    await useCompanion(page);
    await alternatePlayback(f);
    assert.deepEqual(navigations, []);
    assert.deepEqual(f.outside, []);
    assert.deepEqual(f.peer.requests, ["/companion-0.2.3.screenpack.tar.gz"]);
});
