import {
    decodeSaved,
    request,
    settingsUrl,
    type PatchV2,
    type Snapshot,
    type SnapshotV2,
} from "./api";
import {
    element,
    promptForm,
    settingsForm,
    settingsSection,
    type Section,
} from "./forms";
import { leavePrompt } from "./guard/leave";
import { mountKeyboard } from "./keyboard";
import type { UiState } from "../model";
import { packControls } from "./packs";
import {
    endpointMessages,
    loadSettings,
    restartWarning,
    saveSettingsV2,
} from "./api-v2";
import { openAIOptions, portosForm, screenSections } from "./forms-v2";
import { voiceForm } from "./voice-model";
import { mountPortos, portosEndpointForm } from "./accounts/portos";
import { mountOpenAI } from "./accounts/openai";
import { accountRow } from "./accounts/account-buttons";
import { museForm } from "./muse/form";
import { mountWifi, wifiExchange } from "./wifi/read";
import { watchWifi } from "./wifi/offline";

const REPUBLISHED = "Relink requested. Return to the screen for instructions.";
const LINK_FROM_PC =
    "Link it from the PC with echo-bridge link. Linking on this screen is coming.";
const RESULT_MS = 4000;
// What Relink can honestly promise: it never starts a sign-in from this page.
const RELINK_RESULT: Record<Snapshot["link_status"], string> = {
    unconfigured: `Port OS is not linked yet. ${LINK_FROM_PC}`,
    link_required: `Port OS needs linking again. ${LINK_FROM_PC}`,
    linked: "Port OS is already linked. Nothing changed.",
};

