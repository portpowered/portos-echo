// T1: a connection's sign-in on the page, with a synthetic 600-byte
// authorization URL. The code is checked against the library's own module
// matrix: no decoder dependency.
import { test } from "node:test";
import assert from "node:assert/strict";
import qrcode from "qrcode-generator";
import { pageFor, emit, calls } from "../browser.mjs";
import { connectState, connectUrl, frame } from "../fixtures.mjs";

const NOW = 1_800_000_000;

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
    return page.locator(".connect-qr svg").evaluate((svg) => ({
        count: Number(svg.dataset.modules),
        viewBox: svg.getAttribute("viewBox"),
        dark: [
            ...svg
                .querySelector("path")
                .getAttribute("d")
                .matchAll(/M(\d+) (\d+)h1v1h-1z/g),
        ].map(([, col, row]) => `${col},${row}`),
    }));
}

test("connect page shows QR and countdown, never the URL", async (t) => {
    const page = await pageFor(t, undefined, false, undefined, {
        viewport: { width: 960, height: 600 },
    });
    assert.equal(connectUrl.length, 600);
    await page.clock.setSystemTime(NOW * 1000);
    await emit(page, frame(1, connectState(NOW + 292)));

    assert.equal(await page.locator("svg").count(), 1);
    assert.equal(await page.locator(".connect-qr svg").count(), 1);
    assert.equal(
        await page.locator(".connect-title").textContent(),
        "Connect Notion",
    );
    assert.deepEqual(await page.locator(".details p").allTextContents(), [
        "Scan with your phone",
        "Expires in 4:52",
    ]);
    const body = await page.evaluate(() => document.body.textContent);
    assert.equal(body.includes(connectUrl), false);
    assert.equal(body.includes("example.test"), false);
    const markup = await page.evaluate(() => document.body.outerHTML);
    assert.equal(markup.includes("example.test"), false);

    const expected = expectedModules(connectUrl);
    const drawn = await drawnModules(page);
    assert.equal(drawn.count, expected.count);
    assert.equal(drawn.viewBox, `-4 -4 ${drawn.count + 8} ${drawn.count + 8}`);
    assert.deepEqual(drawn.dark, expected.dark);
    // A 600-byte URL at level L is version 17: 85 modules, each at least
    // 4 px with the 4-module quiet zone, clear of the gear and the text.
    assert.equal(drawn.count, 85);
    const qr = await page.locator(".connect-qr svg").boundingBox();
    assert.ok(qr.width / (drawn.count + 8) >= 4, `QR ${qr.width} px`);
    assert.ok(qr.x + qr.width <= 960 && qr.y + qr.height <= 600);
    for (const selector of [".details", ".controls"]) {
        const box = await page.locator(selector).boundingBox();
        const apart =
            box.x >= qr.x + qr.width ||
            qr.x >= box.x + box.width ||
            box.y >= qr.y + qr.height ||
            qr.y >= box.y + box.height;
        assert.ok(apart, `${selector} clears the QR`);
    }

    const countdown = page.locator(".connect-countdown");
    await page.clock.runFor(1000);
    assert.equal(await countdown.textContent(), "Expires in 4:51");
    await page.getByRole("button", { name: "Cancel", exact: true }).click();
    await page
        .getByRole("button", { name: "Cancel", exact: true })
        .evaluate((node) => {
            if (node.disabled) throw new Error("Action did not settle");
        });
    assert.deepEqual(
        (await calls(page)).map(({ body }) => body),
        ['{"action":"cancel_connect","attempt_id":"attempt-1"}'],
    );

    await page.clock.runFor(291000);
    assert.equal(await countdown.textContent(), "Expired");
    assert.equal(await page.locator(".connect-qr").count(), 0);
    assert.equal(await page.getByRole("button", { name: "Cancel" }).count(), 0);
    assert.equal(await page.evaluate(() => window.timers.size), 0);

    // Muted, then replaced: the next state leaves no code and no timer.
    await emit(page, frame(2, connectState(NOW + 600, true)));
    assert.deepEqual(await page.locator(".details p").allTextContents(), [
        "Scan with your phone",
        "Expires in 5:08",
        "Microphone muted",
    ]);
    await emit(page, frame(3));
    assert.equal(await page.locator(".connect-qr").count(), 0);
    assert.equal(await page.evaluate(() => window.timers.size), 1);
});

test("connect_done shows connected then failed copy", async (t) => {
    const page = await pageFor(t);
    await page.clock.setSystemTime(NOW * 1000);
    await emit(page, frame(1, connectState(NOW + 300)));
    const done = (connected) =>
        JSON.stringify({
            state: "connect_done",
            service: "Notion",
            connected,
            muted: false,
        });
    await emit(page, frame(2, done(true)));
    assert.equal(await page.locator(".connect-qr").count(), 0);
    assert.deepEqual(await page.locator(".details p").allTextContents(), [
        "Notion connected",
    ]);
    await emit(page, frame(3, done(false)));
    assert.deepEqual(await page.locator(".details p").allTextContents(), [
        "Notion did not connect",
    ]);
    assert.equal(await page.locator("button").count(), 0);
    assert.equal(await page.locator("h1").count(), 0);
    assert.deepEqual(await calls(page), []);
});
