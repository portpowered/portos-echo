// `make e2e-a2ui`, step 6: Map and maps_route on the real bridge (design 6.2
// and 6.3): the fake Routes API sees the key only in its header, the stub
// map draws the route and its markers under the summary; without a key Map
// and maps_route do not exist; the trace never holds a place, a summary, a
// URL path or the key.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { MAPS, mapsRoute } from "../../support/google.mjs";
import {
    IMAGES,
    answer,
    finish,
    images,
    render,
    rest,
    rows,
    traced,
    wake,
} from "../stubs.mjs";
import { assertRubric, holdFace, matchReference } from "../rubric.mjs";
import { launchBrowser, openPage, world } from "../world.mjs";
import {
    ECHO,
    HOME,
    KEY,
    counted,
    gallery,
    mapsConfig,
    routes,
} from "./parts.mjs";

let browser;
before(async () => (browser = await launchBrowser()));
after(() => browser?.close());

const map = (id, values) => ({
    version: "1.0",
    createSurface: {
        surfaceId: id,
        catalogId: ECHO,
        components: [{ id: "root", component: "Map", ...values }],
    },
});

/** HH:MM in UTC, the page's time zone. */
const hhmm = (at) => new Date(at).toISOString().slice(11, 16);

test("maps_route sends the key in a header and a Map draws the route under its summary", async (t) => {
    const fake = await routes(t);
    const bridge = await world(t, { extra: mapsConfig(fake.origin) });
    const scripts = [];
    const { page, aborted, posted } = await openPage(t, browser, bridge, {
        stubs: { [MAPS]: mapsRoute(scripts) },
    });
    await page.locator('[data-ui-state="ready"]').waitFor();
    await wake(bridge);
    const asked = Date.now();
    const [result] = await bridge.codex.delegate("drive to the square", [
        ["maps_route", { destination: "Synthetic Square 1" }],
    ]);
    // The runner's model saw maps_route offered on the turn that called it.
    assert.ok(bridge.codex.tools().includes("maps_route"));
    const route = answer(result);
    assert.equal(route.success, true, JSON.stringify(route.value));
    // The fake Routes API saw one request, keyed in its header only.
    assert.equal(fake.seen.length, 1);
    const [request] = fake.seen;
    assert.equal(request.method, "POST");
    assert.equal(request.url, "/directions/v2:computeRoutes");
    assert.equal(request.headers["x-goog-api-key"], KEY);
    assert.ok(!request.url.includes(KEY), "the key is not in the URL");
    assert.deepEqual(request.body.origin, {
        location: { latLng: { latitude: 52.52, longitude: 13.4 } },
    });
    assert.deepEqual(request.body.destination, {
        address: "Synthetic Square 1",
    });
    const { route: line, summary, markers } = route.value;
    assert.deepEqual(
        [summary.duration, summary.distance, markers.length],
        ["25 min", "18 km", 2],
    );
    assert.deepEqual(
        await render(bridge, map("route", { route: line, summary, markers })),
        { success: true, value: { surface_id: "route" } },
    );
    await posted((message) => message.action?.name === "echo.rendered");
    await page.waitForFunction(() => window.e2eMaps?.markers === 2);
    assert.deepEqual(await page.evaluate(() => ({ ...window.e2eMaps })), {
        loads: 1,
        keyed: true,
        maps: 1,
        polylines: 1,
        markers: 2,
    });
    assert.equal(scripts.length, 1);
    const text = await page.locator(".echo-map-summary").textContent();
    assert.ok(text.startsWith("25 min · 18 km · arrive "), text);
    // The bridge's clock is the real one: the arrival is the ask plus 25
    // minutes, within the minute the call took.
    const arrival = text.slice(-5);
    assert.ok(
        [hhmm(asked + 25 * 60000), hhmm(Date.now() + 25 * 60000)].includes(
            arrival,
        ),
        `arrival ${arrival}`,
    );
    // The shot: the same route with the arrival at the page's fixed clock.
    await render(bridge, {
        version: "1.0",
        updateComponents: {
            surfaceId: "route",
            components: [
                {
                    id: "root",
                    component: "Map",
                    route: line,
                    markers,
                    summary: { ...summary, arriveBy: "2026-11-21T10:06:00Z" },
                },
            ],
        },
    });
    await page
        .locator(".echo-map-summary", { hasText: "arrive 10:06" })
        .waitFor();
    await rest(bridge, page);
    await holdFace(page);
    const numbers = await assertRubric(page, "map");
    console.log(
        "map rubric",
        JSON.stringify(numbers.surface),
        numbers.fill,
        numbers.colours,
        numbers.texts
            .map((t) => `${t.size}px/${t.contrast.toFixed(1)}`)
            .join(" "),
    );
    await matchReference(page, "catalog/map");
    // The trace: structure only.
    const trace = await bridge.trace();
    assert.deepEqual(rows(trace, "a2ui.catalog"), [{ map: true }]);
    assert.deepEqual(rows(trace, "maps.route"), [
        { status: "ok", travel: "drive" },
    ]);
    // The key, home and the Routes origin are in no row at all; the route
    // itself only in the delegation payload rows (trace.payloads).
    const all = trace.map((row) => JSON.stringify(row));
    for (const value of [
        KEY,
        HOME,
        fake.origin,
        "computeRoutes",
        "maps/api/js",
    ])
        assert.deepEqual(
            all.filter((line) => line.includes(value)),
            [],
            `no trace row holds ${value}`,
        );
    const lines = trace
        .filter((row) => !String(row.event).startsWith("delegation."))
        .map((row) => JSON.stringify(row));
    for (const value of [
        "directions",
        "Synthetic Square",
        "52.52",
        "-120.2",
        "-120.95",
        "_p~iF",
        "25 min",
        "18 km",
    ])
        assert.deepEqual(
            lines.filter((line) => line.includes(value)),
            [],
            `no trace row holds ${value}`,
        );
    assert.deepEqual(aborted, []);
    await bridge.stop();
});

