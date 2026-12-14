// The rows of the Settings tabs that are made of parts built elsewhere, each
// with its title, its one-line description and its current value.
import type { PatchV2, Snapshot, SnapshotV2 } from "../api";
import { element, settingsSection } from "../forms";
import { accountRow } from "../accounts/account-buttons";
import type { packControls } from "../packs";

export const accountRows = () => ({
    openai: accountRow(
        "ChatGPT",
        "Sign in so the Echo can talk with your ChatGPT account.",
    ),
    portos: accountRow("Port OS", "Link this Echo to your Port OS account."),
});

// The Accounts tab: sign-ins only, never configuration.
export function accountsList(...rows: HTMLElement[]) {
    const list = element("section");
    list.className = "settings-accounts";
    list.setAttribute("aria-label", "Accounts");
    list.append(...rows);
    return list;
}

// The presentation layers, one row each: the pack in use, the gallery that
// adds packs, the screen's own layers, and the advanced install last.
export function displayRows(
    packs: ReturnType<typeof packControls>,
    layers: HTMLElement[],
) {
    return [
        settingsSection("Screen pack", packs.selection, {
            hint: "The character and layout the screen shows.",
            value: packs.active,
        }),
        packs.gallery,
        ...layers,
        settingsSection("Install from a link", packs.install, {
            hint: "Advanced: download a pack by its HTTPS URL and SHA-256.",
        }),
    ];
}

// Port OS's own components: this Echo as an endpoint, and the permissions
// its link asks for. The sign-in itself is in Accounts.
export function portosRows(
    portos: SnapshotV2["portos"],
    endpoint: HTMLElement | undefined,
    permissions: HTMLElement,
) {
    const server = portos.server;
    return [
        ...(endpoint
            ? [
                  settingsSection("Endpoint", endpoint, {
                      hint: "How this Echo shows in Port OS, and whether it connects.",
                      value: () =>
                          `${portos.endpoint_name ?? ""} · ${portos.endpoint_enabled ? "On" : "Off"}`,
                  }),
              ]
            : []),
        settingsSection("Permissions", permissions, {
            hint: "The scopes and tools the Port OS link asks for.",
            value: () =>
                server
                    ? `${server.requested_scopes.length} scopes · ${server.allow_tools.length} tools`
                    : "Not configured",
        }),
    ];
}

// A saved patch's leaves, applied to the snapshot every row reads its value
// from.
export function applyPatch(data: SnapshotV2, patch: PatchV2) {
    const { settings, portos } = data;
    if (patch.voice) Object.assign(settings.voice, patch.voice);
    if (patch.codex) Object.assign(settings.codex, patch.codex);
    if (patch.agent) Object.assign(settings.agent, patch.agent);
    if (patch.live && settings.live) Object.assign(settings.live, patch.live);
    if (patch.screen && settings.screen)
        Object.assign(settings.screen, patch.screen);
    if (patch.home && settings.home) {
        const groups = settings.home.agent_tools;
        groups.splice(0, groups.length, ...patch.home.agent_tools);
    }
    const permissions = patch.portos;
    if (permissions?.endpoint_name !== undefined)
        portos.endpoint_name = permissions.endpoint_name;
    if (permissions?.endpoint_enabled !== undefined)
        portos.endpoint_enabled = permissions.endpoint_enabled;
    const server = portos.server;
    if (permissions?.scopes && server)
        server.requested_scopes.splice(
            0,
            server.requested_scopes.length,
            ...permissions.scopes,
        );
    if (permissions?.allow_tools && server)
        server.allow_tools.splice(
            0,
            server.allow_tools.length,
            ...permissions.allow_tools,
        );
}

const PROMPTS = {
    voice: [
        "Voice instructions",
        "What the voice is told before every conversation (voice.md).",
    ],
    runner: [
        "Runner instructions",
        "What the task runner is told for longer tasks (runner.md).",
    ],
} as const;

// The instruction texts, last: each long editor opens only on a tap.
export function instructionRow(
    kind: "voice" | "runner",
    form: HTMLElement,
    data: Snapshot | SnapshotV2,
) {
    const [title, hint] = PROMPTS[kind];
    return settingsSection(title, form, {
        hint,
        value: () => {
            const lines = data.prompts[kind].split("\n").length;
            return lines === 1 ? "1 line" : `${lines} lines`;
        },
    });
}
