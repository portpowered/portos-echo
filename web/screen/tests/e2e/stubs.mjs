// Shared pieces of the A2UI cases on the real bridge (design 6.2): the
// loopback image server behind `https://images.e2e.test`, the runner's screen
// tools, the recipe surface and the trace waits.
import assert from "node:assert/strict";
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { createServer } from "node:http";

export const BASIC =
    "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";
export const IMAGES = "https://images.e2e.test";
export const MEDIA = "https://media.e2e.test";

/**
 * Images on a 127.0.0.1 server. `route` is the Playwright stub for
 * `IMAGES`: it fetches the same path from the loopback server.
 */
export async function images(t) {
    const picture = await readFile(
        new URL("references/face.png", import.meta.url),
    );
    const paths = [];
    const server = createServer((request, response) => {
        paths.push(request.url);
        response.writeHead(200, { "Content-Type": "image/png" });
        response.end(picture);
    });
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    t.after(() => server.close());
    const origin = "http://127.0.0.1:" + server.address().port;
    return {
        paths,
        async route(route) {
            const url = new URL(route.request().url());
            const response = await fetch(origin + url.pathname);
            return route.fulfill({
                status: response.status,
                contentType: response.headers.get("content-type"),
                body: Buffer.from(await response.arrayBuffer()),
            });
        },
    };
}

/** A media stub serving the pack's idle clip. */
export async function media() {
    const clip = await readFile(
        new URL("idle.webm", "file://" + process.env.E2E_SCREEN_PACK + "/"),
    );
    return (route) =>
        route.fulfill({ status: 200, contentType: "video/webm", body: clip });
}

/** The text of a bridge tool answer, parsed. */
export function answer(result) {
    assert.ok(result?.contentItems, JSON.stringify(result));
    return {
        success: result.success,
        value: JSON.parse(result.contentItems[0].text),
    };
}

/** Wake the bridge and wait for its Live call. */
export async function wake(bridge) {
    bridge.satellite.wake();
    await bridge.codex.connected();
}

/** One runner turn that calls `tool` once; resolves to its parsed answer. */
export async function call(bridge, tool, args) {
    const [result] = await bridge.codex.delegate("screen " + tool, [
        [tool, args],
    ]);
    return answer(result);
}

/**
 * End the run as a model does: the runner calls end_session, the voice says
 * goodbye, and the bridge ends the run on the satellite.
 */
export async function finish(bridge) {
    const ends = bridge.satellite.seen.filter((kind) => kind === "hassmic-end");
    assert.deepEqual(await call(bridge, "end_session", {}), {
        success: true,
        value: { ending_after_reply: true },
    });
    bridge.codex.speak("Goodbye.");
    await bridge.satellite.received("hassmic-end", ends.length + 1);
}

/** Resolves once a run holds the call: only then does extend_session apply. */
export async function running(bridge) {
    for (;;) {
        const extended = await call(bridge, "extend_session", { seconds: 30 });
        if (extended.success) return;
        await new Promise((resolve) => setTimeout(resolve, 50));
    }
}

/** Wake again on the retained call and wait for the run. */
export async function rewake(bridge) {
    bridge.satellite.wake();
    await running(bridge);
}

/**
 * The run ended and the page is back at rest: the face shows its idle clip
 * alone, with the run's last clip gone.
 */
export async function rest(bridge, page) {
    await finish(bridge);
    await page.locator('[data-ui-state="ready"]').waitFor();
    await page.waitForFunction(() => {
        const shown = [
            ...document.querySelectorAll(".pack-stage video:not([hidden])"),
        ];
        return (
            shown.length === 1 &&
            !("leaving" in shown[0].dataset) &&
            (shown[0].dataset.clip ?? "").includes("idle") &&
            shown[0].readyState >= 2
        );
    });
}

/** One runner turn that renders `messages`. */
export function render(bridge, ...messages) {
    return call(bridge, "screen_render", { messages });
}

/** The trace once `match` accepts `count` of its rows. */
export async function traced(bridge, match, count = 1) {
    for (;;) {
        const rows = await bridge.trace();
        if (rows.filter(match).length >= count) return rows;
        await new Promise((resolve) => setTimeout(resolve, 50));
    }
}

/** `a2ui.*` rows of one event, without the envelope. */
export function rows(trace, event) {
    return trace
        .filter((row) => row.event === event)
        .map((row) => {
            const fields = { ...row };
            for (const key of [
                "event",
                "elapsed_ms",
                "mode",
                "run",
                "provider_auth_mode",
            ])
                delete fields[key];
            return fields;
        });
}

export const STEPS = [
    "1. Whisk the flour, eggs and milk",
    "2. Rest the batter for ten minutes",
    "3. Cook each side until golden",
];

export const text = (id, value, variant) => ({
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

/** Both surfaces take the whole screen, as their references show them. */
const FULL = { extensions: { echo_placement: "full" } };

export function recipe(current = 0) {
    return {
        version: "1.0",
        createSurface: {
            surfaceId: "recipe",
            catalogId: BASIC,
            metadata: FULL,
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

/** Four pictures from the loopback image server, in a row of headers. */
export function pictures(id = "pandas") {
    const names = ["p0", "p1", "p2", "p3"];
    return {
        version: "1.0",
        createSurface: {
            surfaceId: id,
            catalogId: BASIC,
            metadata: FULL,
            dataModel: { caption: "Red pandas" },
            components: [
                {
                    id: "root",
                    component: "Column",
                    children: ["row", "caption"],
                },
                { id: "row", component: "Row", children: names },
                ...names.map((name, index) => ({
                    id: name,
                    component: "Image",
                    url: `${IMAGES}/panda-${index + 1}.png?size=large`,
                    variant: "header",
                })),
                text("caption", { "@path": "/caption" }),
            ],
        },
    };
}

export const visible = (page) =>
    page.evaluate(
        () => !!document.querySelector(".pack-surface:not([hidden])"),
    );

/** The page is ready and the pack has mounted its stage. */
export async function ready(page) {
    await page.locator('[data-ui-state="ready"]').waitFor();
    await page.locator(".pack-stage").waitFor();
}
