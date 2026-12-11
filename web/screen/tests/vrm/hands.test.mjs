// Every built-in gesture's raised hand, and every idle variation's, stays in the
// VTuber bust: the wrist and each fingertip of every keyframe, on the 16:10
// page, idle, speaking and listening (which zooms in), on a generated figure
// as VRM 1.0 and as VRM 0.x.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { PerspectiveCamera, Vector3 } from "three";
import { vrmModel } from "../support/vrm-model.mjs";
import { loadVrm } from "./load.mjs";
import { compile, readEmote, sample } from "../../dist/lib/vrm/emote.js";
import { applyEmote } from "../../dist/lib/vrm/apply.js";
import { Body } from "../../dist/lib/vrm/body.js";
import { StateMachine } from "../../dist/lib/vrm/machine.js";
import { frameBust } from "../../dist/lib/vrm/util.js";
import { IDLES } from "../../dist/lib/vrm/motion/idle.js";

const source = readFileSync(
    new URL(
        "../../../../crates/echo-screen-server/src/emotes/builtin.rs",
        import.meta.url,
    ),
    "utf8",
);
const gestures = [
    ...[...source.matchAll(/r#"(\{.*?)"#/gs)].map((m) => JSON.parse(m[1])),
    ...IDLES,
].filter((d) => d.keyframes.some((k) => k.hands));
const beats = { nod() {}, turn() {}, pulse() {}, brow() {}, blink() {} };
const tips = ["Index", "Middle", "Ring", "Little", "Thumb"];
// Inside the frame with a little room: |x| and |y| in clip space.
const EDGE = 0.95;
// An upper arm hanging at her side: lowered 70 degrees or more, not swung.
const atSide = ([, y, z]) => Math.abs(z) >= 70 && Math.abs(y) < 10;

// The machine's parameters once a state has settled, on a fake 30 fps clock.
function settled(state) {
    const sm = new StateMachine(1, beats);
    let P = sm.update(0, 0, 0);
    if (state !== "idle") sm.setState(state);
    for (let t = 0; t <= 4000; t += 33) P = sm.update(t, 0.033, 0);
    return P;
}

// The keyframe's channels plus those held from the keyframes before it.
function held(def, k) {
    const out = { bones: {}, hands: {} };
    for (const j of def.keyframes.filter((j) => j.t_ms <= k.t_ms)) {
        Object.assign(out.bones, j.bones ?? {});
        Object.assign(out.hands, j.hands ?? {});
    }
    return out;
}

for (const version of ["1.0", "0.0"]) {
    const vrm = await loadVrm(vrmModel(version));
    const body = new Body(vrm, 1);
    const at = (bone) =>
        vrm.humanoid.getRawBoneNode(bone).getWorldPosition(new Vector3());
    // Framed as the runtime frames the rest pose.
    body.update(0, 0, settled("idle"), 0);
    vrm.humanoid.update();
    vrm.scene.updateMatrixWorld(true);
    const head = at("head");
    const torso = Math.max(0.3, head.y - at("hips").y);
    const figure = { x: head.x, z: head.z, head: head.y, torso };
    const camera = new PerspectiveCamera(22, 1280 / 800, 0.05, 20);
    const place = frameBust(figure, camera.aspect, camera.fov);
    camera.position.set(place.x, place.y, place.z);
    camera.lookAt(place.x, place.y, figure.z);

    for (const state of ["idle", "speaking", "listening"]) {
        test(`VRM ${version}, ${state}: every gesture's and idle's hand is in frame`, () => {
            const P = settled(state);
            camera.zoom = P.zoom;
            camera.updateProjectionMatrix();
            camera.updateMatrixWorld(true);
            for (const def of gestures) {
                for (const k of def.keyframes.filter((k) => k.bones)) {
                    const pose = held(def, k);
                    body.update(4000, 0.033, P, 0);
                    const emote = readEmote({
                        format: 1,
                        name: "probe",
                        duration_ms: 1000,
                        keyframes: [
                            { t_ms: 0, ...pose },
                            { t_ms: 1000, ...pose },
                        ],
                    });
                    applyEmote(vrm, sample(compile(emote), 500));
                    vrm.humanoid.update();
                    vrm.scene.updateMatrixWorld(true);
                    for (const side of ["left", "right"]) {
                        const arm = pose.bones[`${side}UpperArm`];
                        // An arm lowered to her side, as count_to_ten parks
                        // her left before it rises, is below the bust like
                        // the rest pose's.
                        if (!arm || atSide(arm)) continue;
                        const points = { wrist: at(`${side}Hand`) };
                        for (const f of tips) {
                            const end = at(`${side}${f}Distal`);
                            const before = at(
                                `${side}${f}${f === "Thumb" ? "Proximal" : "Intermediate"}`,
                            );
                            points[f] = end
                                .clone()
                                .multiplyScalar(2)
                                .sub(before);
                        }
                        for (const [name, p] of Object.entries(points)) {
                            const { x, y } = p.project(camera);
                            assert.ok(
                                Math.abs(x) < EDGE && Math.abs(y) < EDGE,
                                `${def.name} @${k.t_ms} ${side} ${name}: ${x.toFixed(2)}, ${y.toFixed(2)}`,
                            );
                        }
                    }
                }
            }
        });
    }
}
