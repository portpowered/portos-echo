// The character's state machine: turns the pack state the page shows into
// spring targets for the body, gaze and face layers. Every change eases its
// targets with critically damped springs whose half-life comes from the
// transition; a barge-in (speaking -> listening) uses a short one. Beats in
// between (nods, brow flicks, blinks) run on the simulation clock.
import { SpringSet, hlFor, mulberry32, clamp } from "./util";
import type { Beats, Pose } from "./pose";

export const EMOTIONS = [
    "happy",
    "relaxed",
    "sad",
    "surprised",
    "angry",
] as const;
export type Expression = (typeof EMOTIONS)[number];

const DUR: Record<string, number> = {
    default: 450,
    idle: 550,
    listening: 420,
    thinking: 600,
    speaking: 400,
    muted: 600,
    error: 1000,
    sleeping: 2600,
    barge: 150,
    wake: 800,
    recover: 1000,
};

const BASE = {
    lean: 0,
    headPitch: 0,
    headYaw: 0,
    headRoll: 0,
    sway: 1,
    breath: 1,
    breathDepth: 1,
    shoulderUp: 0,
    hand: 0,
    hmm: 0,
    talkGain: 0,
    fidget: 1,
    gazeYaw: 0,
    gazePitch: 0,
    lid: 0,
    saccade: 1,
    blinkSlow: 1,
    blinkRate: 1,
    pucker: 0,
    mouthRest: 0,
    // VRoid's brow-only Sorrow morph: inner brows lifted (vrm/face.ts).
    brood: 0,
    // VRoid's closed neutral mouth: lips shut while she is not talking (vrm/face.ts).
    seal: 0,
    bodyYaw: 0,
    hipRoll: 0,
    zoom: 1,
    doze: 0,
    handMouth: 0,
    limp: 0,
    droop: 0,
};
export type Key = keyof typeof BASE;
export type Params = Record<Key, number> & { saccadeEvery: [number, number] };
// Eye-related keys follow the faster gaze spring: the eyes lead the head.
const GAZE_KEYS = new Set<Key>([
    "gazeYaw",
    "gazePitch",
    "lid",
    "saccade",
    "pucker",
    "mouthRest",
    "brood",
    "seal",
]);

// Per-state targets. Angles in rad (head values spread over neck and head,
// lean over the spine); gaze in eye degrees (positive pitch is down, negative
// yaw the character's right). Unlisted keys use BASE.
const POSE: Record<Pose, Partial<Record<Key, number>>> = {
    idle: {
        bodyYaw: 0.27,
        hipRoll: 0.06,
        headYaw: -0.05,
        headRoll: -0.03,
        gazeYaw: 3,
        sway: 1.3,
        breath: 1.12,
        fidget: 1.2,
    },
    listening: {
        seal: 1,
        zoom: 1.07,
        lean: 0.17,
        headPitch: -0.01,
        headRoll: 0.2,
        headYaw: 0.04,
        sway: 0.6,
        saccade: 0.25,
        fidget: 0.3,
        blinkRate: 1.7,
        shoulderUp: 0.02,
    },
    // Pensive: head a little down and aside, eyes lowered off to the side
    // under heavier lids, inner brows lifted, lips closed.
    thinking: {
        lean: -0.02,
        headPitch: 0.05,
        headYaw: -0.18,
        headRoll: -0.13,
        sway: 0.5,
        hmm: 1,
        breath: 1.2,
        gazeYaw: -12,
        gazePitch: 5,
        lid: 0.2,
        brood: 0.8,
        seal: 1,
        saccade: 0.5,
        blinkSlow: 1.9,
        blinkRate: 1.3,
        fidget: 0,
        hand: 1,
    },
    speaking: {
        lean: 0.03,
        talkGain: 1.7,
        sway: 1.05,
        saccade: 0.6,
        fidget: 0.3,
    },
    // Keeping quiet: a hand over the mouth, eyes on the viewer.
    muted: {
        handMouth: 1,
        lean: 0.03,
        headPitch: 0.08,
        headRoll: 0.07,
        sway: 0.5,
        breath: 1.2,
        gazePitch: 3,
        lid: 0.12,
        saccade: 0.35,
        fidget: 0.15,
        shoulderUp: -0.02,
        blinkRate: 1.3,
    },
    // A comic faint: head lolled back and aside, eyes shut, arms limp.
    error: {
        lean: -0.05,
        headPitch: -0.27,
        headRoll: 0.52,
        headYaw: 0.08,
        hipRoll: 0.07,
        sway: 0.35,
        breath: 1.3,
        breathDepth: 1.3,
        doze: 0.3,
        gazePitch: -6,
        lid: 1,
        saccade: 0,
        fidget: 0,
        shoulderUp: -0.09,
        limp: 1,
        mouthRest: 0.25,
        droop: 1,
    },
    sleeping: {
        lean: 0.08,
        headPitch: 0.45,
        headRoll: 0.17,
        headYaw: 0.06,
        sway: 0.45,
        doze: 1,
        breath: 1.4,
        breathDepth: 2.1,
        gazePitch: 6,
        lid: 1,
        saccade: 0,
        fidget: 0,
        shoulderUp: -0.07,
        mouthRest: 0.1,
    },
};
const SACCADE_EVERY: Record<Pose, [number, number]> = {
    idle: [0.7, 2.6],
    listening: [1.8, 3.6],
    thinking: [0.6, 1.6],
    speaking: [0.8, 2.2],
    muted: [1.8, 4],
    error: [5, 9],
    sleeping: [5, 9],
};
// Expression bias per state. VRoid's surprised and sad open the mouth, so
// listening and thinking use neither: the mouth stays closed until she speaks.
// A little relaxed shuts the lip line that a turned head shows from above.
export const STATE_EXPR: Record<Pose, Partial<Record<Expression, number>>> = {
    idle: { relaxed: 0.3 },
    listening: { relaxed: 0.15 },
    thinking: { relaxed: 0.12 },
    speaking: { relaxed: 0.2 },
    muted: { relaxed: 0.2 },
    error: {},
    sleeping: {},
};

