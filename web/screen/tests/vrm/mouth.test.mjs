// Lip sync under an emote (owner 2026-12-08: "if the agent talks while
// emoting then the mouth doesn't move"). The page's lips keep taking samples
// under an emotion frame of a VRM pack, and on the face every built-in emote
// leaves the visemes free to move the mouth: VRoid-style Fcl_ALL_* morphs
// give way while she talks, and a VRM 1.0 preset's overrideMouth does not
// block the visemes. A fake clock throughout.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import {
    BufferAttribute,
    BufferGeometry,
    Float32BufferAttribute,
    Mesh,
    MeshBasicMaterial,
} from "three";
import { VRMExpressionMorphTargetBind, VRMUtils } from "@pixiv/three-vrm";
import { vrmModel } from "../support/vrm-model.mjs";
import { loadVrm } from "./load.mjs";
import { Lips, lipsFollow } from "../../dist/lib/packs/mouth.js";
import { decodeMouth } from "../../dist/lib/decoder.js";
import {
    compile,
    mixNumber,
    readEmote,
    sample,
} from "../../dist/lib/vrm/emote.js";
import { applyExpressions } from "../../dist/lib/vrm/apply.js";
import { StateMachine } from "../../dist/lib/vrm/machine.js";
import {
    Face,
    MouthLayer,
    adoptVroidMorphs,
    vroidPart,
} from "../../dist/lib/vrm/face.js";

