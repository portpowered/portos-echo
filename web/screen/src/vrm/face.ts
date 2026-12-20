// Face layer: expression springs, blinks, eye saccades and lookAt toward the
// viewer, with the visemes from the mouth layer.
import * as THREE from "three";
import {
    VRMExpression,
    VRMExpressionMorphTargetBind,
    type VRM,
    type VRMExpressionManager,
    type VRMExpressionOverrideType,
    type VRMLookAt,
} from "@pixiv/three-vrm";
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
// How fast the talk level follows lip sync starting and stopping.
const TALK_MS = 120;
// How much of an emote's mouth-covering expression gives way while she talks.
export const TALK_DUCK = 0.7;
const RELEASE_MS = 90;
const SMILE_DUCK = 0.55;
const ENERGY_RELEASE_MS = 260;

export class MouthLayer {
    shape: MouthShape | undefined;
    readonly w: Record<Viseme, number> = { aa: 0, ih: 0, ou: 0, ee: 0, oh: 0 };
    energy = 0;
    rawOpen = 0;
    // 0..1: lip sync is driving the mouth (any shape, closed between words).
    talk = 0;
    // The shapes since the last frame, on the page clock: the mouth follows
    // the audio's timeline, so a 15 fps frame shows what 60 fps would, even
    // for a shape shorter than a frame.
    private changes: Array<[number, MouthShape | undefined]> = [];
    private before: MouthShape | undefined;
    private last = -1;
    set(shape: MouthShape | undefined, at: number): void {
        this.shape = shape;
        // A stage that draws nothing still hears the call: keep the newest.
        if (this.changes.push([at, shape]) > 64) this.changes.shift();
    }
    // `now` is the page time of this frame; without it the current shape
    // holds over the whole `dt`.
    update(dt: number, smile: number, now?: number): void {
        let from = this.last;
        let shape = this.before;
        if (now === undefined || from < 0 || now <= from) {
            this.step(dt, this.shape, smile);
        } else {
            // dt may be shorter than the page time (a stall is capped).
            const scale = dt / (now - from);
            for (const [at, next] of this.changes) {
                const to = Math.min(Math.max(at, from), now);
                this.step((to - from) * scale, shape, smile);
                [from, shape] = [to, next];
            }
            this.step((now - from) * scale, this.shape, smile);
        }
        this.changes = [];
        this.before = this.shape;
        if (now !== undefined) this.last = now;
    }
    private step(dt: number, shape: MouthShape | undefined, smile: number) {
        const on = shape ? 1 : 0;
        this.talk += (on - this.talk) * (1 - Math.exp(-dt / (TALK_MS / 1000)));
        if (this.talk < 1e-3) this.talk = 0;
        const target = shape ? SHAPES[shape] : {};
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

// VRoid face morphs the face drives outside the presets: the brows of Sorrow
// (its expression opens the mouth too), the closed neutral mouth (a VRoid
// face rests with the lips a little apart), and each emotion's own eyes and
// brows, which keep its look while lip sync owns the mouth.
const SEAL = "MTH_Neutral";
const BROOD = "BRW_Sorrow";
const PARTS: Record<Expression, readonly string[]> = {
    happy: ["EYE_Joy", "BRW_Joy"],
    relaxed: ["EYE_Fun", "BRW_Fun"],
    surprised: ["EYE_Surprised", "BRW_Surprised"],
    angry: ["EYE_Angry", "BRW_Angry"],
    sad: ["EYE_Sorrow", BROOD],
};
const VROID = [SEAL, ...new Set(Object.values(PARTS).flat())];
export const vroidPart = (morph: string) => `vroid:${morph}`;

// VRMUtils.combineMorphs keeps only the morphs an expression binds, so each
// VRoid part the face drives becomes an expression of its own before it runs.
export function adoptVroidMorphs(vrm: VRM): void {
    const em = vrm.expressionManager;
    if (!em) return;
    const adopted = new Map<string, VRMExpression>();
    vrm.scene.traverse((o) => {
        const mesh = o as THREE.Mesh;
        const dict = mesh.morphTargetDictionary;
        if (!dict || !mesh.morphTargetInfluences) return;
        for (const [morph, index] of Object.entries(dict))
            for (const part of VROID) {
                if (!isVroidMorph(morph, part)) continue;
                const name = vroidPart(part);
                let expression = adopted.get(name);
                if (!expression) {
                    expression = new VRMExpression(name);
                    adopted.set(name, expression);
                }
                expression.addBind(
                    new VRMExpressionMorphTargetBind({
                        primitives: [mesh],
                        index,
                        weight: 1,
                    }),
                );
            }
    });
    for (const expression of adopted.values())
        if (!em.getExpression(expression.expressionName))
            em.registerExpression(expression);
}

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
    // Each expression's own overrideMouth, put back when she stops talking.
    private overrides: [VRMExpression, VRMExpressionOverrideType][] = [];
    // Each expression's own overrideBlink, put back between her blinks.
    private blinkModes: [VRMExpression, VRMExpressionOverrideType][] = [];
    // Her own blink this frame: 0 open, 1 shut.
    private blinking = 0;
    // Her own face this frame, under any emote.
    private own = {} as Record<Expression, number>;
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
        for (const n of EMOTIONS) {
            this.expr.set(n, new Spring(0));
            this.own[n] = 0;
        }
        for (const e of this.em?.expressions ?? []) {
            this.overrides.push([e, e.overrideMouth]);
            this.blinkModes.push([e, e.overrideBlink]);
        }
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
        const w = this.own;
        for (const n of EMOTIONS)
            w[n] = clamp(
                this.expr.get(n)!.step(clamp(target[n]), hl, dt) +
                    (accent[n] ?? 0),
            );
        this.smile = clamp(
            Math.max(w.happy, w.relaxed * 0.8, w.surprised * 0.3),
        );
        const closedBy = clamp(w.happy * 1.3);
        this.blinking = this.blinkWeight(t, P, holdBlink);
        const blink = this.blinking * (1 - closedBy);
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
        // The VRoid parts (adoptVroidMorphs); the lips part again as soon as
        // the mouth layer speaks.
        if (em) {
            for (const part of VROID) em.setValue(vroidPart(part), 0);
            em.setValue(vroidPart(BROOD), P.brood);
            em.setValue(
                vroidPart(SEAL),
                clamp(P.seal) * (1 - clamp(mouth.rawOpen * 3)),
            );
        }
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

    /**
     * Her own blinks go on under an emote. Nearly every gesture smiles, and a
     * VRM 1.0 preset such as happy may block or blend the blink out (a VRoid
     * export's does), so while she blinks the overrides are lifted and put
     * back between. An emote that sets the lids itself (`held`, such as
     * sleepy) keeps them. After the emotes are applied, before vrm.update.
     */
    blinkOver(held: boolean): void {
        const lift = this.blinking > 0 && !held;
        for (const [e, mode] of this.blinkModes)
            e.overrideBlink = lift ? "none" : mode;
    }

    /**
     * While she talks, an emote's expressions give way to lip sync: VRoid's
     * Fcl_ALL_* shape the mouth too, and a VRM 1.0 preset may block or blend
     * the visemes out. Only the emote's lift above her own face is scaled
     * down, by the talk level; a VRoid face keeps that emotion's eyes and
     * brows. After the emotes are applied, before vrm.update.
     */
    talkOver(talk: number): void {
        const em = this.em;
        if (!em) return;
        for (const [e, mode] of this.overrides)
            e.overrideMouth = talk > 0 ? "none" : mode;
        if (talk <= 0) return;
        for (const n of EMOTIONS) {
            const name = this.name(n);
            const value = em.getValue(name) ?? 0;
            const cut = Math.max(0, value - this.own[n]) * TALK_DUCK * talk;
            if (cut <= 0) continue;
            em.setValue(name, value - cut);
            for (const part of PARTS[n]) {
                const kept = em.getValue(vroidPart(part));
                if (kept !== null) em.setValue(vroidPart(part), kept + cut);
            }
        }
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
