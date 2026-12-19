// T1: a Wi-Fi network typed on the Echo itself (owner 2026-12-18). The Show 5
// has no usable input method, so the name and the password are typed on the
// page's own keyboard, which on its 960x480 screen leaves the fields the room
// the title row had. Synthetic loopback data.
import { test } from "node:test";
import assert from "node:assert/strict";
import { openSection } from "../../support/settings.mjs";
import { wifiPage } from "../../support/wifi.mjs";

const key = (page, token) =>
    page.locator(`.settings-keyboard button[data-key="${token}"]`);
const press = async (page, ...tokens) => {
    for (const token of tokens) await key(page, token).click();
};
const focused = (locator) =>
    locator.evaluate((node) => node === document.activeElement);

test("Wi-Fi joins a typed network name and a password shown on request, on a 960x480 screen", async (t) => {
    const page = await wifiPage(
        t,
        { ok: true, ssid: null, reachable: false },
        { ok: true, networks: [] },
        true,
        { viewport: { width: 960, height: 480 } },
    );
    await openSection(page, "Wi-Fi");
    await page.getByRole("button", { name: "Other network" }).click();
    const name = page.getByLabel("Network name", { exact: true });
    const board = page.locator(".settings-keyboard");
    assert.equal(await focused(name), true);
    assert.equal(await board.isVisible(), true);
    assert.equal(await name.getAttribute("inputmode"), "none");
    // The title row steps aside; the field stays above the keys.
    assert.equal(await page.locator(".settings-header").isVisible(), false);
    const keys = await board.boundingBox();
    const field = await name.boundingBox();
    assert.ok(field.y >= 0 && field.y + field.height <= keys.y, "name shown");
    assert.ok(keys.y + keys.height <= 480, JSON.stringify(keys));
    for (const button of await board.locator("button").all())
        assert.equal((await button.boundingBox()).height, 48);

    await press(page, "shift", "H", "o", "m", "e");
    assert.equal(await name.inputValue(), "Home");
    const password = page.getByLabel("Password (blank if open)", {
        exact: true,
    });
    await password.click();
    assert.equal(await password.getAttribute("inputmode"), "none");
    await press(page, "a", "b", "layer", "1", "!");
    assert.equal(await password.inputValue(), "ab1!");
    assert.equal(await password.getAttribute("type"), "password");
    // Show unmasks it and leaves the caret and the keyboard where they were.
    const show = page.getByRole("button", { name: "Show password" });
    await show.click();
    assert.equal(await password.getAttribute("type"), "text");
    assert.equal(await show.getAttribute("aria-pressed"), "true");
    assert.equal(await focused(password), true);
    assert.equal(await board.isVisible(), true);
    await show.click();
    assert.equal(await password.getAttribute("type"), "password");

    await page.evaluate(() => {
        window.wifiResults.join = { ok: true, ssid: "Home", reachable: true };
        window.wifiCalls.length = 0;
    });
    const typed = await password.elementHandle();
    await press(page, "done");
    assert.equal(await page.locator(".settings-header").isVisible(), true);
    await page.getByRole("button", { name: "Join network" }).click();
    await page.getByText("Connected to Home").waitFor();
    assert.deepEqual(
        await page.evaluate(() => window.wifiCalls[0].frame.data),
        { version: 1, op: "join", ssid: "Home", password: "ab1!" },
    );
    // The password left the field as the join was sent.
    assert.equal(await typed.evaluate((node) => node.value), "");
});
