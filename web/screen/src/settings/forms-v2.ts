import { readingModes, searchModes, shownGroups, speeds } from "./api-v2";
import { actions, element, field } from "./forms";
import type { Row, Save, Track } from "./forms";
import type { PatchV2, SnapshotV2 } from "./api";

function choices<T extends string>(
    label: string,
    items: readonly T[],
    current: string[],
) {
    const fieldset = element("fieldset");
    fieldset.className = "settings-choices";
    fieldset.append(element("legend", label));
    const inputs = items.map((name) => {
        const input = element("input");
        input.type = "checkbox";
        input.checked = current.includes(name);
        const choice = element("label");
        choice.append(input, element("span", name));
        fieldset.append(choice);
        return { name, input };
    });
    const selected = () =>
        inputs.filter(({ input }) => input.checked).map(({ name }) => name);
    return {
        fieldset,
        changed: () =>
            inputs.some(
                ({ name, input }) => input.checked !== current.includes(name),
            ),
        selected,
    };
}

const speedLabels = {
    standard: "Standard",
    fast: "Fast",
    ultrafast: "Ultrafast",
} as const;
const SPEED_HINT =
    "Ultrafast needs GPT-6 Astra or GPT-6.1 Sol and costs more. Unsupported models run at standard.";

const TASKS_HINT = "Changes apply after the current reply finishes.";

// What the assistant may do beyond talking: search the web and hand longer
// tasks to a delegated model, with the local tools it may use.
export function tasksForm(
    settings: SnapshotV2["settings"],
    save: Save<PatchV2>,
    track: Track,
) {
    const { codex, home } = settings;
    const form = element("form");
    form.setAttribute("aria-label", "Tasks and search");
    const search = element("select");
    for (const mode of searchModes) search.append(element("option", mode));
    search.value = codex.web_search;
    const model = element("input");
    model.value = codex.delegate_model;
    model.placeholder = "Pin default";
    const effort = element("input");
    effort.value = codex.delegate_effort;
    effort.placeholder = "Pin default";
    const speed = element("select");
    for (const tier of speeds) {
        const option = element("option", speedLabels[tier]);
        option.value = tier;
        speed.append(option);
    }
    speed.value = codex.delegate_speed;
    const speedHint = element("p", SPEED_HINT);
    speedHint.className = "settings-hint";
    const local =
        home && choices("Local agent tools", shownGroups, home.agent_tools);
    const applies = element("p", TASKS_HINT);
    applies.className = "settings-hint";
    form.append(
        field("Web search", search),
        field("Delegated model", model),
        field("Delegated reasoning effort", effort),
        field("Delegated speed", speed),
        speedHint,
        local?.fieldset ?? element("p", "Local agent tools unavailable"),
        applies,
        actions(element("button", "Save tasks")),
    );
    // Read the saved values now: an accepted save has already updated them.
    function edits() {
        const patch: PatchV2 = {};
        const mode = searchModes.find((mode) => mode === search.value);
        if (mode && mode !== codex.web_search)
            (patch.codex ??= {}).web_search = mode;
        if (model.value !== codex.delegate_model)
            (patch.codex ??= {}).delegate_model = model.value;
        if (effort.value !== codex.delegate_effort)
            (patch.codex ??= {}).delegate_effort = effort.value;
        const tier = speeds.find((tier) => tier === speed.value);
        if (tier && tier !== codex.delegate_speed)
            (patch.codex ??= {}).delegate_speed = tier;
        if (local?.changed()) patch.home = { agent_tools: local.selected() };
        return patch;
    }
    form.addEventListener("submit", (event) => {
        event.preventDefault();
        void save(edits());
    });
    track({
        dirty: () => Object.keys(edits()).length > 0,
        save: () => save(edits()),
    });
    return form;
}

export function portosForm(
    status: SnapshotV2["portos"],
    save: Save<PatchV2>,
    track: Track,
) {
    const section = element("section");
    const server = status.server;
    if (!server) return section;
    const form = element("form");
    const scopes = choices(
        "Requested scopes",
        status.scope_choices,
        server.requested_scopes,
    );
    const tools = choices(
        "Allowed tools",
        status.tool_choices,
        server.allow_tools,
    );
    form.append(
        element("p", server.name),
        element("p", server.url),
        scopes.fieldset,
        tools.fieldset,
        actions(element("button", "Save Port OS permissions")),
    );
    for (const [label, current, full] of [
        [
            "Other requested scopes",
            server.requested_scopes,
            status.scope_choices,
        ],
        ["Other allowed tools", server.allow_tools, status.tool_choices],
    ] as const) {
        const custom = current.filter(
            (name) => !(full as readonly string[]).includes(name),
        );
        if (custom.length)
            form.append(element("p", label + ": " + custom.join(", ")));
    }
    function submit() {
        const patch: NonNullable<PatchV2["portos"]> = {};
        if (scopes.changed()) patch.scopes = scopes.selected();
        if (tools.changed()) patch.allow_tools = tools.selected();
        return save(Object.keys(patch).length ? { portos: patch } : {});
    }
    form.addEventListener("submit", (event) => {
        event.preventDefault();
        void submit();
    });
    track({
        dirty: () => scopes.changed() || tools.changed(),
        save: submit,
    });
    section.append(form);
    return section;
}

