import assert from "node:assert/strict";
import { test } from "node:test";
import { gzipSync } from "node:zlib";
import * as T from "three";
import { readCage } from "../../dist/lib/vrm/portrait/cage-data.js";
import { installCage } from "../../dist/lib/vrm/portrait/cage.js";

const grid = { shape: [2, 2, 2], min: [-1, 0, -1], max: [1, 2, 1] };
const count = 50;
const encoded = (bytes) => gzipSync(bytes).toString("base64");
function example() {
    return {
        version: 1,
        grid,
        zipped: true,
        layers: Array.from({ length: count }, (_, i) => [
            i,
            encoded(new Int16Array(24).fill(i)),
            "i16",
            0.001,
        ]),
    };
}
test("cage: exact packed deltas, signed vectors, real-valued grids and cancellation", async () => {
    const spec = example();
    const planes = new Uint8Array(48);
    for (let c = 0; c < 3; c++)
        for (let i = 0; i < 8; i++) {
            const v = [32767, -32768, 3][c];
            planes[c * 16 + i] = v & 255;
            planes[c * 16 + i + 8] = v >> 8;
        }
    const float = new Float32Array(24).fill(0.8125);
    spec.layers[3] = [3, encoded(planes), "delta16", 1 / 32767];
    spec.layers[8] = [8, encoded(float), "f32", 1];
    const { fields } = await readCage(spec);
    assert.equal(fields.length, 50);
    assert.deepEqual(
        [...fields[3].data.slice(0, 9)],
        [32767, -32768, 3, -2, 0, 6, 32765, -32768, 9],
    );
    assert.equal(fields[3].factor, 1 / 32767);
    assert.deepEqual(fields[8].data, float);
    assert.equal(fields[49].data[23], 49);
    assert.equal(await readCage(spec, AbortSignal.abort()), undefined);
});
test("cage: reject incomplete, duplicate, unbounded, truncated or invalid grids as a unit", async () => {
    const spec = example();
    for (const update of [
        undefined,
        null,
        {},
        { ...spec, version: 2 },
        { ...spec, layers: spec.layers.slice(1) },
        { ...spec, grid: { ...grid, shape: [65, 65, 65] } },
        { ...spec, grid: { ...grid, min: [1, 1, 1] } },
    ])
        assert.equal(await readCage(update), undefined);
    for (const row of [
        [1, spec.layers[0][1], "i16", 0.01],
        [0, encoded(new Uint8Array(49)), "delta16", 1],
        [0, encoded(new Uint8Array(47)), "i16", 1],
        [0, encoded(new Float32Array(24).fill(NaN)), "f32", 1],
        [0, "!!", "i16", 1],
        [0, "!!!", "unrecognized", 1],
    ]) {
        spec.layers[0] = row;
        assert.equal(await readCage(spec), undefined);
    }
});

function stage(full = true) {
    const scene = new T.Scene(),
        mat = new T.MeshStandardMaterial();
    const original = mat.onBeforeCompile;
    scene.add(new T.Mesh(new T.BoxGeometry(), mat));
    const renderer = {
        capabilities: { maxVertexTextures: 16 },
        extensions: { has: () => full },
    };
    const fields = Array.from({ length: count }, (_, i) => ({
        data: new Int16Array(24).fill(i),
        factor: 0.01,
    }));
    const cage = installCage(renderer, scene, { grid, fields });
    const shader = { vertexShader: "#include <project_vertex>", uniforms: {} };
    mat.onBeforeCompile(shader, renderer);
    const { uniforms } = shader;
    const value = () =>
        uniforms.fieldWeights.value
            .toArray()
            .reduce(
                (sum, w, i) =>
                    sum + w * uniforms["pose" + i].value.image.data[0],
                0,
            );
    return { cage, shader, mat, original, value };
}
const near = (v, expected) =>
    assert.ok(Math.abs(v - expected) < 1e-6, v + " vs " + expected);
test("cage: match forward, reversed, wrap and shortcut motion, including mid-arc interruption", () => {
    const { cage, shader, mat, original, value } = stage();
    const { uniforms } = shader;
    assert.deepEqual(uniforms.fieldScale.value.toArray(), [0.25, 0.25, 0.25]);
    assert.deepEqual(uniforms.fieldOrigin.value.toArray(), [0.5, 0.25, 0.5]);
    const textures = new Set();
    for (let i = 0; i < 10; i++)
        for (let k = 0; k < 6; k++) {
            const to = (i + 1) % 10,
                expected = ((5 * i + k) % 50) * 0.01;
            cage.sample(i, to, k / 5);
            near(value(), expected);
            for (let s = 0; s < 4; s++)
                textures.add(uniforms["pose" + s].value);
            cage.sample(to, i, 1 - k / 5);
            near(value(), expected);
        }
    assert.equal(textures.size, 4);
    cage.sample(9, 0, 0.5);
    near(value(), 0.475);
    cage.capture();
    cage.reach(2, 0);
    near(value(), 0.475);
    cage.reach(2, 0.5);
    near(value(), 0.2875);
    cage.capture();
    cage.reach(3, 0);
    near(value(), 0.2875);
    cage.sample(1, 7, 0.5);
    near(value(), 0.2);
    cage.sample(9, 9, 1);
    cage.capture();
    cage.reach(0, 0.4);
    near(value(), 0.47);
    let disposed = 0;
    for (const tex of textures)
        tex.addEventListener("dispose", () => disposed++);
    cage.dispose();
    assert.equal(disposed, 4);
    assert.equal(mat.onBeforeCompile, original);
});
test("cage: animated meshes remain visible when their bind bounds leave the camera", () => {
    const scene = new T.Scene();
    const head = new T.SkinnedMesh();
    const paw = new T.Mesh();
    paw.frustumCulled = false;
    scene.add(head, paw);
    const renderer = {
        capabilities: { maxVertexTextures: 16 },
        extensions: { has: () => true },
    };
    const fields = Array.from({ length: count }, () => ({
        data: new Int16Array(24),
        factor: 1,
    }));
    const cage = installCage(renderer, scene, { grid, fields });
    assert.equal(head.frustumCulled, false);
    assert.equal(paw.frustumCulled, false);
    cage.dispose();
    assert.equal(head.frustumCulled, true);
    assert.equal(paw.frustumCulled, false);
});

test("cage: hardware fallback uses half-floats with linear filtering", () => {
    const { cage, shader } = stage(false);
    cage.sample(3, 3, 1);
    const tex = shader.uniforms.pose1.value;
    assert.equal(tex.type, T.HalfFloatType);
    assert.equal(tex.minFilter, T.LinearFilter);
    assert.equal(
        T.DataUtils.fromHalfFloat(tex.image.data[2]).toFixed(3),
        "0.150",
    );
    assert.equal(
        installCage({ capabilities: { maxVertexTextures: 3 } }, new T.Scene(), {
            grid,
            fields: [],
        }),
        undefined,
    );
    cage.dispose();
});
