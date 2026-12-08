// Pins docs/emotes.md's rotation table (and the hand shapes) on a generated
// figure, as VRM 1.0 and as VRM 0.x: the agent writes angles from that table.
import { test } from "node:test";
import assert from "node:assert/strict";
import { Vector3 } from "three";
import { vrmModel } from "../support/vrm-model.mjs";
import { loadVrm } from "./load.mjs";
import { compile, readEmote, sample } from "../../dist/lib/vrm/emote.js";
import { applyEmote } from "../../dist/lib/vrm/apply.js";

const models = {
    "1.0": await loadVrm(vrmModel("1.0")),
    "0.0": await loadVrm(vrmModel("0.0")),
};

// The figure with only this keyframe's pose on it, at full weight.
function posed(vrm, keyframe) {
    for (const node of Object.values(vrm.humanoid.normalizedHumanBones))
        node.node.quaternion.identity();
    const emote = readEmote({
        format: 1,
        name: "probe",
        duration_ms: 1000,
        keyframes: [
            { t_ms: 0, ...keyframe },
            { t_ms: 1000, ...keyframe },
        ],
    });
    applyEmote(vrm, sample(compile(emote), 500));
    vrm.humanoid.update();
    vrm.scene.updateMatrixWorld(true);
    // Where every bone is now, kept: the next pose moves the same nodes.
    const at = new Map(
        Object.entries(vrm.humanoid.rawHumanBones).map(([bone, { node }]) => [
            bone,
            node.getWorldPosition(new Vector3()),
        ]),
    );
    return (bone) => at.get(bone).clone();
}
const between = (at, a, b) => at(a).add(at(b)).multiplyScalar(0.5);
const from = (at, a, b) => at(b).sub(at(a)).normalize();

for (const [version, vrm] of Object.entries(models)) {
    const rest = posed(vrm, {});
    const eyes = between(rest, "leftEye", "rightEye");

    test(`VRM ${version}: head and neck nod, turn and tilt`, () => {
        for (const bone of ["head", "neck"]) {
            const at = (angles) =>
                between(
                    posed(vrm, { bones: { [bone]: angles } }),
                    "leftEye",
                    "rightEye",
                );
            assert.ok(at([30, 0, 0]).y < eyes.y - 0.01, `${bone} x nods down`);
            // Her left is +X: she faces the viewer at +Z.
            assert.ok(at([0, 30, 0]).x > eyes.x + 0.01, `${bone} y turns left`);
            assert.ok(
                at([0, 0, 30]).x < eyes.x - 0.01,
                `${bone} z tilts right`,
            );
        }
    });

    test(`VRM ${version}: spine and chest lean forward`, () => {
        for (const bone of ["spine", "chest"]) {
            const at = posed(vrm, { bones: { [bone]: [20, 0, 0] } });
            assert.ok(at("head").z > rest("head").z + 0.05, bone);
        }
    });

    test(`VRM ${version}: arms lower, raise, swing and bend`, () => {
        for (const [side, s] of [
            ["left", -1],
            ["right", 1],
        ]) {
            const upper = `${side}UpperArm`;
            const lower = `${side}LowerArm`;
            const hand = `${side}Hand`;
            // About -70 (left) or +70 (right) is at her side.
            let at = posed(vrm, { bones: { [upper]: [0, 0, 70 * s] } });
            assert.ok(from(at, upper, hand).y < -0.9, `${side} lowered`);
            at = posed(vrm, { bones: { [upper]: [0, 0, -40 * s] } });
            assert.ok(at(hand).y > at(upper).y + 0.2, `${side} raised`);
            at = posed(vrm, { bones: { [upper]: [0, 40 * s, 0] } });
            assert.ok(at(hand).z > at(upper).z + 0.2, `${side} forward`);
            at = posed(vrm, { bones: { [lower]: [0, 60 * s, 0] } });
            assert.ok(at(hand).z > at(lower).z + 0.15, `${side} elbow bent`);
            assert.ok(Math.abs(at(lower).z - rest(lower).z) < 1e-6);
        }
    });

    test(`VRM ${version}: hand shapes curl toward the palm`, () => {
        for (const side of ["left", "right"]) {
            const tip = (finger) => `${side}${finger}Distal`;
            const at = (shape) => posed(vrm, { hands: { [side]: shape } });
            const hand = rest(`${side}Hand`);
            // How far a fingertip reaches from the wrist, and that it went
            // under the hand: the T-pose palm faces down.
            const reach = (shape, finger) =>
                at(shape)(tip(finger)).distanceTo(hand);
            const under = (shape, finger) =>
                at(shape)(tip(finger)).y < hand.y - 0.005;
            const open = (finger) => rest(tip(finger)).distanceTo(hand);
            const straight = (shape, finger) =>
                Math.abs(reach(shape, finger) - open(finger)) < 1e-6;
            const curled = (shape, finger) =>
                reach(shape, finger) < open(finger) - 0.002 &&
                under(shape, finger);
            for (const finger of ["Index", "Middle", "Ring", "Little"]) {
                assert.ok(curled("fist", finger), `${side} fist ${finger}`);
                assert.ok(straight("open", finger), `${side} open ${finger}`);
                assert.ok(
                    curled("relaxed", finger),
                    `${side} relaxed ${finger}`,
                );
                assert.ok(reach("relaxed", finger) > reach("fist", finger));
            }
            assert.ok(straight("point", "Index") && curled("point", "Middle"));
            assert.ok(straight("peace", "Middle") && curled("peace", "Ring"));
            assert.ok(curled("thumbs_up", "Index"));
            assert.ok(straight("three", "Ring") && curled("three", "Little"));
            assert.ok(straight("four", "Little") && straight("four", "Index"));
            assert.ok(
                straight("middle_finger", "Middle") &&
                    curled("middle_finger", "Index") &&
                    curled("middle_finger", "Ring"),
            );
            const thumb = `${side}ThumbDistal`;
            const moved = (shape) => at(shape)(thumb).distanceTo(rest(thumb));
            assert.ok(moved("thumbs_up") < 1e-6, `${side} thumb up`);
            assert.ok(moved("fist") > 0.01, `${side} thumb tucked`);
            assert.ok(
                at("fist")(thumb).y < rest(thumb).y,
                `${side} thumb under`,
            );
            // Counting folds the thumb across the palm, toward the little finger.
            const little = rest(`${side}LittleProximal`);
            for (const shape of [
                "point",
                "peace",
                "three",
                "four",
                "middle_finger",
            ])
                assert.ok(
                    at(shape)(thumb).distanceTo(little) <
                        rest(thumb).distanceTo(little) - 0.01,
                    `${side} ${shape} thumb across`,
                );
        }
    });
}
