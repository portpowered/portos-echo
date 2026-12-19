import type { UiState } from "../model";
import { linkQr } from "../connect";
import { formatExpiry } from "../expiry";
import { element } from "../settings/forms";

type Code = Extract<UiState, { state: "link_code" | "open_ai_signin" }>;

/**
 * A device code as the page draws it, ChatGPT's and Port OS's alike: the
 * main page's side card from its frame, and Settings' sign-in popup from the
 * account's challenge.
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
    code.className = "device-code";
    const openai = state.state === "open_ai_signin";
    const qr = linkQr(state, openai ? "ChatGPT sign-in code" : undefined);
    // One card for every device code (owner 2026-12-18): the QR is its main
    // part (owner 2026-12-07), the words beside or under it as the card's
    // shape leaves room (screen.css).
    const words = element("div");
    words.className = "device-code-words";
    words.append(code, uri, expiry);
    if (qr) details.append(qr);
    details.append(words);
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
