import type { Mood } from "./moods";

type Weight = Partial<Record<Mood, number>>;
type Angles = [number, number, number];

const unit = (t: number) => Math.max(0, Math.min(1, t));
const ease = (x: number) => {
    const t = unit(x);
    return t * t * t * (10 + t * (6 * t - 15));
};

// Use elapsed time, not frame count. The look holds long enough to be
// readable, and the chest follows the head a little later.
function hold(t: number, a: number, b: number, c: number, d: number) {
    return ease((t - a) / (b - a)) - ease((t - c) / (d - c));
}

export function idlePose(seconds: number, weight = 1) {
    const time = Number.isFinite(seconds) ? Math.max(0, seconds) : 0;
    const t = time % 28;
    const flip = Math.floor(time / 28) % 2 ? -1 : 1;
    const mix = unit(weight);
    const gaze = (s: number) =>
        flip *
        mix *
        (-hold(s, 0.95, 1.97, 3.06, 4.35) +
            0.82 * hold(s, 5.45, 6.36, 7.15, 8.67) +
            0.58 * hold(s, 16.27, 17.37, 18.57, 19.82) -
            0.85 * hold(s, 20.6, 21.74, 23.62, 25.16));
    const look = gaze(t);
    const follow = gaze(t - 0.19);
    const gather = mix * hold(t, 9.7, 10.34, 10.4, 11.14);
    const stretch = mix * hold(t, 10.37, 11.78, 12.55, 14.14);
    const lift = mix * hold(t, 10.63, 12.05, 12.8, 14.45);
    const settle = mix * hold(t, 13.28, 14.08, 14.19, 15.44);
    const interest = mix * hold(t, 21.15, 22.05, 23.2, 24.8);
    const head: Angles = [
        2.8 * gather - 7.5 * lift + 1.5 * settle + 1.9 * look + 2.1 * interest,
        12.5 * look + flip * 2.5 * lift,
        -2.15 * look + flip * (3.3 * interest - 2.5 * stretch),
    ];
    const body: Angles = [
        1.1 * gather - 2.15 * stretch + 0.48 * settle,
        2.45 * follow,
        0.68 * follow + flip * 0.65 * stretch,
    ];
    return { head, body, squash: 0.0025 * gather - 0.003 * stretch };
}

// These are small additive accents. The expression stays on its own layer
// so capturing a pose mid-gesture never applies a head tilt twice.
const accents: Record<Mood, Angles> = {
    angry: [3.2, 0, 0],
    happy: [-2.5, 0, -2],
    sad: [4.3, -1, -3],
    annoyed: [0, 4, -3],
    confused: [-1, -2.5, 8],
    surprised: [-3.8, 0, 0],
};
export function moodTilt(moods: Weight, bow: number): Angles {
    const angles: Angles = [0, 0, 0];
    for (const m of Object.keys(accents) as Mood[]) {
        const k = (moods[m] ?? 0) * (1 - unit(bow));
        for (let i = 0; i < 3; i++) angles[i]! += accents[m][i]! * k;
    }
    return angles;
}

// Crossfade from the actual blend on screen even if a second selection
// interrupts the first one. No persistent easing tail at neutral.
export function createMoodBlend() {
    let last: Mood | undefined;
    let source: Weight = {};
    let start = 0;
    const at = (time: number) => {
        const t = ease((time - start) / 0.44);
        if (t === 1) return last ? { [last]: 1 } : {};
        const out: Weight = {};
        for (const name of Object.keys(accents) as Mood[]) {
            const weight =
                (source[name] ?? 0) * (1 - t) + (last === name ? t : 0);
            if (weight > 0) out[name] = weight;
        }
        return out;
    };
    return (target: Mood | undefined, time: number): Weight => {
        if (target !== last) {
            source = at(time);
            start = time;
            last = target;
        }
        return at(time);
    };
}
