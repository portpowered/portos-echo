// The emote player's sampler (docs/emotes.md): pure, so a definition can be
// checked at any time without a model or a clock. It answers, for one moment
// of a show, every channel's place between two of its keys; a key that is the
// character's own state pose is `null`, which the runtime resolves to the pose
// it drew this frame.

export type Ease = "linear" | "in" | "out" | "inOut";
export type Vec3 = [number, number, number];
export type HandShape =
    | "relaxed"
    | "open"
    | "fist"
    | "point"
    | "peace"
    | "three"
    | "four"
    | "thumbs_up"
    | "middle_finger";
export type Side = "left" | "right";
export interface Look {
    yaw: number;
    pitch: number;
}
export interface Keyframe {
    t_ms: number;
    ease?: Ease;
    bones?: Record<string, Vec3>;
    expressions?: Record<string, number>;
    look?: Look;
    hands?: Partial<Record<Side, HandShape>>;
}
export interface Emote {
    format: 1;
    name: string;
    duration_ms: number;
    loop: boolean;
    keyframes: Keyframe[];
}

// A channel between two keys: `from` at u = 0, `to` at u = 1. A null end is
// the state pose.
export interface Mix<V> {
    from: V | null;
    to: V | null;
    u: number;
}
export interface Sample {
    // The show's blend: 0 is the state pose alone, 1 the emote alone.
    weight: number;
    bones: Map<string, Mix<Vec3>>;
    expressions: Map<string, Mix<number>>;
    look: Mix<Look> | undefined;
    hands: Map<Side, Mix<HandShape>>;
}

export const BLEND_IN_MS = 200;
export const BLEND_OUT_MS = 300;
export const HAND_BLEND_MS = 150;
// While the voice speaks, lip sync owns these.
export const VISEMES = ["aa", "ih", "ou", "ee", "oh"] as const;
export const BLINKS = ["blink", "blinkLeft", "blinkRight"] as const;
export const HAND_SHAPES: readonly HandShape[] = [
    "relaxed",
    "open",
    "fist",
    "point",
    "peace",
    "three",
    "four",
    "thumbs_up",
    "middle_finger",
];
// The bones an emote may turn, and each component's limit in degrees.
export const BONE_LIMITS: Readonly<Record<string, number>> = {
    hips: 30,
    spine: 45,
    chest: 45,
    upperChest: 45,
    neck: 80,
    head: 80,
    leftShoulder: 45,
    rightShoulder: 45,
    leftUpperArm: 180,
    rightUpperArm: 180,
    leftLowerArm: 180,
    rightLowerArm: 180,
    leftHand: 90,
    rightHand: 90,
};
const EXPRESSIONS = new Set<string>([
    "happy",
    "angry",
    "sad",
    "relaxed",
    "surprised",
    ...VISEMES,
    ...BLINKS,
]);
const NAME = /^[a-z][a-z0-9_]{0,31}$/;

const clamp = (x: number, lo = 0, hi = 1) => Math.min(hi, Math.max(lo, x));
const lerp = (a: number, b: number, u: number) => a + (b - a) * u;

export function ease(kind: Ease | undefined, u: number): number {
    const x = clamp(u);
    switch (kind) {
        case "linear":
            return x;
        case "in":
            return x * x;
        case "out":
            return 1 - (1 - x) * (1 - x);
        default:
            return x * x * (3 - 2 * x);
    }
}

// The time within one pass: a looping emote repeats, one that does not holds
// its last keyframe.
export function passTime(emote: Emote, elapsed: number): number {
    const length = emote.duration_ms;
    if (elapsed <= 0) return 0;
    if (!emote.loop) return Math.min(elapsed, length);
    return elapsed % length;
}

// In over the first 200 ms; out over the 300 ms before `end`, once the show's
// end is known.
export function envelope(elapsed: number, end?: number): number {
    const into = ease("inOut", elapsed / BLEND_IN_MS);
    if (end === undefined) return into;
    return into * ease("inOut", (end - elapsed) / BLEND_OUT_MS);
}

export interface Key<V> {
    t: number;
    v: V | null;
    ease: Ease | undefined;
}
export interface Tracks {
    emote: Emote;
    bones: Map<string, Key<Vec3>[]>;
    expressions: Map<string, Key<number>[]>;
    look: Key<Look>[];
    hands: Map<Side, Key<HandShape>[]>;
}

