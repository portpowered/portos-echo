import { decodeSaved } from "../api";
import { saveSettingsV2 } from "../api-v2";
import { actions as formActions, element } from "../forms";
import { museReasons, probeMuse } from "./api";
import { confirmStrip } from "../layout/confirm";
import type { MuseStatusV2 } from "../model";

type Perform = (
    work: (signal: AbortSignal) => Promise<string>,
    message?: string,
    keep?: boolean,
) => Promise<boolean>;

// Pairing happens on the bridge host (echo-bridge import-muse), so the
// screen only shows the link, tests it and unpairs it. Nothing here is private.
export function museForm(
    initial: MuseStatusV2,
    actions: string,
    perform: Perform,
) {
    let accepted = initial;
    const form = element("form");
    form.setAttribute("aria-label", "Muse connection");
    const status = element("p");
    status.setAttribute("aria-live", "polite");
    const test = element("button", "Test connection");
    test.type = "button";
    const unpair = element("button", "Unpair Muse");
    unpair.type = "button";
    const confirm = confirmStrip("Unpair");
    form.append(status, formActions(test, unpair), confirm.element);

    function sync() {
        test.disabled = unpair.disabled = !accepted.configured;
        status.textContent = connectionStatus(accepted);
        if (!accepted.configured) confirm.dismiss();
    }
    form.addEventListener("submit", (event) => event.preventDefault());
    test.addEventListener("click", () => {
        if (test.disabled) return;
        void perform(
            async (signal) => {
                const result = await probeMuse(actions, signal);
                if (signal.aborted) return "";
                const reason = result.reason ?? "unexpected_response";
                accepted = result.reachable
                    ? { configured: true, reachability: "reachable" }
                    : reason === "unconfigured"
                      ? { configured: false, reachability: "unchecked" }
                      : {
                            configured: true,
                            reachability: "unreachable",
                            reason,
                        };
                sync();
                return "";
            },
            "Testing Muse connection…",
            true,
        );
    });
    unpair.addEventListener("click", () => {
        if (unpair.disabled) return;
        confirm.ask(UNPAIR, unpair, unpairNow);
    });
    function unpairNow() {
        void perform(
            async (signal) => {
                decodeSaved(
                    await saveSettingsV2(actions, signal, {
                        muse: { clear: true },
                    }),
                    2,
                );
                if (signal.aborted) return "";
                accepted = { configured: false, reachability: "unchecked" };
                sync();
                return "Muse unpaired.";
            },
            "Unpairing Muse…",
            true,
        );
    }
    sync();
    return {
        form,
        sync,
        summary: () =>
            !accepted.configured
                ? "Not paired"
                : accepted.reachability === "reachable"
                  ? "Connected"
                  : accepted.reachability === "unreachable"
                    ? "Unreachable"
                    : "Paired",
        forget() {},
        dirty: () => false,
        save: () => Promise.resolve(true),
    };
}

const UNPAIR =
    "Unpair Muse? The assistant can't ask Muse until it is paired again on the bridge host.";

function connectionStatus(status: MuseStatusV2): string {
    if (!status.configured)
        return "Muse is not paired. Pair it on the bridge host with echo-bridge import-muse.";
    if (status.reachability === "reachable") return "Muse is connected.";
    if (status.reason) return museReasons[status.reason];
    return "Muse is paired. Connection unchecked.";
}
