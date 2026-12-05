// What the page and the bridge say to each other about A2UI (ADR 0044;
// design 2026-12-02-a2ui-screen.md, section 4.3): the stream's opt-in, the
// actions and settings URLs beside the paired actions URL, the messages the
// page sends back as the bridge reads them, and whether captions are on.
import type { OutboundMessageListener } from "@a2ui/web_core";
import { settingsUrl } from "../settings/api";

export const VERSION = "1.0";

/** The events URL with the A2UI opt-in, as `mouth=1` opts into lip sync. */
export function a2uiEvents(events: string): string {
    const url = new URL(events);
    url.searchParams.set("a2ui", "1");
    return url.href;
}

/** `/a2ui/actions` beside the paired actions URL, with the same pairing. */
export function a2uiActions(actions: string): string {
    const url = new URL(actions);
    url.pathname = "/a2ui/actions";
    return url.href;
}

/** How long a surface waits to hear whether captions are on before it is
 *  placed as if they were. */
const CAPTIONS_WAIT_MS = 1000;

/** What the bridge's Settings say: captions on (`screen.captions`, settings
 *  v2), unless they say off with no restart pending. */
async function readCaptions(actions: string): Promise<boolean> {
    try {
        const response = await fetch(settingsUrl(actions, "", 2));
        if (response.status !== 200) return true;
        const body = (await response.json()) as {
            restart_pending?: unknown;
            settings?: { screen?: { captions?: unknown } };
        };
        return (
            body.restart_pending !== false ||
            body.settings?.screen?.captions !== false
        );
    } catch {
        return true;
    }
}

/**
 * Whether the agent's speech captions are on. A change not yet applied, an
 * older bridge, a refused read or one slower than CAPTIONS_WAIT_MS count as
 * on, so the side card keeps above the captions band.
 */
export function captionsOn(actions: string): Promise<boolean> {
    return Promise.race([
        readCaptions(actions),
        new Promise<boolean>((done) =>
            setTimeout(done, CAPTIONS_WAIT_MS, true),
        ),
    ]);
}

/** `/a2ui/settings` beside it: the page's Maps key, for a paired page only. */
export function a2uiSettings(actions: string): string {
    const url = new URL(actions);
    url.pathname = "/a2ui/settings";
    return url.href;
}

type Outbound = Parameters<OutboundMessageListener>[0];
export type Body = Record<string, unknown>;

/** Only the fields the contract reads; anything else would be refused. */
function pick(source: object, keys: string[]): Body {
    const body: Body = {};
    for (const key of keys) {
        const value = (source as Body)[key];
        if (value !== undefined) body[key] = value;
    }
    return body;
}

/** The message as the bridge reads it, or none for what it refuses. */
export function wire(message: Outbound): Body | undefined {
    if ("action" in message)
        return {
            version: VERSION,
            action: pick(message.action, [
                "name",
                "surfaceId",
                "sourceComponentId",
                "timestamp",
                "context",
                "userMessage",
                "metadata",
            ]),
        };
    if ("error" in message)
        return {
            version: VERSION,
            error: pick(message.error, [
                "code",
                "message",
                "surfaceId",
                "path",
                "functionCallId",
            ]),
        };
    if ("rendererFunctionResponse" in message)
        return {
            version: VERSION,
            rendererFunctionResponse: message.rendererFunctionResponse,
        };
    // callAgentFunction is refused in the first cut.
    return undefined;
}
