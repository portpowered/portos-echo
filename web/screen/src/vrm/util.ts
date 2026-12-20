// Small math helpers shared by the character's layers: a seeded PRNG,
// critically damped springs, layered 1D gradient noise and hann-shaped pulses.

export function mulberry32(seed: number): () => number {
    let a = seed >>> 0;
    return () => {
        a = (a + 0x6d2b79f5) >>> 0;
        let t = a;
        t = Math.imul(t ^ (t >>> 15), t | 1);
        t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
        return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
}

// The model and emote reads: never cached, no credentials or referrer.
export const fetchOptions: RequestInit = {
    cache: "no-store",
    credentials: "omit",
    referrerPolicy: "no-referrer",
};

export const clamp = (x: number, lo = 0, hi = 1) =>
    x < lo ? lo : x > hi ? hi : x;
export const lerp = (a: number, b: number, t: number) => a + (b - a) * t;

// Seconds a critically damped spring needs to cover ~90% of a step, per unit
// half-life.
const SETTLE90 = 2.8;
/** Half-life for a spring that should settle (~90%) in `ms` milliseconds. */
export const hlFor = (ms: number) => ms / 1000 / SETTLE90;

/** Critically damped spring (exact integration): no overshoot, any frame rate. */
export class Spring {
    v = 0;
    constructor(public x = 0) {}
    step(target: number, hl: number, dt: number): number {
        const y = (2 * Math.LN2) / Math.max(hl, 1e-4);
        const j0 = this.x - target;
        const j1 = this.v + j0 * y;
        const e = Math.exp(-y * dt);
        this.x = e * (j0 + j1 * dt) + target;
        this.v = e * (this.v - j1 * y * dt);
        return this.x;
    }
}

/** A bag of named springs that step toward a target object. */
export class SpringSet<K extends string> {
    private springs = new Map<K, Spring>();
    constructor(init: Record<K, number>) {
        for (const key of Object.keys(init) as K[])
            this.springs.set(key, new Spring(init[key]));
    }
    step(targets: Record<K, number>, hl: (key: K) => number, dt: number) {
        for (const [key, spring] of this.springs)
            spring.step(targets[key] ?? 0, hl(key), dt);
    }
    values(): Record<K, number> {
        const out = {} as Record<K, number>;
        for (const [key, spring] of this.springs) out[key] = spring.x;
        return out;
    }
}

/** 1D gradient noise, roughly in [-1, 1]. */
function noise(seed: number): (x: number) => number {
    const rnd = mulberry32(seed);
    const g = new Float32Array(512);
    for (let i = 0; i < 512; i++) g[i] = rnd() * 2 - 1;
    const fade = (t: number) => t * t * t * (t * (t * 6 - 15) + 10);
    return (x) => {
        const i = Math.floor(x);
        const f = x - i;
        const a = g[i & 511]! * f;
        const b = g[(i + 1) & 511]! * (f - 1);
        return 2 * (a + (b - a) * fade(f));
    };
}

/** Three octaves at non-integer ratios, so the sum never visibly repeats. */
export function makeFbm(seed: number, hz: number): (seconds: number) => number {
    const n1 = noise(seed * 7 + 1);
    const n2 = noise(seed * 7 + 2);
    const n3 = noise(seed * 7 + 3);
    return (seconds) => {
        const x = seconds * hz;
        return (
            (n1(x) + 0.5 * n2(x * 2.13 + 17.3) + 0.25 * n3(x * 4.37 + 41.9)) /
            1.75
        );
    };
}

/** Hann window 0..1..0 over u in [0,1]. */
export const hann = (u: number) =>
    u <= 0 || u >= 1 ? 0 : 0.5 - 0.5 * Math.cos(2 * Math.PI * u);

/** A dip and a small rebound. */
export const nodShape = (u: number) => {
    if (u <= 0 || u >= 1) return 0;
    if (u < 0.62) return hann(u / 0.62);
    return -0.22 * hann((u - 0.62) / 0.38);
};

type Amps = Record<string, number>;
interface Pulse {
    start: number;
    dur: number;
    amps: Amps;
    shape: (u: number) => number;
}

/** Additive one-shot pulses (nods, fidgets, brow flicks) on hann windows. */
export class Pulses {
    private list: Pulse[] = [];
    add(
        now: number,
        dur: number,
        amps: Amps,
        delay = 0,
        shape: (u: number) => number = hann,
    ): void {
        this.list.push({ start: now + delay, dur, amps, shape });
    }
    sample(now: number): Amps {
        const out: Amps = {};
        this.list = this.list.filter((p) => now < p.start + p.dur);
        for (const p of this.list) {
            const w = p.shape((now - p.start) / p.dur);
            if (!w) continue;
            for (const key in p.amps)
                out[key] = (out[key] ?? 0) + p.amps[key]! * w;
        }
        return out;
    }
}

// Where the camera stands to frame the character (ADR 0054): as VTubers
// frame theirs, the head big with a little room above the hair and the bottom
// edge across the chest. On a wide stage the figure stands left of centre, as
// the portrait packs draw theirs, so the right side stays free for the clock
// and cards.

/** The rest pose, measured once the model loads: head position and torso, in metres. */
export interface Figure {
    x: number;
    z: number;
    /** The head bone's height. */
    head: number;
    /** Head bone to hips, at least 0.3. */
    torso: number;
}

/**
 * Whether a morph target is VRoid's face morph `Fcl_<part>`, as VRoid exports
 * name them, sometimes behind a mesh prefix ("Face.M_F00_000_00_Fcl_BRW_Sorrow").
 */
export const isVroidMorph = (name: string, part: string) =>
    name === `Fcl_${part}` || name.endsWith(`_Fcl_${part}`);

/** A stage at least this much wider than tall places the figure left of centre. */
export const WIDE_ASPECT = 1.25;
/** The figure's centre on a wide stage, as a fraction of the stage's width. */
export const WIDE_X = 0.3;

/**
 * The bust, in torso lengths from the head bone: the top edge `above` it (a
 * VRoid head's hair reaches about 0.47-0.51, its eyes 0.13), the bottom edge
 * `below` it (across the chest: the upper chest bone is about 0.39 down), and
 * the least width a narrow stage shows, which keeps the shoulders inside.
 */
export const BUST = { above: 0.53, below: 0.55, width: 1 } as const;

/**
 * The camera's position for a stage of `aspect` (width / height) and a
 * vertical field of view of `fov` degrees. The camera looks straight down
 * -Z, at its own x and y.
 */
export function frameBust(
    figure: Figure,
    aspect: number,
    fov: number,
): { x: number; y: number; z: number } {
    // A narrow stage is as wide as the shoulders need, so it shows more below.
    const height =
        figure.torso * Math.max(BUST.above + BUST.below, BUST.width / aspect);
    const distance = height / 2 / Math.tan((fov * Math.PI) / 360);
    // Moving the camera right moves the figure left on the stage.
    const shift = aspect >= WIDE_ASPECT ? height * aspect * (0.5 - WIDE_X) : 0;
    return {
        x: figure.x + shift,
        y: figure.head + figure.torso * BUST.above - height / 2,
        z: figure.z + distance,
    };
}

interface Settable {
    set(x: number, y: number, z: number): unknown;
}

// The bounce lifts the whole figure, and squashes it about the hips.
export function placeFigure(
    scene: { scale: Settable; position: Settable },
    origin: { x: number; y: number; z: number },
    figure: Figure,
    motion: { lift: number; squash: number },
): void {
    const tall = 1 - motion.squash;
    const wide = 1 + motion.squash / 2;
    const hips = figure.head - figure.torso;
    scene.scale.set(wide, tall, wide);
    scene.position.set(
        origin.x + figure.x * (1 - wide),
        origin.y + hips * (1 - tall) + motion.lift * figure.torso,
        origin.z + figure.z * (1 - wide),
    );
}
