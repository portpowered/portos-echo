// Body layer: a relaxed rest pose (out of the T-pose), breathing, weight
// shift, layered-noise sway with the body following the head a beat later,
// fidgets, the state pose, speaking beats and the bounce (motion/bounce.ts). All
// rotations go to three-vrm's normalized humanoid bones, whose rest is the
// identity with world-aligned axes (the character faces +Z): +x pitches a bone
// forward and down, +y turns it to her left, +z rolls it to her right.
import * as THREE from "three";
import type { VRM, VRMHumanBoneName } from "@pixiv/three-vrm";
import { makeFbm, Pulses, Spring, mulberry32, clamp } from "./util";
import type { Params } from "./machine";
import { STILL, type Motion } from "./motion/bounce";

export const ARM_DOWN = 1.32;
export const ARM_FWD = 0.1;
export const ELBOW_BEND = 0.32;
export const BREATH_PERIOD_S = 4.3;
const WEIGHT_SHIFT_EVERY_S = [5, 11] as const;
const FIDGET_EVERY_S = [6, 14] as const;
// VTubers are never still: the sway is a little larger than a person's.
const SWAY = {
    hipsX: 0.011,
    spineY: 0.028,
    spineZ: 0.024,
    chestX: 0.014,
    neckX: 0.02,
    neckY: 0.03,
    headX: 0.034,
    headY: 0.075,
    headZ: 0.048,
};
// The spine takes this share of the head's sway, this many seconds later.
const FOLLOW = 0.3;
const FOLLOW_LAG_S = 0.35;
// Breathing, rad per unit depth: the chest and shoulders rise on the in-breath.
const BREATH = { chest: 0.018, upperChest: 0.016, shoulder: 0.03, arm: 0.014 };

export const FINGERS = ["Index", "Middle", "Ring", "Little"] as const;
export const SEGMENTS = ["Proximal", "Intermediate", "Distal"] as const;
export const THUMB = ["Metacarpal", "Proximal", "Distal"] as const;
// Relaxed curl per segment (rad), increasing toward the tip.
export const CURL: Record<(typeof FINGERS)[number], number[]> = {
    Index: [0.18, 0.32, 0.22],
    Middle: [0.22, 0.38, 0.25],
    Ring: [0.28, 0.42, 0.28],
    Little: [0.34, 0.46, 0.3],
};
export const THUMB_CURL = [0.25, 0.2, 0.15];

const BODY_BONES = [
    "hips",
    "spine",
    "chest",
    "upperChest",
    "neck",
    "head",
    "leftShoulder",
    "rightShoulder",
    "leftUpperArm",
    "rightUpperArm",
    "leftLowerArm",
    "rightLowerArm",
    "leftHand",
    "rightHand",
];

const _q = new THREE.Quaternion();
const _e = new THREE.Euler();
const _q2 = new THREE.Quaternion();

// VRM 0.x rigs face -Z in their own space (rotateVRM0 turns the scene, not
// the bone frames), so the normalized bones' X and Z rotations are mirrored
// relative to VRM 1.0. Y (turn) is the same.
export function mirror(vrm: VRM): number {
    return vrm.meta?.metaVersion === "0" ? -1 : 1;
}

export type Ik = { key: "hand" | "handMouth"; fn: (w: number) => void };

export class Body {
    readonly bones = new Map<string, THREE.Object3D>();
    readonly m: number;
    private rest = new Map<string, [number, number, number]>();
    private off = new Map<string, [number, number, number]>();
    private restQ = new Map<string, THREE.Quaternion>();
    private rnd: () => number;
    private n: Record<string, (s: number) => number>;
    private breathPhase = 0;
    /** The breath this frame, -1 (out) .. 1 (in). */
    breath = 0;
    private shift = new Spring(0);
    private shiftTarget = 0;
    private nextShiftAt = 0;
    private pulses = new Pulses();
    private nextFidgetAt: number;
    iks: Ik[] = [];

