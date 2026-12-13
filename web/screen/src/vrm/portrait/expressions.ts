import { eyeShape, moodDetails, mouthLift } from "./moods";
import type { VRM, VRMExpressionManager } from "@pixiv/three-vrm";
import {
    DynamicDrawUsage,
    Float32BufferAttribute,
    type BufferAttribute,
    type InterleavedBufferAttribute,
    type SkinnedMesh,
} from "three";

type Section = [height: number, radius: number, front: number, back: number];

interface FaceProfile {
    pixelsPerMeter: number;
    groundPixel: number;
    profile: Section[];
    eye: {
        center: number;
        radius: number;
        centerY: number;
        tilt: number;
        curve: number;
        surpriseDx: number;
        surpriseDy: number;
        surpriseDr: number;
        irisVMin: number;
        recess: number;
    };
    lipOffset: { happy: number; relaxed: number; surprised: number };
}

const moods = ["happy", "surprised", "relaxed", "angry", "sad"];
const vowels = ["aa", "ih", "ee", "oh", "ou"];
const sides = ["blinkLeft", "blinkRight"];
const clamp = (value?: number) => Math.max(0, Math.min(1, value || 0));

function ease(value: number): number {
    const t = clamp(value);
    return t * t * (3 - 2 * t);
}

function valid(data: unknown): data is FaceProfile {
    if (!data || typeof data !== "object") return false;
    const p = data as FaceProfile;
    if (
        !Number.isFinite(p.pixelsPerMeter) ||
        p.pixelsPerMeter <= 0 ||
        !Number.isFinite(p.groundPixel) ||
        !p.eye ||
        !p.lipOffset ||
        !Array.isArray(p.profile) ||
        p.profile.length < 2
    )
        return false;
    const e = p.eye;
    return (
        [
            e.center,
            e.radius,
            e.centerY,
            e.tilt,
            e.curve,
            e.surpriseDx,
            e.surpriseDy,
            e.surpriseDr,
            e.irisVMin,
            e.recess,
            p.lipOffset.happy,
            p.lipOffset.relaxed,
            p.lipOffset.surprised,
        ].every(Number.isFinite) &&
        e.radius > 0 &&
        e.radius + e.surpriseDr > 0 &&
        p.profile.every(
            (row, i) =>
                Array.isArray(row) &&
                row.length === 4 &&
                row.every(Number.isFinite) &&
                row[1] > 0 &&
                (!i || row[0] > p.profile[i - 1]![0]),
        )
    );
}

// Interpolate the artist's cross sections with the same Hermite tangents as
// the exporter. The eyelid and pupil must travel along the curved face.
function surface(profile: Section[]) {
    const slopes = profile.map((p, i) => {
        const a = profile[Math.max(i - 1, 0)]!;
        const b = profile[Math.min(i + 1, profile.length - 1)]!;
        return p.map((_, k) => (b[k]! - a[k]!) / (b[0] - a[0]));
    });
    return (x: number, h: number) => {
        let i = 0;
        while (i < profile.length - 2 && profile[i + 1]![0] < h) ++i;
        const a = profile[i]!,
            b = profile[i + 1]!,
            d = b[0] - a[0];
        const t = clamp((h - a[0]) / d),
            s = 1 - t;
        const section = (k: number) =>
            s * s * (1 + 2 * t) * a[k]! +
            t * t * (1 + 2 * s) * b[k]! +
            d * s * t * (s * slopes[i]![k]! - t * slopes[i + 1]![k]!);
        const radius = section(1),
            front = section(2),
            back = section(3);
        const chord = Math.sqrt(Math.max(0, 1 - (x * x) / (radius * radius)));
        return ((back - front) * chord - front - back) / 2;
    };
}

function eyelid(spec: FaceProfile, x: number, surprise: number) {
    const { eye, pixelsPerMeter, groundPixel } = spec;
    const center = eye.center + eye.surpriseDx * surprise;
    const u =
        (Math.abs(x) * pixelsPerMeter - center) /
        (eye.radius + eye.surpriseDr * surprise);
    return (
        (groundPixel -
            eye.centerY -
            eye.surpriseDy * surprise +
            eye.tilt * u +
            eye.curve * u * u) /
        pixelsPerMeter
    );
}

function copy(attr: BufferAttribute | InterleavedBufferAttribute) {
    const out = new Float32Array(attr.count * 3);
    for (let i = 0; i < attr.count; ++i) {
        out[i * 3] = attr.getX(i);
        out[i * 3 + 1] = attr.getY(i);
        out[i * 3 + 2] = attr.getZ(i);
    }
    return out;
}

const moves = (p: Float32Array, j: number) =>
    p[j] !== 0 || p[j + 1] !== 0 || p[j + 2] !== 0;

