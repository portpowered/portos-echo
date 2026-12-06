// The screenshot rubric of design section 6.2, as numbers, and the committed
// render references of synthetic content. A reference is compared with the
// render snapshots' tolerance: a pixel differs when a channel moves by more
// than 24, and a shot fails when more than 0.2% of its pixels differ.
// UPDATE_E2E_SNAPSHOTS=1 rewrites the references instead.
import assert from "node:assert/strict";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { shoot, shots } from "./world.mjs";

const DELTA = 24;
const SHARE = 0.002;
/**
 * The captions strip's reserved rectangle (design 2026-12-02-agent-captions.md,
 * layout): two 28 px lines and their ruby along the bottom of the 960x600
 * page. A surface's text never sits under it.
 */
export const CAPTION_RECT = { x: 0, y: 480, width: 960, height: 120 };

/** Finish animations and hold the face's current clip on its first frame. */
export async function holdFace(page) {
    await page.waitForFunction(() =>
        [...document.querySelectorAll(".pack-stage video")].some(
            (video) => !video.hidden && video.readyState >= 2,
        ),
    );
    await page.evaluate(async () => {
        for (const animation of document.getAnimations()) animation.finish();
        for (const video of document.querySelectorAll(".pack-stage video")) {
            video.pause();
            // Only a clip with media can seek; an idle slot never fires seeked.
            if (video.hidden || video.readyState < 1) continue;
            await new Promise((resolve) => {
                video.addEventListener("seeked", resolve, { once: true });
                video.currentTime = 0.5 / 30;
            });
        }
        for (let i = 0; i < 3; i++)
            await new Promise((resolve) => requestAnimationFrame(resolve));
    });
}

/** CSS-px boxes of the screen's fixed parts, keyed by name, with the face
 *  where its glide to or from the badge ends. */
export function layout(page) {
    return page.evaluate(() => {
        for (const animation of document
            .querySelector(".pack-stage")
            ?.getAnimations() ?? [])
            if (animation.id === "surface-face") animation.finish();
        const box = (selector) => {
            const node = document.querySelector(selector);
            if (!node || !node.getClientRects().length) return null;
            const { x, y, width, height } = node.getBoundingClientRect();
            return { x, y, width, height };
        };
        return {
            stage: box(".pack-stage"),
            clock: box(".pack-clock"),
            date: box(".pack-date"),
            gear: box(".corner-control"),
            surface: box(".pack-surface"),
        };
    });
}

export const intersects = (a, b) =>
    a.x < b.x + b.width &&
    b.x < a.x + a.width &&
    a.y < b.y + b.height &&
    b.y < a.y + a.height;

async function difference(page, current, reference) {
    return page.evaluate(
        async ({ current, reference, delta }) => {
            const decode = async (base64) =>
                createImageBitmap(
                    await (
                        await fetch("data:image/png;base64," + base64)
                    ).blob(),
                );
            const [a, b] = await Promise.all([
                decode(current),
                decode(reference),
            ]);
            if (a.width !== b.width || a.height !== b.height)
                return { size: [a.width, a.height, b.width, b.height] };
            const pixels = (bitmap) => {
                const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
                const context = canvas.getContext("2d");
                context.drawImage(bitmap, 0, 0);
                return context.getImageData(0, 0, bitmap.width, bitmap.height)
                    .data;
            };
            const left = pixels(a);
            const right = pixels(b);
            let count = 0;
            for (let i = 0; i < left.length; i += 4)
                for (let c = 0; c < 3; c++)
                    if (Math.abs(left[i + c] - right[i + c]) > delta) {
                        count++;
                        break;
                    }
            return { count, total: a.width * a.height };
        },
        {
            current: current.toString("base64"),
            reference: reference.toString("base64"),
            delta: DELTA,
        },
    );
}

