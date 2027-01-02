import type { ScreenFrame, UiAction } from "./model";
import { Presentation } from "./state";
import { endpoints, Events, postAction, watchBuild } from "./transport";
import { renderLinkCode } from "./setup/link-code";
import { renderSetup } from "./setup";
import { mountSettings } from "./settings/view";
import { element as text } from "./settings/forms";
import { mountPlayback } from "./playback/player";
import { playbackEvents } from "./playback/wire";
import { mountPacks } from "./packs/view";
import { mouthEvents } from "./packs/mouth";
import { captionEvents } from "./captions/captions";
import { mountCaptions } from "./captions/strip";
import { mountChrome } from "./chrome";
import { mountA2ui, SIGNIN } from "./a2ui/surface";
import { a2uiEvents } from "./a2ui/wire";
import { renderConnect, renderConnectDone } from "./connect";
import { facer } from "./a2ui/layout/face";
import { lay, signinSlot, theme, unlay } from "./a2ui/layout/place";

const reduced = () => matchMedia("(prefers-reduced-motion: reduce)").matches;
/** The side card's name, by its state; ChatGPT's prompt and code share one. */
const CARD_LABELS: Record<string, string> = {
    setup: "Set up your Echo",
    open_ai_relink: "ChatGPT sign-in",
    open_ai_signin: "ChatGPT sign-in",
    link_code: "Link Port OS",
};

