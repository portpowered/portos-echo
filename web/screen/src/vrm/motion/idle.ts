// Idle variations (ADR 0054): now and then, while she waits with nothing to
// do, the character plays one of a few short VTuber idles, so the idle loop
// does not get boring. They are emote definitions (docs/emotes.md) that the
// runtime plays itself, under the agent's emotes: they ease in from her state
// pose and back to it. One starts 8-20 s after she settles or after the last
// one ends, picked at random and never the same twice in a row. Leaving idle,
// an emote or lip sync cuts the one playing within 150 ms, and the wait
// starts again when she is idle once more. A sleeping character gets none.
// Every hand stays by her face, inside the bust frame (tests/vrm/hands).
import type { Pose } from "../pose";
import { mulberry32 } from "../util";
import {
    compile,
    ease,
    sample,
    type Emote,
    type Sample,
    type Vec3,
} from "../emote";

export const IDLE_EVERY_MS = [8000, 20000] as const;
export const IDLE_CUT_MS = 150;

// Her left hand at her left ear, elbow out, fingers in her hair. The left:
// the figure stands left of centre on a wide page, so her left elbow keeps
// clear of the edge where her right one would not.
const EAR: Record<string, Vec3> = {
    leftUpperArm: [0, -25, 3],
    leftLowerArm: [-93, -152, 0],
    leftHand: [-43, 29, 43],
};

export const IDLES: readonly Emote[] = [
    // A glance off to her left, a quicker one the other way, and back.
    {
        format: 1,
        name: "look_around",
        duration_ms: 3600,
        loop: false,
        keyframes: [
            { t_ms: 0 },
            {
                t_ms: 700,
                ease: "out",
                bones: { head: [2, 20, -3] },
                look: { yaw: 22, pitch: 2 },
            },
            {
                t_ms: 1500,
                bones: { head: [2, 22, -4] },
                look: { yaw: 25, pitch: 0 },
            },
            {
                t_ms: 2200,
                bones: { head: [0, -10, 2] },
                look: { yaw: -16, pitch: 2 },
            },
            {
                t_ms: 2800,
                bones: { head: [0, -9, 2] },
                look: { yaw: -14, pitch: 1 },
            },
            { t_ms: 3600 },
        ],
    },
    // A head tilt with a small smile, at the viewer.
    {
        format: 1,
        name: "head_tilt",
        duration_ms: 2800,
        loop: false,
        keyframes: [
            { t_ms: 0 },
            {
                t_ms: 600,
                ease: "out",
                bones: { head: [2, 4, 14] },
                expressions: { happy: 0.35 },
                look: { yaw: 0, pitch: 2 },
            },
            {
                t_ms: 2000,
                bones: { head: [2, 4, 12] },
                expressions: { happy: 0.3 },
            },
            { t_ms: 2800 },
        ],
    },
    // A stretch: shoulders up, chest and chin up, eyes shut; then she drops.
    {
        format: 1,
        name: "stretch",
        duration_ms: 3200,
        loop: false,
        keyframes: [
            { t_ms: 0 },
            {
                t_ms: 900,
                bones: {
                    leftShoulder: [0, 0, 12],
                    rightShoulder: [0, 0, -12],
                    chest: [-8, 0, 0],
                    head: [-12, 0, 0],
                },
                expressions: { blink: 0.9, relaxed: 0.4 },
            },
            {
                t_ms: 1900,
                bones: {
                    leftShoulder: [0, 0, 14],
                    rightShoulder: [0, 0, -14],
                    chest: [-10, 0, 0],
                    head: [-14, 0, 0],
                },
                expressions: { blink: 0.9 },
            },
            {
                t_ms: 2400,
                ease: "out",
                bones: {
                    leftShoulder: [0, 0, -3],
                    rightShoulder: [0, 0, 3],
                    chest: [2, 0, 0],
                    head: [4, 0, 0],
                },
                expressions: { blink: 0, relaxed: 0.4 },
            },
            { t_ms: 3200 },
        ],
    },
    // Humming to herself: a gentle sway side to side, eyes shut, content.
    {
        format: 1,
        name: "hum_sway",
        duration_ms: 4800,
        loop: false,
        keyframes: [
            { t_ms: 0 },
            {
                t_ms: 600,
                bones: { head: [0, 0, 8], chest: [0, 0, 3] },
                expressions: { blink: 0.85, relaxed: 0.5 },
            },
            { t_ms: 1500, bones: { head: [0, 0, -8], chest: [0, 0, -3] } },
            { t_ms: 2400, bones: { head: [0, 0, 8], chest: [0, 0, 3] } },
            { t_ms: 3300, bones: { head: [0, 0, -7], chest: [0, 0, -3] } },
            {
                t_ms: 4100,
                bones: { head: [0, 0, 2], chest: [0, 0, 0] },
                expressions: { blink: 0, relaxed: 0.3 },
            },
            { t_ms: 4800 },
        ],
    },
    // Tucking her hair behind her left ear, head tipped into the hand.
    {
        format: 1,
        name: "touch_hair",
        duration_ms: 3000,
        loop: false,
        keyframes: [
            { t_ms: 0 },
            {
                t_ms: 700,
                ease: "out",
                bones: { ...EAR, head: [0, -3, -7] },
                hands: { left: "relaxed" },
            },
            {
                t_ms: 1300,
                bones: { ...EAR, leftLowerArm: [-93, -145, 0] },
            },
            { t_ms: 1900, bones: { ...EAR, head: [0, -3, -6] } },
            { t_ms: 3000 },
        ],
    },
    // Checking the camera: a lean in, a peek one way and the other, back.
    {
        format: 1,
        name: "peek",
        duration_ms: 3000,
        loop: false,
        keyframes: [
            { t_ms: 0 },
            {
                t_ms: 800,
                ease: "out",
                bones: {
                    spine: [7, 0, 0],
                    chest: [5, 0, 0],
                    head: [-4, 6, 10],
                },
                expressions: { surprised: 0.15 },
                look: { yaw: 0, pitch: 0 },
            },
            {
                t_ms: 1600,
                bones: {
                    spine: [8, 0, 0],
                    chest: [6, 0, 0],
                    head: [-4, -6, -8],
                },
            },
            {
                t_ms: 2300,
                bones: {
                    spine: [-2, 0, 0],
                    chest: [-1, 0, 0],
                    head: [0, 0, 0],
                },
                expressions: { surprised: 0, happy: 0.3 },
            },
            { t_ms: 3000 },
        ],
    },
];

