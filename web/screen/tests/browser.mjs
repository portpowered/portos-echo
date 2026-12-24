import { chromium } from "playwright";
import { after } from "node:test";
import { readFile, mkdir, writeFile } from "node:fs/promises";
import { randomUUID } from "node:crypto";
import assert from "node:assert/strict";

const browser = await chromium.launch({
    headless: true,
    args: [
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-domain-reliability",
        "--no-proxy-server",
    ],
});
after(() => browser.close());
const html = await readFile(
    new URL("../dist/index.html", import.meta.url),
    "utf8",
);
const css = await readFile(
    new URL("../dist/screen.css", import.meta.url),
    "utf8",
);
// The token sheet and the bundled font are the page's own local assets: the
// harness answers them from the build, like the screen server does.
const tokens = await readFile(
    new URL("../dist/tokens.css", import.meta.url),
    "utf8",
);
const FONT = "/fonts/manrope-latin-wght-normal.woff2";
const font = await readFile(new URL(`../dist${FONT}`, import.meta.url));
// A service's picture, as the screen server answers one: the build's own, or a
// stand-in for the tests' other services; "missing" has none.
const PICTURES = "/connections/";
const picture =
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><circle cx="4" cy="4" r="4" fill="#5e6ad2"/></svg>';
const js = await readFile(
    new URL("../dist/screen.js", import.meta.url),
    "utf8",
);
export async function pageFor(
    t,
    query = "?events=%2Fevents&actions=%2Factions",
    settings = false,
    configure,
    contextOptions = {},
) {
    const context = await browser.newContext({
        viewport: { width: 1280, height: 800 },
        serviceWorkers: "block",
        locale: "en-US",
        timezoneId: "UTC",
        ...contextOptions,
    });
    let profiler;
    const requests = [];
    t.after(async () => {
        try {
            if (!profiler) return;
            assert.deepEqual(
                requests,
                [],
                "component must not request any network resource",
            );
            const { result } = await profiler.send(
                "Profiler.takePreciseCoverage",
            );
            await mkdir("test-results/coverage", { recursive: true });
            await writeFile(
                `test-results/coverage/${randomUUID()}.json`,
                JSON.stringify(
                    result.filter((item) => item.url === "screen.js"),
                ),
            );
        } finally {
            await context.close();
        }
    });
    // Record both clock operations before any page can run the installed clock.
    await context.clock.install({ time: 0 });
    await context.clock.pauseAt(0);
    await context.route("**/*", async (route) => {
        if (new URL(route.request().url()).pathname === FONT)
            return route.fulfill({
                body: font,
                contentType: "font/woff2",
                headers: { "access-control-allow-origin": "*" },
            });
        const { pathname } = new URL(route.request().url());
        if (pathname.startsWith(PICTURES))
            return pathname.endsWith("/missing.svg")
                ? route.fulfill({ status: 404 })
                : route.fulfill({
                      body: await readFile(
                          new URL(`../dist${pathname}`, import.meta.url),
                      ).catch(() => picture),
                      contentType: "image/svg+xml",
                  });
        requests.push(route.request().url());
        return route.abort();
    });
    const page = await context.newPage();
    // V8's block coverage straight from the profiler: what
    // page.coverage.startJSCoverage collects, without its debugger, which
    // sent every parsed script's source back, the 1.5 MB bundle included,
    // and wrote it into every page's coverage file. The gate reads only the
    // functions (tools/coverage.mjs).
    const session = await context.newCDPSession(page);
    await session.send("Profiler.enable");
    await session.send("Profiler.startPreciseCoverage", {
        callCount: true,
        detailed: true,
    });
    profiler = session;
    await page.setContent(
        (settings
            ? html.replace(
                  "<head>",
                  '<head><meta name="echo-settings" content="v1">',
              )
            : html
        )
            .replace('<link rel="stylesheet" href="tokens.css" />', "")
            .replace('<link rel="stylesheet" href="screen.css" />', "")
            .replace('<script src="screen.js"></script>', "")
            .replace(
                "<head>",
                `<head><base href="http://127.0.0.1:4173/${query.replaceAll("&", "&amp;")}">`,
            ),
    );
    // The page replays install and pauseAt with the real time between the
    // two calls, so its performance.now() starts that many ms past 0, more on
    // a busy runner, and requestAnimationFrame's 16 ms grid moves with it.
    // Every page starts on the grid instead, its date still 0: frames counted
    // over a run of the fake clock never depend on the runner.
    const ticks = await page.evaluate(() => performance.now());
    if (ticks % 16) {
        await context.clock.runFor(16 - (ticks % 16));
        await context.clock.setSystemTime(0);
    }
    await page.addStyleTag({ content: tokens });
    await page.addStyleTag({ content: css });
    // Settings text is measured and photographed in Manrope, never mid-swap.
    await page.evaluate(() => document.fonts.load("16px Manrope"));
    await page.evaluate(() => {
        window.calls = [];
        window.streams = [];
        window.postStatus = 204;
        window.timers = new Set();
        const schedule = window.setTimeout.bind(window);
        const cancel = window.clearTimeout.bind(window);
        window.setTimeout = (callback, delay) => {
            const id = schedule(() => {
                window.timers.delete(id);
                callback();
            }, delay);
            window.timers.add(id);
            return id;
        };
        window.clearTimeout = (id) => {
            window.timers.delete(id);
            cancel(id);
        };
        window.aborted = 0;
        window.EventSource = class extends EventTarget {
            constructor(url) {
                super();
                this.url = url;
                this.closed = false;
                window.streams.push(this);
            }
            close() {
                this.closed = true;
            }
        };
        window.fetch = (url, options) => {
            options.signal.addEventListener("abort", () => window.aborted++);
            window.calls.push({
                url,
                method: options.method,
                headers: options.headers,
                body: options.body,
            });
            if (
                new URL(url).pathname === "/settings/v2/openai" &&
                options.method === "GET"
            )
                return Promise.resolve({
                    status: window.openAIAccount ? 200 : 404,
                    json: async () => window.openAIAccount,
                });
            if (
                new URL(url).pathname === "/settings/v2/connections" &&
                options.method === "GET"
            )
                return Promise.resolve({
                    status:
                        window.connectionsStatus ??
                        (window.connectionsBody ? 200 : 404),
                    json: async () => window.connectionsBody,
                });
            if (
                new URL(url).pathname === "/settings/v2" &&
                options.method === "GET" &&
                window.settingsV2Status === undefined
            )
                return Promise.resolve({ status: 404 });
            if (
                new URL(url).pathname === "/settings/v2" &&
                options.method === "GET"
            )
                return Promise.resolve({
                    status: window.settingsV2Status,
                    json: async () => window.settingsV2Body,
                });
            if (window.postStatus === "reject")
                return Promise.reject(new Error("controlled"));
            if (window.postStatus === "pending")
                return new Promise((resolve, reject) => {
                    window.resolvePost = resolve;
                    options.signal.addEventListener(
                        "abort",
                        () =>
                            reject(new DOMException("Cancelled", "AbortError")),
                        { once: true },
                    );
                });
            return Promise.resolve({
                status: window.postStatus,
                json: async () => window.responseBody,
            });
        };
    });
    if (configure) await configure(page);
    await page.addScriptTag({ content: `${js}\n//# sourceURL=screen.js` });
    await page.evaluate(() => document.fonts.ready);
    return page;
}
export const emit = (page, wire) =>
    page.evaluate((data) => window.streams[0].onmessage({ data }), wire);
