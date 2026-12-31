import { actions, element, field, settingsSection } from "../forms";
import type { ConnectionOperationV2 } from "../model";

type Connect = Extract<ConnectionOperationV2, { operation: "connect" }>;

const URL_PROBLEM =
    "Use an address that starts with https:// and holds no password.";
const HEADER_PROBLEM = "Use letters, digits and dashes only.";
const HEADER = /^[A-Za-z0-9-]{1,64}$/;

/** The server's address as the bridge takes it, or undefined. */
export function serverUrl(text: string) {
    const typed = text.trim();
    const url = /^[a-z][a-z0-9+.-]*:/i.test(typed) ? typed : `https://${typed}`;
    if (!typed || url.length > 512 || !URL.canParse(url)) return undefined;
    const { protocol, username, password } = new URL(url);
    return protocol === "https:" && !username && !password && !url.includes("#")
        ? url
        : undefined;
}

/** A name for the server, from its host and free among `taken`. */
export function serverName(url: string, taken: ReadonlySet<string>) {
    const labels = new URL(url).hostname
        .split(".")
        .filter((label) => !["www", "mcp", "api"].includes(label));
    const host = (labels[0] ?? "").toLowerCase().replace(/[^a-z0-9]+/g, "_");
    const base = (/^[a-z]/.test(host) ? host : `server_${host}`)
        .slice(0, 28)
        .replace(/_+$/, "");
    let name = base;
    for (let count = 2; taken.has(name); count++) name = `${base}_${count}`;
    return name;
}

/** "Add by address": a server the catalog does not list. */
export function addressForm(
    taken: () => ReadonlySet<string>,
    connect: (operation: Connect, host: string) => void,
) {
    const form = element("form");
    form.setAttribute("aria-label", "Add by address");
    const address = element("input");
    address.type = "text";
    address.placeholder = "https://";
    address.required = true;
    const way = element("select");
    for (const [value, label] of [
        ["oauth", "Sign in on your phone"],
        ["key", "Use a key"],
    ] as const) {
        const option = element("option", label);
        option.value = value;
        way.append(option);
    }
    const header = element("input");
    header.type = "text";
    header.placeholder = "Authorization";
    for (const input of [address, header]) {
        input.autocomplete = "off";
        input.autocapitalize = "none";
        input.spellcheck = false;
        input.addEventListener("input", () => input.setCustomValidity(""));
    }
    const note = element(
        "p",
        "Leave the header empty unless the service names its own.",
    );
    note.className = "settings-hint";
    const keyOnly = element("fieldset");
    keyOnly.className = "settings-group";
    keyOnly.append(field("Key header (optional)", header), note);
    const sync = () => {
        keyOnly.disabled = keyOnly.hidden = way.value !== "key";
    };
    way.addEventListener("change", sync);
    sync();
    form.noValidate = true;
    form.append(
        field("Address", address),
        field("How to sign in", way),
        keyOnly,
        actions(element("button", "Connect")),
    );
    function refuse(input: HTMLInputElement, problem: string) {
        input.setCustomValidity(problem);
        input.reportValidity();
    }
    form.addEventListener("submit", (event) => {
        event.preventDefault();
        const url = serverUrl(address.value);
        if (!url) return refuse(address, URL_PROBLEM);
        const auth = way.value === "key" ? "key" : "oauth";
        const own = auth === "key" ? header.value.trim() : "";
        if (own && !HEADER.test(own)) return refuse(header, HEADER_PROBLEM);
        connect(
            {
                operation: "connect",
                version: 2,
                name: serverName(url, taken()),
                url,
                auth,
                ...(own ? { header: own } : {}),
            },
            new URL(url).hostname,
        );
    });
    return settingsSection("Add by address", form, {
        hint: "An MCP server that is not in the list.",
    });
}
