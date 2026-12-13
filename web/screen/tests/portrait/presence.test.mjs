import { test } from "node:test";
import assert from "node:assert/strict";
import {
    idlePose,
    moodTilt,
    createMoodBlend,
} from "../../src/vrm/portrait/presence.ts";

test("Both glances, the shoulder follow and the stretch resolve back to rest", () => {
    const left = idlePose(2.5);
    assert.ok(left.head[1] < -10);
    assert.ok(idlePose(6.8).head[1] > 9);
    assert.ok(idlePose(1.1).head[1] < 0);
    assert.equal(Math.abs(idlePose(1.1).body[1]), 0);
    assert.ok(left.body[1] < -1.8);
    assert.ok(idlePose(12.2).head[0] < -6);
    assert.ok(idlePose(12.2).body[0] < -1);
    assert.ok(idlePose(12.2).squash < 0);
    assert.equal(idlePose(30.5).head[1], -left.head[1]);
    assert.deepEqual(idlePose(56), idlePose(0));
    for (const t of [0, 27.98, 28, 55.98, NaN]) {
        const pose = idlePose(t);
        assert.ok(
            [...pose.head, ...pose.body, pose.squash].every((x) => x === 0),
        );
    }
});

test("Head turns remain gradual at cycle boundaries and through the stretch", () => {
    let last = idlePose(0);
    for (let i = 1; i <= 60 * 56; ++i) {
        const current = idlePose(i / 60);
        for (let a = 0; a < 3; ++a) {
            assert.ok(Math.abs(current.head[a] - last.head[a]) < 0.4);
            assert.ok(Math.abs(current.body[a] - last.body[a]) < 0.1);
        }
        last = current;
    }
});

test("A redirected expression is continuous, clears completely and respects the bowed head", () => {
    const blend = createMoodBlend();
    assert.deepEqual(blend("angry", 0), {});
    const midway = blend("angry", 0.22);
    assert.equal(midway.angry, 0.5);
    assert.deepEqual(blend("confused", 0.22), midway);
    assert.deepEqual(blend("confused", 0.8), { confused: 1 });
    assert.deepEqual(moodTilt({ confused: 1 }, 1), [0, 0, 0]);
    assert.ok(moodTilt({ confused: 1 }, 0)[2] > 5);
    blend(undefined, 0.8);
    assert.deepEqual(blend(undefined, 1.3), {});
});