export class StateMachine {
    state: Pose = "idle";
    private rnd: () => number;
    private springs = new SpringSet<Key>(BASE);
    private hlBody = hlFor(DUR.idle!);
    private hlGaze = hlFor(DUR.idle! * 0.6);
    hlExpr = hlFor(420);
    private queue: { at: number; fn: () => void }[] = [];
    private bodyState: Pose = "idle";
    private gazeState: Pose = "idle";
    private nextNodAt = 0;
    private lastBeatAt = -1e9;
    private prevOpen = 0;
    private nextTurnAt = 0;
    private thinkJitter = { y: 0, p: 0, next: 0 };
    private wander = { active: false, until: 0, next: 3000, y: 0, p: 0, hy: 0 };
    private gazeAdd = { y: 0, p: 0 };
    private nextDroopAt = 0;
    private sleepRoll = { side: 1, next: 0 };
    private nextSighAt = 0;
    private t = 0;
    readonly expr: Record<Expression, number> = {
        happy: 0,
        relaxed: 0,
        sad: 0,
        surprised: 0,
        angry: 0,
    };

    constructor(
        seed: number,
        private beats: Beats,
    ) {
        this.rnd = mulberry32(seed * 13 + 9);
    }

    private at(delay: number, fn: () => void): void {
        this.queue.push({ at: this.t + delay, fn });
    }

    setState(s: Pose): void {
        if (s === this.state) return;
        const from = this.state;
        const t = this.t;
        const h = this.beats;
        this.queue = [];
        this.gazeAdd = { y: 0, p: 0 };
        this.wander.active = false;
        this.state = s;
        const barge = from === "speaking" && s === "listening";
        const wake = from === "sleeping";
        const recover = from === "error";
        const dur = barge
            ? DUR.barge!
            : wake
              ? DUR.wake!
              : recover
                ? DUR.recover!
                : (DUR[s] ?? DUR.default!);
        this.hlExpr = hlFor(barge ? DUR.barge! : Math.max(300, dur * 0.85));
        this.bodyState = s;
        this.gazeState = s;
        this.hlBody = hlFor(dur);
        this.hlGaze = hlFor(dur * 0.55);
        if (from === "thinking" && s === "speaking") {
            // Eyes come back first, then the head follows with a small nod.
            this.bodyState = "thinking";
            this.hlGaze = hlFor(220);
            h.blink(t, 1);
            this.at(220, () => {
                this.bodyState = s;
                this.hlBody = hlFor(dur);
                h.nod(this.t, 0.055, 420, 60);
            });
        } else if (s === "sleeping") {
            this.gazeState = from;
            h.blink(t, 2.2);
            this.at(900, () => h.blink(this.t, 2.6));
            this.at(1500, () => {
                this.gazeState = "sleeping";
                this.hlGaze = hlFor(1300);
            });
            this.nextDroopAt = t + 6000 + this.rnd() * 5000;
            this.sleepRoll = { side: 1, next: t + 20000 + this.rnd() * 20000 };
            this.nextSighAt = t + 7000 + this.rnd() * 10000;
        } else if (s === "error") this.faint(from);
        else if (recover) this.recover(s);
        else if (wake) {
            this.hlGaze = hlFor(420);
            h.brow(t, { blinkAdd: 0.55 }, 130, 140);
            h.brow(t, { blinkAdd: 0.4 }, 120, 290);
            h.brow(t, { blinkAdd: 0.25 }, 110, 420);
            if (s !== "listening") h.brow(t, { surprised: 0.25 }, 600, 250);
            if (s === "listening") {
                h.nod(t, 0.035, 420, 780);
                this.nextNodAt = t + 3000 + this.rnd() * 1000;
            }
        } else this.enter(s, from, barge);
    }

