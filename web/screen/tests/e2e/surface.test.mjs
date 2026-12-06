// `make e2e-a2ui`, step 5: the bridge's surface store and its routes (design
// 4.4, 6.2 and 6.3): a picture row from a loopback image server, close by
// touch and by voice, idle close and a scroll restarting it, reconnect replay,
// the crash loop, an action after the call ended, and a trace that holds
// structure and no values.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import {
    IMAGES,
    STEPS,
    call,
    finish,
    images,
    pictures,
    ready,
    recipe,
    render,
    rest,
    rewake,
    rows,
    running,
    traced,
    visible,
    wake,
} from "./stubs.mjs";
import { assertRubric, holdFace, matchReference } from "./rubric.mjs";
import { launchBrowser, openPage, world } from "./world.mjs";

let browser;
before(async () => (browser = await launchBrowser()));
after(() => browser?.close());

const deleted = (trace) =>
    rows(trace, "a2ui.surface")
        .filter((row) => row.op === "deleted")
        .map((row) => [row.surface_id, row.reason]);

/** Count the `a2ui` SSE events the page received, by message kind. */
function countEvents() {
    window.e2eA2ui = [];
    const listen = EventSource.prototype.addEventListener;
    EventSource.prototype.addEventListener = function (
        type,
        listener,
        ...rest
    ) {
        if (type === "a2ui") {
            const counted = (event) => {
                window.e2eA2ui.push(Object.keys(JSON.parse(event.data))[1]);
                return listener.call(this, event);
            };
            return listen.call(this, type, counted, ...rest);
        }
        return listen.call(this, type, listener, ...rest);
    };
}

test("four pictures from a loopback server; closed by voice, then by touch", async (t) => {
    const bridge = await world(t);
    const stub = await images(t);
    const { page, aborted, posted } = await openPage(t, browser, bridge, {
        stubs: { [IMAGES]: stub.route },
    });
    await ready(page);
    await wake(bridge);
    assert.deepEqual(await render(bridge, pictures()), {
        success: true,
        value: { surface_id: "pandas" },
    });
    await posted((message) => message.action?.name === "echo.rendered");
    await page.waitForFunction(
        () =>
            [...document.querySelectorAll(".pack-surface img")].filter(
                (image) => image.complete && image.naturalWidth > 0,
            ).length === 4,
    );
    assert.deepEqual(
        await page.evaluate(() =>
            [...document.querySelectorAll(".pack-surface img")].map(
                (image) => image.naturalWidth,
            ),
        ),
        [960, 960, 960, 960],
    );
    assert.deepEqual(
        stub.paths.toSorted(),
        [1, 2, 3, 4].map((index) => `/panda-${index}.png`),
    );
    // The rubric and the reference, with the face at rest as its badge.
    await rest(bridge, page);
    await holdFace(page);
    const numbers = await assertRubric(page, "pictures");
    console.log(
        "pictures rubric",
        JSON.stringify(numbers.surface),
        numbers.fill,
        numbers.colours,
    );
    await matchReference(page, "pictures");
    // Close by voice, in a new run on the retained call.
    await rewake(bridge);
    assert.deepEqual(
        await call(bridge, "screen_control", { action: "close" }),
        {
            success: true,
            value: { closed: "pandas" },
        },
    );
    await page.locator(".pack-surface").waitFor({ state: "detached" });
    // A second surface, closed by touch.
    await render(bridge, pictures("again"));
    await posted(
        (message) =>
            message.action?.name === "echo.rendered" &&
            message.action.surfaceId === "again",
    );
    await page.getByRole("button", { name: "Close" }).click();
    assert.equal(await visible(page), false);
    const trace = await traced(
        bridge,
        (row) => row.event === "a2ui.surface" && row.op === "deleted",
        2,
    );
    assert.deepEqual(deleted(trace), [
        ["pandas", "voice"],
        ["again", "touch"],
    ]);
    assert.deepEqual(rows(trace, "a2ui.surface")[0], {
        op: "created",
        surface_id: "pandas",
        components: { Column: 1, Image: 4, Row: 1, Text: 1 },
        catalog_id:
            "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
        placement: "full",
    });
    assert.deepEqual(
        rows(trace, "a2ui.sent")
            .filter((row) => row.surface_id === "pandas")
            .map((row) => row.kind),
        ["createSurface", "deleteSurface"],
    );
    assert.deepEqual(aborted, []);
    await finish(bridge);
    await bridge.stop();
});