test("without a Maps key there is no Map and no maps_route; the gallery still works", async (t) => {
    const bridge = await world(t);
    const stub = await images(t);
    const scripts = [];
    const { page, aborted, posted } = await openPage(t, browser, bridge, {
        stubs: { [IMAGES]: stub.route, [MAPS]: mapsRoute(scripts) },
    });
    await page.locator('[data-ui-state="ready"]').waitFor();
    await wake(bridge);
    const [skill] = await bridge.codex.delegate("how does the screen work", [
        ["read_skill", { name: "echo-screen" }],
    ]);
    // What the runner's model is offered and told, seen on its first turn.
    const tools = bridge.codex.tools();
    assert.ok(tools.includes("screen_render") && tools.includes("read_skill"));
    assert.ok(!tools.includes("maps_route"), tools.join(" "));
    // Neither the instructions nor the screen skill name Map.
    const instructions = bridge.codex.instructions();
    assert.ok(instructions.includes("echo-screen"), "the skill is listed");
    assert.doesNotMatch(instructions, /\bMap\b|maps_route/);
    const body = skill.contentItems.map((item) => item.text).join("\n");
    assert.match(body, /## Gallery/);
    assert.doesNotMatch(body, /\bMap\b|maps_route/);
    // A Map is refused with Map named; so is a component nobody knows.
    const refused = await render(bridge, map("route", { zoom: 3 }));
    assert.equal(refused.success, false);
    assert.equal(refused.value.error, "not_offered");
    assert.match(refused.value.detail, /\bMap\b/);
    const unknown = await render(bridge, {
        version: "1.0",
        createSurface: {
            surfaceId: "odd",
            catalogId: ECHO,
            components: [{ id: "root", component: "Carousel" }],
        },
    });
    assert.equal(unknown.success, false);
    assert.match(JSON.stringify(unknown.value), /Carousel/);
    const trace = await traced(bridge, (row) => row.event === "a2ui.catalog");
    assert.deepEqual(rows(trace, "a2ui.catalog"), [{ map: false }]);
    assert.deepEqual(rows(trace, "maps.route"), []);
    // The gallery case still passes.
    await render(bridge, gallery());
    await posted((message) => message.action?.name === "echo.rendered");
    await counted(page, "1 of 4");
    await page.waitForFunction(
        () =>
            [...document.querySelectorAll(".echo-gallery-image")].filter(
                (image) => image.naturalWidth > 0,
            ).length === 4,
    );
    await finish(bridge);
    assert.equal(scripts.length, 0, "no request reached maps.googleapis.com");
    assert.equal(await page.evaluate(() => typeof window.google), "undefined");
    assert.deepEqual(aborted, []);
    await bridge.stop();
});
