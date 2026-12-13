// `make e2e-a2ui`, step 6: WebVideo on the real bridge (design 6.2 and 6.3):
// the exact nocookie embed URL with the page's origin, the iframe alone
// sending a referrer, the stub embed reporting it plays, pause while the user
// speaks and resume after, and an embed the owner refuses (error 150) or
// that never gets ready, which becomes a card and reaches the running
// delegation as EMBED_REFUSED. A playing video: the models are told what
// the screen shows and a stop closes it; a video that ends closes itself.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { EMBED, embedRoute } from "../../support/google.mjs";
import {
    call,
    finish,
    render,
    rest,
    rewake,
    rows,
    running,
    traced,
    wake,
} from "../stubs.mjs";
import { assertRubric, holdFace, matchReference } from "../rubric.mjs";
import { launchBrowser, openPage, world } from "../world.mjs";
import { ECHO, countCommands } from "./parts.mjs";

let browser;
before(async () => (browser = await launchBrowser()));
after(() => browser?.close());

const video = (id, videoId) => ({
    version: "1.0",
    createSurface: {
        surfaceId: id,
        catalogId: ECHO,
        components: [
            { id: "root", component: "WebVideo", provider: "youtube", videoId },
        ],
    },
});

const commands = (page, func) =>
    page.evaluate(
        (func) => window.e2eCommands.filter((name) => name === func).length,
        func,
    );

test("a YouTube video plays in its embed, pauses while the user speaks and resumes", async (t) => {
    const bridge = await world(t);
    const frames = [];
    const { page, aborted, posted } = await openPage(t, browser, bridge, {
        stubs: { [EMBED]: embedRoute("playing", frames) },
        init: countCommands,
    });
    await page.locator('[data-ui-state="ready"]').waitFor();
    await wake(bridge);
    await render(bridge, video("clip", "e2eVideo_01"));
    await posted((message) => message.action?.name === "echo.rendered");
    const frame = page.locator(".pack-surface iframe");
    assert.equal(
        await frame.getAttribute("src"),
        `${EMBED}/embed/e2eVideo_01?autoplay=1&enablejsapi=1&rel=0&origin=${bridge.origin}`,
    );
    assert.equal(await frame.getAttribute("referrerpolicy"), "origin");
    // The page itself sends no referrer; the embed gets the page's origin.
    assert.equal(
        await page.evaluate(() =>
            fetch(location.href).then((response) =>
                response.headers.get("referrer-policy"),
            ),
        ),
        "no-referrer",
    );
    assert.equal(frames.length, 1);
    assert.equal(frames[0].headers.referer, bridge.origin + "/");
    const playing = await posted(
        (message) =>
            message.action?.name === "echo.media" &&
            message.action.context.state === "playing",
    );
    assert.deepEqual(playing.action.context, { state: "playing" });
    // The run ends with the video playing; the shot holds the stub's frame.
    await rest(bridge, page);
    await holdFace(page);
    const numbers = await assertRubric(page, "video", { texts: false });
    console.log(
        "video rubric",
        JSON.stringify(numbers.surface),
        numbers.fill,
        numbers.colours,
    );
    await matchReference(page, "catalog/video");
    // A wake: the user speaks, the embed pauses; the turn ends, it plays.
    bridge.satellite.wake();
    await page.waitForFunction(() => window.e2eCommands.includes("pauseVideo"));
    await running(bridge);
    await finish(bridge);
    await page.waitForFunction(() => window.e2eCommands.includes("playVideo"));
    assert.deepEqual(
        [await commands(page, "pauseVideo"), await commands(page, "playVideo")],
        [1, 1],
    );
    const trace = await traced(
        bridge,
        (row) => row.event === "a2ui.page" && row.report === "media_resumed",
    );
    assert.deepEqual(
        rows(trace, "a2ui.page")
            .filter((row) => row.report.startsWith("media_"))
            .map((row) => [row.report, row.reason ?? null]),
        [
            ["media_playing", null],
            ["media_paused", "listening"],
            ["media_resumed", null],
        ],
    );
    // The video id is in the delegation payload rows (trace.payloads) only;
    // the embed URL is in none.
    const payload = (row) => String(row.event).startsWith("delegation.");
    for (const [value, skip] of [
        ["e2eVideo_01", payload],
        ["youtube-nocookie", () => false],
        ["enablejsapi", () => false],
    ])
        assert.deepEqual(
            trace
                .filter((row) => !skip(row))
                .map((row) => JSON.stringify(row))
                .filter((line) => line.includes(value)),
            [],
            `no trace row holds ${value}`,
        );
    assert.deepEqual(aborted, []);
    await bridge.stop();
});

/** A world whose page plays `videoId`; resolves once the bridge heard it play. */
async function playing(t, videoId) {
    const bridge = await world(t);
    const opened = await openPage(t, browser, bridge, {
        stubs: { [EMBED]: embedRoute("playing") },
    });
    await opened.page.locator('[data-ui-state="ready"]').waitFor();
    await wake(bridge);
    await render(bridge, video("clip", videoId));
    await traced(
        bridge,
        (row) => row.event === "a2ui.page" && row.report === "media_playing",
    );
    return { bridge, ...opened };
}