function prepare(vrm: VRM, manager: VRMExpressionManager) {
    const spec: unknown = vrm.scene.userData.portosMotion?.face;
    if (!valid(spec)) return null;
    const meshes: SkinnedMesh[] = [];
    vrm.scene.traverse((o) => {
        const mesh = o as SkinnedMesh;
        const dict = mesh.morphTargetDictionary;
        if (
            mesh.isSkinnedMesh &&
            dict &&
            [...moods, ...sides, "aa"].every((k) => k in dict)
        )
            meshes.push(mesh);
    });
    const mesh = meshes[0];
    if (!mesh) return null;
    const geo = mesh.geometry,
        dict = mesh.morphTargetDictionary!;
    const source = geo.getAttribute("position"),
        uv = geo.getAttribute("uv");
    if (!geo.index || !source || !uv || !geo.morphTargetsRelative) return null;
    const delta: Record<string, Float32Array> = {};
    for (const key of [...moods, ...sides, "aa"]) {
        const attr = geo.morphAttributes.position?.[dict[key]!];
        if (!attr || attr.count !== source.count) return null;
        delta[key] = copy(attr);
    }
    const look = geo.morphAttributes.position?.[dict.lookLeft!];
    if (look && look.count === source.count) delta.lookLeft = copy(look);
    const rest = copy(source);
    const pos = new Float32BufferAttribute(rest, 3).setUsage(DynamicDrawUsage);
    geo.setAttribute("position", pos);
    const depth = surface(spec.profile);
    const eyes = [];
    const lips = [];
    const region = new Uint8Array(source.count);
    for (let v = 0; v < source.count; v++) {
        const j = v * 3;
        const key = sides.find((k) => moves(delta[k]!, j));
        if (key) {
            const x = rest[j]!,
                y = rest[j + 1]!;
            const lid = y + delta[key]![j + 1]! - eyelid(spec, x, 0);
            const iris = uv.getY(v) > spec.eye.irisVMin;
            eyes.push({
                j,
                key,
                lid,
                iris,
                raised: rest[j + 2]! - depth(x, y),
            });
        } else if (moves(delta.aa!, j)) region[v] = 1;
    }

    // Include stationary vertices on the upper lip in the same speech mask.
    const idx = geo.index.array;
    for (let i = 0; i < idx.length; i += 3) {
        const a = idx[i]!,
            b = idx[i + 1]!,
            c = idx[i + 2]!;
        if (region[a] || region[b] || region[c])
            region[a] = region[b] = region[c] = 1;
    }
    for (let v = 0; v < region.length; ++v) if (region[v]) lips.push(v * 3);
    // Replace global exclusion with per-feature exclusion on this rig.
    for (const mood of moods) {
        const expr = manager.getExpression(mood);
        if (expr) {
            expr.overrideBlink = "none";
            expr.overrideMouth = "none";
        }
    }
    return { eyes, lips, pos, rest, delta, spec, depth };
}

const portraits = new WeakMap<VRM, ReturnType<typeof prepare>>();

