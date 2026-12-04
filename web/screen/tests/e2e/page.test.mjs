// `make e2e-a2ui`: the page draws what the real bridge's runner tools send
// and posts back to /a2ui/actions (design 6.2 and 6.3: steps from basic
// components, no navigation, renderer fault, pause on listening and by voice,
// and the screenshot rubric). Step 5 moved these cases from a test-played
// screen server onto the real bridge and its fake runner.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { assertRubric, holdFace, layout, matchReference } from "./rubric.mjs";
import {
    BASIC,
    MEDIA,
    STEPS,
    call,
    finish,
    media,
    ready,
    recipe,
    render,
    rest,
    rewake,
    running,
    rows,
    text,
    traced,
    visible,
    wake,
} from "./stubs.mjs";
import { height, launchBrowser, openPage, width, world } from "./world.mjs";

let browser;
before(async () => (browser = await launchBrowser()));
after(() => browser?.close());

test("steps from basic components draw, move by action and close to the face", async (t) => {
    const bridge = await world(t);
    const { page, aborted, streams, messages, posted } = await openPage(
        t,
        browser,
        bridge,
    );
    await ready(page);
    assert.ok(
        streams.every(
            (query) => new URLSearchParams(query).get("a2ui") === "1",
        ),
        "the page opts in with a2ui=1",
    );
    await wake(bridge);
    assert.deepEqual(await render(bridge, recipe()), {
        success: true,
        value: { surface_id: "recipe" },
    });
    const rendered = await posted(
        (message) => message.action?.name === "echo.rendered",
    );
    assert.equal(rendered.action.surfaceId, "recipe");
    const steps = await page.evaluate(() =>
        [...document.querySelectorAll(".pack-surface a2ui-basic-text")]
            .map((node) => node.textContent.trim())
            .filter((value) => /^\d\. /.test(value)),
    );
    assert.deepEqual(steps, STEPS, "3 step texts in order");
    const boxes = await layout(page);
    assert.deepEqual(
        { x: boxes.stage.x, y: boxes.stage.y },
        { x: 12, y: 12 },
        "the face is the badge",
    );
    assert.deepEqual(
        [boxes.stage.width, boxes.stage.height],
        [144, 90],
        "badge size",
    );
    // The face rests once the run ends; the surface stays.
    await rest(bridge, page);
    assert.equal(await visible(page), true, "the surface outlives the run");
    await holdFace(page);
    const numbers = await assertRubric(page, "steps");
    console.log("steps rubric", JSON.stringify(numbers.surface), numbers.fill);
    await matchReference(page, "steps");
    // Next reaches the running call as user text; the runner moves the step.
    await rewake(bridge);
    await page.getByRole("button", { name: "Next" }).click();
    const [next] = await bridge.codex.appended(1);
    assert.equal(
        next,
        "Screen action next_step on surface recipe. Context: {}. Screen data: " +
            JSON.stringify({ current: "Now: " + STEPS[0] }),
    );
    assert.deepEqual(
        await render(bridge, {
            version: "1.0",
            updateDataModel: {
                surfaceId: "recipe",
                path: "/current",
                value: "Now: " + STEPS[1],
            },
        }),
        { success: true, value: { surface_id: "recipe" } },
    );
    await page
        .locator(".pack-surface a2ui-basic-text", { hasText: /^Now: 2\. Rest/ })
        .waitFor();
    await page.getByRole("button", { name: "Back" }).click();
    const texts = await bridge.codex.appended(2);
    assert.match(texts[1], /^Screen action previous_step on surface recipe\./);
    assert.match(texts[1], /"current":"Now: 2\. Rest/);
    // Close: the page lets go at once and tells the bridge.
    await page.getByRole("button", { name: "Close" }).click();
    const closed = await posted(
        (message) => message.action?.name === "echo.close",
    );
    assert.equal(closed.action.surfaceId, "recipe");
    assert.equal(await visible(page), false, "no surface after close");
    const trace = await traced(
        bridge,
        (row) => row.event === "a2ui.surface" && row.op === "deleted",
    );
    assert.deepEqual(
        rows(trace, "a2ui.action").map((row) => [row.name, row.routed]),
        [
            ["next_step", "delegation"],
            ["previous_step", "delegation"],
            ["echo.close", "bridge"],
        ],
    );
    assert.deepEqual(
        rows(trace, "a2ui.surface").find((row) => row.op === "deleted"),
        { op: "deleted", surface_id: "recipe", reason: "touch" },
    );
    await rest(bridge, page);
    const face = await layout(page);
    assert.deepEqual(face.stage, { x: 0, y: 0, width, height });
    await holdFace(page);
    await matchReference(page, "face");
    const errors = messages.filter((message) => message.error);
    assert.deepEqual(errors, [], "the page reported no error");
    assert.deepEqual(aborted, []);
    await bridge.stop();
});

test("no navigation: openUrl is refused and a link in text goes nowhere", async (t) => {
    const bridge = await world(t);
    const { page, aborted, posted } = await openPage(t, browser, bridge);
    await ready(page);
    const start = page.url();
    await wake(bridge);
    const refused = await render(bridge, {
        version: "1.0",
        createSurface: {
            surfaceId: "away",
            catalogId: BASIC,
            components: [
                {
                    id: "root",
                    component: "Button",
                    child: "label",
                    action: {
                        functionCall: {
                            "@call": "openUrl",
                            args: { url: "https://example.com/" },
                        },
                    },
                },
                text("label", "Open"),
            ],
        },
    });
    assert.equal(refused.success, false);
    assert.deepEqual(
        [refused.value.error, refused.value.at],
        ["function", "openUrl"],
    );
    assert.equal(await visible(page), false, "the refused surface never shows");
    await render(bridge, {
        version: "1.0",
        createSurface: {
            surfaceId: "link",
            catalogId: BASIC,
            components: [
                { id: "root", component: "Column", children: ["words"] },
                text("words", "Read more at https://example.com/pandas"),
            ],
        },
    });
    await posted(
        (message) =>
            message.action?.name === "echo.rendered" &&
            message.action.surfaceId === "link",
    );
    assert.equal(await page.locator(".pack-surface a[href]").count(), 0);
    await page.locator(".pack-surface .a2ui-text").first().click();
    assert.equal(page.url(), start, "the page did not navigate");
    assert.equal(page.context().pages().length, 1, "no new page opened");
    assert.deepEqual(aborted, []);
    await finish(bridge);
    await bridge.stop();
});

test("a renderer fault drops the surface, reports RENDER_FAILED and is not replayed", async (t) => {
    const bridge = await world(t);
    const { page, aborted, posted } = await openPage(t, browser, bridge, {
        // Make every basic Text throw while it draws.
        init: () => {
            const define = customElements.define.bind(customElements);
            customElements.define = (name, element, options) => {
                if (name === "a2ui-basic-text")
                    element.prototype.render = () => {
                        throw new Error("synthetic render fault");
                    };
                define(name, element, options);
            };
        },
    });
    await ready(page);
    await wake(bridge);
    await render(bridge, recipe());
    const failed = await posted((message) => message.error);
    assert.deepEqual(
        [failed.error.code, failed.error.surfaceId],
        ["RENDER_FAILED", "recipe"],
    );
    assert.equal(await visible(page), false);
    const face = await layout(page);
    assert.deepEqual(face.stage, { x: 0, y: 0, width, height });
    const trace = await traced(
        bridge,
        (row) => row.event === "a2ui.surface" && row.op === "deleted",
    );
    assert.deepEqual(
        rows(trace, "a2ui.surface").find((row) => row.op === "deleted"),
        { op: "deleted", surface_id: "recipe", reason: "render_failed" },
    );
    await page.reload();
    await page.locator(".pack-stage").waitFor();
    assert.equal(
        await visible(page),
        false,
        "a dropped surface is not replayed",
    );
    assert.deepEqual(aborted, []);
    await finish(bridge);
    await bridge.stop();
});

test("media pauses while the user speaks, resumes after, and pauses and plays by voice", async (t) => {
    const bridge = await world(t);
    const { page, aborted, posted } = await openPage(t, browser, bridge, {
        stubs: { [MEDIA]: await media() },
    });
    await ready(page);
    await wake(bridge);
    await render(bridge, {
        version: "1.0",
        createSurface: {
            surfaceId: "clip",
            catalogId: BASIC,
            components: [
                { id: "root", component: "Column", children: ["video"] },
                {
                    id: "video",
                    component: "Video",
                    url: MEDIA + "/clip.webm",
                },
            ],
        },
    });
    await posted((message) => message.action?.name === "echo.rendered");
    const video = page.locator(".pack-surface video");
    await video.evaluate(async (node) => {
        node.loop = true;
        node.muted = true;
        await node.play();
    });
    const reported = (state, reason) =>
        posted(
            (message) =>
                message.action?.name === "echo.media" &&
                message.action.context.state === state &&
                (reason === undefined ||
                    message.action.context.reason === reason),
        );
    // A basic video reports its first play, as WebVideo does.
    assert.deepEqual((await reported("playing")).action.context, {
        state: "playing",
    });
    // By voice: the runner's screen_control pauses and plays the clip.
    assert.deepEqual(
        await call(bridge, "screen_control", { action: "pause" }),
        {
            success: true,
            value: {
                surface_id: "clip",
                component: "Video",
                sent: "media.pause",
                media: "paused",
            },
        },
    );
    assert.deepEqual((await reported("paused")).action.context, {
        state: "paused",
        reason: "voice",
    });
    assert.equal(await video.evaluate((node) => node.paused), true);
    await call(bridge, "screen_control", { action: "play" });
    assert.deepEqual((await reported("playing", "voice")).action.context, {
        state: "playing",
        reason: "voice",
    });
    await page.waitForFunction(
        () => !document.querySelector(".pack-surface video").paused,
    );
    // The run ends with the clip playing; the face rests.
    await rest(bridge, page);
    assert.equal(await video.evaluate((node) => node.paused), false);
    // A wake: the clip pauses while the user speaks.
    t.diagnostic("listening");
    bridge.satellite.wake();
    const paused = await posted(
        (message) =>
            message.action?.name === "echo.media" &&
            message.action.context.reason === "listening",
    );
    assert.deepEqual(paused.action.context, {
        state: "paused",
        reason: "listening",
    });
    assert.equal(await video.evaluate((node) => node.paused), true);
    // The turn is over: the clip goes on.
    t.diagnostic("end");
    await running(bridge);
    await finish(bridge);
    t.diagnostic("resumed");
    const resumed = await reported("resumed");
    assert.deepEqual(resumed.action.context, { state: "resumed" });
    await page.waitForFunction(
        () => !document.querySelector(".pack-surface video").paused,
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
            ["media_paused", "voice"],
            ["media_playing", "voice"],
            ["media_paused", "listening"],
            ["media_resumed", null],
        ],
    );
    assert.deepEqual(aborted, []);
    await bridge.stop();
});