/** Shoot the page and compare it with its committed synthetic reference. */
export async function matchReference(page, name) {
    const current = await shoot(page, name);
    const path = new URL(`references/${name}.png`, import.meta.url);
    if (process.env.UPDATE_E2E_SNAPSHOTS === "1") {
        await mkdir(new URL(".", path), { recursive: true });
        await writeFile(path, current);
        return { count: 0 };
    }
    const reference = await readFile(path).catch(() => undefined);
    assert.ok(
        reference,
        `e2e reference ${name}.png is missing; run with UPDATE_E2E_SNAPSHOTS=1`,
    );
    const result = await difference(page, current, reference);
    assert.equal(result.size, undefined, `${name}: shot size changed`);
    assert.ok(
        result.count <= result.total * SHARE,
        `${name}: ${result.count} of ${result.total} pixels differ from references/${name}.png; see ${shots}/${name}.png`,
    );
    return result;
}

/**
 * The surface's rubric numbers (design 6.2): how much of the surface its root
 * fills, each text's size, contrast and fit, what the surface overlaps, which
 * fixed parts stepped aside for a full-screen surface, the shown picture's box
 * and its theme against the pack's.
 */
export function surfaceRubric(page) {
    return page.evaluate((caption) => {
        const rect = (node) => {
            if (!node || !node.getClientRects().length) return null;
            const { x, y, width, height } = node.getBoundingClientRect();
            return { x, y, width, height };
        };
        const meets = (a, b) =>
            a.x < b.x + b.width &&
            b.x < a.x + a.width &&
            a.y < b.y + b.height &&
            b.y < a.y + a.height;
        const inside = (a, b) =>
            a.x >= b.x - 0.5 &&
            a.y >= b.y - 0.5 &&
            a.x + a.width <= b.x + b.width + 0.5 &&
            a.y + a.height <= b.y + b.height + 0.5;
        const channels = (colour) =>
            colour
                .match(/[\d.]+/g)
                .slice(0, 4)
                .map(Number);
        const luminance = ([r, g, b]) => {
            const linear = (value) => {
                const c = value / 255;
                return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
            };
            return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
        };
        const backdrop = (node) => {
            for (let at = node; at; at = at.parentElement) {
                const colour = channels(getComputedStyle(at).backgroundColor);
                if (colour.length < 4 || colour[3] > 0) return colour;
            }
            return [0, 0, 0];
        };
        const surface = document.querySelector(".pack-surface");
        const area = rect(surface);
        const root = surface.querySelector("a2ui-surface > *");
        const rootBox = rect(root);
        const texts = [];
        for (const node of surface.querySelectorAll("a2ui-surface *")) {
            const own = [...node.childNodes].some(
                (child) => child.nodeType === 3 && child.textContent.trim(),
            );
            if (!own || !node.getClientRects().length) continue;
            const style = getComputedStyle(node);
            const [hi, lo] = [
                luminance(channels(style.color)),
                luminance(backdrop(node)),
            ].sort((a, b) => b - a);
            texts.push({
                text: node.textContent.trim(),
                size: parseFloat(style.fontSize),
                contrast: (hi + 0.05) / (lo + 0.05),
                fits:
                    node.scrollWidth <= node.clientWidth + 1 &&
                    node.scrollHeight <= node.clientHeight + 1,
                inside: inside(rect(node), area),
                underCaption: meets(rect(node), caption),
            });
        }
        const parts = {
            badge: document.querySelector(".pack-stage"),
            clock: document.querySelector(".pack-clock"),
            date: document.querySelector(".pack-date"),
            gear: document.querySelector(".corner-control"),
        };
        const fixed = Object.fromEntries(
            Object.entries(parts).map(([name, node]) => [name, rect(node)]),
        );
        // A part that steps aside for a full-screen surface is hidden.
        const hidden = Object.entries(parts)
            .filter(
                ([, node]) =>
                    node && getComputedStyle(node).visibility === "hidden",
            )
            .map(([name]) => name);
        const overlaps = Object.entries(fixed)
            .filter(
                ([name, box]) =>
                    box && !hidden.includes(name) && meets(box, area),
            )
            .map(([name]) => name);
        // The shown picture's element and the part of it the picture draws
        // in, from its natural size and object-fit (cover or contain).
        const image = surface.querySelector(
            ".echo-gallery-image:not([hidden])",
        );
        let picture = null;
        if (image) {
            const box = rect(image);
            const fit = getComputedStyle(image).objectFit;
            const scale = (fit === "cover" ? Math.max : Math.min)(
                box.width / image.naturalWidth,
                box.height / image.naturalHeight,
            );
            const drawn = {
                width: image.naturalWidth * scale,
                height: image.naturalHeight * scale,
            };
            picture = {
                box,
                fit,
                drawn: {
                    x: box.x + (box.width - drawn.width) / 2,
                    y: box.y + (box.height - drawn.height) / 2,
                    ...drawn,
                },
            };
        }
        const stage = document.querySelector(".pack-stage");
        const style = getComputedStyle(surface);
        return {
            surface: area,
            fill: rootBox
                ? (rootBox.width * rootBox.height) / (area.width * area.height)
                : 0,
            texts,
            overlaps,
            hidden,
            full: !!root?.matches("echo-gallery, echo-web-video, echo-map"),
            viewport: {
                x: 0,
                y: 0,
                width: innerWidth,
                height: innerHeight,
            },
            picture,
            badge: fixed.badge,
            closeInside: inside(
                rect(surface.querySelector(".surface-close")),
                area,
            ),
            theme: {
                background: style
                    .getPropertyValue("--a2ui-color-background")
                    .trim(),
                text: style
                    .getPropertyValue("--a2ui-color-on-background")
                    .trim(),
            },
            pack: {
                background: stage?.style.backgroundColor ?? "",
                text: fixed.clock
                    ? getComputedStyle(document.querySelector(".pack-clock"))
                          .color
                    : "",
            },
            errors: surface.querySelectorAll(".a2ui-validation-errors").length,
        };
    }, CAPTION_RECT);
}

