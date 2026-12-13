// A VRM pack's stage (ADR 0054): the rest still until the character draws its
// first frame, and again when WebGL or the model fails. vrm.js, which carries
// three.js, is loaded only here, once per page, so a clip pack never fetches it.
import type { UiState } from "../model";
import type { VrmCharacter, VrmRuntime } from "../vrm/api";
import { settingsUrl } from "../settings/api";
import { stateName } from "./player";
import type { MouthShape } from "./mouth";
import type { StageEvent } from "./media";
import type { Layout } from "./layout";

let runtime: Promise<VrmRuntime> | undefined;

function loadRuntime(): Promise<VrmRuntime> {
    runtime ??= new Promise<VrmRuntime>((resolve, reject) => {
        if (window.echoVrm) return resolve(window.echoVrm);
        const script = document.createElement("script");
        // Beside screen.js, from the same server.
        script.src = new URL("vrm.js", document.baseURI).href;
        script.referrerPolicy = "no-referrer";
        script.onload = () =>
            window.echoVrm
                ? resolve(window.echoVrm)
                : reject(new Error("vrm.js"));
        script.onerror = () => {
            script.remove();
            reject(new Error("vrm.js"));
        };
        document.head.append(script);
    }).catch((error: unknown) => {
        runtime = undefined;
        throw error;
    });
    return runtime;
}

// `/emotes/v1/{name}` on the paired origin, with the page's pairing.
export function emoteUrl(actions: string, name: string): string {
    const url = new URL(settingsUrl(actions));
    url.pathname = `/emotes/v1/${encodeURIComponent(name)}`;
    return url.href;
}

export function vrmStage(
    host: HTMLElement,
    still: HTMLImageElement,
    model: string,
    actions: string,
    report: (event: StageEvent) => void,
    layout?: Layout,
) {
    const stage = document.createElement("div");
    stage.className = "pack-stage";
    stage.dataset.packPersistent = "";
    stage.dataset.vrm = "";
    stage.setAttribute("aria-hidden", "true");
    still.alt = "";
    // An off-centre, full-size scene lets the backdrop fill the safe area.
    // The still and live canvas share one smaller viewport. ResizeObserver
    // frames the model inside it even while a side card is visible.
    const scene = layout?.stage;
    let viewport = stage;
    if (
        layout?.css &&
        scene?.scale === 2 &&
        scene.anchor.y === 50 &&
        scene.anchor.x > 0 &&
        scene.anchor.x < 50
    ) {
        stage.dataset.scenic = "";
        viewport = document.createElement("div");
        viewport.className = "pack-figure";
        viewport.style.setProperty("--figure-width", `${2 * scene.anchor.x}%`);
        stage.append(viewport);
    }
    viewport.append(still);
    host.prepend(stage);
    let character: VrmCharacter | undefined;
    let stopped = false;
    // What the character shows once it is mounted.
    let pose = "idle";
    let emote: string | undefined;
    const failed = (reason: string) => {
        still.hidden = false;
        report({ event: "failed", clip: null, reason });
    };
    loadRuntime().then(
        (vrm) => {
            if (stopped) return;
            character = vrm.mount({
                stage: viewport,
                model,
                emote: (name) => emoteUrl(actions, name),
                ready: () => {
                    still.hidden = true;
                    report({ event: "revealed", clip: null });
                },
                failed,
                // Request to first drawn frame, for the bridge's trace.
                drawn: (name, ms) =>
                    report({
                        event: "revealed",
                        clip: null,
                        emote: name,
                        at_ms: Math.round(ms),
                    }),
            });
            character.state(pose);
            character.emotion(emote);
        },
        () => {
            if (!stopped) failed("script");
        },
    );
    return {
        stage,
        // Every frame reaches the character; an emotion is always its own.
        update(state: UiState): boolean {
            if (state.state === "emotion") {
                emote = state.name;
                character?.emotion(emote);
                return true;
            }
            emote = undefined;
            pose = stateName(state);
            character?.emotion(undefined);
            character?.state(pose);
            // Dead until she can talk, as the clip stage draws it.
            stage.style.filter =
                pose === "disabled" ? "grayscale(1) brightness(0.55)" : "";
            return false;
        },
        mouth(shape: MouthShape | undefined): void {
            // An emotion frame hides what the call is doing: a mouth that
            // moves under it says the voice speaks, and she takes that pose.
            if (emote && shape && shape !== "closed" && pose !== "speaking") {
                pose = "speaking";
                character?.state(pose);
            }
            character?.mouth(shape);
        },
        dispose(): void {
            stopped = true;
            character?.dispose();
            character = undefined;
            stage.remove();
        },
    };
}