    // Faint (~1 s): a wobble with an "oh!", eyes roll up and close, a slump.
    private faint(from: Pose): void {
        const t = this.t;
        const h = this.beats;
        this.bodyState = from;
        this.gazeState = from;
        this.hlGaze = hlFor(220);
        this.gazeAdd = { y: 0, p: -16 };
        h.brow(t, { surprised: 0.45 }, 480, 0);
        h.pulse(t, 300, { tilt: 0.08, turn: 0.035 }, 0);
        h.pulse(t, 300, { tilt: -0.08, turn: -0.03 }, 220);
        h.pulse(t, 260, { tilt: 0.05 }, 440);
        this.at(380, () => {
            this.gazeState = "error";
            this.hlGaze = hlFor(320);
        });
        this.at(440, () => {
            this.bodyState = "error";
            this.hlBody = hlFor(650);
        });
        this.at(900, () => {
            this.gazeAdd = { y: 0, p: 0 };
            this.hlGaze = hlFor(600);
        });
    }

    // Coming round (~1 s): eyes blink open, dazed, a small head shake.
    private recover(s: Pose): void {
        const t = this.t;
        const h = this.beats;
        this.hlGaze = hlFor(650);
        this.gazeAdd = { y: 3, p: -2 };
        h.brow(t, { blinkAdd: 0.5 }, 160, 250);
        h.brow(t, { blinkAdd: 0.35 }, 140, 470);
        h.pulse(t, 240, { turn: 0.075 }, 480);
        h.pulse(t, 240, { turn: -0.075 }, 680);
        h.pulse(t, 220, { turn: 0.035 }, 880);
        this.at(700, () => {
            this.gazeAdd = { y: 0, p: 0 };
            this.hlGaze = hlFor(300);
        });
        if (s === "listening") {
            h.nod(t, 0.035, 420, 1000);
            this.nextNodAt = t + 3200;
        }
        if (s === "idle") this.wander.next = t + 2500;
    }

    private enter(s: Pose, from: Pose, barge: boolean): void {
        const t = this.t;
        const h = this.beats;
        if (s === "thinking") {
            h.blink(t, 1.2);
            this.thinkJitter.next = t + 1500;
        } else if (from === "thinking") h.blink(t, 1);
        if (s === "listening") {
            h.nod(t, barge ? 0.03 : 0.04, 420, barge ? 120 : 280);
            this.nextNodAt = t + 2000 + this.rnd() * 2000;
        } else if (s === "speaking") h.nod(t, 0.04, 400, 140);
        else if (s === "muted") {
            h.nod(t, 0.02, 700, 150);
            h.blink(t, 1.3);
        } else if (s === "idle")
            this.wander.next = t + 1200 + this.rnd() * 1300;
    }

