// The faces the state machine asks for: a closed mouth while listening (VRoid's
// surprised opens it) and a pensive look while thinking.
import { test } from "node:test";
import assert from "node:assert/strict";
import { StateMachine } from "../../dist/lib/vrm/machine.js";
import { isVroidMorph } from "../../dist/lib/vrm/util.js";

function machine() {
    const brows = [];
    const beats = {
        nod() {},
        turn() {},
        pulse() {},
        blink() {},
        brow(t, amps) {
            brows.push(amps);
        },
    };
    return { sm: new StateMachine(1, beats), brows };
}

// Runs the machine on a fake 30 fps clock and returns the last parameters.
function run(sm, from, ms) {
    let P;
    for (let t = from; t <= from + ms; t += 33) P = sm.update(t, 0.033, 0);
    return P;
}

test("machine: listening keeps the mouth closed, however she gets there", () => {
    for (const from of ["idle", "speaking", "sleeping", "thinking"]) {
        const { sm, brows } = machine();
        run(sm, 0, 100);
        sm.setState(from);
        run(sm, 100, 2000);
        brows.length = 0;
        sm.setState("listening");
        const P = run(sm, 2100, 3000);
        assert.equal(sm.expr.surprised, 0, from);
        assert.ok(
            brows.every((b) => !b.surprised),
            from,
        );
        assert.ok(P.mouthRest < 1e-3, from);
        assert.ok(P.pucker < 1e-3, from);
        assert.ok(P.seal > 0.99, from);
    }
});

test("machine: thinking looks pensive, with the lips closed", () => {
    const { sm } = machine();
    run(sm, 0, 100);
    sm.setState("thinking");
    const P = run(sm, 100, 3000);
    // Brows only: VRoid's sad and surprised open the mouth.
    assert.ok(P.brood > 0.5);
    assert.equal(sm.expr.sad, 0);
    assert.equal(sm.expr.surprised, 0);
    assert.ok(P.lid > 0.15);
    assert.ok(P.gazePitch > 0, "eyes lowered");
    assert.ok(P.pucker < 1e-3);
    assert.ok(P.mouthRest < 1e-3);
    assert.ok(P.seal > 0.99, "lips sealed");
});

test("machine: VRoid's face morphs are found with or without a mesh prefix", () => {
    assert.ok(isVroidMorph("Fcl_BRW_Sorrow", "BRW_Sorrow"));
    assert.ok(isVroidMorph("Face.M_F00_000_00_Fcl_BRW_Sorrow", "BRW_Sorrow"));
    assert.ok(isVroidMorph("Fcl_MTH_Neutral", "MTH_Neutral"));
    assert.ok(!isVroidMorph("Fcl_ALL_Sorrow", "BRW_Sorrow"));
    assert.ok(!isVroidMorph("Fcl_BRW_Sorrow_Extra", "BRW_Sorrow"));
});
