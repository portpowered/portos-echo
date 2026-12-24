import {
    assertShape,
    readResponse,
    record,
    send,
    settingsUrl,
    strings,
} from "../api";
import type {
    ConnectionAppRequestV2,
    ConnectionAuthV2,
    ConnectionKeyRequestV2,
    ConnectionOperationV2,
    ConnectionsV2,
} from "../model";

const NAME = /^[a-z][a-z0-9_]{0,31}$/;
const PICTURE = /^[a-z0-9][a-z0-9_-]{0,63}$/;
const ways: readonly string[] = [
    "oauth",
    "own_app",
    "key",
] satisfies ConnectionAuthV2[];
const statuses = [
    "checking",
    "connected",
    "needs_signin",
    "needs_key",
    "error",
    "pending",
];

const MISSING =
    "This Echo's software has no connections yet. Update it to add services.";
const UNAVAILABLE =
    "Connections are unavailable right now. Open this tab again to retry.";

/** What the tab says when its route is not there (404, 503). */
function present(response: Response) {
    if (response.status === 404) throw new Error(MISSING);
    if (response.status === 503) throw new Error(UNAVAILABLE);
    return response;
}

export async function readConnections(actions: string, signal: AbortSignal) {
    const response = await send(
        settingsUrl(actions, "/connections", 2),
        signal,
        "GET",
    );
    return decodeConnections(await readResponse(present(response), 2));
}

export function operateConnections(
    actions: string,
    signal: AbortSignal,
    body: ConnectionOperationV2,
) {
    return accepted(actions, "/connections", signal, "POST", body);
}

/** Stores a key or an own app once, in this request's body. It never returns. */
export function saveSecret(
    actions: string,
    signal: AbortSignal,
    name: string,
    body: ConnectionKeyRequestV2 | ConnectionAppRequestV2,
) {
    const kind = "key" in body ? "key" : "app";
    const suffix = `/connections/${encodeURIComponent(name)}/${kind}`;
    return accepted(actions, suffix, signal, "PUT", body);
}

// Any success counts, and the page reads the connections again for what
// changed. A refusal throws the bridge's own words.
async function accepted(
    actions: string,
    suffix: string,
    signal: AbortSignal,
    method: "POST" | "PUT",
    body: unknown,
) {
    const url = settingsUrl(actions, suffix, 2);
    const response = present(await send(url, signal, method, body));
    if (![200, 202, 204].includes(response.status))
        await readResponse(response, 2);
}

function invalid(): never {
    throw new Error("Settings response could not be read");
}

function httpsUrl(value: unknown) {
    return typeof value === "string" && URL.canParse(value)
        ? new URL(value).protocol === "https:"
        : false;
}

function identity(entry: Record<string, unknown>) {
    if (
        typeof entry.name !== "string" ||
        !NAME.test(entry.name) ||
        typeof entry.display_name !== "string" ||
        !entry.display_name.trim() ||
        ("picture" in entry &&
            (typeof entry.picture !== "string" || !PICTURE.test(entry.picture)))
    )
        invalid();
}

export function decodeConnections(value: unknown): ConnectionsV2 {
    const data = record(value);
    assertShape(
        data,
        ["version", "catalog", "connections"],
        ["signin", "message"],
    );
    if (
        data.version !== 2 ||
        !Array.isArray(data.catalog) ||
        !Array.isArray(data.connections) ||
        ("message" in data && typeof data.message !== "string")
    )
        invalid();
    for (const item of data.catalog) {
        const entry = record(item);
        assertShape(
            entry,
            ["name", "display_name", "auth"],
            ["picture", "notice", "setup_url", "redirect_url"],
        );
        identity(entry);
        if (
            !strings(entry.auth) ||
            !entry.auth.length ||
            !entry.auth.every((way) => ways.includes(way)) ||
            ("notice" in entry && typeof entry.notice !== "string") ||
            ("setup_url" in entry && !httpsUrl(entry.setup_url)) ||
            ("redirect_url" in entry && !httpsUrl(entry.redirect_url))
        )
            invalid();
    }
    for (const item of data.connections) {
        const entry = record(item);
        assertShape(
            entry,
            ["name", "display_name", "auth", "status", "approval", "key_set"],
            ["picture"],
        );
        identity(entry);
        if (
            !ways.some((way) => way === entry.auth) ||
            !statuses.some((status) => status === entry.status) ||
            !["approve", "read_only"].some((mode) => mode === entry.approval) ||
            typeof entry.key_set !== "boolean"
        )
            invalid();
    }
    if ("signin" in data) {
        const signin = record(data.signin);
        assertShape(signin, ["name", "input", "url", "expires_at_unix"]);
        if (
            typeof signin.name !== "string" ||
            !["signin", "key", "app"].some((input) => input === signin.input) ||
            !httpsUrl(signin.url) ||
            !Number.isSafeInteger(signin.expires_at_unix)
        )
            invalid();
    }
    return data as ConnectionsV2;
}
