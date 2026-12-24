import { efforts, protocols } from "../api-v2";
import {
    actions,
    element,
    field,
    settingsForm,
    settingsSection,
} from "../forms";
import { tasksForm } from "../forms-v2";
import type { Save, Track } from "../forms";
import type { PatchV2, SnapshotV2 } from "../api";

type Protocol = (typeof protocols)[number];
const protocolLabels = {
    live: "GPT-Live",
    realtime: "Realtime",
    live_api: "GPT-Live 1.2",
} as const;
const protocolHints = {
    live: "GPT-Live speaks in your ChatGPT voice. Changing it here changes it in ChatGPT everywhere.",
    realtime:
        "Realtime speaks in the voice picked here and is needed for camera vision.",
    live_api:
        "GPT-Live 1.2 speaks in its own voice on this Echo, on the OpenAI key.",
} as const;
const UNREADABLE_HINT =
    "Your ChatGPT voice can't be read right now. Sign in to ChatGPT, then open Settings again.";
const effortLabels = {
    minimal: "Minimal",
    low: "Low",
    medium: "Medium",
    high: "High",
    xhigh: "Extra high",
} as const;
const EFFORT_HINT =
    "Lower is quicker to answer; higher thinks longer before it speaks.";
const APPLY_HINT =
    "A new voice model applies when the bridge restarts, after the current conversation.";
// The bridge reports this alone while the ChatGPT account's voice is unreadable.
const UNAVAILABLE = "default";
// The Realtime API's voices. The app server checks the pick, so a voice saved
// before this list changed stays offered.
export const realtimeVoices = [
    "alloy",
    "ash",
    "ballad",
    "cedar",
    "coral",
    "echo",
    "marin",
    "sage",
    "shimmer",
    "verse",
] as const;

function title(name: string) {
    return name.charAt(0).toUpperCase() + name.slice(1);
}

