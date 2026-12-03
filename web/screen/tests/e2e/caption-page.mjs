// The paired page in headless Chromium at 960x600 for the captions
// full-stack test (design 2026-12-02-agent-captions, section 7.1). The Rust
// test starts it with the page's URL and reads one JSON line per record:
//   {"kind":"ready"}                       the page is up, observed, and its
//                                          event stream is attached
//   {"kind":"strip","at":ms,"lines":[..]}  the strip's text changed; `at` is
//                                          Date.now() at the change, and
//                                          `ruby` lists [text, reading] pairs
//   {"kind":"shot","name":"..."}           a screenshot was written
// It reads commands on stdin: `shot <name>` and `quit`. Screenshots of the
// synthetic replies land in web/screen/test-results/e2e-captions/.
import { createInterface } from "node:readline";
import { mkdir } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";

const [url] = process.argv.slice(2);
if (!url) throw new Error("usage: caption-page.mjs <page url>");
const shots = new URL("../../test-results/e2e-captions/", import.meta.url);
const print = (record) => process.stdout.write(`${JSON.stringify(record)}\n`);

const browser = await chromium.launch({
    headless: true,
    args: ["--disable-background-networking", "--no-proxy-server"],
});
const context = await browser.newContext({
    viewport: { width: 960, height: 600 },
    locale: "en-US",
    timezoneId: "UTC",
    serviceWorkers: "block",
});
// Only the loopback screen server answers; nothing leaves the machine.
const origin = new URL(url).origin;
await context.route("**/*", (route) =>
    new URL(route.request().url()).origin === origin
        ? route.continue()
        : route.abort(),
);
// The screen server answers a stream's request only once it has attached the
// stream, and a stream that joins later gets no caption sent before it. So
// the page is ready when its event stream has opened, not when it has loaded.
await context.addInitScript(() => {
    const Native = window.EventSource;
    window.captionStreamOpened = false;
    window.EventSource = class extends Native {
        constructor(...args) {
            super(...args);
            this.addEventListener("open", () => {
                window.captionStreamOpened = true;
            });
        }
    };
});
const page = await context.newPage();
await page.exposeFunction("captionStrip", (record) => print(record));
await page.goto(url);
await page.waitForSelector(".caption-strip", { state: "attached" });
await page.waitForFunction(() => window.captionStreamOpened);
await page.evaluate(() => {
    const strip = document.querySelector(".caption-strip");
    let last = "[]";
    const report = () => {
        const lines = strip.hasAttribute("data-shown")
            ? [...strip.querySelectorAll(".caption-line")]
            : [];
        // Readings are drawn above the text: they are not part of it.
        const texts = lines.map((line) =>
            [...line.childNodes]
                .map((node) =>
                    node.nodeName === "RUBY"
                        ? node.firstChild.textContent
                        : node.textContent,
                )
                .join(""),
        );
        const key = JSON.stringify(texts);
        if (key === last) return;
        last = key;
        const ruby = lines.map((line) =>
            [...line.querySelectorAll("ruby")].map((node) => [
                node.firstChild.textContent,
                node.querySelector("rt").textContent,
            ]),
        );
        window.captionStrip({
            kind: "strip",
            at: Date.now(),
            lines: texts,
            ruby,
        });
    };
    new MutationObserver(report).observe(strip, {
        attributes: true,
        childList: true,
        characterData: true,
        subtree: true,
    });
});
print({ kind: "ready" });

for await (const command of createInterface({ input: process.stdin })) {
    const [verb, name] = command.trim().split(/\s+/);
    if (verb === "shot" && /^[a-z0-9-]+$/.test(name ?? "")) {
        await mkdir(shots, { recursive: true });
        // A strip that just emptied is still fading: shoot it settled.
        await page.waitForFunction(() => {
            const strip = document.querySelector(".caption-strip");
            return (
                strip.hasAttribute("data-shown") ||
                strip.childElementCount === 0
            );
        });
        await page.evaluate(() =>
            Promise.all(
                document
                    .querySelector(".caption-strip")
                    .getAnimations()
                    .map((animation) => animation.finished),
            ),
        );
        await page.screenshot({
            path: fileURLToPath(new URL(`${name}.png`, shots)),
        });
        print({ kind: "shot", name });
    } else if (verb === "quit") break;
}
await browser.close();
