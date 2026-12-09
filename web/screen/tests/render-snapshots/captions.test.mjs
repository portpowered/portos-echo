// Caption strip renders at 960x600 for the visual rubric (design
// 2026-12-02-agent-captions, section 7.1): one and two lines over the
// speaking face, a long sentence, the strip gone after its clear, a pack with
// its clock in the bottom right corner and the page without a pack. Synthetic text only. The set is
// compared, as one contact sheet, with references/captions.png.
import { test } from "node:test";
import assert from "node:assert/strict";
import { cp, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
    openScreen,
    emit,
    hold,
    faceBoxes,
    surfaces,
    intersects,
    shoot,
    width,
    height,
} from "./harness.mjs";
import { sheet, matchReference } from "./sheet.mjs";
import { settingsBody } from "./settings.mjs";

const generated = process.env.SCREEN_PACK_DEFAULT_FIXTURE;
assert.ok(generated, "suite owner must prepare default@0.3.0");
const id = "default@0.3.0";
const dir = join(generated, id);
const manifest = JSON.parse(await readFile(join(dir, "pack.json"), "utf8"));
const FIRST = "The synthetic forecast says light rain after noon.";
const SECOND = "Take an umbrella if you head out later.";
// The longest event the bridge sends: 84 Latin characters. Longer text comes
// as more events; one too long for two lines is set smaller (page.test.mjs).
const LONG =
    "This synthetic answer runs long, so the strip wraps it onto two lines and shows all.";
// Text over the strip's backdrop, which lets a fifth of the face through.
const CONTRAST = 4.5;

let sent = 0;
const line = (number, text) => ({
    kind: "line",
    line: number,
    lang: "und",
    segments: [{ kind: "text", text }],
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
            (text) =>
                document
                    .querySelector(".caption-strip[data-shown]")
                    ?.textContent.endsWith(text),
            body.segments.at(-1).text,
        );
    await page.evaluate(() => {
        for (const animation of document.getAnimations()) animation.finish();
    });
}

const channels = (value) => {
    const srgb =
        /color\(srgb ([\d.]+) ([\d.]+) ([\d.]+)(?: \/ ([\d.]+))?\)/.exec(value);
    if (srgb)
        return [...srgb.slice(1, 4).map((c) => Number(c) * 255), srgb[4] ?? 1];
    const rgb = /rgba?\(([\d.]+), ([\d.]+), ([\d.]+)(?:, ([\d.]+))?\)/.exec(
        value,
    );
    assert.ok(rgb, `colour ${value}`);
    return [...rgb.slice(1, 4).map(Number), rgb[4] ?? 1];
};
const luminance = ([r, g, b]) => {
    const linear = (c) => {
        const s = c / 255;
        return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
    };
    return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
};
const ratio = (a, b) => {
    const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
    return (hi + 0.05) / (lo + 0.05);
};
const over = (top, under) =>
    top.slice(0, 3).map((c, i) => c * top[3] + under[i] * (1 - top[3]));

// The rubric's checks for one render: inside the page, at most two lines,
// large and legible over any face pixel, below the eyes and clear of the
// clock, date and gear.
async function rubric(page, label, face = true) {
    const strip = page.locator(".caption-strip");
    const box = await strip.boundingBox();
    const look = await strip.evaluate((node) => {
        const style = getComputedStyle(node);
        return {
            color: style.color,
            background: style.backgroundColor,
            lineHeight: parseFloat(style.lineHeight),
            fontSize: parseFloat(style.fontSize),
        };
    });
    const native = await surfaces(page);
    const faces = face ? await faceBoxes(page) : {};
    console.log(
        `RENDER captions ${label} ${JSON.stringify({ strip: box, face: faces.face, clock: native.clock, date: native.date })}`,
    );
    assert.ok(
        box.x >= 0 && box.y >= 0 && box.x + box.width <= width,
        `${label}: inside the page`,
    );
    assert.ok(box.y + box.height <= height, `${label}: above the bottom edge`);
    assert.ok(
        box.height <= 2 * look.lineHeight + 16 + 1,
        `${label}: two lines at most`,
    );
    assert.ok(look.fontSize >= 28, `${label}: ${look.fontSize} px text`);
    for (const surface of ["gear", "clock", "date"])
        if (native[surface])
            assert.ok(
                !intersects(box, native[surface]),
                `${label}: the strip clears the ${surface}`,
            );
    for (const surface of [".home-clock p", ".home-clock p + p"]) {
        const home = page.locator(surface);
        if ((await home.count()) && (await home.first().isVisible()))
            assert.ok(
                !intersects(box, await home.first().boundingBox()),
                `${label}: the strip clears ${surface}`,
            );
    }
    // The strip may cover the bottom of the face, never the middle of an
    // eye; a pack's mouth is checked where the pack has one.
    if (face)
        for (const eye of [faces.left, faces.right])
            assert.ok(
                box.y >= eye.y + eye.height / 2,
                `${label}: the strip leaves the eyes in sight`,
            );
    const text = channels(look.color);
    const backdrop = channels(look.background);
    for (const under of [
        [0, 0, 0],
        [255, 255, 255],
    ]) {
        const contrast = ratio(text, over(backdrop, under));
        assert.ok(contrast >= CONTRAST, `${label}: contrast ${contrast}`);
    }
}

