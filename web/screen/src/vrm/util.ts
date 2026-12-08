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