function finite(value: unknown): value is number {
    return typeof value === "number" && Number.isFinite(value);
}

function record(value: unknown): Record<string, unknown> | undefined {
    return value && typeof value === "object" && !Array.isArray(value)
        ? (value as Record<string, unknown>)
        : undefined;
}

function vec3(value: unknown, limit: number): Vec3 | undefined {
    if (!Array.isArray(value) || value.length !== 3) return undefined;
    if (!value.every(finite)) return undefined;
    const [x, y, z] = value as number[];
    return [
        clamp(x!, -limit, limit),
        clamp(y!, -limit, limit),
        clamp(z!, -limit, limit),
    ];
}

function keyframe(key: Record<string, unknown>): Keyframe {
    const frame: Keyframe = { t_ms: key.t_ms as number };
    if (["linear", "in", "out", "inOut"].includes(key.ease as string))
        frame.ease = key.ease as Ease;
    const bones = record(key.bones);
    if (bones) {
        frame.bones = {};
        for (const [name, angles] of Object.entries(bones)) {
            const limit = BONE_LIMITS[name];
            const value = limit ? vec3(angles, limit) : undefined;
            if (value) frame.bones[name] = value;
        }
    }
    const expressions = record(key.expressions);
    if (expressions) {
        frame.expressions = {};
        for (const [name, weight] of Object.entries(expressions))
            if (EXPRESSIONS.has(name) && finite(weight))
                frame.expressions[name] = clamp(weight);
    }
    const look = record(key.look);
    if (look && finite(look.yaw) && finite(look.pitch))
        frame.look = {
            yaw: clamp(look.yaw, -40, 40),
            pitch: clamp(look.pitch, -30, 30),
        };
    const hands = record(key.hands);
    if (hands) {
        frame.hands = {};
        for (const side of ["left", "right"] as const)
            if (HAND_SHAPES.includes(hands[side] as HandShape))
                frame.hands[side] = hands[side] as HandShape;
    }
    return frame;
}

// The server validates every definition; the page still reads one it cannot
// use as nothing to play, never as an exception. Unknown fields are dropped.
export function readEmote(value: unknown): Emote | undefined {
    const raw = record(value);
    if (!raw || raw.format !== 1 || typeof raw.name !== "string") return;
    if (!NAME.test(raw.name) || !finite(raw.duration_ms)) return;
    if (raw.duration_ms <= 0 || !Array.isArray(raw.keyframes)) return;
    const keyframes: Keyframe[] = [];
    let last = -Infinity;
    for (const item of raw.keyframes) {
        const key = record(item);
        if (!key || !finite(key.t_ms) || key.t_ms <= last) return;
        last = key.t_ms;
        keyframes.push(keyframe(key));
    }
    if (keyframes.length < 2) return;
    return {
        format: 1,
        name: raw.name,
        duration_ms: raw.duration_ms,
        loop: raw.loop === true,
        keyframes,
    };
}

// How long an emote takes to leave the pose under it: until its first
// keyframe that names a channel, and at least its blend-in. An emote that
// replaces another holds the old one under it this long (docs/emotes.md).
export function lead(emote: Emote): number {
    const first = emote.keyframes.find((frame) => !empty(frame));
    return Math.max(BLEND_IN_MS, first?.t_ms ?? 0);
}

// A keyframe that names no channel returns every channel to the state pose.
function empty(frame: Keyframe): boolean {
    const none = (value: object | undefined) =>
        !value || Object.keys(value).length === 0;
    return (
        none(frame.bones) &&
        none(frame.expressions) &&
        !frame.look &&
        none(frame.hands)
    );
}

function push<V>(map: Map<string, Key<V>[]>, name: string, key: Key<V>) {
    const keys = map.get(name);
    if (keys) keys.push(key);
    else map.set(name, [key]);
}

