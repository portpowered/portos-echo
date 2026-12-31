// A sign-in started from Settings pops up over it as the main page's own
// sign-in card (owner 2026-12-13): the device code's QR, drawn by the same
// renderer, the code and the address beside it, the countdown, and Close.
// Settings hides the presentation, so the frame the bridge may also send for
// the sign-in never shows while it is open: the popup follows the account's
// challenge, which Settings reads for every sign-in it starts. The outcome
// stays briefly, then the popup closes on its own.
import type { PortosChallengeV2 } from "../model";
import { renderLinkCode } from "../../setup/link-code";
import { element } from "../forms";
import { popupCard } from "../layout/popup";

export const OUTCOME_MS = 4000;

export type Account = "portos" | "openai";
const TITLES: Record<Account, string> = {
    portos: "Link Port OS",
    openai: "Sign in to ChatGPT",
};

export function signinPopup(account: Account) {
    const close = element("button", "Close");
    close.type = "button";
    const popup = popupCard(TITLES[account], () => close.click());
    const { element: overlay, details } = popup;
    popup.controls.append(close);
    // The code on show, and the one the owner closed: a poll that reads it
    // again does not bring it back.
    let shown: string | undefined;
    let closed: string | undefined;
    let stopExpiry: (() => void) | undefined;
    let outcome: ReturnType<typeof setTimeout> | undefined;

    function clear() {
        stopExpiry?.();
        stopExpiry = undefined;
        clearTimeout(outcome);
        outcome = undefined;
        details.replaceChildren();
    }
    function hide() {
        clear();
        shown = undefined;
        popup.close();
    }
    close.addEventListener("click", () => {
        closed = shown;
        hide();
    });

    return {
        element: overlay,
        /** Shows a new code; the code on show, or one closed, stays as it is. */
        show(challenge: PortosChallengeV2) {
            const code = challenge.user_code;
            if (code === shown || code === closed) return;
            clear();
            shown = code;
            stopExpiry = renderLinkCode(details, {
                ...challenge,
                state: account === "openai" ? "open_ai_signin" : "link_code",
            });
            close.disabled = false;
            popup.open(close);
        },
        /** The sign-in ended: its outcome stays briefly, then the popup goes. */
        settle(message: string) {
            closed = undefined;
            if (overlay.hidden) return;
            if (!message) return hide();
            clear();
            shown = undefined;
            details.append(outcomeLine(message));
            outcome = setTimeout(hide, OUTCOME_MS);
        },
        hide,
    };
}

export function outcomeLine(message: string) {
    const result = element("p", message);
    result.className = "connect-result";
    result.setAttribute("aria-live", "polite");
    return result;
}
