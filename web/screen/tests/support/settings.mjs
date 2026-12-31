// The Settings pages the settings tests open, and the snapshots they answer.
import assert from "node:assert/strict";
import { calls as allCalls, emit, pageFor } from "../browser.mjs";
import { frame } from "../fixtures.mjs";

const query =
    "?events=%2Fevents%3Ftoken%3Dsynthetic-screen-pair&actions=%2Factions%3Ftoken%3Dsynthetic-screen-pair";
export const snapshot = {
    version: 1,
    settings: {
        voice: { session_listen_enabled: true, session_listen_seconds: 15 },
        codex: { voice: "cove" },
        agent: { daily_request_cap: "9223372036854775807", max_tool_calls: 8 },
    },
    allowed_voices: ["cove", "maple", "ember"],
    prompts: { voice: "Voice instructions", runner: "Runner instructions" },
    link_status: "linked",
    bridge_version: "0.1.0",
    restart_pending: false,
    warnings: ["Settings overlay was ignored"],
};
export async function response(page, body, status = 200) {
    await page.evaluate(
        ({ body, status }) => {
            window.responseBody = body;
            window.postStatus = status;
        },
        { body, status },
    );
}
// A V1 Settings page, with the row most tests edit open (null for none).
export async function settingsPage(t, row = "Conversation") {
    const page = await pageFor(t, query, true);
    await emit(page, frame(1));
    await response(page, snapshot);
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    await page.locator('.settings-fields[aria-busy="false"]').waitFor();
    // A successful load needs no message: the status line stays empty.
    assert.equal(
        await page.locator(".settings-panel [role=status]").textContent(),
        "",
    );
    if (row) await openSection(page, row);
    return page;
}

export const scopes = [
    "endpoint:read",
    "endpoint:write",
    "message:send",
    "group:read",
    "group:manage",
    "subscription:read",
    "subscription:write",
];
export const tools = [
    "control",
    "endpoint_query",
    "endpoint_show",
    "endpoint_manage",
    "group_query",
    "group_manage",
    "guide",
    "subscription_list",
    "subscription_inspect",
    "subscription_cancel",
    "subscription_label_edit",
];

export function v2Snapshot() {
    const { link_status: linkStatus, ...base } = snapshot;
    return {
        ...base,
        version: 2,
        settings: {
            ...base.settings,
            codex: {
                voice: "maple",
                web_search: "cached",
                delegate_model: "synthetic-runner",
                delegate_effort: "low",
                delegate_speed: "standard",
            },
            agent: {
                daily_request_cap: base.settings.agent.daily_request_cap,
            },
            home: { agent_tools: ["notes", "prompts"] },
        },
        portos: {
            link_status: linkStatus,
            operation_state: "idle",
            link_waiting_for_restart: false,
            scope_choices: scopes,
            tool_choices: tools,
            server: {
                name: "portos",
                url: "https://127.0.0.1/mcp",
                requested_scopes: ["endpoint:read", "message:send"],
                granted_scopes: [
                    "endpoint:read",
                    "message:send",
                    "endpoint:write",
                ],
                allow_tools: ["endpoint_query", "control"],
            },
        },
    };
}

// Without the reads Settings makes on its own beside the ones under test.
export async function calls(page) {
    return (await allCalls(page)).filter(
        ({ url, method }) =>
            new URL(url).pathname !== "/settings/v2/openai" &&
            !(
                method === "GET" &&
                new URL(url).pathname === "/settings/v2/connections"
            ),
    );
}

export async function open(
    t,
    settingsV2Body,
    settingsV2Status = 200,
    options = {},
) {
    const page = await pageFor(t, query, true, undefined, {
        viewport: { width: 960, height: 480 },
        hasTouch: true,
        ...options.context,
    });
    await response(page, snapshot);
    await page.evaluate(
        ({ settingsV2Body, settingsV2Status, openAIAccount, connections }) => {
            window.settingsV2Body = settingsV2Body;
            window.settingsV2Status = settingsV2Status;
            window.openAIAccount = openAIAccount;
            window.connectionsBody = connections;
        },
        {
            settingsV2Body,
            settingsV2Status,
            openAIAccount: options.openAI,
            connections: options.connections,
        },
    );
    await page.getByRole("button", { name: "Settings", exact: true }).tap();
    return page;
}

import { openSection } from "./settings-nav.mjs";
export { row, section, openSection, openTab, tab } from "./settings-nav.mjs";
export async function portosStatus(page, updates) {
    await page.evaluate((updates) => {
        Object.assign(window.settingsV2Body.portos, updates);
    }, updates);
}