// Numeric blink augments the authored pose. Force permits a fully open test
// even in a bow. A null speech cue restores the authored expression.
export function face(
    vrm: VRM,
    weights: Record<string, number>,
    blink: number | { force: number } = 0,
    speech: { key: string; amount: number } | null = null,
): void {
    const manager = vrm.expressionManager;
    if (!manager) return;
    if (!portraits.has(vrm)) portraits.set(vrm, prepare(vrm, manager));
    const rig = portraits.get(vrm);
    const forced = typeof blink === "object";
    const common = forced
        ? clamp(blink.force)
        : Math.max(clamp(weights.blink), clamp(blink));
    const left = forced ? common : Math.max(common, clamp(weights.blinkLeft));
    const right = forced ? common : Math.max(common, clamp(weights.blinkRight));
    const amount = speech ? clamp(speech.amount ?? 1) : 0;
    manager.resetValues();
    for (const [k, v] of Object.entries(weights)) {
        if (v && !k.startsWith("blink") && !vowels.includes(k))
            manager.setValue(k, v);
    }
    manager.setValue("blink", common);
    manager.setValue("blinkLeft", left - common);
    manager.setValue("blinkRight", right - common);
    for (const k of vowels)
        manager.setValue(
            k,
            clamp(weights[k]) * (1 - amount) + (speech?.key === k ? amount : 0),
        );
    manager.update();
    if (!rig) return;

    // Correct in rest space. The renderer still applies all pose-specific fit
    // targets, skinning, and the normal VRM expression bindings afterwards.
    const { eyes, lips, pos, rest, delta, spec, depth } = rig;
    const p = pos.array;
    p.set(rest);
    const active = moods.filter((k) => (weights[k] ?? 0) > 0);
    const surprise = clamp(weights.surprised);
    const detail = moodDetails(weights);
    const shapes = detail && {
        blinkLeft: eyeShape(detail, true),
        blinkRight: eyeShape(detail, false),
    };
    if (left || right || shapes) {
        for (const { j, key, lid, iris, raised } of eyes) {
            const close = key === "blinkLeft" ? left : right;
            const shape = shapes?.[key as keyof typeof shapes];
            if (!close && !shape) continue;
            let x = rest[j]!,
                y = rest[j + 1]!,
                z = rest[j + 2]!;
            for (const k of active) {
                const d = delta[k]!,
                    w = weights[k]!;
                x += d[j]! * w;
                y += d[j + 1]! * w;
                z += d[j + 2]! * w;
            }
            const startX = x,
                startY = y;
            let line = eyelid(spec, x, surprise);
            if (shape) {
                const unit = spec.pixelsPerMeter;
                const u =
                    (Math.abs(rest[j]!) * unit - spec.eye.center) /
                    spec.eye.radius;
                const round = delta.surprised!;
                x +=
                    shape.round * round[j]! +
                    shape.glance * (delta.lookLeft?.[j] ?? 0);
                y += shape.round * round[j + 1]!;
                line = eyelid(spec, x, surprise + shape.round);
                const offset = (shape.lift + shape.slope * u) / unit;
                y += offset + shape.narrow * (line - y);
                line += offset;
                p[j] = rest[j]! + x - startX;
            }
            const h = y + close * (line + (iris ? 0 : lid) - y);
            const lift = iris
                ? raised -
                  (raised + spec.eye.recess) * ease((close - 0.945) / 0.055)
                : raised;
            const d = delta[key]!;
            p[j + 1] = rest[j + 1]! + h - startY - d[j + 1]! * close;
            p[j + 2] =
                rest[j + 2]! + depth(x, h) + lift - z - d[j + 2]! * close;
        }
    }
    // Close the mouth before pulling its corners down. Direct interpolation
    // from an open vowel to a frown leaves a thin V of tongue in the crease.
    const happy = clamp(weights.happy),
        relaxed = clamp(weights.relaxed);
    const open = happy + surprise;
    const other = relaxed + clamp(weights.angry) + clamp(weights.sad);
    const bridge =
        open > 0 && open < 1 ? clamp(1 - other / (1 - open)) * (1 - amount) : 0;
    if (amount || bridge) {
        const rounded = bridge ? ease((open - 0.4) / 0.6) : open;
        const smile = speech?.key === "closed" ? clamp(happy + relaxed) : 0;
        const change = bridge ? (rounded / open - 1) * bridge : 0;
        const adjustment = {
            happy: (change - amount) * happy,
            surprised: (change - amount) * surprise,
            relaxed:
                amount * (smile - relaxed) +
                (ease(open / 0.4) - rounded) * bridge,
            angry: -amount * clamp(weights.angry),
            sad: -amount * clamp(weights.sad),
        };
        // Uncurl the remaining frown before a partial vowel exposes the tongue.
        if (speech && speech.key !== "closed" && amount > 0 && amount < 1) {
            const frown = clamp(
                (1 - amount) * (1 - open - other) +
                    (open - ease(open / 0.4)) * bridge,
            );
            adjustment.relaxed += ease(amount / 0.25) * frown;
        }
        const terms = Object.entries(adjustment).filter(
            ([, weight]) => weight !== 0,
        );
        // Keep the top of the lip attached to the nose through both corrections.
        const offset = spec.lipOffset;
        const shift =
            -(
                offset.happy * adjustment.happy +
                offset.relaxed * adjustment.relaxed +
                offset.surprised * adjustment.surprised
            ) / spec.pixelsPerMeter;
        for (const j of lips) {
            let x = rest[j]!,
                y = rest[j + 1]! + shift,
                z = rest[j + 2]!;
            for (const [mood, w] of terms) {
                const d = delta[mood]!;
                x += d[j]! * w;
                y += d[j + 1]! * w;
                z += d[j + 2]! * w;
            }
            p[j] = x;
            p[j + 1] = y;
            p[j + 2] = z;
        }
    }
    if (detail && amount < 1) {
        for (const j of lips) {
            const u = (rest[j]! * spec.pixelsPerMeter) / 21;
            const dy =
                (mouthLift(detail, u) * (1 - amount)) / spec.pixelsPerMeter;
            const y = p[j + 1]!;
            p[j + 1] = y + dy;
            p[j + 2] = p[j + 2]! + depth(rest[j]!, y + dy) - depth(rest[j]!, y);
        }
    }
    pos.needsUpdate = true;
}
