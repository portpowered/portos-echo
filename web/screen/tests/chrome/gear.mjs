import { test } from "node:test";
import assert from "node:assert/strict";
import { pageFor, emit } from "../browser.mjs";
import { frame } from "../fixtures.mjs";

// The gear reads on any scene: a pale one like a misty paddy and a dark one
// like dots (owner, 2026-12-13). Its soft dark halo shows on white, its light
// glyph on black.
test("the settings gear reads on a white and on a black scene", async (t) => {
    const page = await pageFor(t, undefined, true);
    await emit(page, frame(1));
    const gear = page.getByRole("button", { name: "Settings", exact: true });
    await gear.waitFor();
    const luma = async (background) => {
        await page.evaluate((colour) => {
            const veil = document.createElement("div");
            veil.id = "veil";
            veil.style.cssText = `position:fixed;inset:0;z-index:1;background:${colour}`;
            document.getElementById("veil")?.remove();
            document.body.append(veil);
        }, background);
        const png = await gear.screenshot({ animations: "disabled" });
        return page.evaluate(
            async (bytes) => {
                const bitmap = await createImageBitmap(
                    new Blob([new Uint8Array(bytes)]),
                );
                const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
                const context = canvas.getContext("2d");
                context.drawImage(bitmap, 0, 0);
                const { data } = context.getImageData(
                    0,
                    0,
                    bitmap.width,
                    bitmap.height,
                );
                let [low, high] = [255, 0];
                for (let i = 0; i < data.length; i += 4) {
                    const y =
                        0.2126 * data[i] +
                        0.7152 * data[i + 1] +
                        0.0722 * data[i + 2];
                    [low, high] = [Math.min(low, y), Math.max(high, y)];
                }
                return { low: Math.round(low), high: Math.round(high) };
            },
            [...png],
        );
    };
    const white = await luma("#ffffff");
    const black = await luma("#000000");
    t.diagnostic(
        `gear darkest on white ${white.low}, lightest on black ${black.high}`,
    );
    assert.ok(white.low <= 170, `gear on white: darkest ${white.low}`);
    assert.ok(black.high >= 120, `gear on black: lightest ${black.high}`);
});
