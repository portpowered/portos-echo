// The Connections tab: the saved services, the ones to add, and a bridge that
// has no connections (docs/design/2026-12-23-gpt-live-12-api-key-video.md, 6.2).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
    openSection,
    openTab,
    response,
    row,
} from "../../support/settings.mjs";
import {
    answer,
    body,
    connectionsPage,
    reads,
    saved,
    writes,
} from "./fixture.mjs";

const PATH = "/settings/v2/connections";
const button = (page, name) => page.getByRole("button", { name, exact: true });
const status = (page) => page.locator(".settings-panel > [role=status]");
const services = (page) => page.getByRole("group", { name: "Services" });
const inView = (page) =>
    services(page).evaluate((rail) => {
        const { left, right } = rail.getBoundingClientRect();
        return [...rail.children]
            .filter((card) => {
                const box = card.getBoundingClientRect();
                return box.left >= left - 1 && box.right <= right + 1;
            })
            .map((card) => card.querySelector(".service-name").textContent);
    });

test("connections: each saved service shows its picture and status, and opens its choices", async (t) => {
    const page = await connectionsPage(
        t,
        body([
            saved("notion", "connected"),
            saved("linear", "needs_signin", { picture: "linear" }),
            saved("github", "pending", { auth: "key", key_set: true }),
            saved("docs", "error", { picture: "missing" }),
        ]),
    );
    const values = page.locator(".connection-card .settings-summary-value");
    assert.deepEqual(await values.allTextContents(), [
        "Connected",
        "Needs sign-in",
        "Ready after the conversation ends",
        "Not working",
    ]);
    // A picture that is not there gives way to the service's letter.
    await page.getByText("D", { exact: true }).waitFor();
    assert.deepEqual(
        await page
            .locator(".connection-card .connection-tile")
            .evaluateAll((tiles) =>
                tiles.map((tile) => [
                    tile.textContent,
                    tile.querySelector("img")?.getAttribute("src") ?? null,
                ]),
            ),
        [
            ["N", null],
            ["", "connections/linear.svg"],
            ["G", null],
            ["D", null],
        ],
    );
    await openSection(page, "Github");
    const github = row(page, "Github");
    await github.getByText("Key set", { exact: true }).waitFor();
    assert.equal(await github.getByText("Replace key").isVisible(), true);

    // The approval is saved as it is picked; a refused one is put back.
    const may = github.getByLabel("What it may do", { exact: true });
    await may.selectOption({ label: "Only read" });
    await page.locator('.settings-fields[aria-busy="false"]').waitFor();
    assert.equal(await may.inputValue(), "read_only");
    await response(page, { version: 2, message: "Not now." }, 409);
    await may.selectOption("approve");
    await page.getByText("Not now.", { exact: true }).waitFor();
    assert.equal(await may.inputValue(), "approve");

    // Remove asks first, with the focus on Cancel.
    await response(page, null, 202);
    await button(page, "Remove Github").tap();
    assert.equal(
        await button(page, "Cancel").evaluate(
            (node) => node === document.activeElement,
        ),
        true,
    );
    await page.evaluate(
        (next) => (window.connectionsBody = next),
        body([saved("notion", "connected")]),
    );
    await button(page, "Remove").tap();
    await github.waitFor({ state: "detached" });
    assert.deepEqual(await writes(page), [
        [
            "POST",
            PATH,
            {
                operation: "set_approval",
                version: 2,
                name: "github",
                approval: "read_only",
            },
        ],
        [
            "POST",
            PATH,
            {
                operation: "set_approval",
                version: 2,
                name: "github",
                approval: "approve",
            },
        ],
        [
            "POST",
            PATH,
            {
                operation: "disconnect",
                version: 2,
                name: "github",
                confirm: true,
            },
        ],
    ]);
});

