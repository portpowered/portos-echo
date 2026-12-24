import { eagernesses, efforts, protocols } from "../api-v2";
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
import { liveVoices, voiceTitle } from "./live-voices";

type Protocol = (typeof protocols)[number];
const protocolLabels = {
    live: "GPT-Live",
    realtime: "Realtime",
    live_api: "GPT-Live 1.2",
} as const;
const protocolHints = {
    live: "GPT-Live speaks in your ChatGPT voice. Changing it here changes it in ChatGPT everywhere.",
    realtime:
        "Realtime speaks in the voice picked here and can look at camera pictures.",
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
const eagernessLabels = {
    low: "Low: gives you more time",
    medium: "Medium",
    high: "High: may cut into a pause",
} as const;
const VIDEO_HINT =
    "Live video from the camera while you talk. OpenAI charges about $0.07 a minute with video, $0.05 without.";
// The voice models an account can start: GPT-Live comes with a ChatGPT
// sign-in, GPT-Live 1.2 with an OpenAI API key, and Realtime with either.
const offered = {
    chatgpt: ["live", "realtime"],
    key: ["live_api", "realtime"],
} as const satisfies Record<string, readonly Protocol[]>;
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

function choice(value: string, label: string) {
    const option = element("option", label);
    option.value = value;
    return option;
}
function note(text: string) {
    const line = element("p", text);
    line.className = "settings-hint";
    return line;
}
function group(...rows: HTMLElement[]) {
    const fieldset = element("fieldset");
    fieldset.className = "settings-group";
    fieldset.append(...rows);
    return fieldset;
}

// The ChatGPT section's Voice part: the voice model and the one voice it
// speaks in. GPT-Live speaks in the ChatGPT account's voice, so the list holds
// the account's voices and a pick writes the account (owner, 2026-12-04).
// Realtime speaks in its own voice from the Realtime API's list, with its
// model, thinking effort and camera vision. GPT-Live 1.2 speaks in one of the
// Live API's voices, with how quickly it answers and live camera video. Each
// model keeps its own pick while the operator switches between them; only
// changed leaves are sent. `accountRead` calls back whenever the account is read,
// with whether an API key pays, since that decides the models on offer.
export function voiceForm(
    snapshot: SnapshotV2,
    save: Save<PatchV2>,
    track: Track,
    accountRead: (read: (apiKey: boolean) => void) => void,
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
    const voice = element("select");
    // A disabled fieldset keeps its controls disabled even after Settings
    // re-enables every input when a request ends.
    const voiceGroup = group(field("Voice", voice));
    const hint = note("");
    const model = element("input");
    model.value = saved.realtime_model;
    const effort = element("select");
    effort.append(...efforts.map((name) => choice(name, effortLabels[name])));
    effort.value = saved.realtime_effort;
    const eagerness = element("select");
    eagerness.append(
        ...eagernesses.map((name) => choice(name, eagernessLabels[name])),
    );
    eagerness.value = saved.speech_eagerness;
    const vision = element("input");
    vision.type = "checkbox";
    vision.checked = saved.vision_stream;
    const videoHint = note(VIDEO_HINT);
    const realtime = group(
        field("Realtime model", model),
        field("Thinking effort", effort),
        note(EFFORT_HINT),
    );
    const liveApi = group(field("How quickly it answers", eagerness));
    const camera = group(field("Camera vision", vision), videoHint);
    form.append(
        field("Voice model", protocol),
        voiceGroup,
        hint,
        realtime,
        liveApi,
        camera,
        note(APPLY_HINT),
        actions(element("button", "Save voice")),
    );
    let shown: Protocol = saved.protocol;
    function chosen(): Protocol {
        return protocols.find((name) => name === protocol.value) ?? shown;
    }
    // A saved model the account cannot start stays shown.
    function offer(apiKey: boolean) {
        const picked = chosen();
        const names: readonly Protocol[] = offered[apiKey ? "key" : "chatgpt"];
        protocol.replaceChildren(
            ...protocols
                .filter(
                    (name) =>
                        names.includes(name) ||
                        name === saved.protocol ||
                        name === picked,
                )
                .map((name) => choice(name, protocolLabels[name])),
        );
        protocol.value = picked;
    }
    function choices(name: Protocol): HTMLElement[] {
        if (name === "live")
            return readable
                ? account.voices.map((voice) =>
                      choice(voice, voiceTitle(voice)),
                  )
                : [choice(UNAVAILABLE, "Unavailable")];
        const known: readonly string[] =
            name === "realtime"
                ? realtimeVoices
                : liveVoices.flatMap(([, voices]) => voices);
        const picked =
            name === "realtime" ? saved.realtime_voice : saved.live_voice;
        const other = known.includes(picked)
            ? []
            : [choice(picked, voiceTitle(picked))];
        if (name === "realtime")
            return [
                ...realtimeVoices.map((voice) =>
                    choice(voice, voiceTitle(voice)),
                ),
                ...other,
            ];
        return [
            ...liveVoices.map(([label, voices]) => {
                const language = element("optgroup");
                language.label = label;
                language.append(
                    ...voices.map((voice) => choice(voice, voiceTitle(voice))),
                );
                return language;
            }),
            ...other,
        ];
    }
    function sync() {
        picks[shown] = voice.value || picks[shown];
        shown = chosen();
        voice.replaceChildren(...choices(shown));
        voice.value = picks[shown];
        const unreadable = shown === "live" && !readable;
        voiceGroup.disabled = unreadable;
        hint.textContent = unreadable ? UNREADABLE_HINT : protocolHints[shown];
        realtime.disabled = realtime.hidden = shown !== "realtime";
        liveApi.disabled = liveApi.hidden = shown !== "live_api";
        camera.disabled = camera.hidden = shown === "live";
        videoHint.hidden = shown !== "live_api";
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
        if (name === "live_api") {
            if (voice.value !== saved.live_voice)
                (patch.live ??= {}).live_voice = voice.value;
            const quick = eagernesses.find((name) => name === eagerness.value);
            if (quick && quick !== saved.speech_eagerness)
                (patch.live ??= {}).speech_eagerness = quick;
        } else {
            if (model.value !== saved.realtime_model)
                (patch.live ??= {}).realtime_model = model.value;
            if (voice.value !== saved.realtime_voice)
                (patch.live ??= {}).realtime_voice = voice.value;
            const picked = efforts.find((name) => name === effort.value);
            if (picked && picked !== saved.realtime_effort)
                (patch.live ??= {}).realtime_effort = picked;
        }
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
    accountRead(offer);
    offer(false);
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
    accountRead: (read: (apiKey: boolean) => void) => void,
) {
    const { live, codex, voice } = data.settings;
    const form = voiceForm(data, save, track, accountRead);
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
                          `${protocolLabels[live.protocol]} · ${voiceName() === UNAVAILABLE ? "Unavailable" : voiceTitle(voiceName())}`,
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
