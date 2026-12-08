// Hand gestures: a hand to the collarbone (thinking) or over the mouth
// (muted), by analytic two-bone IK on the normalized arm bones, blended in by
// a 0..1 weight over whatever the procedural layers produced this frame.
import * as THREE from "three";
import type { VRM, VRMHumanBoneName } from "@pixiv/three-vrm";
import { clamp } from "./util";
import { mirror } from "./body";

const v = () => new THREE.Vector3();
const q = () => new THREE.Quaternion();
const S = v();
const E = v();
const T = v();
const H = v();
const dir = v();
const pole = v();
const perp = v();
const elbow = v();
const a1 = v();
const a2 = v();
const c = v();
const want = v();
const Qcur = q();
const Qd = q();
const Qp = q();
const Qn = q();
const Qloc = q();
const Qanchor = q();

type V3 = [number, number, number];
interface Gesture {
    side?: "left" | "right";
    local?: boolean;
    anchor: VRMHumanBoneName;
    offset: V3;
    approach?: V3;
    pole: V3;
    handDir: V3;
    palm?: V3;
    curl: number;
    thumb: number;
}

// Targets are wrist positions relative to an anchor bone (metres, model
// facing +Z, -X her right), scaled by torso length / 0.6 m. Written for the
// right hand and mirrored in X for the left.
export const GESTURES: Record<"collar" | "mouth", Gesture> = {
    collar: {
        anchor: "upperChest",
        // z keeps the bell cuff off the chest and badge.
        offset: [-0.02, 0.06, 0.16],
        pole: [-0.6, -1, 0.15],
        handDir: [0.75, 0.55, -0.25],
        curl: 0.1,
        thumb: 0.2,
    },
    // Muted: the left hand flat over the mouth, fingers up and straight, palm
    // to the face, the wrist forward of the headset mic so the fingers cover
    // the lips. It rises from below rather than swinging past the eyes.
    mouth: {
        side: "left",
        local: true,
        anchor: "head",
        offset: [-0.04, -0.129, 0.176],
        approach: [-0.03, -0.1, 0.12],
        pole: [-0.6, -1, 0.2],
        handDir: [0.1, 1, -0.08],
        palm: [0, 0, -1],
        curl: -0.28,
        thumb: 0.6,
    },
};
// Palm normal of a normalized hand at rest (T-pose, palm down).
const PALM_LOCAL = new THREE.Vector3(0, -1, 0);

function aimBone(
    node: THREE.Object3D,
    childLocal: THREE.Vector3,
    target: THREE.Vector3,
    weight: number,
): void {
    node.updateWorldMatrix(true, false);
    node.getWorldQuaternion(Qcur);
    a1.copy(childLocal).normalize();
    c.copy(a1).applyQuaternion(Qcur);
    Qd.setFromUnitVectors(c, target);
    Qn.copy(Qd).multiply(Qcur);
    node.parent!.getWorldQuaternion(Qp);
    Qloc.copy(Qp).invert().multiply(Qn);
    node.quaternion.slerp(Qloc, weight);
    node.updateWorldMatrix(false, false);
}

