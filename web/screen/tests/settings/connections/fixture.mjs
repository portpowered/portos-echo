// A bridge's Connections answers, and the page that shows them.
import { calls as allCalls } from "../../browser.mjs";
import {
    open,
    openTab,
    response,
    v2Snapshot,
} from "../../support/settings.mjs";

export const SETUP = "https://setup.example.invalid/apps";
const service = (name, displayName, auth, more = {}) => ({
    name,
    display_name: displayName,
    auth,
    ...more,
});
export const catalog = [
    service("notion", "Notion", ["oauth"]),
    service("linear", "Linear", ["oauth", "key"], { picture: "linear" }),
    service("github", "GitHub", ["key"], {
        picture: "github",
        setup_url: SETUP,
    }),
    service("slack", "Slack", ["own_app"], {
        picture: "missing",
        notice: "Your workspace admin may have to approve the app.",
        setup_url: SETUP,
        redirect_url: "https://echo.example.invalid:8765/callback/synthetic-id",
    }),
    service("zapier", "Zapier", ["oauth", "key"], { picture: "zapier" }),
    service("monday", "monday.com", ["oauth"], {
        notice: "Needs your admin's approval.",
    }),
    service("gmail", "Gmail", ["own_app"], { setup_url: SETUP }),
    service("calendar", "Google Calendar", ["own_app"], { setup_url: SETUP }),
    service("asana", "Asana", ["own_app"], { picture: "asana" }),
    service("airtable", "Airtable", ["key"]),
];
export const saved = (name, status, more = {}) => ({
    name,
    display_name: name[0].toUpperCase() + name.slice(1),
    auth: "oauth",
    status,
    approval: "approve",
    key_set: false,
    ...more,
});
export const body = (connections = [], more = {}) => ({
    version: 2,
    catalog,
    connections,
    ...more,
});
export const signin = (name, input, path = "one") => ({
    name,
    input,
    url: `https://phone.example.invalid/${path}`,
    expires_at_unix: 300,
});

/** Settings on its Connections tab, at the Show 8's size. */
export async function connectionsPage(t, connections, options = {}) {
    const page = await open(t, v2Snapshot(), 200, {
        context: { viewport: { width: 960, height: 600 } },
        connections,
        ...options,
    });
    await page.locator('.settings-fields[aria-busy="false"]').waitFor();
    // Every write is accepted; what it changed is the next answer's.
    await response(page, null, 202);
    await openTab(page, "Connections");
    return page;
}
/** What the bridge answers from now on, after one poll of the page. */
export async function answer(page, next, status) {
    await page.evaluate(
        ({ next, status }) => {
            window.connectionsBody = next;
            window.connectionsStatus = status;
        },
        { next, status },
    );
    await page.clock.runFor(1000);
}
const path = ({ url }) => new URL(url).pathname;
/** The writes: [method, path, body]. */
export async function writes(page) {
    return (await allCalls(page))
        .filter(({ method }) => method !== "GET")
        .map((call) => [call.method, path(call), JSON.parse(call.body)]);
}
export async function reads(page) {
    return (await allCalls(page)).filter(
        (call) =>
            call.method === "GET" && path(call) === "/settings/v2/connections",
    ).length;
}