    private targets(t: number): Record<Key, number> {
        const body = { ...BASE, ...POSE[this.bodyState] };
        const gaze = { ...BASE, ...POSE[this.gazeState] };
        const target = {} as Record<Key, number>;
        for (const k of Object.keys(BASE) as Key[])
            target[k] = (GAZE_KEYS.has(k) ? gaze : body)[k];
        target.gazeYaw += this.gazeAdd.y;
        target.gazePitch += this.gazeAdd.p;
        if (this.gazeState === "thinking") {
            const j = this.thinkJitter;
            if (t >= j.next) {
                j.y = (this.rnd() * 2 - 1) * 2.5;
                j.p = (this.rnd() * 2 - 1) * 1.5;
                j.next = t + 1200 + this.rnd() * 1800;
            }
            target.gazeYaw += j.y;
            target.gazePitch += j.p;
        }
        // Idle: now and then look around off-camera for 1-3 s.
        if (this.state === "idle") {
            const w = this.wander;
            if (!w.active && t >= w.next) {
                const side = this.rnd() < 0.7 ? 1 : -1;
                w.y = side * (7 + this.rnd() * 4);
                w.p = -2 + this.rnd() * 6;
                w.hy = side * (0.06 + this.rnd() * 0.06);
                w.active = true;
                w.until = t + 1000 + this.rnd() * 2000;
            } else if (w.active && t >= w.until) {
                w.active = false;
                w.next = t + 2500 + this.rnd() * 4500;
            }
            if (w.active) {
                target.gazeYaw += w.y;
                target.gazePitch += w.p;
                target.headYaw += w.hy;
                target.headPitch += w.p * 0.004;
            }
        }
        // Sleeping: every 20-40 s the head rolls over to the other shoulder.
        if (this.state === "sleeping") {
            const r = this.sleepRoll;
            if (t >= r.next) {
                r.side = -r.side;
                r.next = t + 20000 + this.rnd() * 20000;
            }
            target.headRoll *= r.side;
            target.headYaw *= r.side;
        }
        return target;
    }

    private beat(t: number, open: number): void {
        const h = this.beats;
        if (this.state === "listening" && t >= this.nextNodAt) {
            const a = 0.035 + this.rnd() * 0.025;
            h.nod(t, a, 440, 0);
            if (this.rnd() < 0.3) h.nod(t, a * 0.7, 380, 450);
            this.nextNodAt = t + 2000 + this.rnd() * 2000;
        }
        if (this.state === "speaking") {
            if (
                open > 0.6 &&
                this.prevOpen <= 0.6 &&
                t - this.lastBeatAt > 480 &&
                this.rnd() < 0.65
            ) {
                h.nod(t, 0.02 + 0.045 * open, 380, 0);
                if (this.rnd() < 0.35) h.brow(t, { surprised: 0.18 }, 360, 0);
                this.lastBeatAt = t;
            }
            this.prevOpen = open;
            if (t >= this.nextTurnAt) {
                h.turn(t, (this.rnd() * 2 - 1) * 0.08, 1300 + this.rnd() * 900);
                this.nextTurnAt = t + 1600 + this.rnd() * 2000;
            }
        }
        if (this.state === "sleeping") {
            if (t >= this.nextDroopAt) {
                const a = 0.08 + this.rnd() * 0.04;
                h.pulse(t, 2800, { nod: a }, 0);
                h.pulse(t, 420, { nod: -0.75 * a, lean: -0.02 }, 2350);
                if (this.rnd() < 0.4) {
                    h.brow(t, { blinkAdd: -0.45 }, 260, 2450);
                    if (this.rnd() < 0.5)
                        h.brow(t, { blinkAdd: -0.3 }, 220, 2800);
                }
                this.nextDroopAt = t + 8000 + this.rnd() * 7000;
            }
            if (t >= this.nextSighAt) {
                h.pulse(t, 2600, { sigh: 1 }, 0);
                this.nextSighAt = t + 20000 + this.rnd() * 25000;
            }
        }
    }

    // `open`: the mouth's openness, 0..1, for speaking beats.
    update(t: number, dt: number, open: number): Params {
        this.t = t;
        if (this.queue.length) {
            const due = this.queue.filter((q) => q.at <= t);
            this.queue = this.queue.filter((q) => q.at > t);
            for (const q of due) q.fn();
        }
        const target = this.targets(t);
        const sleeping = this.state === "sleeping";
        this.springs.step(
            target,
            (k) => {
                if (GAZE_KEYS.has(k)) return this.hlGaze;
                if (k === "hand") return Math.max(this.hlBody, hlFor(800));
                if (k === "handMouth") return hlFor(500);
                if (k === "droop") return hlFor(900);
                if (sleeping && (k === "headRoll" || k === "headYaw"))
                    return Math.max(this.hlBody, hlFor(4000));
                return this.hlBody;
            },
            dt,
        );
        this.beat(t, open);
        const bias = STATE_EXPR[this.state];
        for (const n of EMOTIONS) this.expr[n] = clamp(bias[n] ?? 0);
        return {
            ...this.springs.values(),
            saccadeEvery: SACCADE_EVERY[this.gazeState],
        };
    }
}
