// The A2UI page the catalog tests open: the pack page with a fake stream.
import assert from "node:assert/strict";
import { packPage } from "../packs/fixture.mjs";

export const ECHO = "urn:portos:echo:a2ui:catalog:v1";

// `before` runs before the page script (packPage).
export async function open(t, { key, pack, before } = {}) {
    const page = await packPage(t, pack, true, before);
    await page.evaluate((key) => {
        window.posts = [];
        window.settingsReads = 0;
        const base = window.fetch;
        window.fetch = async (url, options = {}) => {
            const path = new URL(url).pathname;
            if (path === "/a2ui/actions") {
                window.posts.push(JSON.parse(options.body));
                return { status: 204, ok: true };
            }
            if (path === "/a2ui/settings") {
                window.settingsReads++;
                return {
                    status: 200,
                    ok: true,
                    json: async () => (key ? { maps_key: key } : {}),
                };
            }
            return base(url, options);
        };
    }, key);
    return page;
}

export const a2ui = (page, message) =>
    page.evaluate(
        (data) =>
            window.streams
                .find((stream) => stream.url.includes("a2ui=1"))
                .dispatchEvent(new MessageEvent("a2ui", { data })),
        JSON.stringify({ version: "1.0", ...message }),
    );

export const create = (surfaceId, components, dataModel) => ({
    createSurface: { surfaceId, catalogId: ECHO, components, dataModel },
});

/**
 * Waits until `predicate(arg)` holds in the page. The context's clock is
 * paused, so waitForFunction's frame polling never runs again: this asks,
 * then lets 50 ms of page time pass, up to 10 s of page time.
 */
export async function until(page, predicate, arg) {
    for (let i = 0; i < 200; i++) {
        if (await page.evaluate(predicate, arg)) return;
        await page.clock.runFor(50);
    }
    assert.fail(`never true: ${predicate}`);
}

export const picture = (colour) =>
    "data:image/svg+xml," +
    encodeURIComponent(
        `<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="40" height="30" fill="${colour}"/></svg>`,
    );
