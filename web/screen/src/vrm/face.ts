// Face layer: expression springs, blinks, eye saccades and lookAt toward the
// viewer, with the visemes from the mouth layer.
import * as THREE from "three";
import type { VRM, VRMExpressionManager, VRMLookAt } from "@pixiv/three-vrm";
import { Spring, Pulses, mulberry32, clamp, isVroidMorph } from "./util";
import { EMOTIONS, type Expression, type Params } from "./machine";
import type { MouthShape } from "../packs/mouth";

const BLINK_EVERY_S = [2.5, 6] as const;
const DOUBLE_BLINK_P = 0.15;
const BLINK_CLOSE_MS = 70;
const BLINK_OPEN_MS = 110;
const SACCADE_DEG = [1.8, 0.9] as const;
const SACCADE_HL = 0.018;

export const VISEMES = ["aa", "ih", "ou", "ee", "oh"] as const;
type Viseme = (typeof VISEMES)[number];

// The bridge's samples reach the character as the page's mouth shapes
// (packs/mouth.ts): the same thresholds, the same sender clock.
const SHAPES: Record<MouthShape, Partial<Record<Viseme, number>>> = {
    closed: {},
    half: { aa: 0.35 },
    open: { aa: 0.75 },
    a: { aa: 0.85 },
    i: { ih: 0.75 },
    u: { ou: 0.75 },
    e: { ee: 0.75 },
    o: { oh: 0.8 },
};
const ATTACK_MS = 40;
const RELEASE_MS = 90;
const SMILE_DUCK = 0.55;
const ENERGY_RELEASE_MS = 260;

export class MouthLayer {
    shape: MouthShape | undefined;
    readonly w: Record<Viseme, number> = { aa: 0, ih: 0, ou: 0, ee: 0, oh: 0 };
    energy = 0;
    rawOpen = 0;
    update(dt: number, smile: number): void {
        const target = this.shape ? SHAPES[this.shape] : {};
        const duck = 1 - SMILE_DUCK * clamp(smile);
        let open = 0;
        for (const k of VISEMES) {
            const goal = (target[k] ?? 0) * duck;
            const tau = (goal > this.w[k] ? ATTACK_MS : RELEASE_MS) / 1000;
            this.w[k] += (goal - this.w[k]) * (1 - Math.exp(-dt / tau));
            if (this.w[k] < 1e-3) this.w[k] = 0;
            open = Math.max(open, target[k] ?? 0);
        }
        this.rawOpen = open;
        const tau = (open > this.energy ? 30 : ENERGY_RELEASE_MS) / 1000;
        this.energy += (open - this.energy) * (1 - Math.exp(-dt / tau));
    }
}

const _v = new THREE.Vector3();
type Morph = { mesh: THREE.Mesh; i: number };

interface RangeMap {
    inputMaxValue: number;
    outputScale: number;
}

export class Face {
    readonly em: VRMExpressionManager | undefined;
    private rnd: () => number;
    private has: Set<string>;
    // Some VRM 0.x exports carry a preset under another case ("Surprised").
    readonly alias = new Map<string, string>();
    private expr = new Map<Expression, Spring>();
    private pulses = new Pulses();
    private nextBlinkAt: number;
    private blinkStart = -1;
    private blinkSlow = 1;
    private pendingDouble = false;
    private sacc = {
        yaw: new Spring(0),
        pitch: new Spring(0),
        ty: 0,
        tp: 0,
        next: 0,
    };
    private lookAt: VRMLookAt | undefined;
    // VRoid face morphs driven directly, outside any expression: the brows
    // of Sorrow (its expression opens the mouth too) and the closed neutral
    // mouth (a VRoid face rests with the lips a little apart).
    private brows: Morph[] = [];
    private closers: Morph[] = [];
    private gainH = 1;
    private gainV = 1;
    smile = 0;

    constructor(vrm: VRM, seed = 1) {
        this.em = vrm.expressionManager ?? undefined;
        this.rnd = mulberry32(seed * 17 + 3);
        this.has = new Set(
            this.em ? this.em.expressions.map((e) => e.expressionName) : [],
        );
        for (const name of [
            ...EMOTIONS,
            ...VISEMES,
            "blink",
            "blinkLeft",
            "blinkRight",
        ]) {
            if (this.has.has(name)) continue;
            const hit = [...this.has].find(
                (h) => h.toLowerCase() === name.toLowerCase(),
            );
            if (hit) this.alias.set(name, hit);
        }
        for (const n of EMOTIONS) this.expr.set(n, new Spring(0));
        vrm.scene.traverse((o) => {
            const mesh = o as THREE.Mesh;
            const dict = mesh.morphTargetDictionary;
            if (!dict || !mesh.morphTargetInfluences) return;
            for (const [name, i] of Object.entries(dict)) {
                if (isVroidMorph(name, "BRW_Sorrow"))
                    this.brows.push({ mesh, i });
                if (isVroidMorph(name, "MTH_Neutral"))
                    this.closers.push({ mesh, i });
            }
        });
        this.nextBlinkAt = 1500 + this.rnd() * 2000;
        this.lookAt = vrm.lookAt ?? undefined;
        if (this.lookAt) {
            this.lookAt.autoUpdate = false;
            this.lookAt.target = null;
        }
        // Gaze offsets are eye degrees; lookAt yaw/pitch feed the model's
        // range maps, so convert per model.
        const applier = this.lookAt?.applier as
            Partial<Record<string, RangeMap>> | undefined;
        const gain = (a?: RangeMap, b?: RangeMap) => {
            if (!a || !b) return 1;
            const g = (m: RangeMap) =>
                m.outputScale > 1.01
                    ? m.inputMaxValue / m.outputScale
                    : m.inputMaxValue / (12 * Math.max(m.outputScale, 0.01));
            return (g(a) + g(b)) / 2;
        };
        this.gainH = gain(
            applier?.rangeMapHorizontalInner,
            applier?.rangeMapHorizontalOuter,
        );
        this.gainV = gain(
            applier?.rangeMapVerticalUp,
            applier?.rangeMapVerticalDown,
        );
    }