    constructor(vrm: VRM, seed = 1) {
        this.rnd = mulberry32(seed * 31 + 5);
        this.m = mirror(vrm);
        const want = [...BODY_BONES];
        for (const side of ["left", "right"]) {
            for (const f of FINGERS)
                for (const s of SEGMENTS) want.push(`${side}${f}${s}`);
            for (const s of THUMB) want.push(`${side}Thumb${s}`);
        }
        for (const name of want) {
            const node = vrm.humanoid.getNormalizedBoneNode(
                name as VRMHumanBoneName,
            );
            if (!node) continue;
            this.bones.set(name, node);
            this.rest.set(name, [0, 0, 0]);
            this.off.set(name, [0, 0, 0]);
        }
        this.setRest("leftUpperArm", -ARM_FWD, 0, -ARM_DOWN);
        this.setRest("rightUpperArm", -ARM_FWD, 0, ARM_DOWN);
        this.setRest("leftLowerArm", 0, -ELBOW_BEND, 0);
        this.setRest("rightLowerArm", 0, ELBOW_BEND, 0);
        this.setRest("leftHand", 0, -0.12, -0.12);
        this.setRest("rightHand", 0, 0.12, 0.12);
        for (const f of FINGERS)
            SEGMENTS.forEach((s, i) => {
                this.setRest(`left${f}${s}`, 0, 0, -CURL[f][i]!);
                this.setRest(`right${f}${s}`, 0, 0, CURL[f][i]!);
            });
        THUMB.forEach((s, i) => {
            const a = THUMB_CURL[i]!;
            this.setRest(`leftThumb${s}`, 0, -a, -a * 0.4);
            this.setRest(`rightThumb${s}`, 0, a, a * 0.4);
        });
        for (const [name, [x, y, z]] of this.rest)
            this.restQ.set(
                name,
                new THREE.Quaternion().setFromEuler(
                    new THREE.Euler(this.m * x, y, this.m * z, "XYZ"),
                ),
            );
        const f = (i: number, hz: number) => makeFbm(seed * 100 + i, hz);
        this.n = {
            spineY: f(1, 0.11),
            spineZ: f(2, 0.09),
            chestX: f(3, 0.13),
            neckX: f(4, 0.17),
            neckY: f(5, 0.12),
            headX: f(6, 0.21),
            headY: f(7, 0.14),
            headZ: f(8, 0.16),
            breathJ: f(9, 0.05),
            armL: f(10, 0.1),
            armR: f(11, 0.1),
            hipsX: f(12, 0.07),
            hmm: f(13, 0.2),
            dozeZ: f(14, 0.045),
            dozeY: f(15, 0.035),
        };
        this.nextFidgetAt = 4000 + this.rnd() * 5000;
    }

    private setRest(name: string, x: number, y: number, z: number): void {
        if (this.rest.has(name)) this.rest.set(name, [x, y, z]);
    }
    private add(name: string, x: number, y: number, z: number): void {
        const o = this.off.get(name);
        if (!o) return;
        o[0] += x;
        o[1] += y;
        o[2] += z;
    }

    /** Channels: nod, tilt, turn (head), shL/shR, lean, chestY, sigh. */
    pulse(
        now: number,
        dur: number,
        amps: Record<string, number>,
        delay = 0,
        shape?: (u: number) => number,
    ): void {
        this.pulses.add(now, dur, amps, delay, shape);
    }

    private fidget(now: number): void {
        const r = this.rnd();
        const side = this.rnd() < 0.5 ? -1 : 1;
        if (r < 0.35)
            this.pulse(
                now,
                1100 + this.rnd() * 500,
                side < 0
                    ? { shL: 0.07, chestY: 0.015 }
                    : { shR: 0.07, chestY: -0.015 },
            );
        else if (r < 0.7)
            this.pulse(now, 1400 + this.rnd() * 800, {
                tilt: 0.06 * side,
                turn: 0.03 * side,
            });
        else if (r < 0.85)
            this.pulse(now, 1600 + this.rnd() * 600, {
                lean: -0.025,
                shL: 0.025,
                shR: 0.025,
            });
        else this.pulse(now, 1500, { shL: 0.04, shR: 0.04, nod: -0.015 });
    }