// Each channel's keys: the keyframes that name it, and every empty one.
export function compile(emote: Emote): Tracks {
    const bones = new Map<string, Key<Vec3>[]>();
    const expressions = new Map<string, Key<number>[]>();
    const look: Key<Look>[] = [];
    const hands = new Map<string, Key<HandShape>[]>();
    for (const frame of emote.keyframes) {
        const base = { t: frame.t_ms, ease: frame.ease };
        for (const [name, v] of Object.entries(frame.bones ?? {}))
            push(bones, name, { ...base, v });
        for (const [name, v] of Object.entries(frame.expressions ?? {}))
            push(expressions, name, { ...base, v });
        if (frame.look) look.push({ ...base, v: frame.look });
        for (const [side, v] of Object.entries(frame.hands ?? {}))
            push(hands, side, { ...base, v });
    }
    const tracks: Key<unknown>[][] = [
        ...bones.values(),
        ...expressions.values(),
        look,
        ...hands.values(),
    ];
    for (const frame of emote.keyframes) {
        if (!empty(frame)) continue;
        for (const keys of tracks)
            keys.push({ t: frame.t_ms, v: null, ease: frame.ease });
    }
    for (const keys of tracks) keys.sort((a, b) => a.t - b.t);
    return {
        emote,
        bones,
        expressions,
        look,
        hands: hands as Map<Side, Key<HandShape>[]>,
    };
}

// A continuous track: eased between the keys around `t`, held outside them.
export function track<V>(keys: Key<V>[], t: number): Mix<V> | undefined {
    const first = keys[0];
    const last = keys[keys.length - 1];
    if (!first || !last) return undefined;
    if (t <= first.t) return { from: first.v, to: first.v, u: 1 };
    if (t >= last.t) return { from: last.v, to: last.v, u: 1 };
    let index = 1;
    while (keys[index]!.t < t) index++;
    const a = keys[index - 1]!;
    const b = keys[index]!;
    return { from: a.v, to: b.v, u: ease(b.ease, (t - a.t) / (b.t - a.t)) };
}

// A hand switches shape at its key and blends over 150 ms.
export function handTrack(
    keys: Key<HandShape>[],
    t: number,
): Mix<HandShape> | undefined {
    if (!keys[0]) return undefined;
    let index = 0;
    while (keys[index + 1] && keys[index + 1]!.t <= t) index++;
    const key = keys[index]!;
    if (index === 0) return { from: key.v, to: key.v, u: 1 };
    return {
        from: keys[index - 1]!.v,
        to: key.v,
        u: clamp((t - key.t) / HAND_BLEND_MS),
    };
}

export interface SampleOptions {
    // When the show ends: it blends out over the 300 ms before.
    end?: number;
    // Lip sync owns the visemes while the voice speaks.
    speaking?: boolean;
}

export function sample(
    tracks: Tracks,
    elapsed: number,
    options: SampleOptions = {},
): Sample {
    const t = passTime(tracks.emote, elapsed);
    const bones = new Map<string, Mix<Vec3>>();
    for (const [name, keys] of tracks.bones) {
        const mix = track(keys, t);
        if (mix) bones.set(name, mix);
    }
    const expressions = new Map<string, Mix<number>>();
    for (const [name, keys] of tracks.expressions) {
        if (options.speaking && (VISEMES as readonly string[]).includes(name))
            continue;
        const mix = track(keys, t);
        if (mix) expressions.set(name, mix);
    }
    // A hand switched by the last keyframe finishes its blend after the pass.
    const handT = tracks.emote.loop ? t : Math.max(0, elapsed);
    const hands = new Map<Side, Mix<HandShape>>();
    for (const [side, keys] of tracks.hands) {
        const mix = handTrack(keys, handT);
        if (mix) hands.set(side, mix);
    }
    return {
        weight: Math.max(0, envelope(elapsed, options.end)),
        bones,
        expressions,
        look: track(tracks.look, t),
        hands,
    };
}

// The emote sets a blink: the face's own blinks wait.
export function setsBlink(sample: Sample): boolean {
    return (
        sample.weight > 0 && BLINKS.some((name) => sample.expressions.has(name))
    );
}

// A scalar channel resolved against the state pose's value, then blended.
export function mixNumber(
    mix: Mix<number>,
    state: number,
    weight: number,
): number {
    const value = lerp(mix.from ?? state, mix.to ?? state, mix.u);
    return lerp(state, value, weight);
}
