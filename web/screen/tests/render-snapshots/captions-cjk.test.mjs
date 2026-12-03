// CJK caption renders at 960x600 for the visual rubric (design
// 2026-12-02-agent-captions, section 7.3, C2): Japanese, Chinese and Korean
// lines with their readings over the speaking face, two lines, a pack with its
// clock in the bottom right corner, and the notice a screen with no CJK font
// shows. The lines are echo-ruby's synthetic golden cases. The set is compared,
// as one contact sheet, with references/captions-cjk.png.
import { test } from "node:test";
import assert from "node:assert/strict";
import { cp, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
    openScreen,
    emit,
    hold,
    surfaces,
    intersects,
    shoot,
    width,
    height,
} from "./harness.mjs";
import { sheet, matchReference } from "./sheet.mjs";

const generated = process.env.SCREEN_PACK_DEFAULT_FIXTURE;
assert.ok(generated, "suite owner must prepare default@0.3.0");
const id = "default@0.3.0";
const dir = join(generated, id);
const manifest = JSON.parse(await readFile(join(dir, "pack.json"), "utf8"));
const golden = JSON.parse(
    await readFile(
        new URL(
            "../../../../crates/echo-ruby/tests/golden.json",
            import.meta.url,
        ),
        "utf8",
    ),
);
const cases = Object.fromEntries(golden.cases.map((c) => [c.name, c]));
const JA = cases["ja-t5"];
const ZH_HANS = cases["zh-hans-t5"];
const ZH_HANT = cases["zh-hant-bank"];
const KO = cases["ko-t5"];
// A reading this small or smaller is hard to read at arm's length.
const READING_PX = 14;
// Korean readings are one per word: a word's reading never runs into the next.
const WORD_GAP_PX = 4;

let sent = 0;
const line = (number, golden) => ({
    kind: "line",
    line: number,
    lang: golden.lang,
    segments: golden.segments,
    done: true,
});

// Send one caption, due at once, and wait until the strip settles.
async function caption(page, body) {
    sent += 1;
    const wire = JSON.stringify({ sent_ms: sent, at_ms: sent, body });
    await page.evaluate(
        (data) =>
            window.streams[0].dispatchEvent(
                new MessageEvent("caption", { data }),
            ),
        wire,
    );
    if (body.kind === "clear")
        await page.waitForFunction(
            () => !document.querySelector(".caption-strip").childElementCount,
        );
    else
        await page.waitForFunction(
            (number) =>
                document.querySelector(
                    `.caption-strip[data-shown] [data-line="${number}"]`,
                ),
            body.line,
        );
    await page.evaluate(() => {
        for (const animation of document.getAnimations()) animation.finish();
    });
}

// The strip, its lines and each ruby's base and reading boxes, in CSS px.
function measure(page) {
    return page.evaluate(() => {
        const plain = (r) => ({
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        });
        const strip = document.querySelector(".caption-strip");
        const box = strip.getBoundingClientRect();
        const style = getComputedStyle(strip);
        return {
            box: { x: box.x, y: box.y, width: box.width, height: box.height },
            // Overflow clips at the padding box, inside the top border.
            top: box.top + strip.clientTop,
            // The lines' own size, which they inherit from the strip.
            fontSize: Math.min(
                ...[...strip.querySelectorAll(".caption-line")].map((node) =>
                    parseFloat(getComputedStyle(node).fontSize),
                ),
            ),
            lineHeight: parseFloat(style.lineHeight),
            paddingTop: parseFloat(style.paddingTop),
            lines: [...strip.querySelectorAll(".caption-line")].map((node) => ({
                lang: node.lang,
                missing: node.hasAttribute("data-font-missing"),
                text: node.textContent,
                rubies: [...node.querySelectorAll("ruby")].map((ruby) => {
                    const range = document.createRange();
                    range.selectNodeContents(ruby.firstChild);
                    const rt = ruby.querySelector("rt");
                    return {
                        text: ruby.firstChild.textContent,
                        reading: rt.textContent,
                        base: plain(range.getBoundingClientRect()),
                        rt: plain(rt.getBoundingClientRect()),
                        size: parseFloat(getComputedStyle(rt).fontSize),
                    };
                }),
            })),
        };
    });
}

