import type { UiState } from "../model";
import { linkQr } from "../connect";
import { formatExpiry } from "../expiry";
import { element } from "../settings/forms";

type Code = Extract<UiState, { state: "link_code" | "open_ai_signin" }>;

/**
 * A device code as the page draws it: the main page from its frame, and
 * Settings' sign-in popup from the account's challenge.
 */
export type DeviceCode = Pick<
    Code,
    "state" | "user_code" | "verification_uri"
> & {
    verification_uri_complete?: string;
    expires_at_unix: bigint | number;
};

export function renderLinkCode(
    details: HTMLElement,
    state: DeviceCode,
    onExpired?: () => void,
): () => void {
    let expiryTimer: ReturnType<typeof setTimeout> | undefined;
    const expiry = element("p", "");
    const code = element("p", state.user_code);
    const uri = element("p", state.verification_uri);
    const openai = state.state === "open_ai_signin";
    if (openai) code.className = "openai-code";
    const qr = linkQr(state, openai ? "ChatGPT sign-in code" : undefined);
    // ChatGPT's QR is its card's main part, its words under it (owner
    // 2026-12-07); Port OS's code keeps its QR after its words.
    if (qr && openai) details.append(qr);
    details.append(code, uri, expiry);
    if (qr && !openai) details.append(qr);
    function refresh(): void {
        const { label, refreshInMs } = formatExpiry(
            state.expires_at_unix,
            "countdown",
        );
        expiry.textContent = label;
        // A stale code is never left to scan.
        if (label === "Expired") qr?.remove();
        if (label === "Expired" && onExpired) {
            code.remove();
            uri.remove();
            onExpired();
        }
        expiryTimer =
            refreshInMs === undefined
                ? undefined
                : setTimeout(refresh, refreshInMs);
    }
    refresh();
    return () => clearTimeout(expiryTimer);
}