test("connections: the services to add come four to a page, by button, swipe and key", async (t) => {
    const page = await connectionsPage(t, body([saved("notion", "connected")]));
    const count = page.locator(".connection-heading .pack-navigation > span");
    // Nine are left: a saved service is not offered again.
    assert.equal(await count.textContent(), "1 / 3");
    assert.deepEqual(await inView(page), [
        "Linear",
        "GitHub",
        "Slack",
        "Zapier",
    ]);
    assert.equal(await button(page, "Linear Phone or key").count(), 1);
    assert.equal(await button(page, "GitHub Key").count(), 1);
    assert.equal(await button(page, "Slack Set up once").count(), 1);
    const previous = button(page, "Previous services");
    const next = button(page, "Next services");
    assert.equal(await previous.getAttribute("aria-disabled"), "true");
    await next.tap();
    assert.equal(await count.textContent(), "2 / 3");
    assert.deepEqual(await inView(page), [
        "monday.com",
        "Gmail",
        "Google Calendar",
        "Asana",
    ]);
    // A swipe is a scroll of the row: the page follows it.
    await services(page).evaluate((rail) => (rail.scrollLeft = 9999));
    await count.filter({ hasText: "3 / 3" }).waitFor();
    assert.equal(await next.getAttribute("aria-disabled"), "true");
    assert.ok((await inView(page)).includes("Airtable"));
    // One card takes Tab, and the arrows go along the row across pages.
    const airtable = button(page, "Airtable Key");
    assert.equal(await services(page).locator("[tabindex='0']").count(), 1);
    await airtable.focus();
    await airtable.press("ArrowLeft");
    assert.equal(
        await button(page, "Asana Set up once").evaluate(
            (node) => node === document.activeElement,
        ),
        true,
    );
    assert.equal(await count.textContent(), "2 / 3");
    // Every target is as large as Settings' others, and none is cut off.
    const boxes = await page
        .locator('[role="tabpanel"]:visible :is(button, summary):visible')
        .evaluateAll((nodes) =>
            nodes.map((node) => {
                const { width, height } = node.getBoundingClientRect();
                return [node.textContent, width, height];
            }),
        );
    for (const [name, width, height] of boxes)
        assert.ok(width >= 64 && height >= 64, `${name}: ${width}x${height}`);
    assert.equal(
        await page
            .locator(".settings-fields")
            .evaluate((node) => node.scrollWidth - node.clientWidth),
        0,
    );
});

test("connections: a bridge without them says so, and the rest of Settings works", async (t) => {
    const page = await connectionsPage(t);
    const panel = page.getByRole("tabpanel", { name: "Connections" });
    const says = async (text) => {
        await panel.getByText(text, { exact: true }).waitFor();
        // Nothing else shows, and nothing is asked again.
        assert.equal(await panel.innerText(), text);
        const before = await reads(page);
        await page.clock.runFor(60_000);
        assert.equal(await reads(page), before);
        await openTab(page, "Device");
        await page.getByText("Version: 0.1.0", { exact: true }).waitFor();
    };
    await says(
        "This Echo's software has no connections yet. Update it to add services.",
    );
    assert.equal(await status(page).textContent(), "");
    await answer(page, undefined, 503);
    await openTab(page, "Connections");
    await says(
        "Connections are unavailable right now. Open this tab again to retry.",
    );
    // What the contract does not say is not drawn.
    const one = saved("notion", "connected");
    for (const wrong of [
        { ...body(), version: 1 },
        { ...body(), key: "SYNTHETIC_VALUE" },
        body([{ ...one, status: "linked" }]),
        body([{ ...one, name: "../x" }]),
        body([{ ...one, picture: "../x" }]),
        body([{ ...one, key: "SYNTHETIC_VALUE" }]),
        { ...body(), catalog: [{ name: "x", display_name: "X", auth: [] }] },
        body([], {
            signin: {
                name: "x",
                input: "signin",
                url: "http://phone.example.invalid/",
                expires_at_unix: 1,
            },
        }),
    ]) {
        await answer(page, wrong, 200);
        await openTab(page, "Connections");
        await says("Settings response could not be read");
    }
    // The tab reads again each time it shows.
    await answer(page, body([one]), 200);
    await openTab(page, "Connections");
    await page.getByText("Notion", { exact: true }).waitFor();
    assert.equal(await panel.locator(".connection-message").isVisible(), false);
});
