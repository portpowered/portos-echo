import assert from "node:assert/strict";
import { mkdir } from "node:fs/promises";
import { response } from "../support/settings.mjs";

// Muse pairs on the bridge host; the screen only reports, tests and unpairs.
export async function verifyMuseSettings(page, calls) {
    const summary = page
        .getByText("Muse", { exact: true })
        .and(page.locator("summary"));
    await summary.focus();
    await page.keyboard.press("Enter");
    const form = page.getByRole("form", { name: "Muse connection" });
    const testConnection = page.getByRole("button", {
        name: "Test connection",
    });
    const unpair = page.getByRole("button", { name: "Unpair Muse" });
    assert.equal(await form.getByRole("textbox").count(), 0);
    assert.equal(await form.locator("input").count(), 0);
    await page.getByText("Muse is paired. Connection unchecked.").waitFor();
    const load = (await calls(page))[0];
    assert.equal(new URL(load.url).searchParams.get("include_muse"), "true");
    assert.equal(
        new URL(load.url).searchParams.get("token"),
        "synthetic-screen-pair",
    );
    await response(page, { version: 2, reachable: true });
    await testConnection.focus();
    await page.keyboard.press("Enter");
    await page.getByText("Muse is connected.", { exact: true }).waitFor();
    const probe = (await calls(page)).at(-1);
    assert.equal(new URL(probe.url).pathname, "/settings/v2/muse");
    assert.equal(probe.method, "POST");
    assert.deepEqual(JSON.parse(probe.body), {
        version: 2,
        operation: "probe",
    });
    assert.equal(
        await page.evaluate(() => document.documentElement.scrollWidth),
        960,
    );
    await form.evaluate((node) => node.scrollIntoView({ block: "center" }));
    await mkdir("test-results/screenshots", { recursive: true });
    await page.screenshot({
        path: "test-results/screenshots/settings-muse-960x480.png",
    });
    await response(page, {
        version: 2,
        reachable: false,
        reason: "unavailable",
    });
    await testConnection.press("Enter");
    await page
        .getByText("Muse is unavailable. Try again later.", { exact: true })
        .waitFor();
    await response(page, { version: 2, restart_pending: false });
    await unpair.press("Enter");
    await page
        .getByText(
            "Muse is not paired. Pair it on the bridge host with echo-bridge import-muse.",
            { exact: true },
        )
        .waitFor();
    assert.deepEqual(JSON.parse((await calls(page)).at(-1).body), {
        version: 2,
        settings: { muse: { clear: true } },
    });
    assert.equal(await testConnection.isDisabled(), true);
    assert.equal(await unpair.isDisabled(), true);
    await page.getByRole("button", { name: "Back", exact: true }).click();
    assert.equal(
        await page.getByRole("button", { name: "Don't save" }).count(),
        0,
    );
}