    name(expression: string): string {
        return this.alias.get(expression) ?? expression;
    }

    blink(now: number, slow = 1): void {
        if (this.blinkStart >= 0) return;
        this.blinkStart = now;
        this.blinkSlow = slow;
    }

    pulse(now: number, dur: number, amps: Record<string, number>, delay = 0) {
        this.pulses.add(now, dur, amps, delay);
    }

    private blinkWeight(t: number, P: Params, hold: boolean): number {
        if (this.blinkStart < 0 && t >= this.nextBlinkAt) {
            // An emote that sets a blink skips the face's own.
            if (hold) this.nextBlinkAt = t + 500;
            else {
                this.blink(t, P.blinkSlow);
                this.pendingDouble = this.rnd() < DOUBLE_BLINK_P;
            }
        }
        if (this.blinkStart < 0) return 0;
        const close = BLINK_CLOSE_MS * this.blinkSlow;
        const open = BLINK_OPEN_MS * this.blinkSlow;
        const shut = 20 * this.blinkSlow;
        const u = t - this.blinkStart;
        if (u < close) return Math.sin(((u / close) * Math.PI) / 2);
        if (u < close + shut) return 1;
        if (u < close + shut + open)
            return Math.cos((((u - close - shut) / open) * Math.PI) / 2);
        this.blinkStart = -1;
        if (this.pendingDouble) {
            this.pendingDouble = false;
            this.nextBlinkAt = t + 90 + this.rnd() * 60;
        } else {
            const [lo, hi] = BLINK_EVERY_S;
            this.nextBlinkAt =
                t + 1000 * (lo + this.rnd() * (hi - lo)) * P.blinkRate;
        }
        return 0;
    }

    update(
        t: number,
        dt: number,
        P: Params,
        target: Record<Expression, number>,
        hl: number,
        mouth: MouthLayer,
        holdBlink: boolean,
    ): void {
        const accent = this.pulses.sample(t);
        const w = {} as Record<Expression, number>;
        for (const n of EMOTIONS)
            w[n] = clamp(
                this.expr.get(n)!.step(clamp(target[n]), hl, dt) +
                    (accent[n] ?? 0),
            );
        this.smile = clamp(
            Math.max(w.happy, w.relaxed * 0.8, w.surprised * 0.3),
        );
        const closedBy = clamp(w.happy * 1.3);
        const blink = this.blinkWeight(t, P, holdBlink) * (1 - closedBy);
        const lid = clamp(P.lid * (1 - closedBy));
        const blinkW = clamp(lid + (1 - lid) * blink + (accent.blinkAdd ?? 0));
        const em = this.em;
        if (em) {
            for (const n of EMOTIONS) em.setValue(this.name(n), w[n]);
            em.setValue(this.name("blink"), blinkW);
            em.setValue(this.name("blinkLeft"), 0);
            em.setValue(this.name("blinkRight"), 0);
            // Resting mouths (pursed while thinking, slack while asleep)
            // under the visemes.
            const talk = clamp(mouth.rawOpen * 3);
            for (const k of VISEMES) {
                let v = mouth.w[k];
                if (k === "ou") v = Math.max(v, P.pucker * (1 - talk));
                if (k === "aa") v = Math.max(v, P.mouthRest * (1 - talk));
                em.setValue(this.name(k), v);
            }
        }
        // No expression binds these morphs, so the manager leaves them be.
        // The lips part again as soon as the mouth layer speaks.
        const seal = clamp(P.seal) * (1 - clamp(mouth.rawOpen * 3));
        for (const b of this.brows)
            b.mesh.morphTargetInfluences![b.i] = clamp(P.brood);
        for (const c of this.closers) c.mesh.morphTargetInfluences![c.i] = seal;
        const s = this.sacc;
        if (t >= s.next) {
            const amp = P.saccade;
            s.ty = (this.rnd() * 2 - 1) * SACCADE_DEG[0] * amp;
            s.tp = (this.rnd() * 2 - 1) * SACCADE_DEG[1] * amp;
            if (this.rnd() < 0.4) {
                s.ty *= 0.25;
                s.tp *= 0.25;
            }
            const [lo, hi] = P.saccadeEvery;
            s.next = t + (lo + this.rnd() * (hi - lo)) * 1000;
        }
        s.yaw.step(s.ty, SACCADE_HL, dt);
        s.pitch.step(s.tp, SACCADE_HL, dt);
    }

    // Where the eyes look, in eye degrees off the viewer: yaw to her left,
    // pitch down. Saccades ride on top.
    gaze(P: Params): { yaw: number; pitch: number } {
        return { yaw: P.gazeYaw, pitch: P.gazePitch };
    }

    /** After the humanoid update, before vrm.update. */
    aim(camera: THREE.Camera, gaze: { yaw: number; pitch: number }): void {
        const la = this.lookAt;
        if (!la) return;
        camera.getWorldPosition(_v);
        la.lookAt(_v);
        la.yaw += this.gainH * (gaze.yaw + this.sacc.yaw.x);
        la.pitch += this.gainV * (gaze.pitch + this.sacc.pitch.x);
    }
}
