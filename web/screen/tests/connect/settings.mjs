// T1: a sign-in started from Settings pops up the main page's sign-in card
// over Settings: the device code's QR, the code beside it, one Close. It
// shows the outcome briefly and closes on its own. Synthetic loopback data;
// the code is checked against the library's own module matrix.
import { test } from "node:test";
import assert from "node:assert/strict";
import qrcode from "qrcode-generator";
import {
    open,
    portosStatus,
    response,
    v2Snapshot,
} from "../support/settings.mjs";

const NOW = 1_800_000_000;
const URI = "https://127.0.0.1/approve";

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

async function drawnModules(svg) {
    return svg.evaluate((node) => ({
        count: Number(node.dataset.modules),
        dark: [
            ...node
                .querySelector("path")
                .getAttribute("d")
                .matchAll(/M(\d+) (\d+)h1v1h-1z/g),
        ].map(([, col, row]) => `${col},${row}`),
    }));
}

// The popup's QR is the URI's code, large enough to scan, inside the screen.
async function assertQr(page, dialog, label) {
    const svg = dialog.getByRole("img", { name: label, exact: true });
    assert.deepEqual(await drawnModules(svg), expectedModules(URI));
    const box = await svg.boundingBox();
    const { width, height } = page.viewportSize();
    assert.ok(box.width >= 200, `QR ${box.width} px`);
    assert.ok(box.x >= 0 && box.x + box.width <= width);
    assert.ok(box.y >= 0 && box.y + box.height <= height);
}

const challenge = (user_code, expires = NOW + 600) => ({
    verification_uri: URI,
    user_code,
    expires_at_unix: expires,
});

test("Settings pops up the Port OS link QR and closes it once approved", async (t) => {
    const data = v2Snapshot();
    data.portos.link_status = "link_required";
    const page = await open(t, data, 200, {
        context: { viewport: { width: 960, height: 600 } },
    });
    page.setDefaultTimeout(5000);
    await page.clock.setSystemTime(NOW * 1000);
    const row = page.getByRole("region", { name: "Port OS", exact: true });
    await response(page, { version: 2, operation: "link" }, 202);
    await portosStatus(page, {
        operation_state: "linking",
        challenge: challenge("LOCAL-PORTOS"),
    });
    await row.getByRole("button", { name: "Link Port OS", exact: true }).tap();
    await page.clock.runFor(500);

    const dialog = page.getByRole("dialog", { name: "Link Port OS" });
    await dialog.waitFor();
    assert.deepEqual(await dialog.locator("p").allTextContents(), [
        "LOCAL-PORTOS",
        URI,
        "Expires in 10 min",
    ]);
    await assertQr(page, dialog, "Link code");
    const close = dialog.getByRole("button", { name: "Close", exact: true });
    assert.equal(
        await close.evaluate((node) => node === document.activeElement),
        true,
    );

    // Approved on the phone: the outcome, then nothing.
    await portosStatus(page, {
        link_status: "linked",
        operation_state: "idle",
    });
    await page.evaluate(() => delete window.settingsV2Body.portos.challenge);
    await page.clock.runFor(500);
    assert.deepEqual(await dialog.locator("p").allTextContents(), [
        "Port OS linked",
    ]);
    assert.equal(await dialog.locator("svg").count(), 0);
    await page.clock.runFor(4000);
    assert.equal(await dialog.isVisible(), false);
    assert.equal(await page.locator(".settings-signin svg").count(), 0);
});

test("Settings pops up the ChatGPT sign-in QR beside its code", async (t) => {
    const page = await open(t, v2Snapshot(), 200, {
        context: { viewport: { width: 960, height: 600 } },
        openAI: {
            version: 2,
            link_status: "link_required",
            operation_state: "idle",
        },
    });
    page.setDefaultTimeout(5000);
    await page.clock.setSystemTime(NOW * 1000);
    const setOpenAI = (updates) =>
        page.evaluate((data) => {
            window.openAIAccount = { version: 2, ...data };
        }, updates);
    const row = page.getByRole("region", { name: "OpenAI (GPT Live)" });
    await response(page, { version: 2, operation: "link" }, 202);
    await setOpenAI({
        link_status: "link_required",
        operation_state: "linking",
        challenge: challenge("LOCAL-ONE"),
    });
    await row.getByRole("button", { name: "Link OpenAI", exact: true }).tap();

    const dialog = page.getByRole("dialog", { name: "Sign in to ChatGPT" });
    await dialog.waitFor();
    assert.equal(
        await dialog.locator(".openai-code").textContent(),
        "LOCAL-ONE",
    );
    assert.deepEqual(await dialog.locator("p").allTextContents(), [
        "LOCAL-ONE",
        URI,
        "Expires in 10 min",
    ]);
    await assertQr(page, dialog, "ChatGPT sign-in code");

    // Closed, the same code stays closed while the sign-in waits.
    await dialog.getByRole("button", { name: "Close", exact: true }).tap();
    assert.equal(await dialog.isVisible(), false);
    await page.clock.runFor(500);
    assert.equal(await dialog.isVisible(), false);

    // A new code pops up again; once it runs out its QR goes, and the
    // expired sign-in is the outcome.
    await setOpenAI({
        link_status: "link_required",
        operation_state: "linking",
        challenge: challenge("LOCAL-TWO", NOW + 120),
    });
    await page.clock.runFor(500);
    await dialog.waitFor();
    assert.equal(
        await dialog.locator(".openai-code").textContent(),
        "LOCAL-TWO",
    );
    await page.clock.runFor(120000);
    assert.equal(await dialog.locator("svg").count(), 0);
    await setOpenAI({
        link_status: "link_required",
        operation_state: "expired",
    });
    await page.clock.runFor(500);
    assert.deepEqual(await dialog.locator("p").allTextContents(), [
        "OpenAI sign-in expired. Link again to get a new code.",
    ]);
    await page.clock.runFor(4000);
    assert.equal(await dialog.isVisible(), false);
});