const TRACKS = IDLES.map(compile);

export interface IdleDrive {
    state: Pose;
    // An emote shows or lip sync drives the mouth.
    busy: boolean;
}

interface Playing {
    index: number;
    start: number;
    cut?: number;
}

export class Idler {
    private rnd: () => number;
    // When the next one starts; none while she is not free.
    private next: number | undefined;
    private play: Playing | undefined;
    private last = -1;

    constructor(seed = 1) {
        this.rnd = mulberry32(seed * 31 + 7);
    }

    /** The variation playing, cut or not. */
    get playing(): string | undefined {
        return this.play && IDLES[this.play.index]!.name;
    }

    private gap(t: number): number {
        const [lo, hi] = IDLE_EVERY_MS;
        return t + lo + this.rnd() * (hi - lo);
    }

    // Any of them but the last one.
    private pick(): number {
        const n = IDLES.length;
        if (this.last < 0) return Math.floor(this.rnd() * n);
        const index = Math.floor(this.rnd() * (n - 1));
        return index >= this.last ? index + 1 : index;
    }

    /** What the variation adds at `t` ms, if one plays. */
    update(t: number, d: IdleDrive): Sample | undefined {
        const free = d.state === "idle" && !d.busy;
        if (!free) {
            this.next = undefined;
            if (this.play && this.play.cut === undefined) this.play.cut = t;
        } else if (!this.play) {
            this.next ??= this.gap(t);
            if (t >= this.next) {
                const index = this.pick();
                this.play = { index, start: t };
                this.last = index;
            }
        }
        const play = this.play;
        if (!play) return undefined;
        const tracks = TRACKS[play.index]!;
        const length = tracks.emote.duration_ms;
        const elapsed = t - play.start;
        const fade =
            play.cut === undefined
                ? 1
                : ease("inOut", 1 - (t - play.cut) / IDLE_CUT_MS);
        if (elapsed >= length || fade <= 0) {
            this.play = undefined;
            if (free) this.next = this.gap(t);
            return undefined;
        }
        const out = sample(tracks, elapsed, { end: length });
        out.weight *= fade;
        return out;
    }
}
