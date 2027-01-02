import { assertShape, record, settingsUrl } from "../api";

export type Command =
    { action: "status" | "check" } | { action: "install"; version: string };

const phases = [
    "unsupported",
    "idle",
    "checking",
    "current",
    "available",
    "downloading",
    "verifying",
    "installing",
    "restarting",
    "updated",
    "rolled_back",
    "failed",
] as const;

export type Status = {
    phase: (typeof phases)[number];
    installed: string | null;
    available: string | null;
    bytes: number | null;
    error: string | null;
};

// An installed build may be a development version. An offer must name
// exactly one stable release the owner can confirm, without any URL or path.
function stable(version: string) {
    const parts = version.split(".");
    return (
        parts.length === 3 &&
        parts.every(
            (part) =>
                /^(0|[1-9]\d{0,19})$/.test(part) &&
                BigInt(part) <= 18_446_744_073_709_551_615n,
        )
    );
}

function decode(body: unknown): Status {
    const data = record(body);
    assertShape(data, ["phase", "installed", "available", "bytes", "error"]);
    if (
        !phases.some((phase) => data.phase === phase) ||
        (data.installed !== null &&
            (typeof data.installed !== "string" ||
                data.installed.length > 100 ||
                !/^\d+\.\d+\.\d+([+-][\w.+-]+)?$/.test(data.installed))) ||
        (data.available !== null &&
            (typeof data.available !== "string" || !stable(data.available))) ||
        (data.phase === "available" && data.available === null) ||
        (data.bytes !== null &&
            (typeof data.bytes !== "number" ||
                !Number.isSafeInteger(data.bytes) ||
                data.bytes < 0)) ||
        (data.error !== null && typeof data.error !== "string")
    )
        throw new Error("Invalid software update status");
    return data as Status;
}

export async function exchange(
    actions: string,
    command: Command,
    lifetime: AbortSignal,
): Promise<Status | "unreachable" | "invalid" | "pairing" | "unsupported"> {
    const request = new AbortController();
    const stop = () => request.abort();
    lifetime.addEventListener("abort", stop);
    const timeout = setTimeout(stop, 10000);
    try {
        const response = await fetch(settingsUrl(actions, "/updates"), {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify(command),
            cache: "no-store",
            credentials: "omit",
            redirect: "error",
            referrerPolicy: "no-referrer",
            signal: request.signal,
        });
        if (response.status === 401 || response.status === 403)
            return "pairing";
        if (response.status === 404 || response.status === 405)
            return "unsupported";
        if (response.status !== 200) return "unreachable";
        try {
            return decode(await response.json());
        } catch {
            return request.signal.aborted ? "unreachable" : "invalid";
        }
    } catch {
        return "unreachable";
    } finally {
        clearTimeout(timeout);
        lifetime.removeEventListener("abort", stop);
    }
}
