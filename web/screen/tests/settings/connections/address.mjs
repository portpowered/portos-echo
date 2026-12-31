// A server the catalog does not list, by its address.
import { test } from "node:test";
import assert from "node:assert/strict";
import { openSection } from "../../support/settings.mjs";
import { body, connectionsPage, saved, writes } from "./fixture.mjs";

test("connections: an address connects by phone or by key, over https alone", async (t) => {
    const page = await connectionsPage(
        t,
        body([saved("acme", "connected"), saved("notion", "connected")]),
    );
    await openSection(page, "Add by address");
    const form = page.getByRole("form", { name: "Add by address" });
    const address = form.getByLabel("Address", { exact: true });
    const header = form.getByLabel("Key header (optional)", { exact: true });
    const submit = form.getByRole("button", { name: "Connect", exact: true });
    const dialog = page.getByRole("dialog");
    assert.equal(await header.isVisible(), false);
    for (const wrong of [
        "",
        "http://mcp.example.invalid/mcp",
        "https://user:pass@example.invalid/mcp",
        "https://example.invalid/mcp#part",
        "https://",
        "file:///etc/hosts",
    ]) {
        await address.fill(wrong);
        await submit.click();
        assert.equal(
            await address.evaluate((node) => node.validationMessage),
            "Use an address that starts with https:// and holds no password.",
            wrong,
        );
    }
    async function connect(url) {
        await address.fill(url);
        await submit.click();
        await dialog.getByText("Getting the code…").waitFor();
        await dialog.getByRole("button", { name: "Cancel" }).click();
        await page.locator('.settings-fields[aria-busy="false"]').waitFor();
    }
    // The name comes from the host, and never takes one in use.
    await connect("mcp.acme.example.invalid/mcp");
    await connect("https://127.0.0.1:8443/mcp");
    await form
        .getByLabel("How to sign in")
        .selectOption({ label: "Use a key" });
    await header.fill("X Key");
    await address.fill("https://portos.example.invalid/mcp");
    await submit.click();
    assert.equal(
        await header.evaluate((node) => node.validationMessage),
        "Use letters, digits and dashes only.",
    );
    await header.fill("X-Api-Key");
    await connect("https://portos.example.invalid/mcp");
    await header.fill("");
    await connect("https://docs-hub.example.invalid/mcp");
    const sent = (await writes(page))
        .map(([, , body]) => body)
        .filter(({ operation }) => operation === "connect")
        .map(({ name, url, auth, header }) => [name, url, auth, header]);
    assert.deepEqual(sent, [
        ["acme_2", "https://mcp.acme.example.invalid/mcp", "oauth", undefined],
        ["server_127", "https://127.0.0.1:8443/mcp", "oauth", undefined],
        ["portos_2", "https://portos.example.invalid/mcp", "key", "X-Api-Key"],
        ["docs_hub", "https://docs-hub.example.invalid/mcp", "key", undefined],
    ]);
});
