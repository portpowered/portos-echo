// Our A2UI catalog in the page (design 2026-12-02-a2ui-screen.md, 4.2): the
// Gallery's touch, swipe and voice moves, WebVideo's IFrame API handshake,
// pause and refusal, and Map's key, loader, overlays and summary. The page is
// the pack page with a fake stream; Google's two services are the fakes of
// tests/support/google.mjs on Playwright routes.
import { test } from "node:test";
import assert from "node:assert/strict";
import { packPage, send } from "../packs/page.mjs";
import { EMBED, MAPS, embedRoute, mapsRoute } from "../support/google.mjs";

export const ECHO = "urn:portos:echo:a2ui:catalog:v1";

export async function open(t, { key, pack } = {}) {
    const page = await packPage(t, pack);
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

const posts = (page) => page.evaluate(() => window.posts);
async function posted(page, match) {
    await until(
        page,
        (source) => window.posts.some(new Function(`return ${source}`)()),
        match.toString(),
    );
    return (await posts(page)).find(match);
}

const call = (page, surfaceId, name, id) =>
    a2ui(page, {
        callRendererFunction: {
            surfaceId,
            functionCallId: id,
            callFunction: { "@call": name, "@catalogId": ECHO },
        },
    });

export const picture = (colour) =>
    "data:image/svg+xml," +
    encodeURIComponent(
        `<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="40" height="30" fill="${colour}"/></svg>`,
    );

test("a2ui catalog: a gallery moves by touch, swipe, voice and its data", async (t) => {
    const page = await open(t);
    await a2ui(
        page,
        create(
            "pics",
            [
                {
                    id: "root",
                    component: "Gallery",
                    index: { "@path": "/index" },
                    images: [
                        {
                            url: picture("#c33"),
                            caption: "Red",
                            source: "https://www.example.org/red",
                        },
                        { url: picture("#3c3"), source: "not a url" },
                        { url: picture("#33c"), caption: "Blue" },
                    ],
                },
            ],
            { index: 0 },
        ),
    );
    const count = page.locator(".echo-gallery-count");
    await count.filter({ hasText: "1 of 3" }).waitFor();
    assert.equal(
        await page.locator(".echo-gallery-source").textContent(),
        "example.org",
    );
    await posted(page, (m) => m.action?.name === "echo.rendered");
    await page.getByRole("button", { name: "Next" }).click();
    await count.filter({ hasText: "2 of 3" }).waitFor();
    assert.equal(await page.locator(".echo-gallery-source").count(), 0);
    const moved = await posted(page, (m) => m.action?.name === "echo.gallery");
    assert.deepEqual(moved.action.context, { index: 1 });
    // A swipe to the left is the next picture; a short drag is not.
    const swipe = (from, to) =>
        page.locator(".echo-gallery").evaluate(
            (node, [from, to]) => {
                const at = (type, clientX) =>
                    node.dispatchEvent(
                        new PointerEvent(type, { clientX, bubbles: true }),
                    );
                at("pointerdown", from);
                at("pointerup", to);
            },
            [from, to],
        );
    await swipe(600, 580);
    await swipe(600, 400);
    await count.filter({ hasText: "3 of 3" }).waitFor();
    assert.equal(await page.getByRole("button", { name: "Next" }).count(), 0);
    // By voice: back one, then forward past the end.
    await call(page, "pics", "gallery.previous", "v1");
    await count.filter({ hasText: "2 of 3" }).waitFor();
    await call(page, "pics", "gallery.next", "v2");
    await call(page, "pics", "gallery.next", "v3");
    await call(page, "elsewhere", "gallery.next", "v4");
    await posted(
        page,
        (m) => m.rendererFunctionResponse?.functionCallId === "v4",
    );
    const answers = (await posts(page))
        .filter((m) => m.rendererFunctionResponse)
        .map((m) => [
            m.rendererFunctionResponse.functionCallId,
            m.rendererFunctionResponse.value,
        ]);
    assert.deepEqual(answers, [
        ["v1", true],
        ["v2", true],
        ["v3", false],
        ["v4", false],
    ]);
    // The agent moves it through the bound index; a swipe back still works.
    await a2ui(page, {
        updateDataModel: { surfaceId: "pics", path: "/index", value: 0 },
    });
    await count.filter({ hasText: "1 of 3" }).waitFor();
    await swipe(300, 500);
    await count.filter({ hasText: "1 of 3" }).waitFor();
    await page.locator(".echo-gallery").dispatchEvent("pointercancel");
});

test("a2ui catalog: a YouTube embed plays, pauses for the user and resumes", async (t) => {
    const page = await open(t);
    const frames = [];
    await page.route(EMBED + "/**", embedRoute("playing", frames));
    await page.evaluate(() => {
        window.commands = [];
        addEventListener("message", (event) => {
            const data = JSON.parse(event.data);
            if (data.event === "e2eCommand") window.commands.push(data.func);
        });
    });
    await a2ui(
        page,
        create("clip", [
            {
                id: "root",
                component: "WebVideo",
                provider: "youtube",
                videoId: "synthetic01",
                start: 42.5,
            },
        ]),
    );
    const frame = page.locator(".echo-video-frame");
    await frame.waitFor();
    assert.match(
        await frame.getAttribute("src"),
        /^https:\/\/www\.youtube-nocookie\.com\/embed\/synthetic01\?autoplay=1&enablejsapi=1&rel=0&origin=.*&start=42$/,
    );
    assert.equal(await frame.getAttribute("referrerpolicy"), "origin");
    // The embed answers once the page keeps asking.
    for (let i = 0; i < 40; i++) {
        if ((await posts(page)).some((m) => m.action?.name === "echo.media"))
            break;
        await page.clock.runFor(250);
    }
    const playing = await posted(page, (m) => m.action?.name === "echo.media");
    assert.deepEqual(playing.action.context, { state: "playing" });
    // The user speaks: pauseVideo. A fresh call connects while they still
    // speak and the Echo answers: the video waits, so its sound never joins
    // their words. The answer is over: playVideo.
    await send(page, 1, { state: "ready", message: "Ready" });
    await send(page, 2, { state: "listening" });
    await until(page, () => window.commands.includes("pauseVideo"));
    await send(page, 3, { state: "connected" });
    await send(page, 4, { state: "speaking" });
    await page.clock.runFor(1000);
    assert.equal(
        await page.evaluate(() => window.commands.includes("playVideo")),
        false,
        "no play before the answer is over",
    );
    await send(page, 5, { state: "connected" });
    await until(page, () => window.commands.includes("playVideo"));
    // By voice, once the embed says it plays again.
    await until(page, () => !document.querySelector("echo-web-video").paused);
    await call(page, "clip", "media.pause", "p1");
    await until(
        page,
        () => window.commands.filter((c) => c === "pauseVideo").length === 2,
    );
    await call(page, "clip", "media.play", "p2");
    await until(
        page,
        () => window.commands.filter((c) => c === "playVideo").length === 2,
    );
    // It ends: one "ended", however often the embed repeats its state; a
    // replay is a new play-through.
    const embed = page.frames().find((f) => f.url().startsWith(EMBED));
    const states = (...infos) =>
        embed.evaluate((infos) => {
            for (const info of infos)
                parent.postMessage(
                    JSON.stringify({
                        event: "infoDelivery",
                        info: { playerState: info },
                        channel: "widget",
                    }),
                    "*",
                );
        }, infos);
    const media = async () =>
        (await posts(page))
            .filter((m) => m.action?.name === "echo.media")
            .map((m) => m.action.context);
    await states(0, 0, 0);
    await until(page, () =>
        window.posts.some((m) => m.action?.context?.state === "ended"),
    );
    await states(1, 1, 0, 0);
    await page.clock.runFor(500);
    assert.deepEqual(await media(), [
        { state: "playing" },
        { state: "paused", reason: "listening" },
        { state: "resumed" },
        { state: "paused", reason: "voice" },
        { state: "playing", reason: "voice" },
        { state: "ended" },
        { state: "playing" },
        { state: "ended" },
    ]);
    assert.equal(frames.length, 1);
});

test("a2ui catalog: a refused or silent embed becomes a card and EMBED_REFUSED", async (t) => {
    for (const mode of ["error150", "silent"]) {
        const page = await open(t);
        await page.route(EMBED + "/**", embedRoute(mode));
        await a2ui(
            page,
            create("clip", [
                {
                    id: "root",
                    component: "WebVideo",
                    provider: "youtube",
                    videoId: "refused01",
                    autoplay: false,
                },
            ]),
        );
        await page.locator(".echo-video-frame").waitFor();
        assert.match(
            await page.locator(".echo-video-frame").getAttribute("src"),
            /autoplay=0/,
        );
        for (let i = 0; i < 44; i++) {
            if (await page.locator(".echo-video-refused").count()) break;
            await page.clock.runFor(250);
        }
        await page
            .getByText("This video can't play here")
            .waitFor({ timeout: 2000 });
        assert.equal(await page.locator("iframe").count(), 0, mode);
        const refused = await posted(page, (m) => m.error);
        assert.deepEqual(
            [refused.error.code, refused.error.surfaceId],
            ["EMBED_REFUSED", "clip"],
            mode,
        );
    }
});

const route = {
    // Two points of Google's encoded polyline format.
    polyline: "_p~iF~ps|U_ulLnnqC",
    mode: "drive",
};

test("a2ui catalog: a map draws its route, markers and summary with the key", async (t) => {
    const page = await open(t, { key: "fake-maps-key" });
    const scripts = [];
    await page.route(MAPS + "/**", mapsRoute(scripts));
    await a2ui(
        page,
        create("route", [
            {
                id: "root",
                component: "Map",
                route,
                summary: {
                    duration: "25 min",
                    distance: "18 km",
                    arriveBy: "2026-11-21T10:06:00Z",
                    leaveBy: "soon",
                },
                markers: [
                    { position: { lat: 38.5, lng: -120.2 }, label: "Start" },
                    { position: { lat: 40.7, lng: -120.95 }, label: "End" },
                ],
            },
        ]),
    );
    const summary = page.locator(".echo-map-summary");
    await summary.waitFor();
    assert.equal(
        await summary.textContent(),
        "25 min · 18 km · leave soon · arrive 10:06",
    );
    await until(page, () => window.e2eMaps?.markers === 2);
    assert.deepEqual(await page.evaluate(() => ({ ...window.e2eMaps })), {
        loads: 1,
        keyed: true,
        maps: 1,
        polylines: 1,
        markers: 2,
    });
    assert.equal(scripts.length, 1);
    assert.equal(
        new URL(scripts[0]).searchParams.get("callback"),
        "echoMapsReady",
    );
    // A redraw with a centre and zoom replaces the overlays on the same map.
    await a2ui(page, {
        updateComponents: {
            surfaceId: "route",
            components: [
                {
                    id: "root",
                    component: "Map",
                    center: { lat: 1, lng: 2 },
                    zoom: 9,
                    markers: [{ position: { lat: 1, lng: 2 } }],
                },
            ],
        },
    });
    await until(
        page,
        () => window.e2eMaps.polylines === 0 && window.e2eMaps.markers === 1,
    );
    assert.equal(await page.locator(".echo-map-summary").count(), 0);
    assert.equal(await page.evaluate(() => window.settingsReads), 1);
    assert.equal(
        (await posts(page)).filter((m) => m.error).length,
        0,
        "no render error",
    );
});

test("a2ui catalog: without a key a Map fails naming Map, and nothing loads", async (t) => {
    const page = await open(t);
    const scripts = [];
    await page.route(MAPS + "/**", mapsRoute(scripts));
    await a2ui(
        page,
        create("route", [
            { id: "root", component: "Map", center: { lat: 1, lng: 2 } },
        ]),
    );
    const failed = await posted(page, (m) => m.error);
    assert.equal(failed.error.code, "RENDER_FAILED");
    assert.match(failed.error.message, /^Map is not offered/);
    assert.equal(scripts.length, 0);
    await page.locator(".pack-surface").waitFor({ state: "detached" });
});
