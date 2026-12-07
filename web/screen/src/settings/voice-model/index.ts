import { protocols } from "../api-v2";
import { actions, element, field } from "../forms";
import type { Save, Track } from "../forms";
import type { PatchV2, SnapshotV2 } from "../api";

type LivePatch = NonNullable<PatchV2["live"]>;
const protocolLabels = { live: "GPT-Live", realtime: "Realtime" } as const;
const protocolHints = {
    live: "Uses your ChatGPT account's voice. Model, voice and camera vision need Realtime.",
    realtime: "Needed for camera vision. Speaks in the Realtime voice below.",
} as const;
const APPLY_HINT =
    "Changes apply when the bridge restarts, after the current conversation.";

// The call's voice model: GPT-Live or the Realtime API. The Realtime model,
// voice and camera vision apply only to Realtime, so GPT-Live disables them;
// the bridge never streams the camera on a GPT-Live call. Only the leaves the
// operator changed are sent; an accepted save becomes the new baseline.
export function voiceModelSection(
    settings: SnapshotV2["settings"],
    save: Save<PatchV2>,
    track: Track,
    wrap: (title: string, body: HTMLElement) => HTMLElement,
) {
    if (!settings.live) return [];
    const saved = { ...settings.live };
    const form = element("form");
    const protocol = element("select");
    for (const name of protocols) {
        const option = element("option", protocolLabels[name]);
        option.value = name;
        protocol.append(option);
    }
    protocol.value = saved.protocol;
    const hint = element("p");
    hint.className = "settings-hint";
    const model = element("input");
    model.value = saved.realtime_model;
    const voice = element("input");
    voice.value = saved.realtime_voice;
    const vision = element("input");
    vision.type = "checkbox";
    vision.checked = saved.vision_stream;
    // A disabled fieldset keeps its controls disabled even after Settings
    // re-enables every input when a request ends.
    const realtime = element("fieldset");
    realtime.className = "settings-realtime";
    realtime.append(
        field("Realtime model", model),
        field("Realtime voice", voice),
        field("Camera vision", vision),
    );
    const applies = element("p", APPLY_HINT);
    applies.className = "settings-hint";
    form.append(
        field("Voice model", protocol),
        hint,
        realtime,
        applies,
        actions(element("button", "Save voice model")),
    );
    function chosen() {
        return protocols.find((name) => name === protocol.value);
    }
    function sync() {
        const name = chosen() ?? saved.protocol;
        hint.textContent = protocolHints[name];
        realtime.disabled = name !== "realtime";
    }
    function edits(): LivePatch {
        const patch: LivePatch = {};
        const name = chosen();
        if (name && name !== saved.protocol) patch.protocol = name;
        if (name !== "realtime") return patch;
        if (model.value !== saved.realtime_model)
            patch.realtime_model = model.value;
        if (voice.value !== saved.realtime_voice)
            patch.realtime_voice = voice.value;
        if (vision.checked !== saved.vision_stream)
            patch.vision_stream = vision.checked;
        return patch;
    }
    async function submit() {
        const patch = edits();
        const accepted = await save(
            Object.keys(patch).length ? { live: patch } : {},
        );
        if (accepted) Object.assign(saved, patch);
        return accepted;
    }
    protocol.addEventListener("change", sync);
    form.addEventListener("submit", (event) => {
        event.preventDefault();
        void submit();
    });
    track({ dirty: () => Object.keys(edits()).length > 0, save: submit });
    sync();
    return [wrap("Voice model", form)];
}
