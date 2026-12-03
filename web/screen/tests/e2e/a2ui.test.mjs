// `make e2e-a2ui`: the A2UI screen feature end to end (design 2026-12-02-a2ui-screen.md, section 6.2).
// Step 3 proves the harness: the face at rest, measured and matched to its synthetic reference, and
// one spoken turn through the real bridge, its Live seam and its runner seam.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { holdFace, intersects, layout, matchReference } from "./rubric.mjs";
import { height, launchBrowser, openPage, width, world } from "./world.mjs";

/** The trace once it holds `event`; the bridge writes rows as they happen. */
async function waitForTrace(bridge, event) {
    for (;;) {
        const rows = await bridge.trace();
        if (rows.some((row) => row.event === event)) return rows;
        await new Promise((resolve) => setTimeout(resolve, 50));
    }
}

let browser;
before(async () => (browser = await launchBrowser()));
after(() => browser?.close());

test("face at rest fills the stage and matches its reference", async (t) => {
    const bridge = await world(t);
    const { page, aborted } = await openPage(t, browser, bridge);
    await holdFace(page);
    const ui = await page.evaluate(
        () => document.querySelector("[data-ui-state]")?.dataset.uiState,
    );
    assert.equal(ui, "ready");
    const boxes = await layout(page);
    assert.deepEqual(boxes.stage, { x: 0, y: 0, width, height });
    assert.equal(boxes.surface, null, "no surface is open");
    for (const name of ["clock", "date", "gear"]) {
        const box = boxes[name];
        assert.ok(box && box.width > 0 && box.height > 0, `${name} is shown`);
        assert.ok(
            box.x >= 0 &&
                box.y >= 0 &&
                box.x + box.width <= width &&
                box.y + box.height <= height,
            `${name} is not clipped: ${JSON.stringify(box)}`,
        );
    }
    assert.equal(intersects(boxes.clock, boxes.gear), false);
    assert.equal(
        await page.locator(".pack-clock").textContent(),
        "09:41 AM",
        "the fixed clock reads the test's time",
    );
    await matchReference(page, "face");
    assert.deepEqual(aborted, [], "the page fetched nothing off the bridge");
    await bridge.stop();
});

test("a spoken turn runs through the Live and runner seams", async (t) => {
    const bridge = await world(t);
    await openPage(t, browser, bridge);
    bridge.satellite.wake();
    await bridge.codex.connected();
    // Without agent tools the voice session offers only its own two tools;
    // step 5 adds screen_render, screen_close and screen_control here.
    assert.deepEqual(await bridge.codex.delegate("say hello"), {
        append: "browser-turn",
        tools: ["extend_session", "end_session"],
        content: [{ type: "input_text", text: "Hello." }],
    });
    bridge.codex.speak();
    await bridge.satellite.received("audio-stop");
    const rows = await waitForTrace(bridge, "reply.played");
    const count = (event) => rows.filter((row) => row.event === event).length;
    assert.deepEqual(
        [
            "call.live_connected",
            "delegation.created",
            "delegation.resolved",
            "reply.played",
        ].map(count),
        [1, 1, 1, 1],
    );
    await bridge.stop();
});
