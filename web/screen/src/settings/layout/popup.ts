import { element } from "../forms";

// A card that pops up over Settings: its title, what it says and its buttons.
// It holds the focus while it shows, Escape is its `escape`, and the control
// that opened it has the focus again once it goes.
export function popupCard(title: string, escape: () => void) {
    const overlay = element("div");
    overlay.className = "settings-signin";
    overlay.hidden = true;
    const card = element("section");
    card.className = "signin-card";
    card.setAttribute("role", "dialog");
    card.setAttribute("aria-modal", "true");
    const heading = element("h2");
    const details = element("div");
    details.className = "details";
    const controls = element("div");
    controls.className = "controls";
    card.append(heading, details, controls);
    overlay.append(card);
    let returnTo: Element | null = null;

    function rename(text: string, picture?: HTMLElement) {
        heading.replaceChildren(...(picture ? [picture] : []), text);
        card.setAttribute("aria-label", text);
    }
    // Tab goes round the card's own controls, never to the page behind it.
    function cycle(event: KeyboardEvent) {
        const stops = [
            ...card.querySelectorAll<HTMLElement>(
                "input:enabled,button:enabled",
            ),
        ];
        const at = stops.findIndex((stop) => stop === document.activeElement);
        const next = at + (event.shiftKey ? -1 : 1);
        event.preventDefault();
        stops[(next + stops.length) % stops.length]?.focus();
    }
    overlay.addEventListener("keydown", (event) => {
        // The panel's own Escape would leave Settings.
        event.stopPropagation();
        if (event.key === "Escape") escape();
        else if (event.key === "Tab") cycle(event);
    });
    rename(title);

    return {
        element: overlay,
        card,
        details,
        controls,
        rename,
        open(focus: HTMLElement) {
            if (overlay.hidden) returnTo = document.activeElement;
            overlay.hidden = false;
            focus.focus();
        },
        close() {
            const focused = overlay.contains(document.activeElement);
            overlay.hidden = true;
            if (
                focused &&
                returnTo instanceof HTMLElement &&
                returnTo.isConnected
            )
                returnTo.focus();
        },
    };
}
