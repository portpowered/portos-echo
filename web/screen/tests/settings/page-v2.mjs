import { test } from "node:test";
import assert from "node:assert/strict";
import { verifyMuseSettings } from "./muse.mjs";
import {
    calls,
    open,
    openSection,
    openTab,
    portosStatus,
    response,
    scopes,
    section,
    snapshot,
    tab,
    tools,
    v2Snapshot,
} from "../support/settings.mjs";
import { snapshot as pixelSnapshot } from "../support/snapshot.mjs";

test("paired Muse settings support keyboard test and unpair without private inputs", async (t) => {
    const page = await open(t, {
        ...v2Snapshot(),
        muse: { configured: true, reachability: "unchecked" },
    });
    await verifyMuseSettings(page, calls);
});

test("settings V2 displays configured options and submits only changed requested scopes", async (t) => {
    const page = await open(t, v2Snapshot());
    assert.equal(await page.getByRole("status").textContent(), "");
    const back = page.getByRole("button", { name: "Back", exact: true });
    const unlink = page.getByRole("button", {
        name: "Remove Port OS link",
        exact: true,
    });
    for (const control of [back, unlink]) {
        const { y, height } = await control.boundingBox();
        assert.ok(height >= 64 && y + height <= 480);
    }
    await pixelSnapshot(page, "settings-v2-960x480");
    // Back, then the selected category, then its first action.
    await back.press("Tab");
    assert.equal(
        await tab(page, "Accounts").evaluate(
            (node) => node === document.activeElement,
        ),
        true,
    );
    await page.keyboard.press("Tab");
    assert.equal(
        await unlink.evaluate((node) => node === document.activeElement),
        true,
    );
    // A row opens from the keyboard too.
    await tab(page, "Accounts").press("ArrowDown");
    const conversation = section(page, "Conversation");
    await conversation.focus();
    await conversation.press("Enter");
    await openSection(page, "Tasks and search");
    for (const [label, value] of [
        ["ChatGPT voice", "maple"],
        ["Web search", "cached"],
        ["Delegated model", "synthetic-runner"],
        ["Delegated reasoning effort", "low"],
        ["Follow-up window (seconds)", "15"],
        ["Daily request cap", "9223372036854775807"],
    ]) {
        assert.equal(
            await page.getByLabel(label, { exact: true }).inputValue(),
            value,
        );
    }
    for (const label of ["Follow-up listening", "prompts"])
        assert.equal(
            await page.getByLabel(label, { exact: true }).isChecked(),
            true,
        );
    // "notes" is a no-op since the notes tools retired (B6): not offered.
    assert.deepEqual(
        await page
            .getByRole("group", { name: "Local agent tools" })
            .locator("label")
            .allTextContents(),
        ["prompts"],
    );
    await openSection(page, "Voice instructions");
    await openSection(page, "Runner instructions");
    for (const [label, value] of [
        ["voice.md", "Voice instructions"],
        ["runner.md", "Runner instructions"],
    ])
        assert.equal(
            await page.getByLabel(label, { exact: true }).inputValue(),
            value,
        );
    await openSection(page, "Permissions");
    await pixelSnapshot(page, "settings-v2-portos-960x480");
    assert.equal(
        await page.getByLabel("endpoint_query", { exact: true }).isChecked(),
        true,
    );
    assert.equal(
        await page.getByText("https://127.0.0.1/mcp", { exact: true }).count(),
        1,
    );
    assert.equal(
        await page
            .getByText(
                "Granted scopes: endpoint:read, message:send, endpoint:write",
                { exact: true },
            )
            .count(),
        1,
    );
    for (const [label, choices] of [
        ["Requested scopes", scopes],
        ["Allowed tools", tools],
    ]) {
        assert.deepEqual(
            await page
                .getByRole("group", { name: label })
                .locator("label")
                .allTextContents(),
            choices,
        );
    }
    await page.getByText("message:send", { exact: true }).tap();
    assert.equal(
        await page.getByLabel("message:send", { exact: true }).isChecked(),
        false,
    );
    await response(page, { version: 2, restart_pending: true });
    await page.getByRole("button", { name: "Save Port OS permissions" }).tap();
    assert.equal(
        await page.locator(".settings-panel [role=status]").textContent(),
        "Saved. The bridge will restart after the current reply finishes.",
    );
    assert.deepEqual(
        (await calls(page)).map(({ method, body }) => ({ method, body })),
        [
            { method: "GET", body: undefined },
            {
                method: "PATCH",
                body: '{"version":2,"settings":{"portos":{"scopes":["endpoint:read"]}}}',
            },
        ],
    );
    // Back stays the corner control (--corner-* tokens) while saving, in
    // the right-edge column 12 px from the edge.
    assert.deepEqual(await back.boundingBox(), {
        x: 876,
        y: 12,
        width: 72,
        height: 72,
    });
    await back.tap();
    assert.equal(
        await page
            .getByRole("button", { name: "Settings", exact: true })
            .evaluate((node) => node === document.activeElement),
        true,
    );
});

