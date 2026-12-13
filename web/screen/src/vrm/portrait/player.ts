import { Euler, Quaternion, MathUtils, type WebGLRenderer } from "three";
import { installCage } from "./cage";
import { keys as cageKeys, type CageData } from "./cage-data";
import type { VRM } from "@pixiv/three-vrm";
import { createArcs, type ArcSample } from "./arcs";
import { face } from "./expressions";
import { applyMood, type Mood } from "./moods";
import { idlePose, moodTilt } from "./presence";
import type { Emote } from "../emote";

const joints = [
    "leftUpperArm",
    "leftLowerArm",
    "leftHand",
    "rightUpperArm",
    "rightLowerArm",
    "rightHand",
    "head",
] as const;
type Angles = [number, number, number];
interface Key {
    label: string;
    effort?: number;
    wave?: number;
    bones: Record<(typeof joints)[number], Angles>;
    expressions: Record<string, number>;
    lean: Angles;
}
interface Profile {
    version: 1;
    rest: number;
    frame: { width: number; height: number; center: number };
    poses: Key[];
    arcs: unknown;
    follow?: { bone: string; angles: Angles }[];
    // Other emote names and the pose each plays, such as happy → cheer.
    aliases?: Record<string, string>;
}
interface Controls {
    idle?: number;
    idleWeight?: number;
    mood?: Mood;
    moods?: Partial<Record<Mood, number>>;
    blink?: number;
    naturalBlink?: number;
    sweep?: number;
    speech?: { key: string; amount: number } | null;
    still?: boolean;
    energy?: number;
}
const limit = (v: unknown, max: number): v is number =>
    typeof v === "number" && Math.abs(v) <= max;
const vec = (v: unknown, max: number) =>
    Array.isArray(v) && v.length === 3 && v.every((n) => limit(n, max));

// This model extension contains data only. An incomplete or unrecognized
// profile takes the ordinary VRM path, including user-supplied emotes.
export function readProfile(value: unknown): Profile | undefined {
    const m = value as Profile | undefined;
    if (
        m?.version !== 1 ||
        !Array.isArray(m.poses) ||
        !m.poses.length ||
        m.poses.length > 24 ||
        !Number.isInteger(m.rest) ||
        !m.poses[m.rest]
    )
        return;
    const f = m.frame;
    if (
        !f ||
        !limit(f.center, 5) ||
        ![f.height, f.width].every((n) => limit(n, 8) && n > 0.1)
    )
        return;
    if (
        m.follow !== undefined &&
        (!Array.isArray(m.follow) ||
            m.follow.length > 16 ||
            !m.follow.every(
                (n) =>
                    typeof n?.bone === "string" &&
                    /^hair[A-Za-z0-9_]{1,40}$/.test(n.bone) &&
                    vec(n.angles, 10),
            ))
    )
        return;
    const seen = new Set<string>();
    for (const k of m.poses) {
        if (
            typeof k?.label !== "string" ||
            !/^[a-z][a-z0-9_]{0,31}$/.test(k.label) ||
            seen.has(k.label) ||
            (k.wave !== undefined && !limit(k.wave, 12)) ||
            (k.effort !== undefined &&
                (!limit(k.effort, 1.4) || k.effort < 0)) ||
            !vec(k.lean, 15) ||
            !joints.every((j) => vec(k.bones?.[j], 360)) ||
            !k.expressions ||
            typeof k.expressions !== "object" ||
            Array.isArray(k.expressions) ||
            Object.keys(k.expressions).length > 32 ||
            !Object.entries(k.expressions).every(
                ([name, n]) =>
                    /^[a-zA-Z][a-zA-Z0-9_]{0,31}$/.test(name) &&
                    limit(n, 1) &&
                    n >= 0,
            )
        )
            return;
        seen.add(k.label);
    }
    const a = m.aliases;
    if (
        a !== undefined &&
        (!a ||
            typeof a !== "object" ||
            Array.isArray(a) ||
            Object.keys(a).length > 64 ||
            !Object.entries(a).every(
                ([name, label]) =>
                    /^[a-z][a-z0-9_]{0,39}$/.test(name) &&
                    typeof label === "string" &&
                    seen.has(label),
            ))
    )
        return;
    return m;
}
const deg = Math.PI / 180;
const rotation = ([x, y, z]: Angles) =>
    new Quaternion().setFromEuler(new Euler(x * deg, y * deg, z * deg));
const ease = (t: number, a: number, b: number) => MathUtils.smoothstep(t, a, b);
const pulse = (t: number, a: number, b: number, c: number) =>
    ease(t, a, b) * (1 - ease(t, b, c));

// How long a reached pose stays before it eases back.
const HOLD_MS = 1600;

