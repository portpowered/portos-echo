import type { UiAction, UiState } from "../model";
import { accountRow } from "../settings/accounts/account-buttons";
import { actions, element } from "../settings/forms";

export function renderSetup(
    state: Extract<UiState, { state: "setup" }>,
    button: (label: string, action: UiAction) => HTMLButtonElement,
    openWifi: () => void,
): HTMLElement {
    const panel = element("div");
    panel.className = "settings-panel settings-accounts setup-steps";
    const header = element("header");
    header.className = "settings-header";
    header.append(element("h2", "Set up your Echo"));
    panel.append(header);
    for (const [key, title, label] of [
        ["wifi", "Wi-Fi", "Connect"],
        ["chatgpt", "ChatGPT", "Sign in"],
        ["portos", "Port OS", "Link"],
    ] as const) {
        if (state[key] === "unavailable") continue;
        const row = accountRow(title);
        const controls = actions();
        if (state[key] === "done") {
            controls.append(element("span", "✓ Done"));
        } else {
            const control = button(label, { action: `setup_${key}` });
            control.disabled = key !== "wifi" && state.wifi === "todo";
            if (key === "wifi") control.addEventListener("click", openWifi);
            controls.append(control);
        }
        row.header.append(controls);
        panel.append(row.section);
    }
    return panel;
}