// Owner, 2026-12-04: the row shows the ChatGPT account's voice; a saved pick
// is the bridge's only write of it. Unreadable, the row says so.
test("settings V2: the ChatGPT voice row picks the account voice or reads unavailable", async (t) => {
    const unreadable = v2Snapshot();
    unreadable.settings.codex.voice = "default";
    unreadable.allowed_voices = ["default"];
    let page = await open(t, unreadable);
    await openSection(page, "Conversation");
    assert.equal(
        await page.getByLabel("ChatGPT voice", { exact: true }).textContent(),
        "Unavailable",
    );
    assert.equal(
        await page.getByRole("combobox", { name: "ChatGPT voice" }).count(),
        0,
    );
    const save = () =>
        page
            .getByRole("button", { name: "Save conversation", exact: true })
            .tap();
    await save();
    assert.equal(
        await page.getByRole("status").textContent(),
        "No settings changed",
    );
    page = await open(t, v2Snapshot());
    await openSection(page, "Conversation");
    await page
        .getByLabel("ChatGPT voice", { exact: true })
        .selectOption("cove");
    await response(page, { version: 2, restart_pending: false });
    await save();
    assert.deepEqual(
        (await calls(page)).map(({ method, body }) => ({ method, body })),
        [
            { method: "GET", body: undefined },
            {
                method: "PATCH",
                body: '{"version":2,"settings":{"codex":{"voice":"cove"}}}',
            },
        ],
    );
});

