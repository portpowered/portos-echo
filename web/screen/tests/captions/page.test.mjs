// The caption strip in the built page: inert segments, ruby, two lines,
// clears, Settings and the stream it asks on.
import { test } from "node:test";
import assert from "node:assert/strict";
import { pageFor, emit } from "../browser.mjs";
import { frame } from "../fixtures.mjs";

const event = (body, at = 0) => JSON.stringify({ sent_ms: 0, at_ms: at, body });
const line = (number, segments, lang = "und") =>
    event({ kind: "line", line: number, lang, segments, done: true });
const text = (value) => ({ kind: "text", text: value });

async function caption(page, wire) {
    await page.evaluate(
        (data) =>
            window.streams[0].dispatchEvent(
                new MessageEvent("caption", { data }),
            ),
        wire,
    );
    await page.clock.runFor(1);
}

const strip = (page) =>
    page.evaluate(() => {
        const node = document.querySelector(".caption-strip");
        return {
            shown: node.hasAttribute("data-shown"),
            html: node.innerHTML,
            lines: [...node.querySelectorAll(".caption-line")].map(
                (item) => item.textContent,
            ),
        };
    });

test("captions page: the one stream asks for captions and the strip starts empty", async (t) => {
    const page = await pageFor(t);
    assert.deepEqual(
        await page.evaluate(() => window.streams.map((s) => s.url)),
        ["http://127.0.0.1:4173/events?captions=1"],
    );
    assert.deepEqual(await strip(page), { shown: false, html: "", lines: [] });
});

test("captions page: segments render as text and ruby nodes, never as markup", async (t) => {
    const page = await pageFor(t);
    await caption(
        page,
        line(
            0,
            [
                { kind: "ruby", text: "今日", reading: "きょう" },
                text("は<b>晴れ</b>"),
            ],
            "ja",
        ),
    );
    const shown = await strip(page);
    assert.equal(shown.shown, true);
    assert.equal(
        shown.html,
        '<p class="caption-line" data-line="0" lang="ja"><ruby>今日<rp>(</rp><rt>きょう</rt><rp>)</rp></ruby>は&lt;b&gt;晴れ&lt;/b&gt;</p>',
    );
    assert.equal(
        await page.locator(".caption-strip").getAttribute("data-ruby"),
        "",
    );
    await caption(page, line(1, [text("Plain.")], "zh-hant"));
    assert.equal(
        await page.locator('.caption-line[data-line="1"]').getAttribute("lang"),
        "zh-Hant",
    );
});

test("captions page: a CJK line with no font for it shows a notice, never empty boxes", async (t) => {
    const page = await pageFor(t);
    // Force the glyph check to report every character missing: it draws
    // nothing, exactly as a screen with no CJK font draws notdef.
    await page.evaluate(() => {
        CanvasRenderingContext2D.prototype.fillText = () => {};
    });
    await caption(
        page,
        line(0, [{ kind: "ruby", text: "今日", reading: "きょう" }], "ja"),
    );
    await caption(page, line(1, [text("안녕하세요")], "ko"));
    const shown = await strip(page);
    assert.equal(
        shown.html,
        '<p class="caption-line" data-line="0" data-font-missing="">Japanese caption: this screen has no font for it</p>' +
            '<p class="caption-line" data-line="1" data-font-missing="">Korean caption: this screen has no font for it</p>',
    );
    assert.equal(
        await page.locator(".caption-strip").getAttribute("data-ruby"),
        null,
    );
    // A line with no CJK language is never checked.
    await caption(page, line(2, [text("Plain 今日.")]));
    assert.equal((await strip(page)).lines.at(-1), "Plain 今日.");
});

test("captions page: two lines at most, at least 28 px, and a clear empties the strip", async (t) => {
    const page = await pageFor(t, undefined, false, undefined, {
        viewport: { width: 960, height: 600 },
    });
    for (let n = 0; n < 3; n++) await caption(page, line(n, [text(`S${n}.`)]));
    assert.deepEqual((await strip(page)).lines, ["S1.", "S2."]);
    const size = await page
        .locator(".caption-line")
        .first()
        .evaluate((node) => parseFloat(getComputedStyle(node).fontSize));
    assert.ok(size >= 28, `caption text ${size} px`);
    await caption(page, event({ kind: "clear" }));
    assert.equal((await strip(page)).shown, false);
    await page.clock.runFor(200);
    assert.deepEqual(await strip(page), { shown: false, html: "", lines: [] });
});

test("captions page: the strip rises above the home clock and hides under Settings", async (t) => {
    const page = await pageFor(t, undefined, false, undefined, {
        viewport: { width: 960, height: 600 },
    });
    await emit(page, frame(1));
    const long = "A long synthetic sentence that wraps. ".repeat(8);
    await caption(page, line(0, [text(long)]));
    const boxes = await page.evaluate(() => {
        const box = (selector) =>
            document.querySelector(selector).getBoundingClientRect().toJSON();
        return { strip: box(".caption-strip"), clock: box(".home-clock p") };
    });
    assert.ok(
        boxes.strip.bottom <= boxes.clock.top,
        `strip ${JSON.stringify(boxes)}`,
    );
    assert.ok(boxes.strip.left >= 0 && boxes.strip.right <= 960);
    // A caption longer than two lines at the smallest size grows the strip
    // upwards: every word shows.
    const fitted = await fitting(page);
    assert.equal(fitted.size, 20);
    assert.ok(fitted.whole && fitted.lines > 2, JSON.stringify(fitted));
    await page.evaluate(() => {
        document.querySelector(".screen-presentation").hidden = true;
    });
    assert.equal(await page.locator(".caption-strip").isVisible(), false);
});

// The one caption's size, its text lines, and whether all of it shows.
const fitting = (page) =>
    page.evaluate(() => {
        const strip = document.querySelector(".caption-strip");
        const line = strip.lastElementChild;
        const style = getComputedStyle(strip);
        return {
            size: parseFloat(style.fontSize),
            lines: Math.round(line.offsetHeight / parseFloat(style.lineHeight)),
            whole:
                line.offsetTop >= 0 &&
                line.offsetTop + line.offsetHeight <= strip.clientHeight,
        };
    });

test("captions page: a caption too long for two lines is set smaller, never clipped", async (t) => {
    const page = await pageFor(t, undefined, false, undefined, {
        viewport: { width: 640, height: 600 },
    });
    // Two lines of 42 characters, the most one event holds.
    const words =
        "The keeper climbed the long spiral stairs, and he lit the lamp before the ships came";
    await caption(page, line(0, [text(words)]));
    const fitted = await fitting(page);
    assert.ok(fitted.size < 30 && fitted.size >= 20, JSON.stringify(fitted));
    assert.ok(fitted.whole && fitted.lines <= 2, JSON.stringify(fitted));
    // The next caption starts again at the strip's own size.
    await caption(page, event({ kind: "clear" }));
    await caption(page, line(1, [text("Short.")]));
    assert.equal((await fitting(page)).size, 30);
});

test("captions page: a reopened stream drops what showed", async (t) => {
    const page = await pageFor(t);
    await caption(page, line(0, [text("Stale.")]));
    assert.equal((await strip(page)).shown, true);
    await page.evaluate(() =>
        window.streams[0].dispatchEvent(new Event("open")),
    );
    assert.equal((await strip(page)).shown, false);
});
