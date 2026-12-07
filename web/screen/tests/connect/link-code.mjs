// T1: the Port OS link code with a QR code (MCP connections Task 12). The
// code is checked against the library's own module matrix: no decoder
// dependency.
import { test } from "node:test";
import assert from "node:assert/strict";
import qrcode from "qrcode-generator";
import { pageFor, emit, calls } from "../browser.mjs";
import { frame } from "../fixtures.mjs";

const NOW = 1_800_000_000;
const VERIFY = "https://example.invalid/verify";
const COMPLETE = `${VERIFY}?user_code=DEMO-CODE`;

function expectedModules(url) {
    const code = qrcode(0, "L");
    code.addData(url);
    code.make();
    const count = code.getModuleCount();
    const dark = [];
    for (let row = 0; row < count; row++)
        for (let col = 0; col < count; col++)
            if (code.isDark(row, col)) dark.push(`${col},${row}`);
    return { count, dark };
}

async function drawnModules(page) {
    return page.locator(".link-qr svg").evaluate((svg) => ({
        count: Number(svg.dataset.modules),
        dark: [
            ...svg
                .querySelector("path")
                .getAttribute("d")
                .matchAll(/M(\d+) (\d+)h1v1h-1z/g),
        ].map(([, col, row]) => `${col},${row}`),
    }));
}

const linkCode = (complete) =>
    JSON.stringify({
        state: "link_code",
        user_code: "DEMO-CODE",
        verification_uri: VERIFY,
        ...(complete ? { verification_uri_complete: complete } : {}),
        expires_at_unix: NOW + 540,
    });

test("link_code shows a QR of the complete URI, else of the verification URI, and the code", async (t) => {
    const page = await pageFor(t, undefined, false, undefined, {
        viewport: { width: 960, height: 600 },
    });
    await page.clock.setSystemTime(NOW * 1000);
    for (const [seq, complete, url] of [
        [1, COMPLETE, COMPLETE],
        [2, undefined, VERIFY],
    ]) {
        await emit(page, frame(seq, linkCode(complete)));
        assert.equal(await page.locator("svg").count(), 1);
        assert.equal(await page.locator(".details .link-qr svg").count(), 1);
        // The words stay as they were: the code, where to type it, the expiry.
        assert.deepEqual(await page.locator(".details p").allTextContents(), [
            "DEMO-CODE",
            VERIFY,
            "Expires in 9 min",
        ]);
        const expected = expectedModules(url);
        assert.deepEqual(await drawnModules(page), expected);
        // Modules of at least 4 px inside the 4-module quiet zone, in the card.
        const qr = await page.locator(".link-qr svg").boundingBox();
        assert.ok(qr.width / (expected.count + 8) >= 4, `QR ${qr.width} px`);
        assert.equal(Math.round(qr.width), Math.round(qr.height));
        const card = await page.locator(".details").boundingBox();
        assert.ok(qr.x >= card.x && qr.x + qr.width <= card.x + card.width);
        assert.ok(qr.y >= card.y && qr.y + qr.height <= card.y + card.height);
        // Beside the words, whole: nothing scrolls or clips the code.
        const words = await page.locator(".details p").last().boundingBox();
        assert.ok(qr.x >= words.x + words.width, "QR beside the words");
        assert.equal(
            await page
                .locator(".details")
                .evaluate((node) => node.scrollHeight <= node.clientHeight),
            true,
        );
        assert.ok(qr.y + qr.height <= 600);
    }

    // A stale code is never left to scan; the words stay to say it expired.
    await page.clock.runFor(540000);
    assert.equal(await page.locator(".link-qr").count(), 0);
    assert.deepEqual(await page.locator(".details p").allTextContents(), [
        "DEMO-CODE",
        VERIFY,
        "Expired",
    ]);
    await emit(page, frame(3));
    assert.equal(await page.locator(".link-qr").count(), 0);
    assert.deepEqual(await calls(page), []);
});

test("ChatGPT's sign-in shows a QR of its address beside the code and the address", async (t) => {
    const page = await pageFor(t, undefined, false, undefined, {
        viewport: { width: 960, height: 600 },
    });
    await page.clock.setSystemTime(NOW * 1000);
    await emit(
        page,
        frame(
            1,
            JSON.stringify({
                state: "open_ai_signin",
                attempt_id: "attempt-1",
                user_code: "DEMO-CODE",
                verification_uri: VERIFY,
                expires_at_unix: NOW + 300,
                muted: false,
            }),
        ),
    );
    assert.equal(await page.locator("svg").count(), 1);
    assert.equal(
        await page.locator(".details .link-qr svg").getAttribute("aria-label"),
        "ChatGPT sign-in code",
    );
    assert.deepEqual(await drawnModules(page), expectedModules(VERIFY));
    assert.deepEqual(await page.locator(".details p").allTextContents(), [
        "DEMO-CODE",
        VERIFY,
        "Expires in 5 min",
    ]);
    const qr = await page.locator(".link-qr svg").boundingBox();
    const words = await page.locator(".details p").first().boundingBox();
    assert.ok(qr.x >= words.x + words.width, "QR beside the words");
    assert.ok(qr.y + qr.height <= 600);
    await page.clock.runFor(300000);
    assert.equal(await page.locator(".link-qr").count(), 0);
});
