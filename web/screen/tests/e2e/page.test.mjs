// `make e2e-a2ui`, step 4: the page draws A2UI surfaces from the screen
// server's `a2ui` event and posts back to /a2ui/actions (design 6.2 and 6.3:
// steps from basic components, no navigation, renderer fault, pause on
// listening, and the screenshot rubric). The test plays the bridge through the
// production screen server; step 5 moves these cases onto the real bridge.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { after, before, test } from "node:test";
import { assertRubric, holdFace, layout, matchReference } from "./rubric.mjs";
import { openScreen, screen } from "./screen.mjs";
import { height, launchBrowser, width } from "./world.mjs";

const STEPS = [
    "1. Whisk the flour, eggs and milk",
    "2. Rest the batter for ten minutes",
    "3. Cook each side until golden",
];
const text = (id, value, variant) => ({
    id,
    component: "Text",
    text: value,
    ...(variant ? { variant } : {}),
});
const button = (id, label, name) => [
    {
        id,
        component: "Button",
        child: id + "_label",
        action: { event: { name } },
    },
    text(id + "_label", label),
];

function recipe(current = 0) {
    return {
        version: "1.0",
        createSurface: {
            surfaceId: "recipe",
            catalogId:
                "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
            dataModel: { current: "Now: " + STEPS[current] },
            components: [
                {
                    id: "root",
                    component: "Column",
                    children: ["title", "body", "current", "nav"],
                },
                text("title", "Pancakes"),
                { id: "body", component: "Row", children: ["steps", "items"] },
                {
                    id: "steps",
                    component: "Column",
                    children: ["s0", "s1", "s2"],
                    weight: 2,
                },
                ...STEPS.map((step, index) => text("s" + index, step)),
                {
                    id: "items",
                    component: "List",
                    children: ["i0", "i1"],
                    weight: 1,
                },
                text("i0", "Flour, 200 g"),
                text("i1", "Milk, 300 ml"),
                text("current", { "@path": "/current" }),
                { id: "nav", component: "Row", children: ["back", "next"] },
                ...button("back", "Back", "previous_step"),
                ...button("next", "Next", "next_step"),
            ],
        },
    };
}

const visible = (page) =>
    page.evaluate(
        () => !!document.querySelector(".pack-surface:not([hidden])"),
    );

// The page is ready and the pack has mounted its stage (it loads after the
// first state).
async function ready(page) {
    await page.locator('[data-ui-state="ready"]').waitFor();
    await page.locator(".pack-stage").waitFor();
}

let browser;
before(async () => (browser = await launchBrowser()));
after(() => browser?.close());