const readingLabels = { auto: "Auto", off: "Off" } as const;
const CAPTIONS_HINT =
    "Readings show pronunciation above Chinese, Japanese and Korean captions. Caption changes apply when the bridge restarts.";

// The agent's speech captions, when the bridge reports them. Only the leaves
// the operator changed are sent; an accepted save becomes the new baseline.
function captionsSection(
    settings: SnapshotV2["settings"],
    save: Save<PatchV2>,
    track: Track,
    wrap: (title: string, body: HTMLElement, row: Row) => HTMLElement,
) {
    if (!settings.screen) return [];
    const saved = { ...settings.screen };
    const form = element("form");
    const shown = element("input");
    shown.type = "checkbox";
    shown.checked = saved.captions;
    const readings = element("select");
    for (const mode of readingModes) {
        const option = element("option", readingLabels[mode]);
        option.value = mode;
        readings.append(option);
    }
    readings.value = saved.caption_readings;
    const hint = element("p", CAPTIONS_HINT);
    hint.className = "settings-hint";
    form.append(
        field("Show captions", shown),
        field("Caption readings", readings),
        hint,
        actions(element("button", "Save captions")),
    );
    function edits(): ScreenPatch {
        const patch: ScreenPatch = {};
        if (shown.checked !== saved.captions) patch.captions = shown.checked;
        const mode = readingModes.find((mode) => mode === readings.value);
        if (mode && mode !== saved.caption_readings)
            patch.caption_readings = mode;
        return patch;
    }
    async function submit() {
        const patch = edits();
        const accepted = await save(
            Object.keys(patch).length ? { screen: patch } : {},
        );
        if (accepted) Object.assign(saved, patch);
        return accepted;
    }
    form.addEventListener("submit", (event) => {
        event.preventDefault();
        void submit();
    });
    track({ dirty: () => Object.keys(edits()).length > 0, save: submit });
    return [
        wrap("Captions", form, {
            hint: "Subtitles of what the assistant says.",
            value: () =>
                saved.captions
                    ? `On · readings ${readingLabels[saved.caption_readings].toLowerCase()}`
                    : "Off",
        }),
    ];
}

type ScreenPatch = NonNullable<PatchV2["screen"]>;
const CLOCK_HINT =
    "Turn the clock and date off for recordings. The screen changes at once.";

// The clock and date, shown on every screen unless the operator turned them
// off. The bridge applies a save at once, with no restart.
function clockSection(
    settings: SnapshotV2["settings"],
    save: Save<PatchV2>,
    track: Track,
    wrap: (title: string, body: HTMLElement, row: Row) => HTMLElement,
) {
    if (!settings.screen) return [];
    const saved = { ...settings.screen };
    const form = element("form");
    const shown = element("input");
    shown.type = "checkbox";
    shown.checked = saved.clock;
    const hint = element("p", CLOCK_HINT);
    hint.className = "settings-hint";
    form.append(
        field("Show clock and date", shown),
        hint,
        actions(element("button", "Save clock")),
    );
    const edits = (): ScreenPatch =>
        shown.checked === saved.clock ? {} : { clock: shown.checked };
    async function submit() {
        const patch = edits();
        const accepted = await save(
            Object.keys(patch).length ? { screen: patch } : {},
        );
        if (accepted) Object.assign(saved, patch);
        return accepted;
    }
    form.addEventListener("submit", (event) => {
        event.preventDefault();
        void submit();
    });
    track({ dirty: () => Object.keys(edits()).length > 0, save: submit });
    return [
        wrap("Clock and date", form, {
            hint: "The time and date on the screen.",
            value: () => (saved.clock ? "Shown" : "Hidden"),
        }),
    ];
}

// The screen's own options: captions, then the clock.
export function screenSections(
    ...section: Parameters<typeof captionsSection>
): HTMLElement[] {
    return [...captionsSection(...section), ...clockSection(...section)];
}
