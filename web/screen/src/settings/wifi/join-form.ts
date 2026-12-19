import { element } from "../forms";

export type Joining = (ssid: string, password: string) => void;

// The ways to join a network: one picked from the scan (its password when it
// is secured) and one typed by name, for a hidden network or one the scan
// missed. The fields take the page's on-screen keyboard (keyboard.ts). A
// password is masked until Show is pressed; it is never logged, and the
// field is emptied as the join is sent.

/** A password field and its Show toggle. */
function secret(label: string) {
    const row = element("div");
    row.className = "wifi-secret";
    const name = element("label", label);
    const input = element("input");
    input.type = "password";
    input.autocomplete = "off";
    input.spellcheck = false;
    input.maxLength = 64;
    name.append(input);
    const show = element("button", "Show");
    show.type = "button";
    show.setAttribute("aria-pressed", "false");
    show.setAttribute("aria-label", "Show password");
    // The toggle keeps the field's focus and caret, and the keyboard open.
    for (const event of ["pointerdown", "mousedown"])
        show.addEventListener(event, (press) => press.preventDefault());
    show.addEventListener("click", (event) => {
        event.stopPropagation();
        const shown = input.type === "password";
        input.type = shown ? "text" : "password";
        show.textContent = shown ? "Hide" : "Show";
        show.setAttribute("aria-pressed", String(shown));
    });
    row.append(name, show);
    return { row, input };
}

function joinForm(
    fields: HTMLElement[],
    submit: HTMLButtonElement,
    send: () => void,
) {
    const form = element("form");
    form.className = "wifi-join";
    submit.type = "submit";
    form.append(...fields, submit);
    form.addEventListener("submit", (event) => {
        event.preventDefault();
        send();
    });
    return form;
}

/** Joins a scanned network; `first` is what takes the focus. */
export function scannedJoin(ssid: string, secured: boolean, join: Joining) {
    const submit = element("button", `Join ${ssid}`);
    const password = secured ? secret(`Password for ${ssid}`) : undefined;
    if (password) password.input.required = true;
    const form = joinForm(password ? [password.row] : [], submit, () => {
        const value = password?.input.value ?? "";
        if (password) password.input.value = "";
        join(ssid, value);
    });
    return { form, first: password?.input ?? submit };
}

/** Joins a network by the name typed; a blank password joins an open one. */
export function namedJoin(join: Joining) {
    const label = element("label", "Network name");
    const name = element("input");
    name.type = "text";
    name.autocomplete = "off";
    name.spellcheck = false;
    name.required = true;
    name.maxLength = 32;
    label.append(name);
    const password = secret("Password (blank if open)");
    const form = joinForm(
        [label, password.row],
        element("button", "Join network"),
        () => {
            const value = password.input.value;
            password.input.value = "";
            join(name.value, value);
        },
    );
    return { form, first: name };
}
