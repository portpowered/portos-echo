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
    const { aborted } = await openPage(t, browser, bridge);
    bridge.satellite.wake();
    await bridge.codex.connected();
    assert.deepEqual(await bridge.codex.delegate("say hello", []), []);
    // Without agent tools the runner's model gets its own two session tools,
    // the three screen tools (design 4.4, amended for step 5), screen_camera_frame
    // while the screen serves camera live views, and read_skill for the built-in
    // echo-screen skill (step 6); no Maps key, no maps_route.
    // The screen's emotion tools and the bridge's audio tools precede read_skill.
    // With a home, the six connection tools precede the wake tools.
    assert.deepEqual(bridge.codex.tools(), [
        "extend_session",
        "end_session",
        "screen_render",
        "screen_close",
        "screen_control",
        "screen_camera_frame",
        "show_emotion",
        "list_emotes",
        "get_emote",
        "save_emote",
        "remove_emote",
        "play_audio",
        "stop_audio",
        "upload_file",
        "read_skill",
        "list_connections",
        "connect_service",
        "connect_status",
        "cancel_connect",
        "disconnect_service",
        "set_connection_approval",
        "set_timer",
        "set_schedule",
        "update_wake",
        "list_wakes",
        "cancel_wake",
        "start_loop",
        "stop_loop",
        "watch",
    ]);
    bridge.codex.speak("Hello.");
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
    assert.deepEqual(aborted, []);
    await bridge.stop();
});

test("armed Timer tiles show a countdown and stop only their own wake", async (t) => {
    const bridge = await world(t);
    const { page, aborted, posted } = await openPage(t, browser, bridge, {
        fakeTimers: true,
    });
    bridge.satellite.wake();
    await bridge.codex.connected();
    const results = await bridge.codex.delegate(
        "show and arm an alarm and a timer",
        [
            [
                "screen_render",
                {
                    messages: [
                        {
                            version: "1.0",
                            createSurface: {
                                surfaceId: "reading",
                                catalogId:
                                    "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
                                components: [
                                    {
                                        id: "root",
                                        component: "Text",
                                        text: "Reading list",
                                    },
                                ],
                            },
                        },
                    ],
                },
            ],
            [
                "start_loop",
                { label: "Alarm", every_seconds: 90, prompt: "Synthetic tick" },
            ],
            ["set_timer", { label: "Tea", in_seconds: 120 }],
        ],
    );
    assert.equal(results.length, 3);
    const panel = page.getByRole("region", { name: "Agent content" });
    const alarm = panel.locator("echo-countdown").filter({ hasText: "Alarm" });
    const tea = panel.locator("echo-countdown").filter({ hasText: "Tea" });
    const alarmStop = alarm.getByRole("button", { name: "Stop", exact: true });
    const teaStop = tea.getByRole("button", { name: "Stop", exact: true });
    await alarmStop.waitFor();
    await teaStop.waitFor();
    assert.equal(await panel.getAttribute("data-placed"), "side");
    const endsAtMs = await alarm.evaluate((element) => element.endsAtMs);
    for (const seconds of [4, 3]) {
        await page.clock.setFixedTime(endsAtMs - seconds * 1000);
        await page.clock.runFor(1000);
        assert.equal(
            await alarm.getByRole("timer").textContent(),
            `0:0${seconds}`,
        );
    }
    await page.reload();
    await alarmStop.waitFor();
    assert.equal(await alarm.getByRole("timer").textContent(), "0:03");
    await page.setViewportSize({ width: 360, height: 600 });
    await panel.and(page.locator('[data-placed="full"]')).waitFor();
    const box = await teaStop.boundingBox();
    assert.ok(box && box.x >= 0 && box.x + box.width <= 360);
    await alarmStop.tap();
    const first = await posted((body) => body.action?.name === "echo.stopWake");
    assert.equal(first.action.surfaceId, "reading");
    assert.match(first.action.sourceComponentId, /-w_1$/);
    await alarm.waitFor({ state: "detached" });
    await teaStop.focus();
    assert.equal(
        await teaStop.evaluate((button) => button === document.activeElement),
        true,
    );
    await teaStop.press("Enter");
    await tea.waitFor({ state: "detached" });
    assert.equal(
        await panel.getByText("Reading list").textContent(),
        "Reading list",
    );
    assert.equal(
        await panel
            .getByRole("button", { name: "Close" })
            .evaluate((button) => button === document.activeElement),
        true,
    );
    const rows = await bridge.trace();
    assert.deepEqual(
        rows
            .filter((row) => row.event === "loop.stopped")
            .map(({ id, by }) => ({ id, by })),
        [{ id: "w_1", by: "screen" }],
    );
    assert.deepEqual(aborted, []);
    await bridge.stop();
});

test("the bridge's screen takes A2UI messages on /a2ui/actions", async (t) => {
    const bridge = await world(t);
    const { page, streams, aborted } = await openPage(t, browser, bridge);
    await page.locator('[data-ui-state="ready"]').waitFor();
    assert.ok(
        streams.length > 0 &&
            streams.every(
                (query) => new URLSearchParams(query).get("a2ui") === "1",
            ),
        "the page opts in with a2ui=1",
    );
    const action = JSON.stringify({
        version: "1.0",
        action: {
            name: "echo.close",
            surfaceId: "s1",
            sourceComponentId: "echo.page",
            timestamp: "2026-11-21T09:41:00.000Z",
            context: {},
        },
    });
    const post = (token, body, origin = bridge.origin) =>
        fetch(bridge.origin + "/a2ui/actions?token=" + token, {
            method: "POST",
            headers: { "Content-Type": "application/json", Origin: origin },
            body,
        }).then((response) => response.status);
    assert.deepEqual(
        [
            await post(bridge.pairing, action),
            await post(
                bridge.pairing,
                '{"version":"1.0","callAgentFunction":{}}',
            ),
            await post("wrong-pairing", action),
            await post(bridge.pairing, action, "http://127.0.0.1:1"),
        ],
        [204, 400, 401, 403],
    );
    assert.deepEqual(aborted, []);
    await bridge.stop();
});
