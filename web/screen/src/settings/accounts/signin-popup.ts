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

export const OUTCOME_MS = 4000;

export type Account = "portos" | "openai";
const TITLES: Record<Account, string> = {
    portos: "Link Port OS",
    openai: "Sign in to ChatGPT",
};

export function signinPopup(account: Account) {
    const overlay = element("div");
    overlay.className = "settings-signin";
    overlay.hidden = true;
    const card = element("section");
    card.className = "signin-card";
    card.setAttribute("role", "dialog");
    card.setAttribute("aria-modal", "true");
    card.setAttribute("aria-label", TITLES[account]);
    const details = element("div");
    details.className = "details";
    const controls = element("div");
    controls.className = "controls";
    const close = element("button", "Close");
    close.type = "button";
    controls.append(close);
    card.append(element("h2", TITLES[account]), details, controls);
    overlay.append(card);
    // The code on show, and the one the owner closed: a poll that reads it
    // again does not bring it back.
    let shown: string | undefined;
    let closed: string | undefined;
    let returnTo: Element | null = null;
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
        const focused = overlay.contains(document.activeElement);
        clear();
        shown = undefined;
        overlay.hidden = true;
        if (focused && returnTo instanceof HTMLElement && returnTo.isConnected)
            returnTo.focus();
    }
    close.addEventListener("click", () => {
        closed = shown;
        hide();
    });
    overlay.addEventListener("keydown", (event) => {
        // The panel's own Escape would leave Settings.
        event.stopPropagation();
        if (event.key === "Escape") close.click();
        // Close is the popup's one control: focus stays on it.
        else if (event.key === "Tab") event.preventDefault();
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
            if (overlay.hidden) returnTo = document.activeElement;
            overlay.hidden = false;
            close.disabled = false;
            close.focus();
        },
        /** The sign-in ended: its outcome stays briefly, then the popup goes. */
        settle(message: string) {
            closed = undefined;
            if (overlay.hidden) return;
            if (!message) return hide();
            clear();
            shown = undefined;
            const result = element("p", message);
            result.className = "connect-result";
            result.setAttribute("aria-live", "polite");
            details.append(result);
            outcome = setTimeout(hide, OUTCOME_MS);
        },
        hide,
    };
}
