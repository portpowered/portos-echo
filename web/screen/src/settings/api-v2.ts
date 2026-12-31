import {
    assertShape,
    decodeSaved,
    decodeShared,
    decodeSnapshot,
    readResponse,
    record,
    request,
    send,
    settingsUrl,
    snapshotKeys,
    strings,
    type PatchV2,
    type Snapshot,
    type SnapshotV2,
} from "./api";
import type {
    OpenAiAccountV2,
    OpenAiApiKeyRequestV2,
    PortosOperationV2,
} from "./model";
import { validateMuseStatus } from "./muse/api";

export async function loadSettings(
    actions: string,
    signal: AbortSignal,
): Promise<Snapshot | SnapshotV2> {
    const response = await send(
        settingsUrl(actions, "", 2, true),
        signal,
        "GET",
    );
    if (response.status === 404)
        return decodeSnapshot(await request(settingsUrl(actions), signal));
    return decodeV2(await readResponse(response, 2));
}

export async function saveSettingsV2(
    actions: string,
    signal: AbortSignal,
    patch: PatchV2,
) {
    const response = await send(settingsUrl(actions, "", 2), signal, "PATCH", {
        version: 2,
        settings: patch,
    });
    return readResponse(response, 2);
}

export const restartWarning =
    "Could not restart bridge; saved settings remain pending";
export const endpointUnavailable =
    "Port OS endpoint connection is unavailable.";
export const endpointConnecting = "Connecting this Echo to Port OS.";
export const endpointMessages: ReadonlySet<string> = new Set([
    endpointUnavailable,
    endpointConnecting,
    "This Echo is connected to Port OS.",
    "Link this Echo with its own Port OS client to connect the endpoint.",
    "Port OS endpoint data could not be cleared.",
]);

export function validEndpointName(name: string) {
    return (
        Array.from(name).length <= 64 &&
        /[^\p{White_Space}]/u.test(name) &&
        !/\p{Cc}/u.test(name)
    );
}

export async function readSettingsProgress(
    actions: string,
    signal: AbortSignal,
    waiting: boolean,
) {
    const response = await send(
        settingsUrl(actions, "", 2, true),
        signal,
        "GET",
    ).catch((error: unknown) => {
        if (waiting && error instanceof TypeError) return undefined;
        throw error;
    });
    if (!response || (waiting && response.status === 503)) return undefined;
    return decodeV2(await readResponse(response, 2));
}

export async function operateAccount(
    actions: string,
    account: "openai" | "portos",
    signal: AbortSignal,
    body: PortosOperationV2,
) {
    const response = await send(
        settingsUrl(actions, "/" + account, 2),
        signal,
        "POST",
        body,
    );
    if (response.status !== 202) {
        await readResponse(response, 2);
        invalid();
    }
    const receipt = record(await response.json());
    assertShape(receipt, ["version", "operation"]);
    if (receipt.version !== 2 || receipt.operation !== body.operation)
        invalid();
}

export async function readOpenAI(actions: string, signal: AbortSignal) {
    const response = await send(
        settingsUrl(actions, "/openai", 2),
        signal,
        "GET",
    );
    if (response.status === 404) return undefined;
    const data = record(await readResponse(response, 2));
    assertShape(
        data,
        ["version", "link_status", "operation_state"],
        ["challenge", "api_key"],
    );
    if (
        data.version !== 2 ||
        !["checking", "unavailable", "link_required", "linked"].some(
            (status) => status === data.link_status,
        ) ||
        !operationState(data.operation_state)
    )
        invalid();
    if ("challenge" in data) validateChallenge(data.challenge);
    if ("api_key" in data) {
        const key = record(data.api_key);
        assertShape(key, ["configured"]);
        if (typeof key.configured !== "boolean") invalid();
    }
    return data as OpenAiAccountV2;
}

// The key travels once, in this request body; responses never carry it.
export async function saveOpenAIKey(
    actions: string,
    signal: AbortSignal,
    key: string,
) {
    const body: OpenAiApiKeyRequestV2 = { version: 2, api_key: key };
    const response = await send(
        settingsUrl(actions, "/openai/api-key", 2),
        signal,
        "POST",
        body,
    );
    return decodeSaved(await readResponse(response, 2), 2);
}

function invalid(): never {
    throw new Error("Settings response could not be read");
}

function options(value: unknown, choices: readonly string[]) {
    return strings(value) && value.every((item) => choices.includes(item));
}