// The CJK characters on the strip that draw exactly as U+10FFFD, a code point
// no font covers, draws: tofu.
function tofu(page) {
    return page.evaluate(() => {
        const strip = document.querySelector(".caption-strip");
        const canvas = document.createElement("canvas");
        canvas.width = 64;
        canvas.height = 64;
        const context = canvas.getContext("2d", { willReadFrequently: true });
        context.font = `600 32px ${getComputedStyle(strip).fontFamily}`;
        const ink = (text) => {
            context.clearRect(0, 0, 64, 64);
            context.fillText(text, 16, 44);
            return context.getImageData(0, 0, 64, 64).data.join();
        };
        const notdef = ink("\u{10FFFD}");
        const cjk =
            /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}]/gu;
        const chars = [...new Set(strip.textContent.match(cjk) ?? [])];
        return {
            checked: chars.length,
            tofu: chars.filter((c) => ink(c) === notdef),
        };
    });
}

const pairs = (segments) =>
    segments.filter((s) => s.kind === "ruby").map((s) => [s.text, s.reading]);

// Each reading sits above its own base text, inside the strip and clear of its
// top edge, large enough to read; Korean readings one per word; no tofu.
async function rubric(page, label, shown) {
    const strip = await measure(page);
    const native = await surfaces(page);
    const glyphs = await tofu(page);
    const rubies = strip.lines.flatMap((l) => l.rubies);
    const above = rubies.map((r) => r.base.top - r.rt.bottom);
    const clear = rubies.map((r) => r.rt.top - strip.top);
    const gaps = strip.lines
        .filter((l) => l.lang === "ko")
        .flatMap((l) =>
            l.rubies.slice(1).map((r, i) => r.rt.left - l.rubies[i].rt.right),
        );
    console.log(
        `RENDER captions-cjk ${label} ${JSON.stringify({
            strip: strip.box,
            langs: strip.lines.map((l) => l.lang),
            readings: rubies.length,
            reading_px: Math.min(...rubies.map((r) => r.size)),
            rt_above_base_px: Math.min(...above),
            rt_below_strip_top_px: Math.min(...clear),
            ko_word_gaps_px: gaps,
            cjk_chars: glyphs.checked,
            tofu: glyphs.tofu.length,
        })}`,
    );
    const { box } = strip;
    assert.ok(
        box.x >= 0 && box.y >= 0 && box.x + box.width <= width,
        `${label}: inside the page`,
    );
    assert.ok(box.y + box.height <= height, `${label}: above the bottom edge`);
    assert.ok(
        box.height <= 2 * strip.lineHeight + 16 + strip.paddingTop + 1,
        `${label}: two lines at most`,
    );
    assert.ok(strip.fontSize >= 28, `${label}: ${strip.fontSize} px text`);
    for (const surface of ["gear", "clock", "date"])
        if (native[surface])
            assert.ok(
                !intersects(box, native[surface]),
                `${label}: the strip clears the ${surface}`,
            );
    // The page shows the lines it was sent, each reading on its own base.
    assert.deepEqual(
        strip.lines.map((l) => [
            l.lang,
            l.rubies.map((r) => [r.text, r.reading]),
        ]),
        shown.map((g) => [
            { ja: "ja", "zh-hans": "zh-Hans", "zh-hant": "zh-Hant", ko: "ko" }[
                g.lang
            ],
            pairs(g.segments),
        ]),
        `${label}: the golden lines and readings`,
    );
    for (const ruby of rubies) {
        const middle = (ruby.rt.left + ruby.rt.right) / 2;
        // The boxes include each font's leading, so the reading's box may
        // overlap the base's a little; its middle is above the base's top.
        assert.ok(
            (ruby.rt.top + ruby.rt.bottom) / 2 < ruby.base.top,
            `${label}: ${ruby.reading} sits above ${ruby.text}`,
        );
        assert.ok(
            middle >= ruby.base.left && middle <= ruby.base.right,
            `${label}: ${ruby.reading} is centred over ${ruby.text}`,
        );
        assert.ok(
            ruby.rt.top >= strip.top - 0.5,
            `${label}: ${ruby.reading} is inside the strip, not clipped`,
        );
        assert.ok(ruby.size >= READING_PX, `${label}: ${ruby.size} px reading`);
    }
    for (const l of strip.lines.filter((l) => l.lang === "ko"))
        for (const ruby of l.rubies)
            assert.ok(
                !/\s/.test(ruby.reading),
                `${label}: one word per reading`,
            );
    for (const gap of gaps)
        assert.ok(
            gap >= WORD_GAP_PX,
            `${label}: Korean readings ${gap} px apart`,
        );
    assert.ok(glyphs.checked > 0, `${label}: CJK characters were checked`);
    assert.deepEqual(glyphs.tofu, [], `${label}: no tofu`);
}