/** Distinct colours in the surface's part of a screenshot. */
export async function distinctColours(page, box) {
    const shot = await page.screenshot({ clip: box });
    return page.evaluate(async (base64) => {
        const bitmap = await createImageBitmap(
            await (await fetch("data:image/png;base64," + base64)).blob(),
        );
        const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
        const context = canvas.getContext("2d");
        context.drawImage(bitmap, 0, 0);
        const data = context.getImageData(
            0,
            0,
            bitmap.width,
            bitmap.height,
        ).data;
        const seen = new Set();
        for (let i = 0; i < data.length; i += 4)
            seen.add((data[i] << 16) | (data[i + 1] << 8) | data[i + 2]);
        return seen.size;
    }, shot.toString("base64"));
}

/**
 * Assert the rubric of design 6.2 on an open surface; returns its numbers.
 * `texts: false` is for a surface that shows only a picture (a video).
 */
export async function assertRubric(page, name, { texts = true } = {}) {
    const numbers = await surfaceRubric(page);
    assert.ok(numbers.fill >= 0.6, `${name}: the root fills ${numbers.fill}`);
    if (texts)
        assert.ok(numbers.texts.length > 0, `${name}: the surface shows text`);
    for (const text of numbers.texts) {
        assert.ok(text.size >= 20, `${name}: "${text.text}" is ${text.size}px`);
        assert.ok(
            text.contrast >= 4.5,
            `${name}: "${text.text}" has contrast ${text.contrast}`,
        );
        assert.ok(
            text.fits && text.inside,
            `${name}: "${text.text}" is clipped`,
        );
        assert.ok(
            !text.underCaption,
            `${name}: "${text.text}" sits under the captions strip`,
        );
    }
    assert.deepEqual(numbers.overlaps, [], `${name}: the surface overlaps`);
    // A picture, video or map is the whole screen and every fixed part steps
    // aside; a text surface hides the clock and the date (owner 2026-12-04).
    if (numbers.full) {
        assert.deepEqual(numbers.surface, numbers.viewport, `${name}: full`);
        assert.deepEqual(numbers.hidden, ["badge", "clock", "date", "gear"]);
    } else
        assert.deepEqual(
            numbers.hidden,
            ["clock", "date"],
            `${name}: clock and date hidden`,
        );
    assert.ok(numbers.closeInside, `${name}: the close control is inside`);
    assert.deepEqual(numbers.theme, numbers.pack, `${name}: the pack's theme`);
    assert.equal(numbers.errors, 0, `${name}: an error element shows`);
    const colours = await distinctColours(page, numbers.surface);
    assert.ok(colours > 16, `${name}: ${colours} colours; blank surface`);
    return { ...numbers, colours };
}