test("an untouched surface closes after screen.surface_idle_seconds", async (t) => {
    const bridge = await world(t, { screen: ["surface_idle_seconds = 2"] });
    const { page, aborted, posted } = await openPage(t, browser, bridge);
    await ready(page);
    await wake(bridge);
    const started = Date.now();
    await render(bridge, recipe());
    await posted((message) => message.action?.name === "echo.rendered");
    await page.locator(".pack-surface").waitFor({ state: "detached" });
    const waited = Date.now() - started;
    assert.ok(waited >= 1900 && waited < 8000, `closed after ${waited} ms`);
    const trace = await traced(bridge, (row) => row.op === "deleted");
    assert.deepEqual(deleted(trace), [["recipe", "idle"]]);
    assert.deepEqual(aborted, []);
    await finish(bridge);
    await bridge.stop();
});

test("scroll resets the idle close", async (t) => {
    const bridge = await world(t, { screen: ["surface_idle_seconds = 3"] });
    const { page, aborted, posted } = await openPage(t, browser, bridge);
    await ready(page);
    await wake(bridge);
    const started = Date.now();
    await render(bridge, recipe());
    await posted((message) => message.action?.name === "echo.rendered");
    // Two seconds in, a scroll by touch: the bridge hears echo.scroll and the
    // three idle seconds start again from it.
    await new Promise((resolve) => setTimeout(resolve, 2000));
    await page
        .locator(".pack-surface > a2ui-surface")
        .evaluate((node) => node.dispatchEvent(new Event("scroll")));
    await posted((message) => message.action?.name === "echo.scroll");
    await page.locator(".pack-surface").waitFor({ state: "detached" });
    const waited = Date.now() - started;
    assert.ok(waited >= 4800 && waited < 12000, `closed after ${waited} ms`);
    const trace = await traced(bridge, (row) => row.op === "deleted");
    assert.deepEqual(
        rows(trace, "a2ui.action").map((row) => [row.name, row.routed]),
        [["echo.scroll", "bridge"]],
    );
    assert.deepEqual(deleted(trace), [["recipe", "idle"]]);
    assert.deepEqual(aborted, []);
    await finish(bridge);
    await bridge.stop();
});

test("a reloaded page gets the open surface replayed as one createSurface", async (t) => {
    const bridge = await world(t);
    const { page, aborted, posted } = await openPage(t, browser, bridge, {
        init: countEvents,
    });
    await ready(page);
    await wake(bridge);
    await render(bridge, recipe(), {
        version: "1.0",
        updateDataModel: {
            surfaceId: "recipe",
            path: "/current",
            value: "Now: " + STEPS[2],
        },
    });
    await posted((message) => message.action?.name === "echo.rendered");
    assert.deepEqual(await page.evaluate(() => window.e2eA2ui), [
        "createSurface",
        "updateDataModel",
    ]);
    await page.reload();
    await page
        .locator(".pack-surface a2ui-basic-text", { hasText: /^Now: 3\. Cook/ })
        .waitFor();
    assert.deepEqual(await page.evaluate(() => window.e2eA2ui), [
        "createSurface",
    ]);
    assert.deepEqual(aborted, []);
    await finish(bridge);
    await bridge.stop();
});

test("three draws within 30 s are a crash loop: the bridge drops the surface", async (t) => {
    const bridge = await world(t);
    const { page, aborted, messages } = await openPage(t, browser, bridge);
    await ready(page);
    await wake(bridge);
    await render(bridge, recipe());
    const drawn = async (count) => {
        for (;;) {
            const found = messages.filter(
                (message) => message.action?.name === "echo.rendered",
            ).length;
            if (found >= count) return;
            await new Promise((resolve) => setTimeout(resolve, 50));
        }
    };
    await drawn(1);
    // The first reload replays the surface; the third draw stops it.
    await page.reload();
    await drawn(2);
    assert.equal(await visible(page), true, "the first reload replays it");
    await page.reload();
    await drawn(3);
    await page.locator(".pack-surface").waitFor({ state: "detached" });
    const trace = await traced(bridge, (row) => row.op === "deleted");
    assert.deepEqual(deleted(trace), [["recipe", "crash_loop"]]);
    await page.reload();
    await page.locator(".pack-stage").waitFor();
    assert.equal(await visible(page), false, "a crash loop is not replayed");
    assert.deepEqual(aborted, []);
    await finish(bridge);
    await bridge.stop();
});

