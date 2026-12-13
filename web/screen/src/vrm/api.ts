// The contract between the page (screen.js) and the VRM chunk (vrm.js). The
// page imports only these types, so three.js stays out of screen.js.
import type { Mood } from "./portrait/moods";
import type { MouthShape } from "../packs/mouth";

export interface VrmOptions {
    // The stage the canvas fills.
    stage: HTMLElement;
    // The pack's model and an emote definition, on the paired origin.
    model: string;
    emote: (name: string) => string;
    // The first frame is drawn: the rest still may go.
    ready: () => void;
    // WebGL or the model failed: the rest still stays.
    failed: (reason: string) => void;
    // An emote's first frame is drawn, `ms` after the page was asked for it.
    drawn?: (name: string, ms: number) => void;
    seed?: number;
}

export interface VrmCharacter {
    // A pack state name (packs/player.ts stateName), never "emotion".
    state(name: string): void;
    // The emote the bridge shows now; undefined ends it.
    emotion(name: string | undefined): void;
    // Optional portrait expression independent of the active gesture.
    mood?(name?: Mood): void;
    // The mouth shape due now, from the page's lip sync.
    mouth(shape: MouthShape | undefined): void;
    dispose(): void;
}

export interface VrmRuntime {
    mount(options: VrmOptions): VrmCharacter;
}

declare global {
    interface Window {
        echoVrm?: VrmRuntime;
    }
}
