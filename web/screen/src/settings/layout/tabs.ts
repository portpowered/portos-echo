import { element } from "../forms";

// Settings' categories, in the order a game's options menu would list them:
// sign-ins first, then what configures the assistant and the services it
// reaches, the screen, Port OS and the device, and the long instruction texts
// last (owner, 2026-12-13).
export const TABS = [
    ["accounts", "Accounts"],
    ["assistant", "Voice & Assistant"],
    ["connections", "Connections"],
    ["display", "Display"],
    ["portos", "Port OS"],
    ["device", "Device"],
    ["instructions", "Instructions"],
] as const;
export type Tab = (typeof TABS)[number][0];

// The category rail at Settings' left and one panel per category inside the
// scrolling fields. The rail stays outside the fields, so a running request
// never disables it. The tab last shown is shown again when Settings reopens.
// `shown` hears of each tab as it shows.
export function settingsTabs(fields: HTMLElement, shown: (tab: Tab) => void) {
    const rail = element("div");
    rail.className = "settings-rail";
    rail.setAttribute("role", "tablist");
    rail.setAttribute("aria-label", "Settings categories");
    rail.setAttribute("aria-orientation", "vertical");
    const entries = TABS.map(([id, label]) => {
        const tab = element("button", label);
        tab.type = "button";
        tab.id = `settings-tab-${id}`;
        tab.setAttribute("role", "tab");
        const panel = element("div");
        panel.id = `settings-tabpanel-${id}`;
        panel.className = "settings-tab";
        panel.setAttribute("role", "tabpanel");
        panel.setAttribute("aria-labelledby", tab.id);
        tab.setAttribute("aria-controls", panel.id);
        tab.addEventListener("click", () => select(id));
        return { id, tab, panel };
    });
    rail.append(...entries.map(({ tab }) => tab));
    let current: Tab = "accounts";

    function select(id: Tab, focus = false) {
        current = id;
        for (const entry of entries) {
            const selected = entry.id === id;
            entry.tab.setAttribute("aria-selected", String(selected));
            entry.tab.tabIndex = selected ? 0 : -1;
            entry.panel.hidden = !selected;
            if (selected && focus) entry.tab.focus();
        }
        fields.scrollTop = 0;
        shown(id);
    }
    // Arrow keys move along the rail, as a tab list's keys do.
    rail.addEventListener("keydown", (event) => {
        const shown = entries.filter(({ tab }) => !tab.hidden);
        const at = shown.findIndex(({ id }) => id === current);
        const next =
            event.key === "ArrowDown"
                ? shown[at + 1]
                : event.key === "ArrowUp"
                  ? shown[at - 1]
                  : event.key === "Home"
                    ? shown[0]
                    : event.key === "End"
                      ? shown[shown.length - 1]
                      : undefined;
        if (!next) return;
        event.preventDefault();
        select(next.id, true);
    });
    const panels = {} as Record<Tab, HTMLElement>;
    for (const { id, panel } of entries) panels[id] = panel;
    return {
        rail,
        panels,
        select,
        /** Empties every panel and shows every tab, for a new load. */
        reset() {
            for (const { tab, panel } of entries) {
                panel.replaceChildren();
                tab.hidden = false;
            }
            fields.replaceChildren(...entries.map(({ panel }) => panel));
            select(current);
        },
        /** Hides the tabs a load left empty; their selection moves up. */
        trim() {
            for (const { tab, panel } of entries)
                tab.hidden = !panel.hasChildNodes();
            const first = entries.find(({ tab }) => !tab.hidden);
            const selected = entries.find(({ id }) => id === current);
            if (first && selected?.tab.hidden) select(first.id);
        },
    };
}
