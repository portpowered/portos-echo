import { test } from "node:test";
import assert from "node:assert/strict";
import { calls, emit, pageFor } from "../browser.mjs";
import { frame, states } from "../fixtures.mjs";

const query =
    "?events=%2Fevents%3Ftoken%3Dsynthetic-screen-pair&actions=%2Factions%3Ftoken%3Dsynthetic-screen-pair";
const source = "/_screen/playback/" + "1".repeat(32) + "/0.";
const track = {
    action: "play-uri",
    title: "Field recordings",
    uri: source + "mp3",
    sourceType: "FILE",
    offsetInMilliseconds: 0,
};
const live = { ...track, uri: source + "m3u8", sourceType: "LIVE_STREAM" };
const id = (n) => String(n).padStart(32, "0");
const button = (page, name) => page.getByRole("button", { name, exact: true });
const panel = (page) =>
    page.getByRole("complementary", { name: "Audio player" });
const reports = async (page) =>
    (await calls(page))
        .filter((call) => new URL(call.url).pathname === "/_screen/playback")
        .map((call) => JSON.parse(call.body));

async function command(page, n, command) {
    await page.evaluate(
        (data) =>
            window.streams[0].dispatchEvent(
                new MessageEvent("playback", { data: JSON.stringify(data) }),
            ),
        { id: id(n), command },
    );
}

function setup(mock) {
    const capability = document.createElement("meta");
    capability.name = "echo-playback";
    capability.content = "v1";
    document.head.append(capability);
    if (!mock) return;
    window.handles = [];
    window.Audio = function () {
        const element = document.createElement("audio");
        window.handles.push(element);
        let paused = true;
        Object.defineProperties(element, {
            src: { writable: true, value: "" },
            currentTime: { writable: true, value: 0 },
            paused: { get: () => paused },
        });
        element.load = () => {};
        element.play = async () => {
            if (window.noHls && element.src.includes(".m3u8"))
                throw new DOMException("Unsupported", "NotSupportedError");
            paused = false;
            element.dispatchEvent(new Event("playing"));
        };
        element.pause = () => {
            paused = true;
        };
        return element;
    };
}

async function open(t, mock = true) {
    const page = await pageFor(
        t,
        query,
        false,
        (p) => p.evaluate(setup, mock),
        {
            viewport: { width: 960, height: 480 },
            hasTouch: true,
        },
    );
    page.setDefaultTimeout(5000);
    await emit(page, frame(1));
    assert.equal(
        await page.evaluate(() =>
            new URL(window.streams[0].url).searchParams.get("playback"),
        ),
        "1",
    );
    return page;
}

async function advance(page, ms) {
    await page.evaluate((ms) => {
        const audio = window.handles.at(-1);
        audio.currentTime = ms / 1000;
        audio.dispatchEvent(new Event("timeupdate"));
    }, ms);
}

test("playback: Chromium actually decodes and advances a synthetic MP3 on the paired path", async (t) => {
    const page = await open(t, false);
    // MPEG-1 Layer III, 48 kHz, 128 kbps mono. Empty side information and
    // zero spectral data give one silent frame, with no recording or music.
    const silent = Buffer.alloc(384);
    silent.set([0xff, 0xfb, 0x94, 0xc0]);
    const body = Buffer.concat(Array(250).fill(silent));
    const paths = [];
    await page.route("**/_screen/playback/**", (route) => {
        paths.push(route.request().url());
        return route.fulfill({ status: 200, contentType: "audio/mpeg", body });
    });
    await page.mouse.click(20, 30);
    await command(page, 1, track);
    await panel(page)
        .getByText(/Playing/)
        .waitFor();
    const [report] = await reports(page);
    assert.equal(report.state, "PLAYING");
    assert.ok(report.positionMs > 0);
    assert.equal(report.id, id(1));
    assert.equal(
        paths[0],
        "http://127.0.0.1:4173" + track.uri + "?token=synthetic-screen-pair",
    );
    await command(page, 2, { action: "pause" });
    assert.equal(
        await page.locator("audio").evaluate((audio) => audio.paused),
        true,
    );
    assert.equal((await reports(page)).at(-1).state, "PAUSED");
    await command(page, 3, { action: "play" });
    await panel(page)
        .getByText(/Playing/)
        .waitFor();
    await button(page, "Stop audio").tap();
    assert.equal((await reports(page)).at(-1).state, "STOPPED");
    assert.equal(await page.locator("audio").count(), 0);
});

