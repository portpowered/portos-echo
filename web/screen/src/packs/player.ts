import type { UiState } from "../model";

export interface Clip {
    webm?: string;
    mp4?: string;
    mode: "loop" | "once";
}
export interface StateClip {
    clip: Clip;
    enter?: Clip;
    exit?: Clip;
}
// An emote leaves rest, peaks and returns. `peak` is the second of the clip
// the face holds while it shows; without one the face holds the midpoint.
export interface Emote extends Clip {
    peak?: number;
}
export interface Character {
    rest: string;
    states?: Record<string, StateClip>;
    emotes?: Record<string, Emote>;
}
// A face plays in two parts: `rise` from rest to the peak, which the stage
// holds, and `fall` from the peak back to rest.
export interface EmotePart {
    part: "rise" | "fall";
    peak: number | undefined;
}
export interface Playback {
    clip: Clip | undefined;
    // A ticket admits only completion of the currently requested clip.
    ticket: number;
    // Clips to fetch ahead, so a later state change never waits for one.
    warm?: Clip[];
    disabled?: boolean;
    emote?: EmotePart;
}
export type Schedule = (run: () => void, ms: number) => () => void;

// Speaking follows reply audio, which pauses between words. The mouth starts
// once audio has lasted SPEAK_START_MS and keeps moving through gaps shorter
// than SPEAK_HOLD_MS, so short pauses never snap it shut and open again.
export const SPEAK_START_MS = 100;
export const SPEAK_HOLD_MS = 500;
// The runner's work shows the thinking face only once it has lasted
// THINK_START_MS, so quick work never flickers it (owner, 2026-12-04).
export const THINK_START_MS = 400;
const urgent = ["listening", "error", "approval", "muted", "setup", "disabled"];

function own<T>(
    values: Record<string, T> | undefined,
    name: string,
): T | undefined {
    return values && Object.prototype.hasOwnProperty.call(values, name)
        ? values[name]
        : undefined;
}

export function stateName(state: UiState): string {
    switch (state.state) {
        case "ready":
            return "idle";
        // Connected is the open session while she is not speaking: the
        // pack's `wake` clip, or its listening clip for packs without one.
        case "connected":
            return "wake";
        case "setup":
            // Dead until she can talk: no ChatGPT, or no network.
            return state.chatgpt === "todo" || state.wifi === "todo"
                ? "disabled"
                : "idle";
        case "open_ai_relink":
        case "open_ai_signin":
            return "disabled";
        case "link_code":
            return "setup";
        default:
            return state.state;
    }
}

// The second a face holds: its peak inside the clip, else the midpoint.
// Unknown until the clip's duration is.
export function peakTime(
    peak: number | undefined,
    duration: number,
): number | undefined {
    if (!Number.isFinite(duration)) return undefined;
    return Math.min(Math.max(peak ?? duration / 2, 0), duration);
}

const timer: Schedule = (run, ms) => {
    const id = setTimeout(run, ms);
    return () => clearTimeout(id);
};

// State changes take effect at once; the media stage eases between clips.
// Media events, not timers, advance a clip: loops replay on ended.
export class Player {
    private state = "idle";
    private shown = "";
    private entered = false;
    private ticket = 0;
    private completion: (() => void) | undefined;
    private emote:
        { name: string; clip: Emote; part: EmotePart["part"] } | undefined;
    private pending: (() => void) | undefined;
    private warmed = false;

    constructor(
        private character: Character,
        private show: (playback: Playback) => void,
        private schedule: Schedule = timer,
    ) {}

    // The pack state whose clips are on the stage: "emotion" while a face
    // rises, holds or falls, whatever state waits under it.
    get showing(): string {
        return this.emote ? "emotion" : this.shown;
    }