test("with a video playing, the models know the screen and a stop closes it", async (t) => {
    const { bridge, page, aborted } = await playing(t, "e2eVideo_02");
    // Every call with the screen carries the rules; the call began before the video.
    const instructions = bridge.codex.instructions();
    for (const rule of [
        "call screen_control first: close for stop",
        "A question, such as what time is it, is never a request to end the call",
        "say only a brief okay, never goodbye",
        "Screen at call start: nothing.",
    ])
        assert.ok(instructions.includes(rule), `instructions say ${rule}`);
    await finish(bridge);
    // A wake on the retained call tells the voice what the screen shows now.
    await rewake(bridge);
    assert.match(
        bridge.codex.quiet().at(-1),
        /\nScreen now: WebVideo \(playing\)\.$/,
    );
    // "Stop the video.": the runner closes it, and the call goes on.
    assert.deepEqual(
        await call(bridge, "screen_control", { action: "close" }),
        {
            success: true,
            value: { closed: "clip", component: "WebVideo" },
        },
    );
    await page.locator(".pack-surface").waitFor({ state: "detached" });
    const trace = await traced(
        bridge,
        (row) => row.event === "a2ui.surface" && row.op === "deleted",
    );
    assert.deepEqual(
        rows(trace, "a2ui.surface").find((row) => row.op === "deleted"),
        { op: "deleted", surface_id: "clip", reason: "voice" },
    );
    await finish(bridge);
    assert.deepEqual(aborted, []);
    await bridge.stop();
});

test("a video that ends closes after a short hold, its end traced once", async (t) => {
    const { bridge, page, aborted } = await playing(t, "e2eVideo_03");
    const embed = page.frames().find((frame) => frame.url().startsWith(EMBED));
    // The embed says it ended, and repeats it as its state info does.
    await embed.evaluate(() => {
        const send = (body) =>
            parent.postMessage(
                JSON.stringify({ ...body, channel: "widget" }),
                "*",
            );
        send({ event: "onStateChange", info: 0 });
        send({ event: "infoDelivery", info: { playerState: 0 } });
        send({ event: "onStateChange", info: 0 });
    });
    const ended = Date.now();
    const trace = await traced(
        bridge,
        (row) => row.event === "a2ui.surface" && row.op === "deleted",
    );
    const held = Date.now() - ended;
    assert.ok(held >= 4000, `the surface closed after ${held} ms`);
    assert.deepEqual(
        rows(trace, "a2ui.page")
            .filter((row) => row.report.startsWith("media_"))
            .map((row) => row.report),
        ["media_playing", "media_ended"],
    );
    assert.deepEqual(
        rows(trace, "a2ui.surface").find((row) => row.op === "deleted"),
        { op: "deleted", surface_id: "clip", reason: "ended" },
    );
    await page.locator(".pack-surface").waitFor({ state: "detached" });
    await finish(bridge);
    assert.deepEqual(aborted, []);
    await bridge.stop();
});

for (const mode of ["error150", "silent"])
    test(`an embed that is refused (${mode}) becomes a card and reaches the running delegation`, async (t) => {
        const bridge = await world(t);
        // A silent embed is refused by the page's 10 s ready timer, so that
        // case runs on the page's fake clock.
        const silent = mode === "silent";
        const { page, aborted, posted } = await openPage(t, browser, bridge, {
            stubs: { [EMBED]: embedRoute(mode) },
            fakeTimers: silent,
        });
        await page.locator('[data-ui-state="ready"]').waitFor();
        await wake(bridge);
        const before = bridge.codex.texts().length;
        // An installed clock still flows with real time: stop it a second
        // ahead, so the ready timer only moves when the case runs it.
        if (silent)
            await page.clock.pauseAt(
                (await page.evaluate(() => Date.now())) + 1000,
            );
        await render(bridge, video("clip", "e2eRefused1"));
        await posted((message) => message.action?.name === "echo.rendered");
        const card = page.getByText("This video can't play here");
        const frame = page.locator(".pack-surface iframe");
        if (silent) {
            // The iframe arms the timer as it is drawn: still waiting at
            // 9.9 s, refused at 10 s.
            await frame.waitFor({ state: "attached" });
            await page.clock.runFor(9900);
            assert.equal(await card.count(), 0, "a card before 10 s");
            assert.equal(await frame.count(), 1);
            await page.clock.runFor(100);
            await card.waitFor();
        } else {
            const drawn = Date.now();
            await card.waitFor({ timeout: 12000 });
            const waited = Date.now() - drawn;
            assert.ok(waited <= 10500, `the card came after ${waited} ms`);
        }
        assert.equal(await frame.count(), 0);
        const refused = await posted((message) => message.error);
        assert.deepEqual(
            [refused.error.code, refused.error.surfaceId],
            ["EMBED_REFUSED", "clip"],
        );
        const texts = await bridge.codex.appended(before + 1);
        assert.match(
            texts.at(-1),
            /^Screen note EMBED_REFUSED on surface clip: /,
        );
        const trace = await traced(
            bridge,
            (row) =>
                row.event === "a2ui.page" && row.report === "embed_refused",
        );
        assert.deepEqual(
            rows(trace, "a2ui.page")
                .filter((row) => row.report === "embed_refused")
                .map((row) => row.surface_id),
            ["clip"],
        );
        assert.deepEqual(rows(trace, "a2ui.action"), []);
        if (mode === "error150") {
            await rest(bridge, page);
            await holdFace(page);
            const numbers = await assertRubric(page, "refused");
            console.log(
                "refused rubric",
                JSON.stringify(numbers.surface),
                numbers.fill,
                numbers.colours,
                numbers.texts
                    .map((t) => `${t.size}px/${t.contrast.toFixed(1)}`)
                    .join(" "),
            );
            await matchReference(page, "catalog/refused");
        } else await finish(bridge);
        assert.deepEqual(aborted, []);
        await bridge.stop();
    });
