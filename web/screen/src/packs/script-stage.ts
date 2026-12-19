// A script character's stage: a pack in Port OS's character pack format
// (`character.json`, kind "script", interface 1) whose entry script draws
// the character, as Port OS's desktop pages run Claudia. The bridge serves
// only an entry it trusts by SHA-256, the script loads once per page, and
// this stage drives it with the screen's states, emotes and voice through
// the pack's own `states` and `gestures` maps. The rest still shows until
// the first frame is drawn, and again if the script fails.
import type { UiState } from "../model";
import { poseOf, Settle, timer, type Pose } from "../vrm/pose";
import { stateName } from "./player";
import type { MouthShape } from "./mouth";
import type { StageEvent } from "./media";

interface Crop {
    x: number;
    y: number;
    width: number;
    height: number;
}
export interface Definition {
    format: 1;
    kind: "script";
    entry: string;
    frame?: {
        width: number;
        height: number;
        crop?: Crop;
        framing?: { chin?: number };
    };
    states: Record<string, string>;
    gestures?: Record<string, string>;
}
interface Drawn {
    setState(animation: string, options?: { via: string }): void;
    setMouth(level: number): void;
    gesture(animation: string | null): unknown;
    destroy?(): void;
}
interface Script {
    interface: number;
    mount(options: {
        stage: HTMLElement;
        manifest: Definition;
        asset(path: string): string;
        reducedMotion: boolean;
        cpu: boolean;
        fit(width: number, height: number): Fit;
        ready(): void;
        failed(reason: string): void;
    }): Drawn;
}
interface Fit {
    scale: number;
    x: number;
    y: number;
}

declare global {
    interface Window {
        portosCharacter?: { define(script: Script): void };
    }
}

// The pose's state in the pack's map: a screen that cannot talk yet sleeps.
const DROID: Partial<Record<Pose, string>> = { sleeping: "asleep" };
// How open the mouth is for each shape the lips give, 0 to 1.
const LEVEL: Record<MouthShape, number> = {
    closed: 0,
    half: 0.35,
    open: 0.85,
    a: 0.8,
    e: 0.6,
    i: 0.45,
    o: 0.7,
    u: 0.5,
};

// One load per entry: a reloaded pack mounts the definition again.
const scripts = new Map<string, Promise<Script>>();
let defining: ((script: Script) => void) | undefined;

function loadScript(src: string): Promise<Script> {
    const key = new URL(src).pathname;
    let loading = scripts.get(key);
    if (!loading) {
        loading = new Promise<Script>((resolve, reject) => {
            if (defining) return reject(new Error("busy"));
            defining = resolve;
            window.portosCharacter = {
                define(script) {
                    const take = defining;
                    defining = undefined;
                    take?.(script);
                },
            };
            const script = document.createElement("script");
            script.src = src;
            script.referrerPolicy = "no-referrer";
            const settle = () => {
                if (defining === resolve) {
                    defining = undefined;
                    reject(new Error("script"));
                }
            };
            script.onload = settle;
            script.onerror = settle;
            document.head.append(script);
        });
        loading.catch(() => scripts.delete(key));
        scripts.set(key, loading);
    }
    return loading;
}

// Where the art goes in a `width` x `height` viewport, as the desktop pages
// frame it: the crop's width fills the width with its top at the top, and a
// viewport too short for the face (down to `framing.chin`) scales it down.
export function fit(definition: Definition, width: number, height: number) {
    const frame = definition.frame;
    const W = frame?.width || 1;
    const H = frame?.height || 1;
    const crop = frame?.crop ?? { x: 0, y: 0, width: W, height: H };
    const chin = frame?.framing?.chin ?? (crop.y + crop.height / 2) / H;
    let scale = width / crop.width;
    const face = chin * H - crop.y;
    if (face > 0 && face * scale > height) scale = height / face;
    return {
        scale,
        x: width / 2 - (crop.x + crop.width / 2) * scale,
        y: -crop.y * scale,
    };
}

export function scriptStage(
    host: HTMLElement,
    still: HTMLImageElement,
    definition: Definition,
    asset: (file: string) => string,
    report: (event: StageEvent) => void,
) {
    const stage = document.createElement("div");
    stage.className = "pack-stage";
    stage.dataset.packPersistent = "";
    stage.dataset.script = "";
    stage.setAttribute("aria-hidden", "true");
    // The character's own viewport: the whole page, or its left on a wide one.
    const viewport = document.createElement("div");
    viewport.className = "pack-character";
    still.alt = "";
    viewport.append(still);
    stage.append(viewport);
    host.prepend(stage);
    // The still is the crop, drawn where the character's first frame will be.
    const crop = definition.frame?.crop;
    const place = () => {
        if (!crop) return;
        const { scale, x, y } = fit(
            definition,
            viewport.clientWidth,
            viewport.clientHeight,
        );
        Object.assign(still.style, {
            inset: "auto",
            left: `${x + crop.x * scale}px`,
            top: `${y + crop.y * scale}px`,
            width: `${crop.width * scale}px`,
            height: `${crop.height * scale}px`,
        });
    };
    const watcher = new ResizeObserver(place);
    watcher.observe(viewport);
    place();
    let drawn: Drawn | undefined;
    let stopped = false;
    let last: string | undefined;
    let gesture = false;
    let pose: Pose = "idle";
    // What the character shows, eased as the VRM figure's poses are.
    const settle = new Settle((next) => {
        pose = next;
        show();
    }, timer);
    function show() {
        const droid = DROID[pose] ?? pose;
        const animation = definition.states[droid] ?? definition.states.idle;
        const waking = definition.states.waking;
        const via =
            last === "asleep" && droid !== "asleep" && droid !== "speaking"
                ? waking
                : undefined;
        if (!drawn || !animation || droid === last) return;
        last = droid;
        drawn.setState(animation, via ? { via } : undefined);
    }
    const failed = (reason: string) => {
        still.hidden = false;
        report({ event: "failed", clip: null, reason });
    };
    loadScript(asset(definition.entry)).then(
        (script) => {
            if (stopped) return;
            if (script.interface !== 1) return failed("interface");
            drawn = script.mount({
                stage: viewport,
                manifest: definition,
                asset,
                reducedMotion: matchMedia("(prefers-reduced-motion: reduce)")
                    .matches,
                cpu: false,
                fit: (width, height) => fit(definition, width, height),
                ready: () => {
                    still.hidden = true;
                    report({ event: "revealed", clip: null });
                },
                failed,
            });
            show();
        },
        () => {
            if (!stopped) failed("script");
        },
    );
    return {
        stage,
        // An emotion is a gesture the pack maps, or nothing it draws.
        update(state: UiState): boolean {
            if (state.state === "emotion") {
                const animation = definition.gestures?.[state.name];
                gesture = !!animation;
                drawn?.gesture(animation ?? null);
                return gesture;
            }
            if (gesture) drawn?.gesture(null);
            gesture = false;
            const name = stateName(state);
            settle.update(poseOf(name));
            // Dead until she can talk, as every stage draws it.
            stage.style.filter =
                name === "disabled" ? "grayscale(1) brightness(0.55)" : "";
            return false;
        },
        mouth(shape: MouthShape | undefined): void {
            drawn?.setMouth(shape ? LEVEL[shape] : 0);
        },
        dispose(): void {
            stopped = true;
            settle.dispose();
            watcher.disconnect();
            drawn?.destroy?.();
            drawn = undefined;
            stage.remove();
        },
    };
}