// The ChatGPT section's Voice part: the voice model and the one voice it
// speaks in. GPT-Live speaks in the ChatGPT account's voice, so the list holds
// the account's voices and a pick writes the account (owner, 2026-12-04).
// Realtime speaks in its own voice from the Realtime API's list, with its
// model, thinking effort and camera vision. Each model keeps its own pick while the operator
// switches between them; only changed leaves are sent.
export function voiceForm(
    snapshot: SnapshotV2,
    save: Save<PatchV2>,
    track: Track,
) {
    const live = snapshot.settings.live;
    if (!live) return null;
    const saved = { ...live };
    const account = {
        voice: snapshot.settings.codex.voice,
        voices: snapshot.allowed_voices,
    };
    const readable = !(
        account.voice === UNAVAILABLE && account.voices.length <= 1
    );
    const picks: Record<Protocol, string> = {
        live: account.voice,
        realtime: saved.realtime_voice,
        live_api: saved.live_voice,
    };
    const form = element("form");
    form.setAttribute("aria-label", "Voice");
    const protocol = element("select");
    for (const name of protocols) {
        if (name === "live_api" && saved.protocol !== name) continue;
        const option = element("option", protocolLabels[name]);
        option.value = name;
        protocol.append(option);
    }
    protocol.value = saved.protocol;
    const voice = element("select");
    // A disabled fieldset keeps its controls disabled even after Settings
    // re-enables every input when a request ends.
    const voiceGroup = element("fieldset");
    voiceGroup.className = "settings-group";
    voiceGroup.append(field("Voice", voice));
    const hint = element("p");
    hint.className = "settings-hint";
    const model = element("input");
    model.value = saved.realtime_model;
    const effort = element("select");
    for (const name of efforts) {
        const option = element("option", effortLabels[name]);
        option.value = name;
        effort.append(option);
    }
    effort.value = saved.realtime_effort;
    const effortHint = element("p", EFFORT_HINT);
    effortHint.className = "settings-hint";
    const vision = element("input");
    vision.type = "checkbox";
    vision.checked = saved.vision_stream;
    const realtime = element("fieldset");
    realtime.className = "settings-group";
    realtime.append(
        field("Realtime model", model),
        field("Thinking effort", effort),
        effortHint,
        field("Camera vision", vision),
    );
    const applies = element("p", APPLY_HINT);
    applies.className = "settings-hint";
    form.append(
        field("Voice model", protocol),
        voiceGroup,
        hint,
        realtime,
        applies,
        actions(element("button", "Save voice")),
    );
    let shown: Protocol = saved.protocol;
    function chosen(): Protocol {
        return protocols.find((name) => name === protocol.value) ?? shown;
    }
    function choices(name: Protocol) {
        if (name === "live") return readable ? account.voices : [UNAVAILABLE];
        if (name === "live_api") return [saved.live_voice];
        const names: string[] = [...realtimeVoices];
        if (!names.includes(saved.realtime_voice))
            names.push(saved.realtime_voice);
        return names;
    }
    function sync() {
        picks[shown] = voice.value || picks[shown];
        shown = chosen();
        voice.replaceChildren(
            ...choices(shown).map((name) => {
                const option = element(
                    "option",
                    name === UNAVAILABLE ? "Unavailable" : title(name),
                );
                option.value = name;
                return option;
            }),
        );
        voice.value = picks[shown];
        const unreadable = shown === "live" && !readable;
        voiceGroup.disabled = unreadable;
        hint.textContent = unreadable ? UNREADABLE_HINT : protocolHints[shown];
        realtime.disabled = realtime.hidden = shown !== "realtime";
    }
    function edits(): PatchV2 {
        const patch: PatchV2 = {};
        const name = chosen();
        if (name !== saved.protocol) (patch.live ??= {}).protocol = name;
        if (name === "live") {
            if (readable && voice.value !== account.voice)
                patch.codex = { voice: voice.value };
            return patch;
        }
        if (name === "live_api") return patch;
        if (model.value !== saved.realtime_model)
            (patch.live ??= {}).realtime_model = model.value;
        if (voice.value !== saved.realtime_voice)
            (patch.live ??= {}).realtime_voice = voice.value;
        const picked = efforts.find((name) => name === effort.value);
        if (picked && picked !== saved.realtime_effort)
            (patch.live ??= {}).realtime_effort = picked;
        if (vision.checked !== saved.vision_stream)
            (patch.live ??= {}).vision_stream = vision.checked;
        return patch;
    }
    async function submit() {
        const patch = edits();
        const accepted = await save(patch);
        if (accepted) {
            Object.assign(saved, patch.live);
            if (patch.codex?.voice) account.voice = patch.codex.voice;
        }
        return accepted;
    }
    protocol.addEventListener("change", sync);
    form.addEventListener("submit", (event) => {
        event.preventDefault();
        void submit();
    });
    track({ dirty: () => Object.keys(edits()).length > 0, save: submit });
    sync();
    return form;
}

// Voice & Assistant: how the assistant sounds (the voice model and its
// voice), how a conversation runs, and what it may do beyond talking. Without
// a `live` value the voice stays a row of the Conversation form.
export function assistantSections(
    data: SnapshotV2,
    save: Save<PatchV2>,
    track: Track,
) {
    const { live, codex, voice } = data.settings;
    const form = voiceForm(data, save, track);
    const voiceName = () =>
        live?.protocol === "realtime"
            ? live.realtime_voice
            : live?.protocol === "live_api"
              ? live.live_voice
              : codex.voice;
    return [
        ...(form && live
            ? [
                  settingsSection("Voice", form, {
                      hint: "The voice model and the voice the assistant speaks in.",
                      value: () =>
                          `${protocolLabels[live.protocol]} · ${voiceName() === UNAVAILABLE ? "Unavailable" : title(voiceName())}`,
                  }),
              ]
            : []),
        settingsSection(
            "Conversation",
            settingsForm(data, save, track, !!form),
            {
                hint: "How long it keeps listening, and its daily request cap.",
                value: () =>
                    voice.session_listen_enabled
                        ? `Follow-up ${voice.session_listen_seconds} s`
                        : "Follow-up off",
            },
        ),
        settingsSection(
            "Tasks and search",
            tasksForm(data.settings, save, track),
            {
                hint: "Web search and the model that takes longer tasks.",
                value: () => `Web search ${codex.web_search}`,
            },
        ),
    ];
}
