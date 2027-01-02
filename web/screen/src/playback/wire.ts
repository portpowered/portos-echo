import { assertShape, record, settingsUrl } from "../settings/api";

export type Track = {
    action: "play-uri";
    uri: string;
    title?: string;
    sourceType: "FILE" | "LIVE_STREAM";
    offsetInMilliseconds: number;
};

type Command = Track | { action: "play" | "pause" | "stop" | "cancel" };
type Event = { id: string; command: Command };
export type Phase = "LOADING" | "PLAYING" | "PAUSED" | "STOPPED" | "ERROR";
export type Failure = "NOT_SUPPORTED" | "NOT_READY" | "TIMEOUT";

export function playbackEvents(url: string): string {
    if (!document.querySelector('meta[name="echo-playback"][content="v1"]'))
        return url;
    const stream = new URL(url);
    stream.searchParams.set("playback", "1");
    return stream.href;
}

// Only a session-scoped, same-origin handle can be loaded. No external URLs,
// app intents or markup are ever taken from the stream.
export function decode(data: unknown): Event | undefined {
    if (typeof data !== "string" || data.length > 4096) return;
    try {
        const envelope = record(JSON.parse(data));
        assertShape(envelope, ["id", "command"]);
        const { id } = envelope;
        if (typeof id !== "string" || !/^[0-9a-f]{32}$/.test(id)) return;
        const command = record(envelope.command);
        const { action } = command;
        if (action === "play-uri") {
            assertShape(
                command,
                ["action", "uri", "sourceType", "offsetInMilliseconds"],
                ["title"],
            );
            const {
                uri,
                title,
                sourceType,
                offsetInMilliseconds: offset,
            } = command;
            if (
                typeof uri !== "string" ||
                !/^\/_screen\/playback\/[0-9a-f]{32}\/0\.(mp3|m3u8)$/.test(
                    uri,
                ) ||
                (sourceType !== "FILE" && sourceType !== "LIVE_STREAM") ||
                typeof offset !== "number" ||
                !Number.isInteger(offset) ||
                offset < 0 ||
                offset > 2147483647 ||
                (sourceType === "LIVE_STREAM" && offset !== 0) ||
                (title !== undefined &&
                    (typeof title !== "string" ||
                        title.includes("://") ||
                        !title.trim() ||
                        Array.from(title).length > 256 ||
                        /\p{Cc}/u.test(title)))
            )
                return;
        } else {
            assertShape(command, ["action"]);
            if (
                action !== "play" &&
                action !== "pause" &&
                action !== "stop" &&
                action !== "cancel"
            )
                return;
        }
        return { id, command: command as Command };
    } catch {
        return;
    }
}

export function transport(actions: string) {
    const url = new URL(settingsUrl(actions));
    url.pathname = "/_screen/playback";
    const requests = new Set<AbortController>();
    return {
        source(path: string) {
            const local = new URL(url);
            local.pathname = path;
            return local.href;
        },
        async post(
            id: string,
            sequence: number,
            state: Phase,
            positionMs: number,
            error?: Failure,
        ) {
            const controller = new AbortController();
            requests.add(controller);
            const timeout = setTimeout(() => controller.abort(), 2000);
            try {
                const response = await fetch(url.href, {
                    method: "POST",
                    headers: { "Content-Type": "application/json" },
                    redirect: "error",
                    credentials: "omit",
                    referrerPolicy: "no-referrer",
                    cache: "no-store",
                    body: JSON.stringify({
                        id,
                        sequence,
                        state,
                        positionMs,
                        error,
                    }),
                    signal: controller.signal,
                });
                return response.status === 204;
            } catch {
                return false;
            } finally {
                clearTimeout(timeout);
                requests.delete(controller);
            }
        },
        close() {
            for (const request of requests) request.abort();
        },
    };
}
