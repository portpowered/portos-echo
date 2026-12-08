// Puts a sampled emote (emote.ts) on a VRM over the state pose the layers
// drew this frame. Bone angles are local Euler XYZ degrees on three-vrm's
// normalized humanoid bones, zero at the T-pose (docs/emotes.md).
import * as THREE from "three";
import type {
    VRM,
    VRMExpressionManager,
    VRMHumanBoneName,
} from "@pixiv/three-vrm";
import { FINGERS, SEGMENTS, THUMB, CURL, THUMB_CURL, mirror } from "./body";
import {
    mixNumber,
    type HandShape,
    type Look,
    type Mix,
    type Sample,
    type Side,
    type Vec3,
} from "./emote";

const DEG = Math.PI / 180;
const _e = new THREE.Euler();
const _state = new THREE.Quaternion();
const _from = new THREE.Quaternion();
const _to = new THREE.Quaternion();

// An angle triple as a bone rotation; VRM 0.x frames mirror X and Z.
export function rotation(
    angles: Vec3,
    m: number,
    out = new THREE.Quaternion(),
): THREE.Quaternion {
    _e.set(m * angles[0] * DEG, angles[1] * DEG, m * angles[2] * DEG, "XYZ");
    return out.setFromEuler(_e);
}

// Finger curl per segment (rad, toward the palm) and the thumb's tuck.
// `across` folds the thumb over the palm, as when counting on the fingers,
// instead of the rest pose's tuck, which leaves it hanging below a raised
// palm.
type Curl = {
    fingers: Record<(typeof FINGERS)[number], number[]>;
    thumb: number[];
    across?: true;
};
const FIST = [1.45, 1.65, 1.1];
const STRAIGHT = [0, 0, 0];
const TUCK = [0.7, 0.6, 0.5];
export const HANDS: Record<HandShape, Curl> = {
    relaxed: { fingers: CURL, thumb: THUMB_CURL },
    open: {
        fingers: {
            Index: STRAIGHT,
            Middle: STRAIGHT,
            Ring: STRAIGHT,
            Little: STRAIGHT,
        },
        thumb: STRAIGHT,
    },
    fist: {
        fingers: { Index: FIST, Middle: FIST, Ring: FIST, Little: FIST },
        thumb: TUCK,
        across: true,
    },
    point: {
        fingers: { Index: STRAIGHT, Middle: FIST, Ring: FIST, Little: FIST },
        thumb: TUCK,
        across: true,
    },
    peace: {
        fingers: {
            Index: STRAIGHT,
            Middle: STRAIGHT,
            Ring: FIST,
            Little: FIST,
        },
        thumb: TUCK,
        across: true,
    },
    three: {
        fingers: {
            Index: STRAIGHT,
            Middle: STRAIGHT,
            Ring: STRAIGHT,
            Little: FIST,
        },
        thumb: TUCK,
        across: true,
    },
    four: {
        fingers: {
            Index: STRAIGHT,
            Middle: STRAIGHT,
            Ring: STRAIGHT,
            Little: STRAIGHT,
        },
        thumb: TUCK,
        across: true,
    },
    thumbs_up: {
        fingers: { Index: FIST, Middle: FIST, Ring: FIST, Little: FIST },
        thumb: STRAIGHT,
    },
    middle_finger: {
        fingers: { Index: FIST, Middle: STRAIGHT, Ring: FIST, Little: FIST },
        thumb: TUCK,
        across: true,
    },
};

// Each finger joint's rotation for a shape, as the body's rest pose writes
// it: fingers curl about Z, the thumb tucks about Y, or folds across the palm
// about X (a mirror keeps the sign of a turn about X, so both sides share it).
export function handJoints(shape: HandShape, side: Side): Map<string, Vec3> {
    const s = side === "left" ? -1 : 1;
    const curl = HANDS[shape];
    const joints = new Map<string, Vec3>();
    for (const f of FINGERS)
        SEGMENTS.forEach((seg, i) => {
            const a = curl.fingers[f][i]! / DEG;
            joints.set(`${side}${f}${seg}`, [0, 0, s * a]);
        });
    THUMB.forEach((seg, i) => {
        const a = curl.thumb[i]! / DEG;
        joints.set(
            `${side}Thumb${seg}`,
            curl.across ? [a, 0, 0] : [0, s * a, s * a * 0.4],
        );
    });
    return joints;
}

type Bone = (name: string) => THREE.Object3D | undefined;

// node = slerp(state, slerp(from, to, u), weight); a null end is the state.
function mixBone(
    node: THREE.Object3D,
    mix: Mix<Vec3>,
    weight: number,
    m: number,
): void {
    _state.copy(node.quaternion);
    if (mix.from) rotation(mix.from, m, _from);
    else _from.copy(_state);
    if (mix.to) rotation(mix.to, m, _to);
    else _to.copy(_state);
    _from.slerp(_to, mix.u);
    node.quaternion.copy(_state).slerp(_from, weight);
}

export function applyBones(bone: Bone, sample: Sample, m: number): void {
    if (sample.weight <= 0) return;
    for (const [name, mix] of sample.bones) {
        const node = bone(name);
        if (node) mixBone(node, mix, sample.weight, m);
    }
    for (const [side, mix] of sample.hands) {
        const from = mix.from ? handJoints(mix.from, side) : undefined;
        const to = mix.to ? handJoints(mix.to, side) : undefined;
        const names = new Set([...(from?.keys() ?? []), ...(to?.keys() ?? [])]);
        for (const name of names) {
            const node = bone(name);
            if (!node) continue;
            mixBone(
                node,
                {
                    from: from?.get(name) ?? null,
                    to: to?.get(name) ?? null,
                    u: mix.u,
                },
                sample.weight,
                m,
            );
        }
    }
}

export function applyExpressions(
    em: VRMExpressionManager,
    sample: Sample,
    name: (expression: string) => string,
): void {
    if (sample.weight <= 0) return;
    for (const [expression, mix] of sample.expressions) {
        const target = name(expression);
        const state = em.getValue(target) ?? 0;
        em.setValue(target, mixNumber(mix, state, sample.weight));
    }
}

// The eyes: emote yaw is to her left and pitch up; the face's gaze is yaw to
// her left and pitch down.
export function mixLook(sample: Sample | undefined, state: Look): Look {
    const mix = sample?.look;
    if (!sample || !mix || sample.weight <= 0) return state;
    const flip = (look: Look | null) =>
        look && { yaw: look.yaw, pitch: -look.pitch };
    const from = flip(mix.from);
    const to = flip(mix.to);
    return {
        yaw: mixNumber(
            { from: from?.yaw ?? null, to: to?.yaw ?? null, u: mix.u },
            state.yaw,
            sample.weight,
        ),
        pitch: mixNumber(
            { from: from?.pitch ?? null, to: to?.pitch ?? null, u: mix.u },
            state.pitch,
            sample.weight,
        ),
    };
}

export function boneLookup(vrm: VRM): Bone {
    return (name) =>
        vrm.humanoid.getNormalizedBoneNode(name as VRMHumanBoneName) ??
        undefined;
}

export function applyEmote(vrm: VRM, sample: Sample): void {
    applyBones(boneLookup(vrm), sample, mirror(vrm));
}