    private breathe(t: number, dt: number, P: Params): number {
        const n = this.n;
        const ts = t / 1000;
        const period = BREATH_PERIOD_S * P.breath * (1 + 0.12 * n.breathJ!(ts));
        this.breathPhase += (2 * Math.PI * dt) / period;
        const ph = this.breathPhase;
        const b = Math.sin(ph + 0.35 * Math.sin(ph));
        const bd = P.breathDepth;
        this.add("spine", 0.006 * b * bd, 0, 0);
        this.add("chest", -BREATH.chest * b * bd, 0, 0);
        this.add("upperChest", -BREATH.upperChest * b * bd, 0, 0);
        this.add("neck", 0.012 * b * bd, 0, 0);
        this.add("head", 0.008 * b * bd, 0, 0);
        this.add("leftShoulder", 0, 0, BREATH.shoulder * b * bd);
        this.add("rightShoulder", 0, 0, -BREATH.shoulder * b * bd);
        this.add("leftUpperArm", 0, 0, -BREATH.arm * b * bd);
        this.add("rightUpperArm", 0, 0, BREATH.arm * b * bd);
        // Weight shift: a slow side-to-side settle every 5-11 s.
        if (t >= this.nextShiftAt) {
            const sgn = this.shiftTarget > 0 ? -1 : 1;
            this.shiftTarget = sgn * (0.35 + 0.65 * this.rnd());
            const [lo, hi] = WEIGHT_SHIFT_EVERY_S;
            this.nextShiftAt = t + 1000 * (lo + this.rnd() * (hi - lo));
        }
        const w = this.shift.step(this.shiftTarget * P.sway, 0.75, dt);
        this.add("hips", 0, 0.02 * w, 0.03 * w);
        this.add("spine", 0, -0.008 * w, -0.014 * w);
        this.add("chest", 0, 0, -0.008 * w);
        this.add("neck", 0, 0, -0.005 * w);
        this.add("leftUpperArm", 0, 0, -0.02 * w);
        this.add("rightUpperArm", 0, 0, -0.02 * w);
        const s = P.sway;
        this.add("hips", SWAY.hipsX * s * n.hipsX!(ts), 0, 0);
        this.add(
            "spine",
            0,
            SWAY.spineY * s * n.spineY!(ts),
            SWAY.spineZ * s * n.spineZ!(ts),
        );
        this.add("chest", SWAY.chestX * s * n.chestX!(ts), 0, 0);
        this.add(
            "neck",
            SWAY.neckX * s * n.neckX!(ts),
            SWAY.neckY * s * n.neckY!(ts),
            0,
        );
        this.add(
            "head",
            SWAY.headX * s * n.headX!(ts),
            SWAY.headY * s * n.headY!(ts),
            SWAY.headZ * s * n.headZ!(ts),
        );
        // The body follows the head: a share of its sway, a beat behind.
        const lag = ts - FOLLOW_LAG_S;
        this.add(
            "spine",
            FOLLOW * SWAY.headX * s * n.headX!(lag),
            FOLLOW * SWAY.headY * s * n.headY!(lag),
            FOLLOW * SWAY.headZ * s * n.headZ!(lag),
        );
        this.add("leftUpperArm", 0.02 * n.armL!(ts), 0, 0.012 * n.armR!(ts));
        this.add("rightUpperArm", 0.02 * n.armR!(ts), 0, 0.012 * n.armL!(ts));
        return b;
    }