test("settings: a select's arrow is drawn like the stepper buttons", async (t) => {
    const page = await open(t, v2Snapshot());
    await openSection(page, "Conversation");
    await openSection(page, "Tasks and search");
    const search = page.getByLabel("Web search", { exact: true });
    const look = await search.evaluate((select) => {
        const style = getComputedStyle(select);
        const plus = select
            .closest(".settings-fields")
            .querySelector(".settings-stepper button");
        return {
            appearance: style.appearance,
            paddingRight: style.paddingRight,
            background: style.backgroundImage,
            height: select.getBoundingClientRect().height,
            stepper: plus.getBoundingClientRect().height,
            stepperWidth: plus.getBoundingClientRect().width,
        };
    });
    assert.equal(look.appearance, "none", "no native arrow");
    assert.equal(look.paddingRight, "84px");
    assert.match(look.background, /^url\("data:image\/svg\+xml/);
    assert.equal(look.height, look.stepper);
    assert.equal(look.stepperWidth, 72);
});

test("settings V2 observes replacement without resending a successful save", async (t) => {
    const page = await open(t, v2Snapshot());
    const tasks = await openSection(page, "Tasks and search");
    const search = page.getByLabel("Web search", { exact: true });
    for (const label of ["Tool calls per task", "Task deadline (seconds)"])
        assert.equal(await page.getByLabel(label).count(), 0);
    await tasks.press("Tab");
    assert.equal(
        await search.evaluate((node) => node === document.activeElement),
        true,
    );
    const fast = page.getByRole("combobox", { name: "Delegated speed" });
    assert.equal(await fast.inputValue(), "standard");
    assert.deepEqual(
        await fast
            .locator("option")
            .evaluateAll((options) =>
                options.map((option) => [option.value, option.textContent]),
            ),
        [
            ["standard", "Standard"],
            ["fast", "Fast"],
            ["ultrafast", "Ultrafast"],
        ],
    );
    assert.equal(
        await page
            .locator(".settings-hint", { hasText: "Ultrafast" })
            .textContent(),
        "Ultrafast needs GPT-6 Astra or GPT-6.1 Sol and costs more. Unsupported models run at standard.",
    );
    const save = page.getByRole("button", {
        name: "Save tasks",
        exact: true,
    });
    await save.tap();
    assert.equal(
        await page.getByRole("status").textContent(),
        "No settings changed",
    );
    await page.getByLabel("Delegated reasoning effort").press("Tab");
    assert.equal(
        await fast.evaluate((node) => node === document.activeElement),
        true,
    );
    const box = await fast.boundingBox();
    assert.ok(box.width >= 64 && box.height >= 64 && box.y + box.height <= 480);
    await fast.selectOption("ultrafast");
    assert.equal(await fast.inputValue(), "ultrafast");
    await page.screenshot({
        path: "test-results/screenshots/settings-fast-on-960x480.png",
    });
    await response(page, { version: 2, restart_pending: true });
    await save.press("Enter");
    const status = page.getByRole("status");
    const saved =
        "Saved. The bridge will restart after the current reply finishes.";
    await page.evaluate(() => {
        window.settingsV2Body.restart_pending = true;
        window.settingsV2Body.settings.codex.delegate_speed = "ultrafast";
    });
    await page.clock.runFor(500);
    assert.equal(await status.textContent(), saved);
    await page.evaluate(() => {
        window.settingsV2Status = 503;
    });
    await page.clock.runFor(500);
    assert.equal(await status.textContent(), saved);
    await page.evaluate(() => {
        window.settingsV2Status = 200;
        window.settingsV2Body.restart_pending = false;
    });
    await page.clock.runFor(500);
    assert.equal(
        await status.textContent(),
        "Bridge restarted. Saved settings are active.",
    );
    // A result clears itself 4 s after it was written; a newer one restarts it.
    await page.clock.runFor(3999);
    assert.equal(
        await status.textContent(),
        "Bridge restarted. Saved settings are active.",
    );
    await page.clock.runFor(1);
    assert.equal(await status.textContent(), "");
    assert.equal(await fast.inputValue(), "ultrafast");
    assert.deepEqual(
        JSON.parse(
            (await calls(page)).find(({ method }) => method === "PATCH").body,
        ),
        { version: 2, settings: { codex: { delegate_speed: "ultrafast" } } },
    );
    assert.deepEqual(
        (await calls(page)).map(({ method }) => method),
        ["GET", "PATCH", "GET", "GET", "GET"],
    );
});

test("settings V2 refuses invalid and unauthorized replies without falling back", async (t) => {
    const missingFast = v2Snapshot();
    delete missingFast.settings.codex.delegate_speed;
    const invalidFast = v2Snapshot();
    invalidFast.settings.codex.delegate_speed = "priority";
    const legacyFast = v2Snapshot();
    delete legacyFast.settings.codex.delegate_speed;
    legacyFast.settings.codex.delegate_fast = false;
    for (const [status, body, message] of [
        [200, snapshot, "Settings response could not be read"],
        [200, missingFast, "Settings response could not be read"],
        [200, invalidFast, "Settings response could not be read"],
        [200, legacyFast, "Settings response could not be read"],
        [
            200,
            { ...v2Snapshot(), extra: true },
            "Settings response could not be read",
        ],
        [401, undefined, "Pairing is unavailable. Reopen the paired screen."],
    ]) {
        const page = await open(t, body, status);
        assert.equal(
            await page.locator(".settings-panel [role=status]").textContent(),
            message,
        );
        assert.deepEqual(
            (await calls(page)).map(({ url, method }) => [
                new URL(url).pathname,
                method,
            ]),
            [["/settings/v2", "GET"]],
        );
        assert.equal(
            await page
                .getByRole("button", { name: "Save conversation", exact: true })
                .count(),
            0,
        );
    }
});

test("settings V2 leaves a failed replacement pending when Settings reopens", async (t) => {
    const data = v2Snapshot();
    data.restart_pending = true;
    data.settings.codex.delegate_speed = "fast";
    data.warnings = ["Could not restart bridge; saved settings remain pending"];
    const page = await open(t, data);
    assert.equal(
        await page.getByRole("status").textContent(),
        data.warnings[0],
    );
    // The restart warning is information the owner needs: it never fades.
    await page.clock.runFor(10000);
    assert.equal(
        await page.getByRole("status").textContent(),
        data.warnings[0],
    );
    assert.deepEqual(
        (await calls(page)).map(({ method }) => method),
        ["GET"],
    );
});

test("settings V2 shows Port OS approval and confirms unlink exactly once", async (t) => {
    const data = v2Snapshot();
    data.portos.link_status = "link_required";
    data.portos.server.granted_scopes = [];
    const page = await open(t, data);
    assert.equal(await page.getByRole("status").textContent(), "");
    await openSection(page, "Tasks and search");
    const model = page.getByLabel("Delegated model");
    await model.fill("unsaved-local-model");
    await openTab(page, "Accounts");
    await response(page, { version: 2, operation: "link" }, 202);
    await page
        .getByRole("button", { name: "Link Port OS", exact: true })
        .click();
    await portosStatus(page, {
        operation_state: "linking",
        challenge: {
            verification_uri: "https://127.0.0.1/approve",
            user_code: "TEST-CODE",
            expires_at_unix: 2000000000,
        },
    });
    await page.clock.runFor(500);
    const code = page.getByText(/^Code: TEST-CODE · Expires at /);
    await code.waitFor();
    await page
        .getByText("On a phone or PC, open https://127.0.0.1/approve")
        .waitFor();
    assert.equal(await model.inputValue(), "unsaved-local-model");
    await page.evaluate(() => {
        const portos = window.settingsV2Body.portos;
        portos.operation_state = "idle";
        portos.link_status = "linked";
        portos.server.granted_scopes = ["endpoint:read"];
        delete portos.challenge;
    });
    await page.clock.runFor(500);
    await code.waitFor({ state: "hidden" });
    // The sign-in popup's outcome steps aside on its own.
    const popup = page.getByRole("dialog", { name: "Link Port OS" });
    await popup.getByText("Port OS linked", { exact: true }).waitFor();
    await page.clock.runFor(4000);
    await popup.waitFor({ state: "hidden" });
    const unlink = page.getByRole("button", {
        name: "Remove Port OS link",
    });
    await unlink.click();
    const cancel = page.getByRole("button", { name: "Cancel", exact: true });
    assert.equal(
        await cancel.evaluate((node) => node === document.activeElement),
        true,
    );
    await cancel.press("Escape");
    assert.equal(
        await unlink.evaluate((node) => node === document.activeElement),
        true,
    );
    const mutations = async () =>
        (await calls(page))
            .filter(({ method }) => method === "POST")
            .map(({ url, body }) => [new URL(url).pathname, JSON.parse(body)]);
    assert.deepEqual(await mutations(), [
        ["/settings/v2/portos", { version: 2, operation: "link" }],
    ]);
    await unlink.click();
    await response(page, { version: 2, operation: "unlink" }, 202);
    await page
        .getByRole("button", { name: "Remove link", exact: true })
        .click();
    await portosStatus(page, { link_status: "link_required" });
    await page.clock.runFor(500);
    await page.getByText("Link required", { exact: true }).waitFor();
    assert.deepEqual(await mutations(), [
        ["/settings/v2/portos", { version: 2, operation: "link" }],
        [
            "/settings/v2/portos",
            { version: 2, operation: "unlink", confirm: true },
        ],
    ]);
});
