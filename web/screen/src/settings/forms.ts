import type { PatchV2, Snapshot, SnapshotV2 } from "./api";
import { stepper } from "./stepper";

// The largest cap the bridge can store (a TOML integer).
const CAP_MAX = 9223372036854775807n;
let fields = 0;

export function element<K extends keyof HTMLElementTagNameMap>(
    tag: K,
    value = "",
): HTMLElementTagNameMap[K] {
    const node = document.createElement(tag);
    node.textContent = value;
    return node;
}
// A row's current value, read again whenever Settings may have changed it.
const values = new WeakMap<HTMLElement, () => string>();
export type Row = { hint?: string; value?: () => string };

// A collapsed row, games' way: its title, its current value at the right and
// a one-line description, so a tab reads without opening anything. A tap
// opens the row's controls in place.
export function rowSummary(title: string, { hint, value }: Row = {}) {
    const summary = element("summary");
    const name = element("span", title);
    name.className = "settings-summary-title";
    summary.append(name);
    if (value) {
        const shown = element("span", value());
        shown.className = "settings-summary-value";
        values.set(shown, value);
        summary.append(shown);
    }
    if (hint) {
        const line = element("span", hint);
        line.className = "settings-summary-hint";
        summary.append(line);
    }
    return summary;
}
export function refreshSummaries(root: ParentNode) {
    for (const shown of root.querySelectorAll<HTMLElement>(
        ".settings-summary-value",
    )) {
        const value = values.get(shown);
        if (value) shown.textContent = value();
    }
}
export function settingsSection(
    title: string,
    body: HTMLElement,
    row: Row = {},
) {
    const section = element("details");
    section.className = "settings-section";
    section.append(rowSummary(title, row), body);
    return section;
}

// What leaving Settings asks of a section: whether it holds edits that were
// never saved, and its own save, true once the bridge accepted it.
export type Section = { dirty: () => boolean; save: () => Promise<boolean> };
export type Track = (section: Section) => void;
export type Save<T> = (value: T) => Promise<boolean>;

// A section's action row: its save button on the column's right edge, any
// secondary action to its left.
export function actions(...buttons: HTMLElement[]) {
    const row = element("div");
    row.className = "settings-actions";
    row.append(...buttons);
    return row;
}
// One row: the label at the left and its control at the right. `control` may
// wrap `target` (a stepper); the label always names `target` alone.
export function field(
    label: string,
    control: HTMLElement,
    target: HTMLElement = control,
): HTMLDivElement {
    const row = element("div");
    row.className = "settings-row";
    const name = element("label", label);
    target.id = `settings-field-${++fields}`;
    name.htmlFor = target.id;
    row.append(name, control);
    return row;
}
export function number(
    label: string,
    value: number,
    min: number,
    max: number,
    fast: bigint,
) {
    const input = element("input");
    Object.assign(input, {
        type: "number",
        value: String(value),
        min: String(min),
        max: String(max),
        step: "1",
        required: true,
    });
    return {
        input,
        label: field(
            label,
            stepper(input, BigInt(min), BigInt(max), fast),
            input,
        ),
    };
}

// The ChatGPT account's voice (owner, 2026-12-04): the bridge reads it and
// its choices, and writes the account only when a pick here is saved. While
// it cannot be read (signed out, `api_key` mode, an error) the bridge reports
// `default` alone and the row says so instead of offering a choice.
const VOICE_HINT =
    "This is your ChatGPT voice. Changing it here changes it in ChatGPT everywhere.";
// Inert text, not a live region: the panel's status line is the only one.
function unavailable() {
    const text = element("output", "Unavailable");
    text.setAttribute("role", "none");
    return text;
}
function voiceRow(snapshot: Snapshot | SnapshotV2) {
    const current = snapshot.settings.codex.voice;
    const hint = element("p", VOICE_HINT);
    hint.className = "settings-hint";
    if (current === "default" && snapshot.allowed_voices.length === 1)
        return {
            rows: [field("ChatGPT voice", unavailable()), hint],
            picked: () => current,
        };
    const voice = element("select");
    for (const name of snapshot.allowed_voices) {
        const option = element(
            "option",
            name.charAt(0).toUpperCase() + name.slice(1),
        );
        option.value = name;
        voice.append(option);
    }
    voice.value = current;
    return {
        rows: [field("ChatGPT voice", voice), hint],
        picked: () => voice.value,
    };
}

