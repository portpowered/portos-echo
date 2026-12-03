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

/** CSS-px boxes of the screen's fixed parts, keyed by name. */
export function layout(page) {
    return page.evaluate(() => {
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
        await mkdir(new URL("references/", import.meta.url), {
            recursive: true,
        });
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