test("an action after the call ended starts one session with the action as its first text", async (t) => {
    const bridge = await world(t);
    const { page, aborted, posted } = await openPage(t, browser, bridge);
    await ready(page);
    await wake(bridge);
    await render(bridge, recipe());
    await posted((message) => message.action?.name === "echo.rendered");
    // The run ends; the surface stays and nothing holds the call.
    await rest(bridge, page);
    const before = bridge.codex.texts().length;
    await page.getByRole("button", { name: "Next" }).click();
    const trace = await traced(bridge, (row) => row.event === "a2ui.action");
    assert.deepEqual(
        rows(trace, "a2ui.action").map((row) => [row.name, row.routed]),
        [["next_step", "new_delegation"]],
    );
    const texts = await bridge.codex.appended(before + 1);
    assert.deepEqual(texts.slice(before), [
        "Screen action next_step on surface recipe. Context: {}. Screen data: " +
            JSON.stringify({ current: "Now: " + STEPS[0] }),
    ]);
    // Close and gallery moves never reach a model.
    await page.getByRole("button", { name: "Close" }).click();
    await traced(bridge, (row) => row.op === "deleted");
    assert.equal(bridge.codex.texts().length, before + 1);
    assert.deepEqual(aborted, []);
    // The started session (listen: false) speaks its answer and ends.
    const completed = (row) => row.event === "bridge.run_completed";
    const runs = (await bridge.trace()).filter(completed).length;
    bridge.codex.speak("Step two: rest the batter.");
    await traced(bridge, completed, runs + 1);
    // After its text the start asked the voice, once, to answer it.
    assert.equal(bridge.codex.spoken().length, 1);
    await bridge.stop();
});

test("the trace holds the a2ui events with structure and never a value", async (t) => {
    const bridge = await world(t);
    const stub = await images(t);
    const { page, aborted, posted } = await openPage(t, browser, bridge, {
        stubs: { [IMAGES]: stub.route },
    });
    await ready(page);
    await wake(bridge);
    await render(bridge, pictures());
    await posted((message) => message.action?.name === "echo.rendered");
    await render(bridge, recipe());
    await posted(
        (message) =>
            message.action?.name === "echo.rendered" &&
            message.action.surfaceId === "recipe",
    );
    await running(bridge);
    await page.getByRole("button", { name: "Next" }).click();
    await bridge.codex.appended(1);
    const refused = await render(bridge, {
        version: "1.0",
        updateDataModel: { surfaceId: "elsewhere", value: { secret: 1 } },
    });
    assert.equal(refused.success, false);
    await call(bridge, "screen_close", {});
    const trace = await traced(
        bridge,
        (row) => row.event === "a2ui.surface" && row.reason === "tool",
    );
    const count = (event) => trace.filter((row) => row.event === event).length;
    assert.deepEqual(
        ["a2ui.catalog", "a2ui.tool", "a2ui.surface", "a2ui.action"].map(count),
        [1, 4, 4, 1],
    );
    assert.deepEqual(rows(trace, "a2ui.catalog"), [{ map: false }]);
    assert.deepEqual(rows(trace, "a2ui.tool"), [
        { name: "screen_render", ok: true },
        { name: "screen_render", ok: true },
        {
            name: "screen_render",
            ok: false,
            error: { code: "unknown_surface", at: "messages[0]" },
        },
        { name: "screen_close", ok: true },
    ]);
    assert.deepEqual(deleted(trace), [
        ["pandas", "replaced"],
        ["recipe", "tool"],
    ]);
    assert.deepEqual(
        rows(trace, "a2ui.page")
            .filter((row) => row.report === "rendered")
            .map((row) => row.surface_id),
        ["pandas", "recipe"],
    );
    const lines = trace
        .filter((row) => row.event.startsWith("a2ui."))
        .map((row) => JSON.stringify(row));
    for (const value of [
        "images.e2e.test",
        "panda-1",
        "size=large",
        "Red pandas",
        "Pancakes",
        "Whisk",
        "Now: ",
        "secret",
    ])
        assert.deepEqual(
            lines.filter((line) => line.includes(value)),
            [],
            `no a2ui trace row holds ${value}`,
        );
    assert.deepEqual(aborted, []);
    await finish(bridge);
    await bridge.stop();
});