async function speaking(t, pack) {
    const page = await openScreen(t, { pack });
    await emit(page, { state: "speaking" });
    await hold(page, "speaking.webm", 31);
    return page;
}

// A pack that puts its clock and date bottom right, as the companion does.
async function cornerPack(t) {
    const corner = await mkdtemp(join(tmpdir(), "captions-cjk-corner-"));
    t.after(() => rm(corner, { recursive: true, force: true }));
    await cp(dir, corner, { recursive: true });
    await writeFile(
        join(corner, "corner-clock.css"),
        ".pack-clock,\n.pack-date {\n    text-align: right;\n}\n.pack-clock {\n    font-size: 72px;\n}\n",
    );
    const fixture = structuredClone(manifest);
    fixture.layout.slots.clock = { x: 96, y: 71 };
    fixture.layout.slots.date = { x: 96, y: 89 };
    fixture.layout.css = "corner-clock.css";
    return { id, dir: corner, manifest: fixture };
}

test("render: CJK captions with readings, two lines, a corner clock and no CJK font", async (t) => {
    const renders = [];
    const page = await speaking(t, { id, dir, manifest });
    let number = 0;
    for (const [label, golden] of [
        ["ja", JA],
        ["zh-hans", ZH_HANS],
        ["zh-hant", ZH_HANT],
        ["ko", KO],
    ]) {
        if (number) await caption(page, { kind: "clear" });
        await caption(page, line(number++, golden));
        renders.push(await shoot(page, `captions-cjk-${label}`));
        await rubric(page, label, [golden]);
    }
    await caption(page, { kind: "clear" });
    await caption(page, line(number++, JA));
    await caption(page, line(number++, KO));
    renders.push(await shoot(page, "captions-cjk-two"));
    await rubric(page, "two", [JA, KO]);

    const cornered = await speaking(t, await cornerPack(t));
    await caption(cornered, line(number++, JA));
    renders.push(await shoot(cornered, "captions-cjk-corner-ja"));
    await rubric(cornered, "corner-ja", [JA]);
    await caption(cornered, line(number++, KO));
    const corner = await measure(cornered);
    renders.push(await shoot(cornered, "captions-cjk-corner-ko"));
    // The older line goes whole when the two need more than two lines.
    await rubric(
        cornered,
        "corner-ko",
        corner.lines.length === 2 ? [JA, KO] : [KO],
    );

    // No CJK font: every glyph check draws nothing, as notdef does, so each
    // character reads as missing. The line becomes a Latin notice.
    const bare = await speaking(t, { id, dir, manifest });
    await bare.evaluate(() => {
        CanvasRenderingContext2D.prototype.fillText = () => {};
    });
    await caption(bare, line(number++, JA));
    const missing = await measure(bare);
    console.log(
        `RENDER captions-cjk font-missing ${JSON.stringify(missing.lines)}`,
    );
    assert.equal(missing.lines.length, 1);
    assert.equal(missing.lines[0].missing, true);
    assert.equal(
        missing.lines[0].text,
        "Japanese caption: this screen has no font for it",
    );
    assert.deepEqual(missing.lines[0].rubies, []);
    renders.push(await shoot(bare, "captions-cjk-font-missing"));
    await matchReference("captions-cjk", await sheet(renders));
});