/** ik(weight) for the named gesture, or undefined when the rig lacks a bone. */
export function makeHandIK(
    vrm: VRM,
    name: keyof typeof GESTURES,
): ((w: number) => void) | undefined {
    const G = GESTURES[name];
    const b = (n: string) =>
        vrm.humanoid.getNormalizedBoneNode(n as VRMHumanBoneName) ?? undefined;
    const side = G.side ?? "right";
    const sx = side === "left" ? -1 : 1;
    const up = b(`${side}UpperArm`);
    const lo = b(`${side}LowerArm`);
    const hand = b(`${side}Hand`);
    const head = b("head");
    const hips = b("hips");
    const anchor = b(G.anchor) ?? b("chest") ?? head;
    if (!up || !lo || !hand || !head || !hips || !anchor?.parent) return;
    if (!up.parent || !lo.parent || !hand.parent) return;
    const L1 = lo.position.length();
    const L2 = hand.position.length();
    head.updateWorldMatrix(true, false);
    head.getWorldPosition(H);
    hips.getWorldPosition(T);
    const scale = clamp((H.y - T.y) / 0.6, 0.5, 2);
    const fingers = ["Index", "Middle", "Ring", "Little"]
        .flatMap((f) =>
            ["Proximal", "Intermediate", "Distal"].map((s) =>
                b(`${side}${f}${s}`),
            ),
        )
        .filter((n) => n !== undefined);
    const thumbs = ["Metacarpal", "Proximal", "Distal"]
        .map((s) => b(`${side}Thumb${s}`))
        .filter((n) => n !== undefined);
    const m = mirror(vrm);
    const M = new THREE.Vector3(m, 1, m);
    const mir = (a: V3) => new THREE.Vector3(a[0] * sx, a[1], a[2]);
    const offset = mir(G.offset).multiply(M);
    const approach = mir(G.approach ?? [0, 0, 0]).multiply(M);
    const POLE = mir(G.pole).normalize();
    const HAND_DIR0 = mir(G.handDir).normalize();
    const HAND_DIR = HAND_DIR0.clone();
    const PALM0 = G.palm ? mir(G.palm).normalize() : undefined;
    const PALM = PALM0?.clone();
    const finger = b(`${side}MiddleProximal`);
    const fq = q();

    return (weight) => {
        const w = clamp(weight);
        up.updateWorldMatrix(true, false);
        up.getWorldPosition(S);
        anchor.getWorldPosition(H);
        anchor.getWorldQuaternion(Qanchor);
        T.copy(offset)
            .addScaledVector(approach, 1 - w)
            .multiplyScalar(scale)
            .applyQuaternion(Qanchor)
            .add(H);
        if (G.local) {
            HAND_DIR.copy(HAND_DIR0)
                .multiply(M)
                .applyQuaternion(Qanchor)
                .normalize();
            if (PALM && PALM0)
                PALM.copy(PALM0)
                    .multiply(M)
                    .applyQuaternion(Qanchor)
                    .normalize();
        }
        dir.copy(T).sub(S);
        const d = clamp(
            dir.length(),
            Math.abs(L1 - L2) + 1e-3,
            (L1 + L2) * 0.999,
        );
        dir.normalize();
        const cosA = (L1 * L1 + d * d - L2 * L2) / (2 * L1 * d);
        const sinA = Math.sqrt(Math.max(0, 1 - cosA * cosA));
        pole.copy(POLE);
        perp.copy(pole).addScaledVector(dir, -pole.dot(dir)).normalize();
        elbow
            .copy(S)
            .addScaledVector(dir, L1 * cosA)
            .addScaledVector(perp, L1 * sinA);
        want.copy(elbow).sub(S).normalize();
        aimBone(up, lo.position, want, w);
        lo.getWorldPosition(E);
        want.copy(T).sub(E).normalize();
        aimBone(lo, hand.position, want, w);
        want.copy(HAND_DIR);
        if (finger) aimBone(hand, finger.position, want, w * 0.8);
        if (PALM && finger) {
            // Roll the hand about its finger axis so the palm faces the way.
            hand.updateWorldMatrix(true, false);
            hand.getWorldQuaternion(Qcur);
            const fd = a1
                .copy(finger.position)
                .normalize()
                .applyQuaternion(Qcur);
            const palm = a2.copy(PALM_LOCAL).applyQuaternion(Qcur);
            c.copy(palm).addScaledVector(fd, -palm.dot(fd)).normalize();
            want.copy(PALM).addScaledVector(fd, -PALM.dot(fd)).normalize();
            Qd.setFromUnitVectors(c, want);
            Qn.copy(Qd).multiply(Qcur);
            hand.parent!.getWorldQuaternion(Qp);
            Qloc.copy(Qp).invert().multiply(Qn);
            hand.quaternion.slerp(Qloc, w * 0.9);
        }
        for (const f of fingers) {
            fq.setFromAxisAngle(a2.set(0, 0, m * sx), G.curl * w);
            f.quaternion.multiply(fq);
        }
        // The thumb folds toward the palm (+Y local tucks the left thumb).
        for (const t of thumbs) {
            fq.setFromAxisAngle(a2.set(0, -sx, 0), G.thumb * w);
            t.quaternion.multiply(fq);
        }
    };
}
