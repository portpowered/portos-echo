// Which pose the character takes for the pack state the page shows, and the
// debounce that keeps it from flickering between them.
export type Pose =
    | "idle"
    | "listening"
    | "thinking"
    | "speaking"
    | "muted"
    | "error"
    | "sleeping";

// The page's pack state names (packs/player.ts stateName) as poses. An open
// session is listening; a screen that cannot talk yet sleeps.
const POSES: Record<string, Pose> = {
    idle: "idle",
    wake: "listening",
    connecting: "listening",
    listening: "listening",
    approval: "listening",
    thinking: "thinking",
    speaking: "speaking",
    muted: "muted",
    error: "error",
    disabled: "sleeping",
};
export function poseOf(state: string): Pose {
    return POSES[state] ?? "idle";
}

export type Schedule = (run: () => void, ms: number) => () => void;

// The page's own timers.
export const timer: Schedule = (run, ms) => {
    const id = setTimeout(run, ms);
    return () => clearTimeout(id);
};
// The same debounce the clip player applies (packs/player.ts): speaking
// starts 100 ms after it arrives and survives gaps under 500 ms; thinking
// shows only once it has lasted 400 ms.
export const SPEAK_START_MS = 100;
export const SPEAK_HOLD_MS = 500;
export const THINK_START_MS = 400;
const URGENT: Pose[] = ["listening", "error", "muted", "sleeping"];

export class Settle {
    private shown: Pose | undefined;
    private cancel: (() => void) | undefined;
    constructor(
        private apply: (pose: Pose) => void,
        private schedule: Schedule,
    ) {}
    get pose(): Pose | undefined {
        return this.shown;
    }
    update(next: Pose): void {
        this.cancel?.();
        this.cancel = undefined;
        if (next === this.shown) return;
        const shown = this.shown;
        let wait = 0;
        if (shown !== undefined) {
            if (next === "speaking") wait = SPEAK_START_MS;
            else if (shown === "speaking" && !URGENT.includes(next))
                wait = SPEAK_HOLD_MS;
            else if (next === "thinking") wait = THINK_START_MS;
        }
        const go = () => {
            this.cancel = undefined;
            this.shown = next;
            this.apply(next);
        };
        if (wait) this.cancel = this.schedule(go, wait);
        else go();
    }
    dispose(): void {
        this.cancel?.();
    }
}

// Hooks into the body and face layers.
export interface Beats {
    nod(t: number, amp: number, dur: number, delay?: number): void;
    turn(t: number, amp: number, dur: number): void;
    pulse(
        t: number,
        dur: number,
        amps: Record<string, number>,
        delay?: number,
    ): void;
    brow(
        t: number,
        amps: Record<string, number>,
        dur: number,
        delay?: number,
    ): void;
    blink(t: number, slow: number): void;
}
