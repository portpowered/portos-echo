// Settings is a category rail of collapsed rows, the way games structure
// their options (owner, 2026-12-13; docs/design/2026-12-13-settings-structure.md).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
    open,
    openSection,
    openTab,
    section,
    tab,
    v2Snapshot,
} from "../../support/settings.mjs";

// Every part a V2 bridge can report: the voice model, the screen's own
// layers, the Port OS endpoint and Muse.
function everything() {
    const data = v2Snapshot();
    data.settings.live = {
        protocol: "live",
        live_voice: "marin",
        speech_eagerness: "medium",
        realtime_model: "gpt-realtime-2.1",
        realtime_voice: "marin",
        realtime_effort: "minimal",
        vision_stream: false,
    };
    data.settings.screen = {
        captions: true,
        caption_readings: "auto",
        clock: true,
    };
    Object.assign(data.portos, {
        endpoint_name: "Echo Show",
        endpoint_enabled: true,
    });
    data.muse = { configured: true, reachability: "unchecked" };
    return data;
}

const CATEGORIES = [
    "Accounts",
    "Voice & Assistant",
    "Connections",
    "Display",
    "Port OS",
    "Device",
    "Instructions",
];

// [tab, row, its value, a control the row holds]
const ROWS = [
    ["Voice & Assistant", "Voice", "GPT-Live · Maple", "Voice model"],
    [
        "Voice & Assistant",
        "Conversation",
        "Follow-up 15 s",
        "Daily request cap",
    ],
    [
        "Voice & Assistant",
        "Tasks and search",
        "Web search cached",
        "Web search",
    ],
    ["Display", "Screen pack", "", "Load screen packs"],
    ["Display", "Pack gallery", null, null],
    ["Display", "Captions", "On · readings auto", "Show captions"],
    ["Display", "Clock and date", "Shown", "Show clock and date"],
    ["Display", "Install from a link", null, "Pack HTTPS URL"],
    ["Port OS", "Endpoint", "Echo Show · On", "Name in Port OS"],
    ["Port OS", "Permissions", "2 scopes · 2 tools", "endpoint_query"],
    ["Port OS", "Muse", "Paired", "Test connection"],
    ["Instructions", "Voice instructions", "1 line", "voice.md"],
    ["Instructions", "Runner instructions", "1 line", "runner.md"],
];

test("settings structure: the rail lists the categories in order, every row starts closed, and the last tab is kept", async (t) => {
    const page = await open(t, everything());
    await page.locator('.settings-fields[aria-busy="false"]').waitFor();
    const rail = page.getByRole("tablist", { name: "Settings categories" });
    assert.deepEqual(await rail.getByRole("tab").allTextContents(), CATEGORIES);
    assert.equal(
        await tab(page, "Accounts").getAttribute("aria-selected"),
        "true",
    );
    // Accounts holds the two sign-ins and nothing that configures.
    const accounts = page.getByRole("tabpanel", { name: "Accounts" });
    assert.deepEqual(await accounts.locator("h3").allTextContents(), [
        "ChatGPT",
        "Port OS",
    ]);
    assert.equal(await accounts.locator("form:visible").count(), 0);
    // No row opens by default: no editor and no pack carousel shows.
    assert.equal(
        await page.locator(".settings-panel details[open]").count(),
        0,
    );
    // Instructions come last: its rows are the page's last rows.
    assert.deepEqual(
        await page
            .locator(".settings-summary-title")
            .evaluateAll((titles) =>
                titles.slice(-2).map((n) => n.textContent),
            ),
        ["Voice instructions", "Runner instructions"],
    );
    // Each tab, as it first shows: evidence for review, not a golden.
    for (const name of CATEGORIES) {
        await openTab(page, name);
        await page.screenshot({
            path: `test-results/screenshots/settings-tab-${name.replace(/\W+/g, "-").toLowerCase()}.png`,
        });
    }
    await openTab(page, "Display");
    assert.equal(
        await page.getByRole("tabpanel", { name: "Display" }).isVisible(),
        true,
    );
    assert.equal(await accounts.isVisible(), false);
    await page.getByRole("button", { name: "Back", exact: true }).tap();
    await page.getByRole("button", { name: "Settings", exact: true }).tap();
    await page.locator('.settings-fields[aria-busy="false"]').waitFor();
    assert.equal(
        await tab(page, "Display").getAttribute("aria-selected"),
        "true",
    );
    // Arrow keys move along the rail.
    await tab(page, "Display").press("ArrowDown");
    assert.equal(
        await tab(page, "Port OS").evaluate(
            (node) => node === document.activeElement,
        ),
        true,
    );
    assert.equal(
        await tab(page, "Port OS").getAttribute("aria-selected"),
        "true",
    );
});

test("settings structure: every control sits in its tab's row, and each row shows its value", async (t) => {
    const page = await open(t, everything());
    await page.locator('.settings-fields[aria-busy="false"]').waitFor();
    for (const [category, title, value, control] of ROWS) {
        const summary = section(page, title);
        assert.equal(
            await summary.evaluate(
                (node) =>
                    document.getElementById(
                        node
                            .closest('[role="tabpanel"]')
                            .getAttribute("aria-labelledby"),
                    ).textContent,
            ),
            category,
            title,
        );
        if (value !== null)
            assert.equal(
                await summary.locator(".settings-summary-value").textContent(),
                value,
                title,
            );
        assert.ok(
            (await summary.locator(".settings-summary-hint").textContent())
                .length > 10,
            title,
        );
        await openSection(page, title);
        if (control)
            assert.equal(
                await page
                    .getByLabel(control, { exact: true })
                    .or(
                        page.getByRole("button", {
                            name: control,
                            exact: true,
                        }),
                    )
                    .isVisible(),
                true,
                `${title}: ${control}`,
            );
    }
    await openTab(page, "Device");
    await page.getByText("Version: 0.1.0", { exact: true }).waitFor();
});
