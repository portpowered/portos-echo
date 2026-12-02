import { settingsUrl } from "../api";
import { decodeJob } from "../packs-api";

export function galleryUrl(actions: string, suffix = "") {
    const url = new URL(settingsUrl(actions));
    url.pathname = `/_screen/pack-gallery/v1${suffix}`;
    return url;
}

const failures = new Map([
    [
        "checksum_mismatch",
        "Checksum mismatch. The screen pack was not installed.",
    ],
    [
        "install_failed",
        "Could not download or install the screen pack. Try again.",
    ],
    [
        "selection_failed",
        "Could not save the screen pack selection. Try again.",
    ],
]);

export class InstallError extends Error {
    constructor(
        message: string,
        readonly refreshGallery = false,
    ) {
        super(message);
    }
}

const unreadable = "Could not read the screen pack installation status.";

function record(value: unknown): Record<string, unknown> {
    if (!value || typeof value !== "object") throw new InstallError(unreadable);
    return value as Record<string, unknown>;
}

function pause(signal: AbortSignal): Promise<void> {
    return new Promise((resolve) => {
        const timer = setTimeout(finish, 250);
        function finish() {
            clearTimeout(timer);
            signal.removeEventListener("abort", finish);
            resolve();
        }
        if (signal.aborted) finish();
        else signal.addEventListener("abort", finish, { once: true });
    });
}

function refusal(response: Response): InstallError {
    if (response.status === 401 || response.status === 403)
        return new InstallError(
            "Screen pairing was lost. Pair the screen again to install packs.",
        );
    if (response.status === 409)
        return new InstallError(
            "The gallery changed. Refresh the gallery and try again.",
            true,
        );
    if (response.status === 503)
        return new InstallError(
            "Screen packs are busy or unavailable. Try again.",
        );
    return new InstallError(
        "Could not confirm the screen pack installation. Refresh packs to check the active pack.",
    );
}

export async function activate(
    actions: string,
    revision: number,
    id: string,
    lifetime: AbortSignal,
): Promise<string> {
    // One request can wait behind three bounded transfers. Closing Settings
    // stops the browser's polling while the bridge retains the admitted job.
    const signal = AbortSignal.any([lifetime, AbortSignal.timeout(260_000)]);
    const options = {
        signal,
        cache: "no-store",
        redirect: "error",
        referrerPolicy: "no-referrer",
    } as const;
    const admission = await fetch(galleryUrl(actions, "/install"), {
        ...options,
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ version: 1, revision, id }),
    });
    if (admission.status !== 202) throw refusal(admission);
    const job = decodeJob(await admission.json());
    const url = galleryUrl(actions, `/jobs/${job}`);
    for (;;) {
        const response = await fetch(url, options);
        if (!response.ok) throw refusal(response);
        const receipt = record(await response.json());
        if (receipt.version === 1) {
            if (receipt.status === "applied" && receipt.active === id)
                return id;
            if (
                receipt.status === "failed" &&
                typeof receipt.reason === "string"
            )
                throw new InstallError(
                    failures.get(receipt.reason) ?? unreadable,
                );
            if (
                receipt.status === "queued" ||
                receipt.status === "downloading"
            ) {
                await pause(signal);
                continue;
            }
        }
        throw new InstallError(unreadable);
    }
}