export const calls = (page) => page.evaluate(() => window.calls);
// `target`: the least touch target, in CSS px; a side card's compact buttons
// keep 44 (ChatGPT's sign-in), the page's own controls 64.
export async function bounds(page, scrollText = false, target = 64) {
    const { width, height } = page.viewportSize();
    const contrasts = await page.evaluate(() => {
        function luminance(color) {
            const rgb = color
                .match(/\d+/g)
                .slice(0, 3)
                .map(Number)
                .map((n) => n / 255)
                .map((v) =>
                    v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4,
                );
            return 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
        }
        return [...document.querySelectorAll("h1,p,button")]
            .filter((node) => node.textContent)
            .map((node) => {
                let background = node;
                while (
                    getComputedStyle(background).backgroundColor ===
                        "rgba(0, 0, 0, 0)" &&
                    background.parentElement
                )
                    background = background.parentElement;
                const a = luminance(getComputedStyle(node).color);
                const b = luminance(
                    getComputedStyle(background).backgroundColor,
                );
                return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
            });
    });
    for (const ratio of contrasts)
        assert.ok(ratio >= 4.5, `text contrast ${ratio}`);
    const measurements = await page.evaluate(() =>
        [...document.querySelectorAll("h1, p, button")]
            .filter((node) => node.textContent || node.matches(".home-tap"))
            .map((node) => {
                const box = node.getBoundingClientRect();
                let clipped = false;
                for (
                    let parent = node.parentElement;
                    parent;
                    parent = parent.parentElement
                ) {
                    if (getComputedStyle(parent).overflowY !== "visible") {
                        const area = parent.getBoundingClientRect();
                        clipped ||=
                            box.top < area.top || box.bottom > area.bottom;
                    }
                }
                return {
                    tag: node.tagName,
                    x: box.x,
                    y: box.y,
                    width: box.width,
                    height: box.height,
                    scroll: node.scrollWidth,
                    client: node.clientWidth,
                    clipped,
                };
            }),
    );
    for (const box of measurements) {
        if (!scrollText || box.tag !== "P")
            assert.equal(box.clipped, false, JSON.stringify(box));
        if (!scrollText || box.tag !== "P")
            assert.ok(
                box.x >= 0 &&
                    box.y >= 0 &&
                    box.x + box.width <= width &&
                    box.y + box.height <= height,
                JSON.stringify(box),
            );
        assert.ok(box.scroll <= box.client, JSON.stringify(box));
        if (box.tag === "BUTTON")
            assert.ok(box.width >= target && box.height >= target);
    }
    if (scrollText) {
        const area = await page.locator(".details").boundingBox();
        assert.ok(
            area.x >= 0 &&
                area.y >= 0 &&
                area.x + area.width <= width &&
                area.y + area.height <= height,
        );
        assert.equal(
            await page
                .locator(".details")
                .evaluate((node) => getComputedStyle(node).overflowY),
            "auto",
        );
    }
    const buttons = measurements.filter((box) => box.tag === "BUTTON");
    for (const [index, a] of buttons.entries())
        for (const b of buttons.slice(index + 1))
            assert.ok(
                a.x + a.width <= b.x ||
                    b.x + b.width <= a.x ||
                    a.y + a.height <= b.y ||
                    b.y + b.height <= a.y,
                "touch targets must not overlap",
            );
    assert.equal(
        await page.evaluate(() => document.documentElement.scrollHeight),
        height,
    );
    assert.equal(
        await page.evaluate(() => document.documentElement.scrollWidth),
        width,
    );
    console.log(
        `geometry: ${measurements.length} text/control boxes; ${buttons.length} targets >=${target}px; min contrast ${Math.min(...contrasts).toFixed(2)}:1; viewport ${width}x${height}`,
    );
}