test("playback: seek, observed progress, controls, voice interruption and YouTube handoff", async (t) => {
    const page = await open(t);
    await command(page, 1, { ...track, offsetInMilliseconds: 65000 });
    assert.deepEqual(await reports(page), []);
    await advance(page, 65000);
    assert.deepEqual(await reports(page), []);
    await advance(page, 65250);
    await advance(page, 65500);
    await advance(page, 66250);
    assert.deepEqual(await reports(page), [
        { id: id(1), sequence: 1, state: "PLAYING", positionMs: 65250 },
        { id: id(1), sequence: 2, state: "PLAYING", positionMs: 66250 },
    ]);
    await panel(page).getByText("Playing · 1:06").waitFor();
    const report = (await calls(page))[0];
    assert.equal(
        report.url,
        "http://127.0.0.1:4173/_screen/playback?token=synthetic-screen-pair",
    );
    assert.equal(report.method, "POST");
    for (const name of ["Pause audio", "Stop audio"]) {
        const box = await button(page, name).boundingBox();
        assert.ok(box.width >= 64 && box.height >= 64);
        assert.ok(box.x > 0 && box.x + box.width < 900);
    }
    await page.screenshot({
        path: "test-results/screenshots/audio-player.png",
    });
    await emit(page, frame(2, states[3]));
    assert.equal((await reports(page)).at(-1).state, "PAUSED");
    await emit(page, frame(3, states[5]));
    await advance(page, 67000);
    assert.equal((await reports(page)).at(-1).state, "PAUSED");
    await emit(page, frame(4));
    await advance(page, 67500);
    assert.equal((await reports(page)).at(-1).state, "PLAYING");
    await button(page, "Pause audio").tap();
    await emit(page, frame(5, states[3]));
    await emit(page, frame(6));
    assert.equal(await page.evaluate(() => window.handles[0].paused), true);
    await button(page, "Play audio").tap();
    await advance(page, 68000);
    await page.evaluate(() =>
        document
            .querySelector("main")
            .dispatchEvent(new Event("echo-video-open")),
    );
    assert.equal((await reports(page)).at(-1).state, "STOPPED");
    assert.equal(await panel(page).count(), 0);
});

test("playback: live HLS support is explicit and encrypted, malformed and unpaired loads stop", async (t) => {
    const page = await open(t);
    for (const bad of [
        { ...live, uri: "https://example.com/other" },
        { ...live, uri: "javascript:void(0)" },
        { ...live, uri: live.uri + "?token=x" },
        { ...live, offsetInMilliseconds: 1 },
        { ...live, title: "https://example.com/path" },
        { ...live, html: "<script>" },
    ])
        await command(page, 1, bad);
    assert.equal(await page.evaluate(() => window.handles.length), 0);
    await command(page, 2, { ...live, title: "<b>Radio</b>" });
    assert.equal(await panel(page).locator("b").count(), 0);
    await advance(page, 500);
    await panel(page).getByText("Live · 0:00").waitFor();
    await page.evaluate(() =>
        window.handles[0].dispatchEvent(new Event("encrypted")),
    );
    assert.equal((await reports(page)).at(-1).error, "NOT_SUPPORTED");
    await button(page, "Dismiss audio error").waitFor();
    await command(page, 5, { action: "stop" });
    assert.equal(await panel(page).count(), 0);
    await page.evaluate(() => {
        window.noHls = true;
    });
    await command(page, 3, live);
    assert.equal((await reports(page)).at(-1).error, "NOT_SUPPORTED");
    assert.equal((await reports(page)).at(-1).id, id(3));
    await button(page, "Dismiss audio error").tap();
    await command(page, 4, track);
    await page.evaluate(() => {
        window.postStatus = 401;
    });
    await advance(page, 250);
    assert.equal(await panel(page).count(), 0);
    assert.equal(await page.evaluate(() => window.handles.at(-1).paused), true);
});

test("playback: stale handles, buffering deadline, natural end and stream loss", async (t) => {
    const page = await open(t);
    await command(page, 1, track);
    await page.clock.runFor(7999);
    assert.deepEqual(await reports(page), []);
    await page.clock.runFor(1);
    assert.equal((await reports(page)).at(-1).error, "TIMEOUT");
    await command(page, 2, track);
    await command(page, 3, live);
    await command(page, 2, { action: "cancel" });
    await page.evaluate(() =>
        window.handles[1].dispatchEvent(new Event("ended")),
    );
    await advance(page, 500);
    assert.equal((await reports(page)).at(-1).id, id(3));
    await page.evaluate(() =>
        window.handles[2].dispatchEvent(new Event("waiting")),
    );
    assert.equal((await reports(page)).at(-1).state, "LOADING");
    await page.evaluate(() =>
        window.handles[2].dispatchEvent(new Event("ended")),
    );
    assert.equal((await reports(page)).at(-1).state, "STOPPED");
    await command(page, 4, track);
    await page.evaluate(() =>
        window.streams[0].dispatchEvent(new Event("error")),
    );
    await page.clock.runFor(20000);
    assert.equal(await panel(page).count(), 0);
    assert.deepEqual(
        (await reports(page)).map((r) => r.state),
        ["ERROR", "PLAYING", "LOADING", "STOPPED"],
    );
});
