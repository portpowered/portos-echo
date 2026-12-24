import { removeButton } from "../accounts/account-buttons";
import { actions, element, field, settingsSection } from "../forms";
import { confirmStrip } from "../layout/confirm";
import type { ConnectionApprovalV2, SavedConnectionV2 } from "../model";
import { tile } from "./tile";

const statusLabels: Record<SavedConnectionV2["status"], string> = {
    checking: "Checking…",
    connected: "Connected",
    needs_signin: "Needs sign-in",
    needs_key: "Needs a key",
    error: "Not working",
    pending: "Ready after the conversation ends",
};
// `read_only` refuses a tool that changes something; it does not ask first.
const approvalLabels: Record<ConnectionApprovalV2, string> = {
    approve: "Read and make changes",
    read_only: "Only read",
};

export type SavedActions = {
    again(saved: SavedConnectionV2): void;
    /** Resolves true once the bridge took the choice. */
    approve(
        saved: SavedConnectionV2,
        approval: ConnectionApprovalV2,
    ): Promise<boolean>;
    remove(saved: SavedConnectionV2): void;
};

function secretLine({ auth, key_set: stored }: SavedConnectionV2) {
    if (auth === "oauth") return [];
    const what = auth === "key" ? "Key" : "App id and secret";
    return [element("p", stored ? `${what} set` : `${what} not set`)];
}

function savedCard(saved: SavedConnectionV2, on: SavedActions) {
    const { display_name: name } = saved;
    const body = element("div");
    const approval = element("select");
    for (const [value, label] of Object.entries(approvalLabels)) {
        const option = element("option", label);
        option.value = value;
        approval.append(option);
    }
    approval.value = saved.approval;
    approval.addEventListener("change", async () => {
        const picked = approval.value === "read_only" ? "read_only" : "approve";
        if (!(await on.approve(saved, picked))) approval.value = saved.approval;
    });
    const remove = removeButton(name);
    const again = element(
        "button",
        saved.auth !== "key"
            ? "Sign in again"
            : saved.key_set
              ? "Replace key"
              : "Enter key",
    );
    again.type = "button";
    again.addEventListener("click", () => on.again(saved));
    const confirm = confirmStrip("Remove");
    remove.addEventListener("click", () =>
        confirm.ask(
            `Remove ${name}? The Echo forgets how it signs in.`,
            remove,
            () => on.remove(saved),
        ),
    );
    body.append(
        ...secretLine(saved),
        field("What it may do", approval),
        actions(remove, again),
        confirm.element,
    );
    const card = settingsSection(name, body, {
        value: () => statusLabels[saved.status],
    });
    card.classList.add("connection-card");
    card.dataset.status = saved.status;
    card.querySelector("summary")?.prepend(tile(name, saved.picture));
    return card;
}

/** The saved connections; a card that did not change stays as it is. */
export function savedList(on: SavedActions) {
    const list = element("div");
    let cards = new Map<string, { wire: string; card: HTMLDetailsElement }>();
    function render(connections: SavedConnectionV2[]) {
        const drawn = cards;
        cards = new Map();
        for (const saved of connections) {
            const wire = JSON.stringify(saved);
            const old = drawn.get(saved.name);
            if (old?.wire === wire) {
                cards.set(saved.name, old);
                continue;
            }
            const card = savedCard(saved, on);
            cards.set(saved.name, { wire, card });
            if (!old) {
                list.append(card);
                continue;
            }
            card.open = old.card.open;
            const focused = old.card.contains(document.activeElement);
            old.card.replaceWith(card);
            if (focused) card.querySelector("summary")?.focus();
        }
        for (const [name, { card }] of drawn)
            if (!cards.has(name)) card.remove();
    }
    return { element: list, render };
}