export function startPage(root: HTMLElement, href: string): () => void {
    const content = document.createElement("section");
    content.className = "screen-presentation";
    content.setAttribute("aria-label", "Screen presentation");
    const diagnostic = text("p", "");
    diagnostic.setAttribute("role", "status");
    const clock = document.createElement("div");
    clock.className = "home-clock";
    const time = text("p", "");
    const date = text("p", "");
    clock.append(time, date);
    root.replaceChildren(content, diagnostic);
    const presentation = new Presentation();
    let stream: Events;
    let urls: ReturnType<typeof endpoints>;
    let pending: AbortController | undefined;
    let pendingFocus: Element | null = null;
    let errorDismiss: HTMLButtonElement | undefined;
    let disposed = false;
    let cancelPending: (() => void) | undefined;
    let clockTimer: ReturnType<typeof setTimeout> | undefined;
    let stopExpiry: (() => void) | undefined;
    let stopConnect: (() => void) | undefined;
    let settings: ReturnType<typeof mountSettings> | undefined;
    let playback: ReturnType<typeof mountPlayback>;
    let packs: ReturnType<typeof mountPacks> | undefined;
    let captions: ReturnType<typeof mountCaptions> | undefined;
    let a2ui: ReturnType<typeof mountA2ui> | undefined;
    let failureTimer: ReturnType<typeof setTimeout> | undefined;
    // ChatGPT's sign-in card (owner 2026-12-07): laid in the side slot as an
    // A2UI side card is, the face gliding beside it (a2ui/layout).
    let card: HTMLElement | undefined;
    const glides = facer(content);
    function placeCard(): void {
        const rect = card?.isConnected ? signinSlot(content) : undefined;
        // With its QR it takes the slot's height, which the QR fills.
        if (card && rect)
            lay(content, card, rect, !card.querySelector(".link-qr"));
    }
    // Back from Settings, or a new window size: the card is laid again.
    const watch = new ResizeObserver(() => placeCard());
    watch.observe(content);
    // A clip that draws the face aside (a pack's link-code `setup`) moves
    // it again once shown, so the face is never pushed off the page.
    const replay = () => card?.isConnected && glides(placeCard, reduced());
    content.addEventListener("pack-revealed", replay);
    const FAILURE = "Action could not be sent";
    // Only a failed action reports, and the report clears itself: the ready
    // state emits no newer frame that would clear it.
    function clearFailure(): void {
        clearTimeout(failureTimer);
        failureTimer = undefined;
        if (diagnostic.textContent === FAILURE) diagnostic.textContent = "";
    }
    async function send(action: UiAction, frame: ScreenFrame): Promise<void> {
        if (disposed || pending || presentation.current !== frame) return;
        const controller = new AbortController();
        const focused = document.activeElement;
        pending = controller;
        pendingFocus = focused;
        const enabled = [
            ...content.querySelectorAll<HTMLButtonElement>("button:enabled"),
        ];
        for (const button of enabled) button.disabled = true;
        clearFailure();
        let timer: ReturnType<typeof setTimeout>;
        const failure = new Promise<never>((_, reject) => {
            cancelPending = () => {
                controller.abort();
                reject(new Error("Action cancelled"));
            };
            timer = setTimeout(() => cancelPending?.(), 10000);
        });
        try {
            await Promise.race([
                postAction(urls.actions, action, controller.signal),
                failure,
            ]);
        } catch {
            if (!disposed && presentation.current === frame) {
                diagnostic.textContent = FAILURE;
                failureTimer = setTimeout(clearFailure, 4000);
            }
        } finally {
            clearTimeout(timer!);
            pending = undefined;
            pendingFocus = null;
            cancelPending = undefined;
            if (!disposed)
                for (const button of enabled) button.disabled = false;
            if (
                !disposed &&
                presentation.current === frame &&
                focused instanceof HTMLButtonElement &&
                focused.isConnected
            )
                focused.focus();
        }
    }
    function button(
        label: string,
        action: UiAction,
        frame: ScreenFrame,
    ): HTMLButtonElement {
        const node = document.createElement("button");
        node.textContent = label;
        // Native click handles keyboard, and detached controls cannot finish stale gestures.
        node.addEventListener("click", () => {
            void send(action, frame);
        });
        return node;
    }
    function refreshClock(): void {
        const now = new Date();
        time.textContent = now.toLocaleTimeString([], {
            hour: "2-digit",
            minute: "2-digit",
        });
        date.textContent = now.toLocaleDateString();
        clockTimer = setTimeout(refreshClock, 60000 - (now.getTime() % 60000));
    }
    function render(frame: ScreenFrame): void {
        settings?.update(frame.state);
        playback?.turn(frame.state.state);
        cancelPending?.();
        clearTimeout(clockTimer);
        stopExpiry?.();
        stopExpiry = undefined;
        stopConnect?.();
        stopConnect = undefined;
        const state = frame.state;
        // Setup and the sign-ins, ChatGPT's (first its prompt, then its code)
        // and Port OS's link code: one side card.
        const recovery = SIGNIN.has(state.state);
        const previous = content.dataset.uiState;
        const leftCard = !recovery && SIGNIN.has(previous ?? "");
        const leftRecovery =
            leftCard && content.contains(document.activeElement);
        const idle = state.state === "ready" || state.state === "connected";
        const restoreDismissFocus =
            state.state === "ready" &&
            errorDismiss !== undefined &&
            (document.activeElement === errorDismiss ||
                (document.activeElement === document.body &&
                    pendingFocus === errorDismiss));
        errorDismiss = undefined;
        // The persistent children stay where they are: moving one would
        // reload an embed on an open surface and restart a pack's video.
        for (const child of [...content.childNodes])
            if (
                !(child instanceof HTMLElement) ||
                !("packPersistent" in child.dataset)
            )
                child.remove();
        content.dataset.uiState = state.state;
        // Settings turned the clock and date off: no state shows them.
        content.classList.toggle("clock-off", frame.hide_clock === true);
        // A pack's face shows the state itself; only prompts keep a heading.
        const face =
            !!content.querySelector(":scope > .pack-stage") &&
            !["link_code", "approval", "error"].includes(state.state);
        const words = state.state.replace(/_/g, " ");
        // An emote is never text: the face draws it, or nothing does. A
        // connection's sign-in titles itself, and ChatGPT's needs no title:
        // its card is the QR and the words under it (owner 2026-12-07).
        if (
            !idle &&
            !face &&
            !recovery &&
            !["emotion", "connect", "connect_done"].includes(state.state)
        )
            content.append(
                text("h1", words.charAt(0).toUpperCase() + words.slice(1)),
            );
        const details = document.createElement("div");
        details.className = "details";
        const controls = document.createElement("div");
        controls.className = "controls";
        card = undefined;
        if (recovery) {
            // The same card, its words changed, from the prompt to the code.
            card = document.createElement("section");
            card.className = "signin-card";
            card.setAttribute("aria-label", CARD_LABELS[state.state] ?? "");
            card.tabIndex = -1;
            card.append(details, controls);
            theme(content, card);
            content.append(card);
        } else content.append(details, controls);
        content.dataset.seq = frame.seq.toString();
        clearFailure();
        diagnostic.textContent = "";
        if (idle && !content.classList.contains("screen-pack")) {
            content.append(clock);
            refreshClock();
        }
        switch (state.state) {
            case "ready": {
                const tap = button(
                    "",
                    { action: "tap", target: "primary" },
                    frame,
                );
                tap.className = "home-tap";
                tap.setAttribute("aria-label", "Begin session");
                content.append(tap);
                if (restoreDismissFocus && !content.hidden) {
                    tap.disabled = false;
                    tap.focus();
                }
                break;
            }
            case "setup":
                details.replaceChildren(
                    renderSetup(
                        state,
                        (label, action) => button(label, action, frame),
                        () => settings?.openWifi(),
                    ),
                );
                break;
            case "link_code":
                if (state.attempt_id)
                    controls.append(
                        button(
                            "Cancel",
                            {
                                action: "cancel_portos_link",
                                attempt_id: state.attempt_id,
                            },
                            frame,
                        ),
                    );
                // An expired code keeps its words to say so; only its QR goes.
                stopExpiry = renderLinkCode(details, state);
                break;
            case "open_ai_signin": {
                const attempt_id = state.attempt_id;
                controls.append(
                    button(
                        "Cancel",
                        { action: "cancel_open_ai_signin", attempt_id },
                        frame,
                    ),
                    button(
                        "Get a new code",
                        { action: "renew_open_ai_signin", attempt_id },
                        frame,
                    ),
                );
                stopExpiry = renderLinkCode(details, state, () => {
                    controls.replaceChildren();
                    placeCard();
                });
                if (state.muted)
                    (
                        details.querySelector(".device-code-words") ?? details
                    ).append(text("p", "Microphone muted"));
                break;
            }
            case "open_ai_relink": {
                const status = text("p", state.message);
                status.setAttribute("aria-live", "polite");
                details.append(status);
                if (state.muted) details.append(text("p", "Microphone muted"));
                if (!state.starting) {
                    const relink = button(
                        "Sign in to ChatGPT",
                        { action: "relink" },
                        frame,
                    );
                    controls.append(relink);
                    if (previous === "open_ai_signin" && !content.hidden)
                        relink.focus();
                }
                break;
            }
            case "approval":
                details.append(text("p", state.prompt));
                controls.append(
                    button(
                        state.accept_label,
                        { action: "approve", id: state.id },
                        frame,
                    ),
                    button(
                        state.deny_label,
                        { action: "deny", id: state.id },
                        frame,
                    ),
                );
                break;
            case "error":
                details.append(text("p", state.message));
                if (state.relink)
                    controls.append(
                        button("Relink", { action: "relink" }, frame),
                    );
                errorDismiss = button("Dismiss", { action: "dismiss" }, frame);
                controls.append(errorDismiss);
                break;
            case "connect": {
                const attempt_id = state.attempt_id;
                stopConnect = renderConnect(
                    content,
                    state,
                    button(
                        "Cancel",
                        { action: "cancel_connect", attempt_id },
                        frame,
                    ),
                );
                break;
            }
            case "connect_done":
                renderConnectDone(content, state);
                break;
            case "emotion": {
                // The pack's emote clip, else its face as it was: never a
                // text face (owner, 2026-12-04). A tap anywhere dismisses it.
                const dismiss = button("", { action: "dismiss" }, frame);
                dismiss.className = "home-tap";
                dismiss.setAttribute("aria-label", "Dismiss");
                content.append(dismiss);
                break;
            }
        }
        if (packs?.update(state) && !recovery) details.replaceChildren();
        // The face glides back from beside the card before an open surface
        // takes the side again, and to it once the surface steps aside.
        if (leftCard) glides(() => unlay(content), reduced());
        a2ui?.update(state);
        if (card) glides(placeCard, reduced());
        if (card && previous !== state.state && !content.hidden) {
            if (!controls.contains(document.activeElement)) card.focus();
        } else if (leftRecovery && !content.hidden) {
            const target = content.querySelector("button") ?? content;
            if (target === content) content.tabIndex = -1;
            target.focus();
        }
    }
    try {
        urls = endpoints(href);
        const packed = !!document.querySelector(
            'meta[name="echo-packs"][content="v1"]',
        );
        urls.events = playbackEvents(urls.events);
        stream = new Events(
            captionEvents(
                packed ? a2uiEvents(mouthEvents(urls.events)) : urls.events,
            ),
        );
        if (packed) a2ui = mountA2ui(content, urls.actions, stream);
        playback = mountPlayback(root, urls.actions, stream);
        if (packed)
            packs = mountPacks(content, urls.actions, stream, () => {
                if (presentation.current) render(presentation.current);
            });
        if (document.querySelector('meta[name="echo-settings"][content="v1"]'))
            settings = mountSettings(
                root,
                content,
                diagnostic,
                urls.actions,
                (signal) =>
                    postAction(urls.actions, { action: "relink" }, signal),
            );
        captions = mountCaptions(root, stream);
    } catch {
        diagnostic.textContent = "Screen configuration is invalid";
        return () => {};
    }
    const build = watchBuild(
        stream,
        href,
        () => settings?.dirty() ?? false,
        () => {
            offline();
            stream.restart();
        },
    );
    const chrome = mountChrome((enabled) => {
        build.setLive(enabled && !document.hidden);
    });
    function offline(): void {
        playback?.offline();
        chrome.wait();
        // A sign-in code is never left up without the bridge behind it.
        const shown = presentation.current?.state.state;
        if (
            shown === "setup" ||
            shown === "open_ai_signin" ||
            shown === "connect" ||
            shown === "link_code"
        ) {
            presentation.clear();
            cancelPending?.();
            stopExpiry?.();
            stopConnect?.();
            content.querySelector(".details")?.replaceChildren();
            content.querySelector(".controls")?.replaceChildren();
            content.querySelector(".connect-qr")?.remove();
            if (card) {
                card.remove();
                card = undefined;
                glides(() => unlay(content), reduced());
            }
        }
    }
    function visibility(): void {
        build.setLive(chrome.enabled && !document.hidden);
    }
    if (!navigator.onLine) offline();
    window.addEventListener("offline", offline);
    document.addEventListener("visibilitychange", visibility);
    stream.onmessage = (event) => {
        if (disposed) return;
        try {
            const changed = presentation.receive(event.data);
            const frame = presentation.current;
            if (frame && (changed || presentation.displays(event.data))) {
                build.receivedFrame();
                chrome.update(
                    frame.state.state === "setup" && frame.state.muted
                        ? "muted"
                        : frame.state.state,
                );
                if (changed) render(frame);
            }
        } catch {
            diagnostic.textContent = "Screen update could not be read";
        }
    };
    const INTERRUPTED = "Screen connection interrupted";
    stream.onopen = () => {
        if (disposed) return;
        presentation.reopened();
        // The same bridge replays the frame already showing, which draws
        // nothing: the line goes when the connection is back.
        if (diagnostic.textContent === INTERRUPTED) diagnostic.textContent = "";
    };
    stream.onerror = () => {
        if (disposed) return;
        offline();
        if (!chrome.enabled) diagnostic.textContent = INTERRUPTED;
    };
    function dispose(): void {
        if (disposed) return;
        disposed = true;
        clearTimeout(clockTimer);
        stopExpiry?.();
        clearTimeout(failureTimer);
        stopConnect?.();
        watch.disconnect();
        settings?.dispose();
        playback?.dispose();
        packs?.dispose();
        captions?.dispose();
        a2ui?.dispose();
        chrome.dispose();
        build.dispose();
        window.removeEventListener("offline", offline);
        document.removeEventListener("visibilitychange", visibility);
        stream.close();
        cancelPending?.();
        window.removeEventListener("pagehide", dispose);
    }
    window.addEventListener("pagehide", dispose);
    return dispose;
}