    update(
        t: number,
        dt: number,
        P: Params,
        energy: number,
        motion: Motion = STILL,
    ): void {
        for (const o of this.off.values()) o[0] = o[1] = o[2] = 0;
        const n = this.n;
        const ts = t / 1000;
        const b = this.breathe(t, dt, P);
        this.breath = b;
        if (t >= this.nextFidgetAt) {
            if (P.fidget > 0.5) this.fidget(t);
            const [lo, hi] = FIDGET_EVERY_S;
            this.nextFidgetAt =
                t +
                (1000 * (lo + this.rnd() * (hi - lo))) /
                    Math.max(0.3, P.fidget);
        }
        const pv = this.pulses.sample(t);
        const nod = (pv.nod ?? 0) + motion.nod;
        const tilt = (pv.tilt ?? 0) + motion.tilt;
        const turn = pv.turn ?? 0;
        // Thinking "hmm": a slow side-to-side rock of the head.
        const hm = P.hmm * n.hmm!(ts);
        this.add("head", 0, 0.03 * hm, 0.05 * hm);
        this.add("spine", 0, 0, 0.012 * hm);
        const sigh = pv.sigh ?? 0;
        this.add("chest", -0.03 * sigh, 0, 0);
        this.add("upperChest", -0.03 * sigh, 0, 0);
        this.add("neck", -0.02 * sigh, 0, 0);
        this.add("leftShoulder", 0, 0, 0.05 * sigh);
        this.add("rightShoulder", 0, 0, -0.05 * sigh);
        // Idle turns three-quarter at the hips; the spine curves back.
        this.add("hips", 0, P.bodyYaw, P.hipRoll);
        this.add("spine", 0, 0, -0.55 * P.hipRoll);
        this.add("chest", 0, 0, -0.3 * P.hipRoll);
        const dz = P.doze;
        if (dz > 1e-3) {
            this.add("neck", -0.026 * b * dz, 0, 0);
            this.add("head", -0.026 * b * dz, 0, 0);
            this.add(
                "spine",
                0,
                0.02 * dz * n.dozeY!(ts),
                0.028 * dz * n.dozeZ!(ts),
            );
            this.add("head", 0, 0, 0.03 * dz * n.dozeZ!(ts + 3.7));
        }
        const lean = P.lean + (pv.lean ?? 0) + motion.lean;
        this.add("spine", 0.35 * lean, 0, 0);
        this.add("chest", 0.35 * lean, 0, 0);
        this.add("upperChest", 0.3 * lean, 0, 0);
        this.add(
            "neck",
            -0.3 * lean + 0.35 * (P.headPitch + nod),
            0.35 * (P.headYaw + turn),
            0.3 * (P.headRoll + tilt),
        );
        this.add(
            "head",
            0.65 * (P.headPitch + nod),
            0.65 * (P.headYaw + turn),
            0.7 * (P.headRoll + tilt),
        );
        this.add("upperChest", 0, 0.25 * P.headYaw + (pv.chestY ?? 0), 0);
        const shL = P.shoulderUp + (pv.shL ?? 0);
        const shR = P.shoulderUp + (pv.shR ?? 0);
        this.add("leftShoulder", 0, 0, shL);
        this.add("rightShoulder", 0, 0, -shR);
        this.add("leftUpperArm", 0, 0, -shL * 0.6);
        this.add("rightUpperArm", 0, 0, shR * 0.6);
        const lp = P.limp;
        if (lp > 1e-3) {
            this.add("leftLowerArm", 0, 0.22 * lp, 0);
            this.add("rightLowerArm", 0, -0.22 * lp, 0);
            this.add("leftUpperArm", 0.06 * lp, 0, -0.04 * lp);
            this.add("rightUpperArm", 0.06 * lp, 0, 0.04 * lp);
        }
        const e = energy * P.talkGain;
        this.add("upperChest", -0.012 * e, 0.012 * e * n.neckY!(ts * 3.1), 0);
        this.add("head", -0.015 * e, 0, 0);
        this.add("leftShoulder", 0, 0, 0.018 * e);
        this.add("rightShoulder", 0, 0, -0.018 * e);
        this.add("leftLowerArm", 0, -0.04 * e, 0);
        this.add("rightLowerArm", 0, 0.04 * e, 0);
        this.apply(P);
    }

    private apply(P: Params): void {
        for (const [name, node] of this.bones) {
            _q.copy(this.restQ.get(name)!);
            const o = this.off.get(name)!;
            _e.set(
                this.m * o[0],
                o[1],
                this.m * o[2],
                name === "head" || name === "neck" ? "YXZ" : "XYZ",
            );
            node.quaternion.copy(_q).multiply(_q2.setFromEuler(_e));
        }
        for (const g of this.iks) if (P[g.key] > 1e-3) g.fn(P[g.key]);
    }
}

// While fainted the spring-bone hair hangs down under gravity instead of
// swinging out with the lolled head: droop (0..1) blends each hair joint
// toward heavy gravity, low stiffness and high drag.
const DROOP = { gravityPower: 1.6, stiffnessMul: 0.25, dragForce: 0.8 };

interface HairJoint {
    s: { gravityPower: number; stiffness: number; dragForce: number };
    g0: number;
    k0: number;
    d0: number;
}

export class HairDroop {
    private joints: HairJoint[] = [];
    private last = -1;
    constructor(vrm: VRM) {
        const manager = vrm.springBoneManager;
        if (!manager) return;
        for (const joint of manager.joints) {
            if (!/hair/i.test(joint.bone?.name ?? "")) continue;
            const s = joint.settings;
            this.joints.push({
                s,
                g0: s.gravityPower,
                k0: s.stiffness,
                d0: s.dragForce,
            });
        }
    }
    apply(droop: number): void {
        const d = clamp(droop);
        if (Math.abs(d - this.last) < 1e-3) return;
        this.last = d;
        for (const j of this.joints) {
            j.s.gravityPower =
                j.g0 + (Math.max(j.g0, DROOP.gravityPower) - j.g0) * d;
            j.s.stiffness = j.k0 * (1 + (DROOP.stiffnessMul - 1) * d);
            j.s.dragForce = j.d0 + (Math.max(j.d0, DROOP.dragForce) - j.d0) * d;
        }
    }
}
