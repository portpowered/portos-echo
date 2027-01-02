import assert from "node:assert/strict";
import { test } from "node:test";
import { pageFor } from "../../browser.mjs";
import { row, openSection } from "../../support/settings-nav.mjs";
import { snapshot, v2Snapshot } from "../../support/settings.mjs";

const title = "Software update";
const query =
    "?events=%2Fevents%3Ftoken%3Dsynthetic-screen-pair&actions=%2Factions%3Ftoken%3Dsynthetic-screen-pair";
const release = "0.4.1";
const state = (phase, fields = {}) => ({
    phase,
    installed: "0.4.0",
    available: null,
    bytes: null,
    error: null,
    ...fields,
});
const available = state("available", { available: release, bytes: 67500000 });
const failed = (error) => state("failed", { error });
const read = { action: "status" };
const check = { action: "check" };
const install = { action: "install", version: release };
const button = (page, name) => page.getByRole("button", { name, exact: true });
const text = (page) => row(page, title).locator("[aria-live]").textContent();
const requests = (page) => page.evaluate(() => window.commands);

async function open(t, replies, version = 2) {
    const page = await pageFor(t, query, true, undefined, {
        viewport: { width: 960, height: 600 },
        hasTouch: true,
    });
    page.setDefaultTimeout(3000);
    await page.evaluate(
        ({ replies, data }) => {
            const capability = document.createElement("meta");
            capability.name = "echo-updates";
            capability.content = "v1";
            document.head.append(capability);
            data.warnings = [];
            if (data.version === 2) {
                window.settingsV2Body = data;
                window.settingsV2Status = 200;
            } else {
                window.responseBody = data;
                window.postStatus = 200;
            }
            const fetch = window.fetch;
            window.commands = [];
            window.interruptions = 0;
            window.fetch = async (url, options) => {
                if (new URL(url).pathname !== "/settings/v1/updates")
                    return fetch(url, options);
                const { signal, body, ...policy } = options;
                window.requestPolicy = { url, ...policy };
                window.commands.push(JSON.parse(body));
                const answer = replies.shift();
                if (answer === "pending")
                    return new Promise((resolve, reject) => {
                        signal.addEventListener("abort", () => {
                            window.interruptions++;
                            reject(new DOMException("aborted", "AbortError"));
                        });
                    });
                if (answer === "offline") throw new Error("private diagnostic");
                if (typeof answer === "number") return { status: answer };
                return { status: 200, json: async () => answer };
            };
        },
        { replies, data: version === 1 ? snapshot : v2Snapshot() },
    );
    await button(page, "Settings").tap();
    await page.locator('.settings-fields[aria-busy="false"]').waitFor();
    await openSection(page, title);
    return page;
}

test("updates: exact paired request, review, explicit version and restart recovery", async (t) => {
    const page = await open(t, [
        state("idle"),
        state("checking"),
        available,
        state("downloading"),
        state("verifying"),
        state("installing"),
        state("restarting"),
        "offline",
        503,
        state("updated", { installed: release }),
    ]);
    assert.deepEqual(await page.evaluate(() => window.requestPolicy), {
        url: "http://127.0.0.1:4173/settings/v1/updates?token=synthetic-screen-pair",
        method: "POST",
        headers: { "Content-Type": "application/json" },
        cache: "no-store",
        credentials: "omit",
        redirect: "error",
        referrerPolicy: "no-referrer",
    });
    const device = page.getByRole("tabpanel", { name: "Device" });
    await device.getByText("Installed 0.4.0").waitFor();
    assert.equal(await device.getByText(/0\.1\.0/).count(), 0);
    await button(page, "Check for updates").tap();
    assert.match(await text(page), /Checking/);
    await page.clock.runFor(1999);
    assert.deepEqual(await requests(page), [read, check]);
    await page.clock.runFor(1);
    assert.match(await text(page), /0\.4\.1 is available · 67\.5 MB/);
    const update = button(page, "Update");
    await update.tap();
    const cancel = button(page, "Cancel");
    assert.ok(await cancel.evaluate((item) => item === document.activeElement));
    await page.keyboard.press("Escape");
    assert.ok(await update.evaluate((item) => item === document.activeElement));
    await update.tap();
    await cancel.tap();
    await update.tap();
    assert.deepEqual(await requests(page), [read, check, read]);
    const confirm = button(page, "Install " + release);
    await device.getByText(/will restart/).waitFor();
    for (const control of [cancel, confirm]) {
        const box = await control.boundingBox();
        assert.ok(box.height >= 64 && box.width >= 64);
        assert.ok(box.x >= 0 && box.x + box.width <= 960);
        assert.ok(box.y >= 0 && box.y + box.height <= 600);
    }
    await page.screenshot({
        path: "test-results/screenshots/update-confirm.png",
    });
    await confirm.tap();
    assert.match(await text(page), /Downloading/);
    for (const phase of [
        /Verifying/,
        /Installing/,
        /Restarting/,
        /Waiting/,
        /Waiting/,
        /successfully/,
    ]) {
        assert.equal(await device.getByRole("button").count(), 0);
        await page.clock.runFor(2000);
        assert.match(await text(page), phase);
    }
    await device.getByText("Installed " + release).waitFor();
    await page.clock.runFor(10000);
    assert.deepEqual(await requests(page), [
        read,
        check,
        read,
        install,
        ...Array(6).fill(read),
    ]);
});