// A portrait waves at the elbow while the paw is up. The built-in track
// spends much of its 1.9 s lifting and lowering a humanoid hand. Give the
// authored arc two legible sweeps without delaying the initial lift.
export function portraitTiming(
    pose: Pick<Key, "label" | "wave"> | undefined,
    elapsed: number,
    emote?: Pick<Emote, "duration_ms" | "loop">,
) {
    const duration = emote?.duration_ms ?? 3600;
    const phase = emote?.loop ? elapsed % duration : elapsed;
    const travel = Math.min(1150, duration * 0.32);
    const wave =
        pose?.label === "wave" &&
        pose.wave &&
        !emote?.loop &&
        duration === 1900;
    // A pose stays at least HOLD_MS once reached: the built-in faces are
    // shorter than a portrait's reach and fell before anyone saw them.
    const drop = wave
        ? travel + HOLD_MS
        : Math.max(duration * 0.66, travel + HOLD_MS);
    const hold = wave
        ? MathUtils.clamp((phase - travel) / HOLD_MS, 0, 1)
        : MathUtils.clamp((phase / duration - 0.32) / 0.34, 0, 1);
    const weight = wave
        ? ease(hold, 0, 0.12) * (1 - ease(hold, 0.88, 1))
        : pulse(hold, 0, 0.32, 1);
    return {
        travel,
        returning: phase >= drop,
        sweep: Math.sin(4 * Math.PI * hold) * weight,
    };
}

interface Snapshot {
    q: Quaternion[];
    effort: number;
    wave: number;
    compression: number;
    flex: number;
    lean: Angles;
    weights: Record<string, number>;
    arms: ArcSample | undefined;
}