test("steps from basic components draw, move by action and close to the face", async (t) => {
    const server = await screen(t);
    const { page, aborted, streams } = await openScreen(t, browser, server);
    await ready(page);
    assert.ok(
        streams.every(
            (query) => new URLSearchParams(query).get("a2ui") === "1",
        ),
        "the page opts in with a2ui=1",
    );
    assert.equal(await server.send(recipe()), 1, "1 stream took the surface");
    const rendered = await server.posted(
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
    await holdFace(page);
    const numbers = await assertRubric(page, "steps");
    console.log("steps rubric", JSON.stringify(numbers.surface), numbers.fill);
    await matchReference(page, "steps");
    // Next: the bridge answers the action with the data model's next step.
    await page.getByRole("button", { name: "Next" }).click();
    const next = await server.posted(
        (message) => message.action?.name === "next_step",
    );
    assert.equal(next.action.surfaceId, "recipe");
    await server.send(
        {
            version: "1.0",
            updateDataModel: {
                surfaceId: "recipe",
                path: "/current",
                value: "Now: " + STEPS[1],
            },
        },
        [recipe(1)],
    );
    const current = page.locator(".pack-surface a2ui-basic-text", {
        hasText: /^2\. Rest/,
    });
    await current.waitFor();
    await page.getByRole("button", { name: "Back" }).click();
    await server.posted((message) => message.action?.name === "previous_step");
    // Close: the page lets go at once and tells the bridge.
    await page.getByRole("button", { name: "Close" }).click();
    const closed = await server.posted(
        (message) => message.action?.name === "echo.close",
    );
    assert.equal(closed.action.surfaceId, "recipe");
    assert.equal(await visible(page), false, "no surface after close");
    assert.equal(
        await server.send(
            { version: "1.0", deleteSurface: { surfaceId: "recipe" } },
            [],
        ),
        1,
    );
    const face = await layout(page);
    assert.deepEqual(face.stage, { x: 0, y: 0, width, height });
    await holdFace(page);
    await matchReference(page, "face");
    const errors = server.page.filter((message) => message.error);
    assert.deepEqual(errors, [], "the page reported no error");
    assert.deepEqual(aborted, []);
    await server.stop();
});

test("no navigation: openUrl is refused and a link in text goes nowhere", async (t) => {
    const server = await screen(t);
    const { page, aborted } = await openScreen(t, browser, server);
    await ready(page);
    const start = page.url();
    await server.send({
        version: "1.0",
        createSurface: {
            surfaceId: "away",
            catalogId:
                "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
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
    const refused = await server.posted((message) => message.error);
    assert.match(JSON.stringify(refused.error), /openUrl/);
    assert.equal(await visible(page), false, "the refused surface never shows");
    await server.send(
        {
            version: "1.0",
            createSurface: {
                surfaceId: "link",
                catalogId:
                    "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
                components: [
                    {
                        id: "root",
                        component: "Column",
                        children: ["words"],
                    },
                    text("words", "Read more at https://example.com/pandas"),
                ],
            },
        },
        [],
    );
    await server.posted(
        (message) =>
            message.action?.name === "echo.rendered" &&
            message.action.surfaceId === "link",
    );
    assert.equal(await page.locator(".pack-surface a[href]").count(), 0);
    await page.locator(".pack-surface .a2ui-text").first().click();
    assert.equal(page.url(), start, "the page did not navigate");
    assert.equal(page.context().pages().length, 1, "no new page opened");
    assert.deepEqual(aborted, []);
    await server.stop();
});

test("a renderer fault drops the surface and reports RENDER_FAILED", async (t) => {
    const server = await screen(t);
    const { page } = await openScreen(t, browser, server, {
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
    await server.send(recipe());
    const failed = await server.posted((message) => message.error);
    assert.deepEqual(
        [failed.error.code, failed.error.surfaceId],
        ["RENDER_FAILED", "recipe"],
    );
    assert.equal(await visible(page), false);
    const face = await layout(page);
    assert.deepEqual(face.stage, { x: 0, y: 0, width, height });
    await server.stop();
});

test("media pauses while the user speaks and resumes after the turn", async (t) => {
    const server = await screen(t);
    const clip = await readFile(join(process.env.E2E_SCREEN_PACK, "idle.webm"));
    const { page } = await openScreen(t, browser, server);
    await page.route("https://media.e2e.test/**", (route) =>
        route.fulfill({ status: 200, contentType: "video/webm", body: clip }),
    );
    await ready(page);
    await server.send({
        version: "1.0",
        createSurface: {
            surfaceId: "clip",
            catalogId:
                "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json",
            components: [
                { id: "root", component: "Column", children: ["video"] },
                {
                    id: "video",
                    component: "Video",
                    url: "https://media.e2e.test/clip.webm",
                },
            ],
        },
    });
    await server.posted((message) => message.action?.name === "echo.rendered");
    const video = page.locator(".pack-surface video");
    await video.evaluate(async (node) => {
        node.loop = true;
        node.muted = true;
        await node.play();
    });
    await server.state({ state: "listening" });
    const paused = await server.posted(
        (message) => message.action?.name === "echo.media",
    );
    assert.deepEqual(paused.action.context, {
        state: "paused",
        reason: "listening",
    });
    assert.equal(await video.evaluate((node) => node.paused), true);
    await server.state({ state: "thinking" });
    assert.equal(await video.evaluate((node) => node.paused), true);
    await server.state({ state: "ready", message: "" });
    const resumed = await server.posted(
        (message) =>
            message.action?.name === "echo.media" &&
            message.action.context.state === "resumed",
    );
    assert.deepEqual(resumed.action.context, { state: "resumed" });
    await page.waitForFunction(
        () => !document.querySelector(".pack-surface video").paused,
    );
    await server.stop();
});
