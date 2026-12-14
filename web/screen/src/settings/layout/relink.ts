// A V1 bridge's Relink, in Accounts: it asks the bridge to publish its relink
// instructions and never starts a sign-in from this page.
import type { Snapshot } from "../api";
import { element } from "../forms";
import type { UiState } from "../../model";

export const REPUBLISHED =
    "Relink requested. Return to the screen for instructions.";
const LINK_FROM_PC =
    "Link it from the PC with echo-bridge link. Linking on this screen is coming.";
// What Relink can honestly promise for each link status.
const RELINK_RESULT: Record<Snapshot["link_status"], string> = {
    unconfigured: `Port OS is not linked yet. ${LINK_FROM_PC}`,
    link_required: `Port OS needs linking again. ${LINK_FROM_PC}`,
    linked: "Port OS is already linked. Nothing changed.",
};

type Perform = (
    work: (signal: AbortSignal) => Promise<string>,
    message: string | undefined,
    keep: boolean,
) => Promise<boolean>;

export function relinkControl(
    relink: (signal: AbortSignal) => Promise<void>,
    perform: Perform,
) {
    // Set by Relink until the bridge answers with its relink error frame.
    let asked = false;
    let shown = false;
    return {
        button(status: Snapshot["link_status"]) {
            const link = element("button", "Relink");
            link.type = "button";
            link.addEventListener("click", () => {
                void perform(
                    async (signal) => {
                        asked = true;
                        shown = false;
                        await relink(signal);
                        return shown ? REPUBLISHED : RELINK_RESULT[status];
                    },
                    undefined,
                    true,
                );
            });
            return link;
        },
        /** Settings closed: a late relink frame confirms nothing. */
        forget() {
            asked = false;
        },
        /** True when this state is the republished error that confirms it. */
        confirmed(state: UiState) {
            if (!asked || state.state !== "error" || !state.relink)
                return false;
            asked = false;
            shown = true;
            return true;
        },
    };
}