const builtins = [
    ...readFileSync(
        new URL(
            "../../../../crates/echo-screen-server/src/emotes/builtin.rs",
            import.meta.url,
        ),
        "utf8",
    ).matchAll(/r#"(\{.*?)"#/gs),
].map((m) => readEmote(JSON.parse(m[1])));

// The page's lips on a manual clock: timers run only as the test advances.
function lipsOn(live) {
    let now = 1000;
    let timers = [];
    const shown = [];
    const lips = new Lips(
        () => true,
        (shape) => shown.push(shape),
        () => now,
        (run, ms) => {
            const timer = { at: now + ms, run };
            timers.push(timer);
            return () => (timers = timers.filter((t) => t !== timer));
        },
    );
    const advance = (ms) => {
        const end = now + ms;
        for (;;) {
            const next = timers
                .filter((t) => t.at <= end)
                .sort((a, b) => a.at - b.at)[0];
            if (!next) break;
            timers = timers.filter((t) => t !== next);
            now = next.at;
            next.run();
        }
        now = end;
    };
    // Ten syllables, 100 ms apart, sent now and heard 50 ms from now.
    const speak = () =>
        lips.receive(
            decodeMouth(
                JSON.stringify({
                    sent_ms: now,
                    samples: [...Array(10).keys()].map((i) => ({
                        at_ms: now + 50 + i * 100,
                        open: i % 2 ? 0 : 80,
                        vowel: "a",
                    })),
                }),
            ),
        );
    const frame = (name) => lips.state(lipsFollow(name, live));
    return { shown, advance, speak, frame };
}

test("lips: a VRM face keeps lip sync under an emotion frame; a clip pack's shuts", () => {
    // She speaks, then shows a face while the voice goes on.
    for (const live of [true, false]) {
        const { shown, advance, speak, frame } = lipsOn(live);
        frame("speaking");
        speak();
        advance(1000);
        assert.ok(shown.includes("a"), `${live}: speaking`);
        frame("emotion");
        shown.length = 0;
        speak();
        advance(1000);
        if (live) assert.deepEqual(shown.slice(0, 3), ["a", "closed", "a"]);
        else assert.ok(!shown.includes("a"), "the clip covers the mouth");
    }
    // The face goes up first (show_emotion, then the reply): samples that
    // arrive under it move the mouth.
    const { shown, advance, speak, frame } = lipsOn(true);
    frame("thinking");
    frame("emotion");
    speak();
    advance(1000);
    assert.deepEqual(shown.slice(0, 2), ["a", "closed"]);
    // Back to listening, the mouth shuts at once.
    frame("listening");
    assert.equal(shown.at(-1), "closed");
});

// A VRoid-style face: whole-face Fcl_ALL_* morphs that shape the mouth,
// vowel morphs, and the eye, brow and neutral-mouth parts no preset binds.
const FACE = {
    happy: "ALL_Joy",
    relaxed: "ALL_Fun",
    surprised: "ALL_Surprised",
    angry: "ALL_Angry",
    sad: "ALL_Sorrow",
    aa: "MTH_A",
    ih: "MTH_I",
    ou: "MTH_U",
    ee: "MTH_E",
    oh: "MTH_O",
};
const PARTS = ["EYE_Joy", "BRW_Joy", "BRW_Sorrow", "MTH_Neutral"];

function vroidFace(vrm) {
    const geometry = new BufferGeometry();
    const point = new Float32Array([0, 0, 0, 0.01, 0, 0, 0, 0.01, 0]);
    geometry.setAttribute("position", new BufferAttribute(point, 3));
    geometry.morphAttributes.position = [...Object.values(FACE), ...PARTS].map(
        (name) => {
            const target = new Float32BufferAttribute(new Float32Array(9), 3);
            target.name = `Face.M_F00_000_00_Fcl_${name}`;
            return target;
        },
    );
    geometry.morphTargetsRelative = true;
    const mesh = new Mesh(geometry, new MeshBasicMaterial());
    mesh.updateMorphTargets();
    vrm.scene.add(mesh);
    const em = vrm.expressionManager;
    for (const [preset, morph] of Object.entries(FACE)) {
        const expression = em.getExpression(preset);
        expression?.addBind(
            new VRMExpressionMorphTargetBind({
                primitives: [mesh],
                index: mesh.morphTargetDictionary[
                    `Face.M_F00_000_00_Fcl_${morph}`
                ],
                weight: 1,
            }),
        );
    }
    return mesh;
}

const beats = { nod() {}, turn() {}, pulse() {}, brow() {}, blink() {} };

for (const version of ["0.0", "1.0"]) {
    test(`VRM ${version}: lip sync moves the mouth under every built-in emote`, async () => {
        const vrm = await loadVrm(vrmModel(version));
        const em = vrm.expressionManager;
        // VRM 0.x has no overrideMouth: three-vrm imports every one as
        // "none". A VRM 1.0 model may block the visemes or blend them out.
        assert.ok(em.expressions.every((e) => e.overrideMouth === "none"));
        if (version === "1.0") {
            em.getExpression("happy").overrideMouth = "block";
            em.getExpression("surprised").overrideMouth = "blend";
            em.getExpression("relaxed").overrideMouth = "block";
        }
        const mesh = vroidFace(vrm);
        adoptVroidMorphs(vrm);
        VRMUtils.combineMorphs(vrm);
        // The parts survive combineMorphs as expressions of their own.
        for (const part of PARTS)
            assert.ok(vroidPart(part) in mesh.morphTargetDictionary, part);
        const face = new Face(vrm, 1);
        const influence = (name) =>
            mesh.morphTargetInfluences[mesh.morphTargetDictionary[name]];
        for (const def of builtins) {
            const tracks = compile(def);
            const sm = new StateMachine(1, beats);
            const mouth = new MouthLayer();
            sm.setState("speaking");
            let t = 0;
            // The emote's own smile this frame (hers is none while speaking).
            let lift = 0;
            const frame = (shape, shown = true) => {
                t += 33;
                mouth.shape = shape;
                const P = sm.update(t, 0.033, mouth.rawOpen);
                mouth.update(0.033, face.smile);
                face.update(t, 0.033, P, sm.expr, sm.hlExpr, mouth, false);
                const one = sample(tracks, t, {
                    speaking: mouth.shape !== undefined,
                });
                const happy = one.expressions.get("happy");
                lift = shown && happy ? mixNumber(happy, 0, one.weight) : 0;
                if (shown) applyExpressions(em, one, (n) => face.name(n));
                face.talkOver(mouth.talk);
                em.update();
            };
            // The emote has blended in; the voice speaks a while.
            const talk = (i) => (i % 12 < 6 ? "a" : "closed");
            for (let i = 0; i < 24; i++) frame(talk(i));
            const open = [];
            const shut = [];
            for (let i = 0; i < 24; i++) {
                frame(talk(i));
                (i % 12 === 5 ? open : i % 12 === 11 ? shut : []).push(
                    influence(face.name("aa")),
                );
            }
            const name = `${version} ${def.name}`;
            assert.ok(Math.min(...open) > 0.6, `${name}: open ${open}`);
            assert.ok(Math.max(...shut) < 0.2, `${name}: shut ${shut}`);
            // Its smile gives way, its eyes and brows stay.
            if (lift) {
                const smile = influence(face.name("happy"));
                assert.ok(smile < 0.35 * lift, `${name}: smile ${smile}`);
                const eyes = influence(vroidPart("EYE_Joy"));
                assert.ok(eyes > 0.65 * lift, `${name}: eyes ${eyes}`);
            }
            // The voice stops: the emote's face comes back in full, and the
            // model's own overrides with it.
            for (let i = 0; i < 30; i++) frame(undefined);
            if (lift) {
                assert.ok(influence(face.name("happy")) > lift - 1e-6, name);
                assert.equal(influence(vroidPart("EYE_Joy")), 0, name);
            }
            if (version === "1.0")
                assert.equal(em.getExpression("happy").overrideMouth, "block");
            // The emote ends.
            for (let i = 0; i < 30; i++) frame(undefined, false);
        }
    });
}

test("face: VRoid's neutral mouth and Sorrow brows survive combineMorphs", async () => {
    const vrm = await loadVrm(vrmModel("0.0"));
    const mesh = vroidFace(vrm);
    adoptVroidMorphs(vrm);
    VRMUtils.combineMorphs(vrm);
    const face = new Face(vrm, 1);
    const sm = new StateMachine(1, beats);
    const mouth = new MouthLayer();
    sm.setState("thinking");
    let P;
    for (let t = 0; t < 3000; t += 33) {
        P = sm.update(t, 0.033, 0);
        mouth.update(0.033, face.smile);
        face.update(t, 0.033, P, sm.expr, sm.hlExpr, mouth, false);
        face.talkOver(mouth.talk);
        vrm.expressionManager.update();
    }
    const influence = (part) =>
        mesh.morphTargetInfluences[mesh.morphTargetDictionary[vroidPart(part)]];
    assert.ok(Math.abs(influence("MTH_Neutral") - P.seal) < 1e-6);
    assert.ok(Math.abs(influence("BRW_Sorrow") - P.brood) < 1e-6);
    assert.ok(P.seal > 0.99 && P.brood > 0.5);
});

// A lean Echo draws her at 15 fps (budget.ts): the mouth follows the voice's
// timeline, so each 15 fps frame shows what 60 fps shows at that moment,
// even a syllable shorter than one frame.
test("mouth: a 15 fps frame shows the 60 fps mouth of that moment", () => {
    // Shapes as the page's lips set them, at page times in ms.
    const voice = [
        [10, "a"],
        [95, "closed"],
        [130, "o"],
        [150, "half"],
        [260, "e"],
        [300, undefined],
    ];
    const run = (fps) => {
        const mouth = new MouthLayer();
        const seen = new Map();
        const step = 1000 / fps;
        let next = 0;
        for (let now = 0; now <= 400 + 1e-9; now += step) {
            while (next < voice.length && voice[next][0] <= now)
                mouth.set(voice[next][1], voice[next++][0]);
            mouth.update(now ? step / 1000 : 0, 0, now);
            seen.set(Math.round(now), { ...mouth.w, talk: mouth.talk });
        }
        return seen;
    };
    const slow = run(15);
    const fast = run(60);
    for (const [at, w] of slow)
        for (const [key, value] of Object.entries(w))
            assert.ok(
                Math.abs(value - fast.get(at)[key]) < 2e-3,
                `${key} at ${at} ms: ${value} vs ${fast.get(at)[key]}`,
            );
    // The 20 ms "o" between two 15 fps frames still rounds her lips.
    assert.ok(slow.get(200).oh > 0.1, `oh ${slow.get(200).oh}`);
});
