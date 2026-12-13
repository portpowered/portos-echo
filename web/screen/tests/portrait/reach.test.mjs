import assert from "node:assert/strict";
import { test } from "node:test";
import { Float32BufferAttribute, Vector3 } from "three";
import {
    armFilter,
    blendSocket,
    preserveReach,
} from "../../dist/lib/vrm/portrait/reach.js";

test("An isolated elbow highlight softens in its own column without crossing the wrist", () => {
    const rows = Array.from({ length: 13 }, (_, i) => ({
        ids: [i * 2, i * 2 + 1],
    }));
    const normal = new Float32BufferAttribute(26 * 3, 3);
    for (let i = 0; i < normal.count; i++) normal.setXYZ(i, 1, 0, 0);
    normal.setXYZ(12, 0, 1, 0);
    const filter = armFilter(rows);
    filter(normal);
    assert.ok(Math.abs(normal.getY(12) - 5 / Math.hypot(20, 5)) < 1e-6);
    assert.equal(normal.getY(10), normal.getY(14));
    assert.equal(normal.getY(13), 0);
    assert.equal(normal.getY(2), 0);
    normal.setXYZ(0, 0, 0, 1);
    normal.setXYZ(24, 0, 0, 1);
    filter(normal);
    assert.equal(normal.getZ(0), 1);
    assert.equal(normal.getZ(24), 1);
    assert.ok(normal.getZ(2) > 0 && normal.getZ(22) > 0);
});

test("The shoulder light rolls away from the weld without crossing the arm or reaching the paw", () => {
    const rows = Array.from({ length: 60 }, (_, i) => ({
        ids: [i * 2, i * 2 + 1],
    }));
    const normal = new Float32BufferAttribute(120 * 3, 3);
    for (let i = 0; i < normal.count; i++) normal.setXYZ(i, 1, 0, 0);
    normal.setXYZ(0, 0, 1, 0);
    const coat = new Vector3(0, 1, 0);
    blendSocket(normal, rows, 0, coat, new Vector3());
    const read = (i) => new Vector3().fromBufferAttribute(normal, i);
    assert.deepEqual(read(0), coat);
    assert.ok(read(2).y > 0.98 && read(2).x > 0);
    for (let r = 1; r < 60; r++) {
        const v = read(r * 2);
        assert.ok(Math.abs(v.length() - 1) < 1e-6);
        assert.ok(v.y <= read(r * 2 - 2).y);
        assert.equal(read(r * 2 + 1).x, 1);
        if (r >= 25) assert.equal(v.x, 1);
    }
    blendSocket(normal, rows.slice(0, 4), 1, coat, new Vector3());
    assert.equal(read(5).x, 1);
});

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
