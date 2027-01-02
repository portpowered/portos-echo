import { element } from "../forms";

// A destructive action asks first, in place: what will happen, Cancel, and a
// button named for the action. Cancel takes the focus, so a second tap never
// confirms by accident; Cancel and Escape return it to the action.
export function confirmStrip(verb: string, onDismiss?: () => void) {
    const strip = element("div");
    strip.className = "settings-account-confirm";
    strip.hidden = true;
    const question = element("p");
    const cancel = element("button", "Cancel");
    const confirm = element("button", verb);
    cancel.type = confirm.type = "button";
    strip.append(question, cancel, confirm);
    let action: (() => void) | undefined;
    let origin: HTMLElement | undefined;
    function dismiss() {
        if (strip.hidden) return;
        strip.hidden = true;
        action = undefined;
        onDismiss?.();
        if (origin?.isConnected) origin.focus();
    }
    cancel.addEventListener("click", dismiss);
    strip.addEventListener("keydown", (event) => {
        if (event.key !== "Escape") return;
        event.stopPropagation();
        dismiss();
    });
    confirm.addEventListener("click", () => {
        const run = action;
        dismiss();
        run?.();
    });
    return {
        element: strip,
        ask(text: string, from: HTMLElement, run: () => void) {
            question.textContent = text;
            origin = from;
            action = run;
            strip.hidden = false;
            cancel.focus();
        },
        dismiss,
    };
}
