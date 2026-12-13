import assert from "node:assert/strict";
import { test } from "node:test";
import { Vector3 } from "three";
import { preserveReach } from "../../dist/lib/vrm/portrait/reach.js";

const chain = (x, y, z) =>
    Array.from({ length: 42 }, (_, i) => ({
        center:
            i === 0
                ? new Vector3()
                : new Vector3(x, y, z).multiplyScalar(i / 100),
    }));
function sample(a, b, t) {
    const path = a.map((p, i) => p.center.clone().lerp(b[i].center, t));
    preserveReach(path, a, b, t);
    return path;
}

test("The socket stays fixed and both authored endpoints survive transport", () => {
    const a = chain(0, -1, 0),
        b = chain(1, 0, 0);
    assert.deepEqual(
        sample(a, b, 0),
        a.map((p) => p.center),
    );
    assert.deepEqual(
        sample(a, b, 1),
        b.map((p) => p.center),
    );
    const half = sample(a, b, 0.5);
    assert.deepEqual(half[0], a[0].center);
    assert.ok(half[41].distanceTo(half[0]) > 0.38);
    assert.ok(half[41].distanceTo(half[0]) < 0.42);
});

test("The distal guide follows an arc when opposite directions cancel", () => {
    for (const [a, b] of [
        [chain(0, 1, 0), chain(0, -1, 0)],
        [chain(0, 0, -1), chain(0, 0, 1)],
    ]) {
        const half = sample(a, b, 0.5);
        assert.ok(half[41].distanceTo(half[40]) > 0.0099);
        for (const t of [0.49, 0.5, 0.51]) {
            const p = sample(a, b, t),
                q = sample(b, a, 1 - t);
            assert.ok(p.every((v, i) => v.distanceTo(q[i]) < 1e-9));
        }
    }
});
