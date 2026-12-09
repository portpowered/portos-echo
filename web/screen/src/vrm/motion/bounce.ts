// VTuber liveliness over the body layer (ADR 0054): a breath lift, a springy
// bob the voice drives syllable by syllable, head bobs and tilts on emphasis,
// a lean-in spring when she engages, small idle bounces, and a hop with
// squash and stretch when a cheerful emote starts. Every channel is a damped
// harmonic spring integrated in closed form, so the motion is the same at
// 10, 20 or 30 frames a second. A sleeping or fainted character only breathes.
import type { Pose } from "../pose";
import { clamp, mulberry32 } from "../util";

/** A damped harmonic spring (zeta < 1), integrated exactly for any step. */
export class Oscillator {
    x = 0;
    v = 0;
    private readonly w: number;
    private readonly wd: number;
    constructor(
        hz: number,
        private readonly zeta: number,
    ) {
        this.w = 2 * Math.PI * hz;
        this.wd = this.w * Math.sqrt(1 - zeta * zeta);
    }
    kick(dv: number): void {
        this.v += dv;
    }
    /** The spring's upward pull this instant, toward `target`. */
    accel(target: number): number {
        return (
            -this.w * this.w * (this.x - target) -
            2 * this.zeta * this.w * this.v
        );
    }
    step(target: number, dt: number): number {
        if (dt <= 0) return this.x;
        const zw = this.zeta * this.w;
        const wd = this.wd;
        const a = this.x - target;
        const b = (this.v + zw * a) / wd;
        const e = Math.exp(-zw * dt);
        const c = Math.cos(wd * dt);
        const s = Math.sin(wd * dt);
        this.x = target + e * (a * c + b * s);
        this.v = e * ((b * wd - zw * a) * c - (a * wd + zw * b) * s);
        return this.x;
    }
}

/** What the bounce adds this frame. */
export interface Motion {
    /** The whole figure's lift, in torso lengths (head bone to hips). */
    lift: number;
    /** Above 0 squashes (shorter, wider) about the hips; below 0 stretches. */
    squash: number;
    /** Extra forward lean of the spine, rad. */
    lean: number;
    /** Extra head pitch (down) and roll (toward her right), rad. */
    nod: number;
    tilt: number;
}
export const STILL: Motion = { lift: 0, squash: 0, lean: 0, nod: 0, tilt: 0 };

export interface Drive {
    state: Pose;
    /** Lip sync: the mouth's openness now (0..1) and its smoothed loudness. */
    open: number;
    energy: number;
    /** The body layer's breath, -1 (out) .. 1 (in), and its depth. */
    breath: number;
    depth: number;
}

// Amplitudes in torso lengths (lift) and rad; kicks in units per second.
export const BOUNCE = {
    breathLift: 0.004,
    // Owner 2026-12-08, "way too bouncy" while talking: the talk lift and
    // the syllable bob are a third of their first size, the nod and the
    // emphasis tilt half, and syllables and tilts come less often.
    talkLift: 0.002,
    // A syllable's kick at full openness: a bob of about 0.004 torso.
    syllable: 0.12,
    syllableGapMs: 250,
    // How far the mouth must open past its last low point to count.
    syllableRise: 0.3,
    // A syllable dips the head about 0.4 degrees; an emphasis tilts it about
    // 1, at most once every 1.5 s.
    nodKick: 0.25,
    tiltKick: 0.3,
    tiltGapMs: 1500,
    // A hop's kick: about 0.025 torso high, after a 90 ms crouch.
    hop: 0.42,
    crouch: -0.012,
    crouchMs: 90,
    giggleMs: 280,
    giggle: 0.16,
    // Leaning in on engagement overshoots the pose by about 0.03 rad.
    engage: 0.72,
    // An idle bounce: about 0.004 torso, every 2.5-5.5 s.
    idleKick: 0.14,
    idleTilt: 0.25,
    idleEveryMs: [2500, 5500],
    // Squash per unit of the hop spring's pull (torso/s²), and its limits.
    squashGain: 0.009,
    stretchGain: 0.005,
    squashMax: 0.03,
    stretchMax: 0.02,
} as const;

// Cheerful emotes hop as they start: the strength and whether it crouches
// first. An agent's own "happy_bounce" or "wave_hello" hops like its stem.
const HOPS: Record<string, { strength: number; crouch: boolean }> = {
    happy: { strength: 1, crouch: true },
    laughing: { strength: 0.8, crouch: true },
    surprised: { strength: 0.85, crouch: false },
    wave: { strength: 0.7, crouch: true },
    thumbs_up: { strength: 0.6, crouch: true },
};
function hopOf(name: string) {
    return HOPS[name] ?? HOPS[name.split("_")[0]!];
}