export const searchModes = ["live", "cached", "disabled"] as const;
export const speeds = ["standard", "fast", "ultrafast"] as const;
export const groups = ["notes", "prompts"] as const;
// "notes" stays in the contract as a no-op since the notes tools retired (B6),
// so Settings offers only the prompt tools.
export const shownGroups = ["prompts"] as const;
export const readingModes = ["auto", "off"] as const;
export const protocols = ["live", "realtime", "live_api"] as const;
export const eagernesses = ["low", "medium", "high"] as const;
export const efforts = ["minimal", "low", "medium", "high", "xhigh"] as const;

function decodeV2(value: unknown): SnapshotV2 {
    const data = record(value);
    const settings = record(data.settings);
    const codex = record(settings.codex);
    const agent = record(settings.agent);
    assertShape(data, [...snapshotKeys, "portos"], ["muse"]);
    assertShape(
        settings,
        ["voice", "codex", "agent"],
        ["home", "screen", "live"],
    );
    assertShape(codex, [
        "voice",
        "delegate_model",
        "delegate_effort",
        "delegate_speed",
        "web_search",
    ]);
    assertShape(agent, ["daily_request_cap"]);
    decodeShared(data, codex, agent);
    if (
        data.version !== 2 ||
        typeof codex.delegate_model !== "string" ||
        typeof codex.delegate_effort !== "string" ||
        !speeds.some((speed) => speed === codex.delegate_speed) ||
        !searchModes.some((mode) => mode === codex.web_search)
    )
        invalid();
    if ("home" in settings) {
        const home = record(settings.home);
        assertShape(home, ["agent_tools"]);
        if (!options(home.agent_tools, groups)) invalid();
    }
    if ("screen" in settings) {
        const screen = record(settings.screen);
        assertShape(screen, ["captions", "caption_readings", "clock"]);
        if (
            typeof screen.captions !== "boolean" ||
            typeof screen.clock !== "boolean" ||
            !readingModes.some((mode) => mode === screen.caption_readings)
        )
            invalid();
    }
    if ("live" in settings) {
        const live = record(settings.live);
        assertShape(live, [
            "protocol",
            "live_voice",
            "speech_eagerness",
            "realtime_model",
            "realtime_voice",
            "realtime_effort",
            "vision_stream",
        ]);
        if (
            !protocols.some((protocol) => protocol === live.protocol) ||
            typeof live.live_voice !== "string" ||
            !eagernesses.some((value) => value === live.speech_eagerness) ||
            typeof live.realtime_model !== "string" ||
            typeof live.realtime_voice !== "string" ||
            !efforts.some((effort) => effort === live.realtime_effort) ||
            typeof live.vision_stream !== "boolean"
        )
            invalid();
    }
    validatePortos(data.portos);
    if ("muse" in data) validateMuseStatus(data.muse);
    return data as SnapshotV2;
}

function validatePortos(value: unknown) {
    const status = record(value);
    assertShape(
        status,
        [
            "link_status",
            "operation_state",
            "link_waiting_for_restart",
            "scope_choices",
            "tool_choices",
        ],
        [
            "server",
            "challenge",
            "relink_advised",
            "endpoint_enabled",
            "endpoint_name",
        ],
    );
    if (
        !["unconfigured", "link_required", "linked", "relink_for_scope"].some(
            (state) => state === status.link_status,
        ) ||
        !operationState(status.operation_state) ||
        typeof status.link_waiting_for_restart !== "boolean" ||
        ("relink_advised" in status &&
            typeof status.relink_advised !== "boolean") ||
        ("endpoint_enabled" in status &&
            typeof status.endpoint_enabled !== "boolean") ||
        ("endpoint_name" in status &&
            (typeof status.endpoint_name !== "string" ||
                !validEndpointName(status.endpoint_name))) ||
        !strings(status.scope_choices) ||
        !strings(status.tool_choices)
    )
        invalid();
    if ("server" in status) {
        const server = record(status.server);
        assertShape(server, [
            "name",
            "url",
            "requested_scopes",
            "granted_scopes",
            "allow_tools",
        ]);
        if (
            typeof server.name !== "string" ||
            typeof server.url !== "string" ||
            !strings(server.requested_scopes) ||
            !strings(server.granted_scopes) ||
            !strings(server.allow_tools)
        )
            invalid();
    }
    if ("challenge" in status) validateChallenge(status.challenge);
}

function operationState(value: unknown) {
    return ["idle", "linking", "unlinking", "expired", "denied", "failed"].some(
        (state) => state === value,
    );
}

function validateChallenge(value: unknown) {
    const challenge = record(value);
    assertShape(challenge, [
        "verification_uri",
        "user_code",
        "expires_at_unix",
    ]);
    if (
        typeof challenge.verification_uri !== "string" ||
        typeof challenge.user_code !== "string" ||
        !Number.isSafeInteger(challenge.expires_at_unix)
    )
        invalid();
}