test("updates: a V1 snapshot, stale offer, busy and rollback each require a fresh choice", async (t) => {
    const page = await open(
        t,
        [
            available,
            failed("version_changed"),
            failed("busy"),
            state("rolled_back"),
            state("current"),
        ],
        1,
    );
    const checkForUpdates = button(page, "Check for updates");
    await button(page, "Update").tap();
    await button(page, "Install " + release).tap();
    assert.match(await text(page), /version changed/);
    await checkForUpdates.tap();
    assert.match(await text(page), /in progress/);
    await page.clock.runFor(2000);
    assert.match(await text(page), /restored/);
    await checkForUpdates.tap();
    assert.match(await text(page), /up to date/);
    assert.equal(await button(page, "Update").count(), 0);
    assert.deepEqual(await requests(page), [read, install, check, read, check]);
});

test("updates: never display raw errors or offer an untrusted release", async (t) => {
    const page = await open(t, [
        state("unsupported", { installed: "0.4.0-clock.1" }),
        404,
        failed("incompatible"),
        { ...available, available: "https://example.invalid" },
        { ...available, available: "0.4.1-test" },
        { ...available, bytes: -1 },
        { ...available, path: "/other" },
        failed("<img src='private'>"),
        failed("signature"),
        failed("checksum"),
        failed("no_space"),
        failed("offline"),
        401,
    ]);
    await row(page, title).getByText("Installed 0.4.0-clock.1").waitFor();
    assert.match(await text(page), /computer/);
    for (const expected of [
        /computer/,
        /computer/,
        /Could not read/,
        /Could not read/,
        /Could not read/,
        /Could not read/,
        /update failed/,
    ]) {
        await button(page, "Refresh status").tap();
        assert.match(await text(page), expected);
        assert.equal(await button(page, "Update").count(), 0);
    }
    for (const expected of [
        /signature/,
        /integrity/,
        /free space/,
        /Wi-Fi/,
        /Pairing/,
    ]) {
        await button(page, "Check for updates").tap();
        assert.match(await text(page), expected);
    }
    assert.equal(await row(page, title).getByRole("button").count(), 0);
    assert.doesNotMatch(
        await row(page, title).textContent(),
        /private|example/,
    );
});

test("updates: unsaved edits block even an already visible confirmation", async (t) => {
    const page = await open(t, [available], 1);
    await button(page, "Update").tap();
    await openSection(page, "Conversation");
    await page.getByLabel("Tool calls per task").fill("9");
    await openSection(page, title);
    await button(page, "Install " + release).tap();
    assert.match(await text(page), /Save or discard/);
    await button(page, "Update").tap();
    assert.equal(await button(page, "Install " + release).count(), 0);
    assert.deepEqual(await requests(page), [read]);
});

test("updates: a timed out install polls only status, then stops on Back and resumes on reopen", async (t) => {
    const page = await open(t, [
        available,
        "pending",
        state("installing"),
        state("updated", { installed: release }),
    ]);
    await button(page, "Update").tap();
    await button(page, "Install " + release).tap();
    await page.clock.runFor(10000);
    assert.equal(await page.evaluate(() => window.interruptions), 1);
    assert.match(await text(page), /Waiting/);
    await page.clock.runFor(2000);
    assert.match(await text(page), /Installing/);
    await button(page, "Back").tap();
    await page.clock.runFor(30000);
    assert.deepEqual(await requests(page), [read, install, read]);
    await button(page, "Settings").tap();
    await page.locator('.settings-fields[aria-busy="false"]').waitFor();
    await openSection(page, title);
    assert.match(await text(page), /successfully/);
    assert.deepEqual(await requests(page), [read, install, read, read]);
});

test("updates: requests cancel on unload and repeated disconnects stop at a manual refresh", async (t) => {
    const page = await open(t, [
        "offline",
        state("restarting"),
        ...Array(30).fill(503),
        "pending",
    ]);
    assert.match(await text(page), /Could not reach/);
    const refresh = button(page, "Refresh status");
    await refresh.tap();
    await page.clock.runFor(64000);
    assert.match(await text(page), /unknown/);
    assert.deepEqual(await requests(page), Array(32).fill(read));
    await refresh.tap();
    await page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
    assert.equal(await page.evaluate(() => window.interruptions), 1);
    await page.clock.runFor(20000);
    assert.equal(await page.evaluate(() => window.timers.size), 0);
});