// Navigation never constructs a ScreenFrame or emits a UiAction. The existing
// presentation continues to accept authoritative SSE updates behind this view.
export function mountSettings(
    root: HTMLElement,
    content: HTMLElement,
    diagnostic: HTMLElement,
    actions: string,
    relink: (signal: AbortSignal) => Promise<void>,
) {
    const gear = element("button", "⚙");
    gear.type = "button";
    gear.className = "corner-control";
    gear.setAttribute("aria-label", "Settings");
    gear.setAttribute("aria-expanded", "false");
    const panel = element("section");
    panel.className = "settings-panel";
    panel.hidden = true;
    panel.setAttribute("aria-label", "Settings");
    // Back is the gear's twin: the same corner control, so opening and
    // closing Settings feels like one toggle. The title sits at the left.
    const back = element("button", "✕");
    back.type = "button";
    back.className = "corner-control";
    back.setAttribute("aria-label", "Back");
    const header = element("div");
    header.className = "settings-header";
    header.append(element("h1", "Settings"), back);
    const status = element("p");
    status.setAttribute("role", "status");
    const muted = element("p", "Microphone muted");
    muted.hidden = true;
    const fields = element("div");
    fields.className = "settings-fields";
    panel.append(header, muted, status, fields);
    root.append(gear, panel);
    const keyboard = mountKeyboard(panel, fields);
    const exchangeWifi = document.querySelector(
        'meta[name="echo-wifi"][content="v1"]',
    )
        ? wifiExchange(actions)
        : undefined;
    let wifi: ReturnType<typeof mountWifi> | undefined;
    let packView = new AbortController();
    // Set by Relink until the bridge answers with its relink error frame.
    let relinkAsked = false;
    let relinkShown = false;
    let pending: AbortController | undefined;
    let timeout: ReturnType<typeof setTimeout> | undefined;
    let disposed = false;
    let portos: ReturnType<typeof mountPortos> | undefined;
    let openai: ReturnType<typeof mountOpenAI> | undefined;
    let muse: ReturnType<typeof museForm> | undefined;
    let fading: ReturnType<typeof setTimeout> | undefined;
    // The sections of this load; each knows its unsaved edits and its save.
    const sections: Section[] = [];
    const track = (section: Section) => void sections.push(section);
    let leaving = false;
    const question = leavePrompt({
        save: () => void saveAndClose(),
        discard: close,
        cancel: () => back.focus(),
    });
    panel.append(question.element);

    // Every status write goes through here, so a new message, close and
    // dispose all cancel the pending clear of a transient result.
    function show(message: string, transient = false) {
        clearTimeout(fading);
        fading = undefined;
        status.textContent = message;
        if (transient && message)
            fading = setTimeout(() => {
                fading = undefined;
                status.textContent = "";
            }, RESULT_MS);
    }
    function settle() {
        if (fading !== undefined) show("");
    }

    function close() {
        panel.hidden = true;
        root.classList.remove("settings-open");
        keyboard.close();
        relinkAsked = false;
        content.hidden = diagnostic.hidden = false;
        gear.hidden = false;
        gear.setAttribute("aria-expanded", "false");
        pending?.abort();
        packView.abort();
        wifi?.stop();
        wifi = undefined;
        portos?.stop();
        portos = undefined;
        openai?.stop();
        openai = undefined;
        muse?.forget();
        muse = undefined;
        pending = undefined;
        clearTimeout(timeout);
        settle();
        gear.focus();
    }
    // Back and Escape: closes at once unless a section holds unsaved edits.
    function leave() {
        if (leaving || question.open) return;
        if (!sections.some((section) => section.dirty())) return close();
        keyboard.close();
        question.ask();
    }
    // Each edited section saves through its own request, in order. A refused
    // save stops here: Settings stays open with that save's error shown.
    async function saveAndClose() {
        back.focus();
        if (pending) {
            show("Another request is still running. Try again when it ends.");
            return;
        }
        leaving = true;
        try {
            for (const section of sections.filter((item) => item.dirty()))
                if (!(await section.save())) return;
        } finally {
            leaving = false;
        }
        if (!disposed && !panel.hidden) close();
    }
    function busy(value: boolean) {
        fields.setAttribute("aria-busy", String(value));
        for (const control of fields.querySelectorAll<
            | HTMLInputElement
            | HTMLButtonElement
            | HTMLSelectElement
            | HTMLTextAreaElement
        >("input,button,select,textarea"))
            control.disabled = value;
        if (!value) muse?.sync();
    }
    // A successful result is transient unless `keep` says it is information
    // the owner still needs (a pending restart); errors always stay. Resolves
    // true only when the work ran to its end.
    async function perform(
        work: (signal: AbortSignal) => Promise<string>,
        message = "Loading…",
        keep = false,
    ) {
        if (pending || disposed || panel.hidden) return false;
        const controller = new AbortController();
        const focused = document.activeElement;
        pending = controller;
        busy(true);
        show(message);
        timeout = setTimeout(() => controller.abort(), 10000);
        try {
            const message = await work(controller.signal);
            if (!controller.signal.aborted && !disposed) show(message, !keep);
            return !controller.signal.aborted;
        } catch (error) {
            if (!panel.hidden && !disposed && pending === controller)
                show(
                    controller.signal.aborted || !(error instanceof Error)
                        ? "Request could not be confirmed. Reopen Settings to check before saving again."
                        : error.message,
                );
            return false;
        } finally {
            if (pending === controller) {
                clearTimeout(timeout);
                pending = undefined;
                busy(false);
                // An open question keeps the focus on its answers.
                const restore =
                    !disposed &&
                    !panel.hidden &&
                    !question.open &&
                    focused instanceof HTMLElement;
                if (restore && focused.isConnected) focused.focus();
                else if (restore)
                    fields
                        .querySelector<HTMLButtonElement>(
                            ".settings-packs > button",
                        )
                        ?.focus();
            }
        }
    }
    function save(suffix: string, body: unknown, accepted: () => void) {
        return perform(async (signal) => {
            const restarting = decodeSaved(
                await request(settingsUrl(actions, suffix), signal, body),
            );
            if (signal.aborted) return "";
            accepted();
            return restarting
                ? "Saved. The bridge will restart after the current reply finishes."
                : "Saved. Changes apply to the next conversation.";
        }, "Saving…");
    }
    function render(data: Snapshot | SnapshotV2) {
        if (data.version === 1) renderV1(data);
        else renderV2(data);
        for (const warning of data.warnings) {
            if (data.version === 1 || !endpointMessages.has(warning))
                fields.append(element("p", warning));
        }
    }
    function renderShared(data: Snapshot | SnapshotV2) {
        for (const kind of ["voice", "runner"] as const)
            fields.append(
                promptForm(
                    kind,
                    data.prompts[kind],
                    (text) =>
                        save(`/prompts/${kind}`, { version: 1, text }, () => {
                            data.prompts[kind] = text;
                        }),
                    track,
                ),
            );
    }
    function renderV2(data: SnapshotV2) {
        const permissions = portosForm(data.portos, saveV2, track);
        async function saveV2(patch: PatchV2) {
            if (!Object.keys(patch).length) {
                show("No settings changed", true);
                return false;
            }
            if (patch.portos?.scopes?.length === 0) {
                show("Select at least one requested scope.");
                return false;
            }
            return perform(async (signal) => {
                const restarting = decodeSaved(
                    await saveSettingsV2(actions, signal, patch),
                    2,
                );
                if (signal.aborted) return "";
                if (patch.voice)
                    Object.assign(data.settings.voice, patch.voice);
                if (patch.codex)
                    Object.assign(data.settings.codex, patch.codex);
                if (patch.agent)
                    Object.assign(data.settings.agent, patch.agent);
                if (patch.home && data.settings.home) {
                    const groups = data.settings.home.agent_tools;
                    groups.splice(0, groups.length, ...patch.home.agent_tools);
                }
                if (patch.portos && data.portos.server) {
                    if (patch.portos.scopes)
                        data.portos.server.requested_scopes.splice(
                            0,
                            data.portos.server.requested_scopes.length,
                            ...patch.portos.scopes,
                        );
                    if (patch.portos.allow_tools)
                        data.portos.server.allow_tools.splice(
                            0,
                            data.portos.server.allow_tools.length,
                            ...patch.portos.allow_tools,
                        );
                }
                const endpointChanged =
                    patch.portos?.endpoint_enabled !== undefined ||
                    patch.portos?.endpoint_name !== undefined;
                if (restarting || endpointChanged)
                    portos?.settingsSaved(
                        restarting,
                        !!patch.portos?.scopes,
                        endpointChanged,
                    );
                if (endpointChanged && !restarting)
                    return "Saved Port OS endpoint settings.";
                if (patch.screen?.clock !== undefined && !restarting)
                    return "Saved. The clock changes now.";
                return restarting
                    ? "Saved. The bridge will restart after the current reply finishes."
                    : "Saved. Changes apply to the next conversation.";
            }, "Saving…");
        }
        const accounts = element("section");
        accounts.className = "settings-accounts";
        accounts.setAttribute("aria-label", "Accounts");
        const openaiRow = accountRow("OpenAI (GPT Live)");
        const portosRow = accountRow("Port OS");
        accounts.append(
            element("h2", "Accounts"),
            openaiRow.section,
            portosRow.section,
        );
        openai = mountOpenAI(openaiRow, actions, perform);
        portos = mountPortos(
            portosRow,
            permissions,
            actions,
            data,
            perform,
            (message, transient) => {
                show(message, transient);
                void openai?.refresh();
            },
        );
        const endpoint = portosEndpointForm(data.portos, saveV2, track);
        if (endpoint) portosRow.section.append(endpoint);
        fields.append(
            accounts,
            presentation(),
            chatgptSection(data, saveV2),
            settingsSection("Port OS permissions", permissions),
            ...screenSections(data.settings, saveV2, track, settingsSection),
        );
        if (data.muse) {
            muse = museForm(data.muse, actions, (work, message, keep) => {
                keyboard.close();
                return perform(work, message, keep);
            });
            track(muse);
            fields.append(settingsSection("Muse", muse.form));
        }
        renderShared(data);
        fields.append(element("p", "Version: " + data.bridge_version));
    }
    function renderV1(data: Snapshot) {
        const form = settingsForm(
            data,
            async (patch) => {
                if (!Object.keys(patch).length) {
                    show("No settings changed", true);
                    return false;
                }
                return save("", { version: 1, settings: patch }, () => {
                    if (patch.voice)
                        Object.assign(data.settings.voice, patch.voice);
                    if (patch.codex)
                        Object.assign(data.settings.codex, patch.codex);
                    if (patch.agent)
                        Object.assign(data.settings.agent, patch.agent);
                });
            },
            track,
        );
        fields.append(form, presentation());
        renderShared(data);
        fields.append(
            element("h2", "Bridge"),
            element("p", `Port OS: ${data.link_status.replace(/_/g, " ")}`),
            element("p", `Version: ${data.bridge_version}`),
        );
        const link = element("button", "Relink");
        link.type = "button";
        link.addEventListener("click", () => {
            void perform(
                async (signal) => {
                    relinkAsked = true;
                    relinkShown = false;
                    await relink(signal);
                    return relinkShown
                        ? REPUBLISHED
                        : RELINK_RESULT[data.link_status];
                },
                undefined,
                true,
            );
        });
        fields.append(link);
    }
    // ChatGPT: its Voice part (voice model and voice) first, then the rest.
    function chatgptSection(
        data: SnapshotV2,
        saveV2: (patch: PatchV2) => Promise<boolean>,
    ) {
        const voice = voiceForm(data, saveV2, track);
        const form = settingsForm(data, saveV2, track, {
            ...openAIOptions(data.settings),
            voiceElsewhere: !!voice,
        });
        if (!voice) return settingsSection("ChatGPT", form);
        const body = element("section");
        body.append(voice, form);
        return settingsSection("ChatGPT", body);
    }
    function presentation() {
        return packControls(
            actions,
            perform,
            track,
            packView.signal,
            wifi ? () => wifi?.open(true) : undefined,
        );
    }
    function open(wifiOutage = false) {
        if (disposed || !panel.hidden) return;
        panel.hidden = false;
        root.classList.add("settings-open");
        keyboard.close();
        content.hidden = diagnostic.hidden = true;
        gear.hidden = true;
        gear.setAttribute("aria-expanded", "true");
        fields.replaceChildren();
        packView = new AbortController();
        if (exchangeWifi) {
            wifi = mountWifi(exchangeWifi);
            fields.append(wifi.element);
        }
        sections.length = 0;
        back.focus();
        if (wifiOutage) wifi?.open(true);
        void perform(
            async (signal) => {
                const data = await loadSettings(actions, signal);
                if (signal.aborted) return "";
                render(data);
                if (data.warnings.includes(restartWarning))
                    return restartWarning;
                return data.restart_pending
                    ? "Saved settings are waiting for a bridge restart."
                    : "";
            },
            undefined,
            true,
        );
    }
    const stopWatching = exchangeWifi
        ? watchWifi(exchangeWifi, () => {
              if (panel.hidden) open(true);
              else wifi?.open(false);
          })
        : undefined;
    gear.addEventListener("click", () => open());
    back.addEventListener("click", leave);
    panel.addEventListener("keydown", (event) => {
        if (event.key === "Escape") leave();
    });
    return {
        openWifi: () => open(true),
        dirty: () => !panel.hidden && sections.some((item) => item.dirty()),
        update(state: UiState) {
            muted.hidden = !(
                state.state === "muted" ||
                (state.state === "setup" && state.muted)
            );
            // The republished error confirms the relink request.
            if (relinkAsked && state.state === "error" && state.relink) {
                relinkAsked = false;
                relinkShown = true;
                if (!pending) show(REPUBLISHED);
            }
        },
        dispose() {
            disposed = true;
            stopWatching?.();
            pending?.abort();
            packView.abort();
            wifi?.stop();
            portos?.stop();
            openai?.stop();
            muse?.forget();
            clearTimeout(timeout);
            clearTimeout(fading);
            gear.remove();
            panel.remove();
            root.classList.remove("settings-open");
            content.hidden = diagnostic.hidden = false;
        },
    };
}