const QUIET: ReadonlySet<Pose> = new Set(["sleeping", "error"]);

export class Bounce {
    private bob = new Oscillator(3, 0.35);
    private hopper = new Oscillator(1.8, 0.3);
    private lean = new Oscillator(2.2, 0.45);
    private nod = new Oscillator(3.5, 0.4);
    private tilt = new Oscillator(1.5, 0.5);
    private rnd: () => number;
    private state: Pose = "idle";
    private trough = 0;
    private lastSyllable = -1e9;
    private lastTilt = -1e9;
    private hop: { at: number; kick: number } | undefined;
    private giggleAt = Infinity;
    private nextIdleAt: number;
    private tiltSide = 1;

    constructor(seed = 1) {
        this.rnd = mulberry32(seed * 29 + 11);
        this.nextIdleAt = this.idleGap(0);
    }

    private idleGap(t: number): number {
        const [lo, hi] = BOUNCE.idleEveryMs;
        return t + lo + this.rnd() * (hi - lo);
    }

    /** An emote starts (or `undefined`, the show ends) at `t` ms. */
    emote(t: number, name: string | undefined): void {
        this.giggleAt = Infinity;
        if (!name || QUIET.has(this.state)) return;
        const hop = hopOf(name);
        if (!hop) return;
        const delay = hop.crouch ? BOUNCE.crouchMs : 0;
        this.hop = { at: t + delay, kick: BOUNCE.hop * hop.strength };
        if (name === "laughing")
            this.giggleAt = t + delay + 2 * BOUNCE.giggleMs;
    }

    private enter(t: number, state: Pose): void {
        const from = this.state;
        this.state = state;
        if (QUIET.has(state)) {
            this.hop = undefined;
            this.giggleAt = Infinity;
            return;
        }
        // Engaged: she leans in a little past the pose and settles back.
        if (state === "listening" && !QUIET.has(from))
            this.lean.kick(BOUNCE.engage);
        if (state === "idle") this.nextIdleAt = this.idleGap(t);
    }

    // A syllable: the mouth opens well past its last low point.
    private speech(t: number, open: number): void {
        this.trough = Math.min(this.trough, open);
        if (open < this.trough + BOUNCE.syllableRise) return;
        if (t - this.lastSyllable < BOUNCE.syllableGapMs) return;
        this.lastSyllable = t;
        this.trough = open;
        this.bob.kick(BOUNCE.syllable * (0.4 + 0.6 * open));
        this.nod.kick(BOUNCE.nodKick * open);
        // Now and then an emphasis tilts the head, alternating sides.
        if (
            open > 0.7 &&
            t - this.lastTilt >= BOUNCE.tiltGapMs &&
            this.rnd() < 0.3
        ) {
            this.lastTilt = t;
            this.tiltSide = -this.tiltSide;
            this.tilt.kick(BOUNCE.tiltKick * this.tiltSide);
        }
    }

    update(t: number, dt: number, d: Drive): Motion {
        if (d.state !== this.state) this.enter(t, d.state);
        const quiet = QUIET.has(this.state);
        let crouch = 0;
        if (!quiet) {
            if (this.state === "speaking") this.speech(t, d.open);
            else this.trough = 0;
            const hop = this.hop;
            if (hop && t >= hop.at) {
                this.hopper.kick(hop.kick);
                this.hop = undefined;
            } else if (hop && hop.at - t <= BOUNCE.crouchMs)
                crouch = BOUNCE.crouch;
            if (t >= this.giggleAt) {
                this.bob.kick(BOUNCE.giggle);
                this.giggleAt = t + BOUNCE.giggleMs;
            }
            if (this.state === "idle" && t >= this.nextIdleAt) {
                this.bob.kick(BOUNCE.idleKick * (0.6 + 0.4 * this.rnd()));
                this.tilt.kick((this.rnd() * 2 - 1) * BOUNCE.idleTilt);
                this.nextIdleAt = this.idleGap(t);
            }
        }
        const talk = this.state === "speaking" ? d.energy : 0;
        this.bob.step(BOUNCE.talkLift * talk, dt);
        this.hopper.step(crouch, dt);
        this.lean.step(0, dt);
        this.nod.step(0, dt);
        this.tilt.step(0, dt);
        const pull = this.hopper.accel(crouch);
        const squash = clamp(
            pull * (pull > 0 ? BOUNCE.squashGain : BOUNCE.stretchGain),
            -BOUNCE.stretchMax,
            BOUNCE.squashMax,
        );
        const breath =
            BOUNCE.breathLift * d.breath * d.depth * (quiet ? 0.6 : 1);
        return {
            lift: breath + this.bob.x + this.hopper.x,
            squash,
            lean: this.lean.x,
            nod: this.nod.x,
            tilt: this.tilt.x,
        };
    }
}