// Where the mouth moves, in CSS px: the pixels that differ between the
// pack's rest frame and its open mouth, drawn as the stage draws them.
function mouthBox(page) {
    return page.evaluate(async () => {
        const still = document.querySelector(".pack-stage .pack-mouth");
        const rect = still.getBoundingClientRect();
        const load = async (name) => {
            const image = new Image();
            image.src = new URL(name, still.src).href;
            await image.decode();
            return image;
        };
        const [rest, open] = await Promise.all(
            ["rest.png", "mouth-open.png"].map(load),
        );
        const [w, h] = [rest.naturalWidth, rest.naturalHeight];
        const pixels = (image) => {
            const canvas = new OffscreenCanvas(w, h);
            const context = canvas.getContext("2d");
            context.drawImage(image, 0, 0);
            return context.getImageData(0, 0, w, h).data;
        };
        const [a, b] = [pixels(rest), pixels(open)];
        const box = { x0: w, y0: h, x1: -1, y1: -1 };
        for (let y = 0; y < h; y++)
            for (let x = 0; x < w; x++) {
                const i = (y * w + x) * 4;
                const moved = [0, 1, 2, 3].some(
                    (c) => Math.abs(a[i + c] - b[i + c]) > 24,
                );
                if (!moved) continue;
                box.x0 = Math.min(box.x0, x);
                box.y0 = Math.min(box.y0, y);
                box.x1 = Math.max(box.x1, x);
                box.y1 = Math.max(box.y1, y);
            }
        // object-fit: contain inside the still's box.
        const scale = Math.min(rect.width / w, rect.height / h);
        const left = rect.left + (rect.width - w * scale) / 2;
        const top = rect.top + (rect.height - h * scale) / 2;
        return {
            x: left + box.x0 * scale,
            y: top + box.y0 * scale,
            width: (box.x1 - box.x0 + 1) * scale,
            height: (box.y1 - box.y0 + 1) * scale,
        };
    });
}

async function speaking(t, pack) {
    const page = await openScreen(t, { pack });
    await emit(page, { state: "speaking" });
    await hold(page, "speaking.webm", 31);
    return page;
}

test("render: captions over the speaking face, a long sentence, a corner clock and the clear", async (t) => {
    const renders = [];
    const page = await speaking(t, { id, dir, manifest });
    await caption(page, line(0, FIRST));
    await rubric(page, "one");
    renders.push(await shoot(page, "captions-one"));
    await caption(page, line(1, SECOND));
    await rubric(page, "two");
    assert.deepEqual(await page.locator(".caption-line").allTextContents(), [
        FIRST,
        SECOND,
    ]);
    renders.push(await shoot(page, "captions-two"));
    await caption(page, line(2, LONG));
    await rubric(page, "long");
    renders.push(await shoot(page, "captions-long"));
    await caption(page, { kind: "clear" });
    assert.equal(await page.locator(".caption-strip").isVisible(), false);
    renders.push(await shoot(page, "captions-gone"));

    // A pack that puts its clock and date bottom right, as the companion does.
    const corner = await mkdtemp(join(tmpdir(), "captions-corner-"));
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
    const cornered = await speaking(t, { id, dir: corner, manifest: fixture });
    await caption(cornered, line(0, FIRST));
    await caption(cornered, line(1, SECOND));
    await rubric(cornered, "corner");
    // Two sentences need three lines between the corners: the older one goes
    // whole, never its tail.
    assert.deepEqual(
        await cornered.locator(".caption-line").allTextContents(),
        [SECOND],
    );
    renders.push(await shoot(cornered, "captions-corner"));

    // No pack: the native home clock and date.
    const home = await openScreen(t);
    await emit(home, { state: "speaking" });
    await caption(home, line(0, FIRST));
    await caption(home, line(1, SECOND));
    await rubric(home, "no-pack", false);
    renders.push(await shoot(home, "captions-no-pack"));

    // The Companion: clock and date bottom right, and a mouth that must stay
    // in sight for lip sync.
    const staged = process.env.SCREEN_COMPANION_FIXTURE;
    assert.ok(staged, "suite owner must prepare companion@0.2.3");
    const companion = join(staged, "companion@0.2.3");
    const her = await speaking(t, {
        id: "companion@0.2.3",
        dir: companion,
        manifest: JSON.parse(
            await readFile(join(companion, "pack.json"), "utf8"),
        ),
    });
    await caption(her, line(0, FIRST));
    await caption(her, line(1, SECOND));
    await rubric(her, "companion", false);
    const mouth = await mouthBox(her);
    const strip = await her.locator(".caption-strip").boundingBox();
    console.log(`RENDER captions companion mouth ${JSON.stringify(mouth)}`);
    assert.ok(mouth.width > 0 && mouth.height > 0, "the mouth was found");
    assert.ok(!intersects(strip, mouth), "the strip clears her mouth");
    renders.push(await shoot(her, "captions-companion"));
    await matchReference("captions", await sheet(renders));
});

test("render: Settings covers the strip while it shows", async (t) => {
    const page = await openScreen(t, {
        pack: { id, dir, manifest },
        settings: settingsBody("linked"),
    });
    await emit(page, { state: "speaking" });
    await caption(page, line(0, FIRST));
    assert.equal(await page.locator(".caption-strip").isVisible(), true);
    await page.getByRole("button", { name: "Settings", exact: true }).tap();
    await page.getByRole("region", { name: "Settings", exact: true }).waitFor();
    assert.equal(await page.locator(".caption-strip").isVisible(), false);
});