    // A face holds its peak for as long as the bridge shows it, then plays
    // back to rest and settles into the state that replaced it.
    update(state: UiState, immediate = false): boolean {
        if (state.state === "emotion") {
            const clip = own(this.character.emotes, state.name);
            if (!clip) return false;
            // A repeated frame keeps holding; it never restarts from rest.
            if (this.emote?.name === state.name && this.emote.part === "rise")
                return true;
            this.cancel();
            this.emote = { name: state.name, clip, part: "rise" };
            this.part(clip, "rise");
            return true;
        }
        this.state = stateName(state);
        const cut = immediate || urgent.includes(this.state);
        if (this.emote && !cut) {
            if (this.emote.part === "rise") {
                this.emote.part = "fall";
                this.part(this.emote.clip, "fall", () => {
                    this.emote = undefined;
                    this.shown = "";
                    this.settle(true);
                });
            }
            return false;
        }
        // A face cut short leaves no state's clips on the stage.
        if (this.emote) this.shown = "";
        this.emote = undefined;
        this.settle(immediate);
        return false;
    }

    ended(ticket: number): void {
        if (ticket !== this.ticket) return;
        this.completion?.();
    }

    private cancel(): void {
        this.pending?.();
        this.pending = undefined;
    }

    private later(ms: number): void {
        this.pending = this.schedule(() => {
            this.pending = undefined;
            this.transition(this.state);
        }, ms);
    }

    private settle(immediate: boolean): void {
        this.cancel();
        const next = this.state;
        if (next === this.shown) return;
        if (this.shown && this.shown !== "disabled" && !immediate) {
            if (next === "speaking") return this.later(SPEAK_START_MS);
            if (this.shown === "speaking" && !urgent.includes(next))
                return this.later(SPEAK_HOLD_MS);
            if (next === "thinking") return this.later(THINK_START_MS);
        }
        this.transition(next);
    }

    private clips(name: string): StateClip | undefined {
        if (name === "disabled") return own(this.character.states, name);
        return (
            own(this.character.states, name) ??
            // An open session is listening whenever she is not speaking.
            (name === "wake"
                ? own(this.character.states, "listening")
                : undefined) ??
            own(this.character.states, "idle")
        );
    }

    private transition(next: string): void {
        const previous = this.shown;
        this.shown = next;
        // Sign-out interrupts even an exit clip; signing back in releases the pose immediately.
        if (next === "disabled" || previous === "disabled")
            return this.enter(next);
        // A state that resolves to the same clips keeps playing undisturbed.
        if (
            previous &&
            this.entered &&
            this.clips(previous) === this.clips(next)
        )
            return;
        const exit = this.entered ? this.clips(previous)?.exit : undefined;
        this.entered = false;
        if (previous && exit) this.play(exit, () => this.enter(this.shown));
        else this.enter(next);
    }

    private enter(name: string): void {
        this.entered = true;
        const clips = this.clips(name);
        if (clips?.enter) this.play(clips.enter, () => this.loop(name));
        else this.loop(name);
    }

    private loop(name: string): void {
        const clip = this.clips(name)?.clip;
        this.play(clip, () => {
            if (clip?.mode === "loop") this.loop(name);
            else this.play(undefined);
        });
    }

    // The states a reply moves through come first: they must not lag audio.
    private all(): Clip[] {
        const states = this.character.states ?? {};
        const first = ["speaking", "wake", "idle", "listening", "thinking"];
        const names = [
            ...first.filter((name) => own(states, name)),
            ...Object.keys(states).filter((name) => !first.includes(name)),
        ];
        return [
            ...names.flatMap((name) => {
                const { clip, enter, exit } = states[name]!;
                return [clip, enter, exit].filter((c) => c !== undefined);
            }),
            ...Object.values(this.character.emotes ?? {}),
        ];
    }

    private part(
        clip: Emote,
        part: EmotePart["part"],
        completion?: () => void,
    ): void {
        this.play(clip, completion, { part, peak: clip.peak });
    }

    private play(
        clip: Clip | undefined,
        completion?: () => void,
        emote?: EmotePart,
    ): void {
        this.completion = completion;
        const playback: Playback = { clip, ticket: ++this.ticket };
        if (this.showing === "disabled") playback.disabled = true;
        if (emote) playback.emote = emote;
        if (!this.warmed) playback.warm = this.all();
        this.warmed = true;
        this.show(playback);
    }
}

export function source(clip: Clip, vp9: boolean): string | undefined {
    return vp9 && clip.webm ? clip.webm : clip.mp4;
}