export function settingsForm(
    snapshot: Snapshot | SnapshotV2,
    save: Save<PatchV2>,
    track: Track,
    // The voice has its own row in Voice & Assistant (the Voice form).
    voiceElsewhere = false,
) {
    const form = element("form");
    form.setAttribute("aria-label", "Conversation");
    const values = snapshot.settings;
    const enabled = element("input");
    enabled.type = "checkbox";
    enabled.checked = values.voice.session_listen_enabled;
    const seconds = number(
        "Follow-up window (seconds)",
        values.voice.session_listen_seconds,
        3,
        300,
        10n,
    );
    const cap = element("input");
    Object.assign(cap, {
        type: "text",
        inputMode: "numeric",
        pattern: "0|[1-9][0-9]{0,18}",
        required: true,
        value: values.agent.daily_request_cap,
    });
    const voice = voiceElsewhere ? null : voiceRow(snapshot);
    const legacyCap =
        snapshot.version === 1 ? snapshot.settings.agent.max_tool_calls : null;
    const tools =
        legacyCap === null
            ? null
            : number("Tool calls per task", legacyCap, 1, 32, 1n);
    form.append(
        field("Follow-up listening", enabled),
        seconds.label,
        ...(voice?.rows ?? []),
        field("Daily request cap", stepper(cap, 0n, CAP_MAX, 10n), cap),
        ...(tools ? [tools.label] : []),
        element(
            "p",
            "Settings apply after the current reply finishes. Prompt edits apply to the next conversation.",
        ),
        actions(element("button", "Save conversation")),
    );
    function edits() {
        const patch: PatchV2 = {};
        if (enabled.checked !== values.voice.session_listen_enabled)
            (patch.voice ??= {}).session_listen_enabled = enabled.checked;
        if (seconds.input.valueAsNumber !== values.voice.session_listen_seconds)
            (patch.voice ??= {}).session_listen_seconds =
                seconds.input.valueAsNumber;
        if (voice && voice.picked() !== values.codex.voice)
            patch.codex = { voice: voice.picked() };
        if (cap.value !== values.agent.daily_request_cap)
            (patch.agent ??= {}).daily_request_cap = cap.value;
        // Read the saved cap now: an accepted save has already updated it.
        if (
            tools &&
            snapshot.version === 1 &&
            tools.input.valueAsNumber !== snapshot.settings.agent.max_tool_calls
        )
            (patch.agent ??= {}).max_tool_calls = tools.input.valueAsNumber;
        return patch;
    }
    form.addEventListener("submit", (event) => {
        event.preventDefault();
        void save(edits());
    });
    track({
        dirty: () => Object.keys(edits()).length > 0,
        save: async () => form.reportValidity() && save(edits()),
    });
    return form;
}

export function promptForm(
    kind: "voice" | "runner",
    text: string,
    save: Save<string>,
    track: Track,
) {
    const form = element("form");
    const input = element("textarea");
    input.value = text;
    input.required = true;
    input.rows = 6;
    input.spellcheck = false;
    const prompt = field(`${kind}.md`, input);
    prompt.classList.add("settings-row-wide");
    form.append(prompt, actions(element("button", `Save ${kind}.md`)));
    let loaded = text;
    async function submit() {
        if (
            !input.value.trim() ||
            new TextEncoder().encode(input.value).length > 32768
        ) {
            input.setCustomValidity("Use nonblank text of at most 32 KiB.");
            input.reportValidity();
            return false;
        }
        const value = input.value;
        const saved = await save(value);
        if (saved) loaded = value;
        return saved;
    }
    form.addEventListener("submit", (event) => {
        event.preventDefault();
        void submit();
    });
    track({ dirty: () => input.value !== loaded, save: submit });
    input.addEventListener("input", () => input.setCustomValidity(""));
    return form;
}