export function createPlayer(
    vrm: VRM,
    value: unknown,
    lattice?: { renderer: WebGLRenderer; data: CageData },
) {
    const profile = readProfile(value);
    if (!profile || !vrm.expressionManager) return;
    const { poses, frame, rest } = profile;
    const nodes = joints.map((j) => vrm.humanoid.getNormalizedBoneNode(j));
    const trunk = (["spine", "chest", "upperChest"] as const).map((n) =>
        vrm.humanoid.getNormalizedBoneNode(n),
    );
    const arcs = createArcs(vrm, profile.arcs);
    const cage =
        lattice && poses.length === cageKeys
            ? installCage(lattice.renderer, vrm.scene, lattice.data)
            : undefined;
    const base = vrm.scene.scale.clone();
    const follow = (profile.follow ?? []).flatMap((spec) => {
        const node = vrm.scene.getObjectByName(spec.bone);
        return node
            ? [{ node, base: node.quaternion.clone(), angles: spec.angles }]
            : [];
    });
    const weights = [
        ...new Set(poses.flatMap((k) => Object.keys(k.expressions))),
    ];
    const keys: Snapshot[] = poses.map((k) => {
        arcs?.reset();
        const q = joints.map((j) => rotation(k.bones[j]));
        nodes.forEach((node, i) => node?.quaternion.copy(q[i]!));
        vrm.humanoid.update();
        face(vrm, k.expressions);
        vrm.scene.updateMatrixWorld(true);
        return {
            q,
            wave: k.wave ?? 0,
            compression: 0,
            flex: 0,
            effort: k.effort ?? 1,
            lean: k.lean,
            weights: k.expressions,
            arms: arcs?.sample(),
        };
    });
    let live = keys[rest]!;
    // Endpoints are captured in chest space. The body can lead the reach
    // without unpinning the shoulders or dragging the feet along with it.
    function blend(
        a: Snapshot,
        b: Snapshot,
        t: number,
        clock: number,
        opts: Controls = {},
    ) {
        const p = a === b ? 1 : MathUtils.clamp(t, 0, 1);
        const arm = ease(p, 0.07, 0.95),
            torso = ease(p, 0.035, 0.79),
            head = ease(p, 0.13, 0.94);
        const effort = b.effort;
        const delay = 0.05 * (1 - effort);
        const gather = effort * pulse(p, 0, 0.135 + delay, 0.36),
            drive = effort * pulse(p, 0.17, 0.48 + delay, 0.72);
        const land = effort * pulse(p, 0.53, 0.755 + delay, 0.92),
            settle = effort * pulse(p, 0.79, 0.902, 1);
        // A second, delayed pulse flexes the spring joints after the chest
        // changes direction. Analytic timing keeps scrubbing deterministic.
        const carry = 1 - ease(p, 0, 0.34);
        const swing =
            a.flex * carry +
            effort *
                (pulse(p, 0.065, 0.235, 0.45) -
                    pulse(p, 0.32, 0.585, 0.81) +
                    0.69 * pulse(p, 0.64, 0.838, 1));
        follow.forEach(({ node, base, angles }, i) => {
            const flex =
                swing +
                (opts.still ? 0 : 0.2 * Math.sin(clock * 2.4 + i * 0.67));
            node.quaternion
                .copy(base)
                .multiply(
                    rotation([
                        angles[0] * flex,
                        angles[1] * flex,
                        angles[2] * flex,
                    ]),
                );
        });
        const idle =
            opts.idle === undefined
                ? undefined
                : idlePose(opts.idle, opts.idleWeight);
        const breath = opts.still ? 0 : Math.sin(clock * 1.76);
        const voice = opts.energy ?? 0;
        const compression =
            a.compression * carry +
            0.008 * gather -
            0.006 * drive +
            0.007 * land -
            0.002 * settle -
            0.0026 * breath -
            0.003 * voice +
            (idle?.squash ?? 0);
        vrm.scene.scale.copy(base);
        vrm.scene.scale.y *= 1 - compression;
        vrm.scene.scale.x *= 1 + compression * 0.46;
        vrm.scene.scale.z *= 1 + compression * 0.46;
        const lean: Angles = [0, 0, 0];
        for (let i = 0; i < 3; i++)
            lean[i] =
                MathUtils.lerp(a.lean[i]!, b.lean[i]!, torso) +
                (idle?.body[i] ?? 0);
        const shift = MathUtils.clamp((b.lean[2] - a.lean[2]) * 0.6, -1, 1);
        lean[0] +=
            1.35 * gather -
            1.05 * drive +
            0.86 * land -
            0.26 * settle +
            0.19 * breath +
            0.34 * voice;
        lean[2] +=
            shift *
            (-1.2 * gather + 1.05 * drive - 0.47 * land + 0.14 * settle);
        trunk.forEach((node, i) => {
            const f = deg * [0.54, 0.32, 0.14][i]!;
            node?.rotation.set(lean[0] * f, lean[1] * f, lean[2] * f);
        });
        const q = nodes.map((node, i) => {
            const isHead = joints[i] === "head";
            const r = a.q[i]!.clone().slerp(b.q[i]!, isHead ? head : arm);
            if (isHead)
                r.multiply(
                    rotation([
                        -0.94 * gather +
                            1.1 * drive -
                            0.91 * land +
                            0.45 * settle,
                        0,
                        -0.52 * shift * drive,
                    ]),
                );
            if (isHead && idle) r.multiply(rotation(idle.head));
            node?.quaternion.copy(r);
            return r;
        });
        const w: Record<string, number> = {};
        for (const key of weights)
            w[key] = MathUtils.lerp(
                a.weights[key] ?? 0,
                b.weights[key] ?? 0,
                arm,
            );
        const moods =
            opts.moods ?? (opts.mood ? { [opts.mood]: 1 } : undefined);
        if (moods && Object.keys(moods).length > 0) {
            const bowed = w.fit05 ?? 0;
            nodes[joints.indexOf("head")]?.quaternion.multiply(
                rotation(moodTilt(moods, bowed)),
            );
        }
        const blinkTime = (clock + 1.44) % 3.67;
        const blink =
            opts.naturalBlink ??
            (opts.still ? 0 : pulse(blinkTime, 0, 0.069, 0.2));
        vrm.humanoid.update();
        face(
            vrm,
            applyMood(w, moods),
            opts.blink === undefined ? blink : { force: opts.blink },
            opts.speech,
        );
        vrm.scene.updateMatrixWorld(true);
        const flick = (p === 0 ? a.wave : b.wave) * deg * (opts.sweep ?? 0);
        if (arcs && a.arms && b.arms) arcs.move(a.arms, b.arms, arm, flick);
        const held: Angles = [
            lean[0] - 0.19 * breath - 0.34 * voice,
            lean[1],
            lean[2],
        ];
        live = {
            q,
            wave: 0,
            effort,
            compression: compression + 0.0026 * breath + 0.003 * voice,
            flex: swing,
            weights: w,
            lean: held,
            arms: undefined,
        };
    }
    function sample(
        from: number,
        to: number,
        t: number,
        clock: number,
        opts?: Controls,
    ) {
        cage?.sample(from, to, t);
        blend(keys[from]!, keys[to]!, t, clock, opts);
    }
    // An interrupted gesture starts from the visible mesh, including an
    // in-flight paw arc, rather than returning through the bind pose.
    let start = keys[rest]!;
    function capture() {
        cage?.capture();
        start = { ...live, arms: arcs?.sample() };
    }
    function reach(to: number, t: number, clock: number, opts?: Controls) {
        cage?.reach(to, t);
        blend(start, keys[to]!, t, clock, opts);
    }
    sample(rest, rest, 1, 0, { still: true });
    // The pose an emote plays: its own name, else the pack's alias for it.
    const aliases = new Map(Object.entries(profile.aliases ?? {}));
    const index = (label?: string) => poses.findIndex((k) => k.label === label);
    const find = (name: string | undefined) => {
        const own = index(name);
        return own < 0 && name !== undefined ? index(aliases.get(name)) : own;
    };
    return {
        poses,
        frame,
        rest,
        find,
        sample,
        capture,
        reach,
        curved: !!arcs,
        cage,
    };
}
