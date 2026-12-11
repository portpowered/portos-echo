// She keeps blinking under an emote (owner 2026-12-11: "the agent doesn't
// blink when it's doing emotes and actions"). Nearly every gesture smiles,
// and a VRM preset such as happy may block or blend the blink out, as
// VRoid's do; her own blinks lift those overrides while they last and put
// them back between. An emote that sets the lids itself keeps them. A fake
// 30 fps clock throughout.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { vrmModel } from "../support/vrm-model.mjs";
import { loadVrm } from "./load.mjs";
import {
    compile,
    readEmote,
    sample,
    setsBlink,
} from "../../dist/lib/vrm/emote.js";
import { applyExpressions } from "../../dist/lib/vrm/apply.js";
import { StateMachine } from "../../dist/lib/vrm/machine.js";
import { Face, MouthLayer } from "../../dist/lib/vrm/face.js";

const builtins = new Map(
    [
        ...readFileSync(
            new URL(
                "../../../../crates/echo-screen-server/src/emotes/builtin.rs",
                import.meta.url,
            ),
            "utf8",
        ).matchAll(/r#"(\{.*?)"#/gs),
    ].map((m) => {
        const def = readEmote(JSON.parse(m[1]));
        return [def.name, def];
    }),
);
const beats = { nod() {}, turn() {}, pulse() {}, brow() {}, blink() {} };

// Holds one built-in emote at its middle for `ms`, as the page's runtime
// does each frame; returns the blink the model shows each frame and the
// lid value the face leaves.
async function hold(name, ms) {
    const vrm = await loadVrm(vrmModel("1.0"));
    const em = vrm.expressionManager;
    em.getExpression("happy").overrideBlink = "block";
    em.getExpression("relaxed").overrideBlink = "blend";
    const blink = em.getExpression("blink");
    const apply = blink.applyWeight.bind(blink);
    let shown = 0;
    blink.applyWeight = (options) => {
        shown = blink.outputWeight * (options?.multiplier ?? 1);
        apply(options);
    };
    const face = new Face(vrm, 1);
    const sm = new StateMachine(1, beats);
    const mouth = new MouthLayer();
    const def = builtins.get(name);
    const tracks = compile(def);
    const frames = [];
    for (let t = 0; t < ms; t += 33) {
        const P = sm.update(t, 0.033, 0);
        mouth.update(0.033, face.smile);
        const one = sample(tracks, def.duration_ms / 2, {});
        const held = setsBlink(one);
        face.update(t, 0.033, P, sm.expr, sm.hlExpr, mouth, held);
        applyExpressions(em, one, (n) => face.name(n));
        face.blinkOver(held);
        face.talkOver(mouth.talk);
        frames.push({
            lids: em.getValue("blink"),
            happy: em.getExpression("happy").overrideBlink,
        });
        em.update();
        frames.at(-1).shown = shown;
    }
    return frames;
}

test("blink: she blinks under the counting gestures and other smiles", async () => {
    for (const name of ["one", "five", "ten", "rock", "love"]) {
        const frames = await hold(name, 12000);
        const shut = frames.filter((f) => f.shown > 0.15);
        // A few blinks in 12 s, each a few frames, never held shut; a
        // bigger smile closes her eyes more and leaves the blink less.
        assert.ok(
            shut.length >= 3 && shut.length < 40,
            `${name}: ${shut.length}`,
        );
        // Between blinks the model's own override is back.
        const open = frames.filter((f) => f.shown === 0);
        assert.ok(open.length > frames.length / 2, name);
        assert.ok(
            open.every((f) => f.happy === "block"),
            name,
        );
    }
});

test("blink: an emote that sets the lids keeps them", async () => {
    const frames = await hold("sleepy", 12000);
    const lids = frames.map((f) => f.lids.toFixed(3));
    // The emote's lids, held at its middle, never a blink of the face's.
    assert.equal(new Set(lids).size, 1, lids.join(" "));
    assert.ok(frames.every((f) => f.happy === "block"));
});
