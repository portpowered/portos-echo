import { test } from "node:test";
import assert from "node:assert/strict";
import * as THREE from "three";
import {
    framePortrait,
    portrait,
} from "../../dist/lib/vrm/portrait/lighting.js";

test("portrait: the limiting dimension fits in both stage orientations", () => {
    for (const aspect of [1.6, 0.6]) {
        const camera = new THREE.PerspectiveCamera(22, aspect);
        framePortrait(camera, { width: 2, height: 3, center: 1.5 });
        camera.updateProjectionMatrix();
        camera.updateMatrixWorld();
        const top = new THREE.Vector3(1, 3, 0).project(camera);
        assert.ok(Math.abs(Math.max(top.x, top.y) - 1) < 1e-6);
        assert.ok(top.z > -1 && top.z < 1);
        assert.equal(camera.position.y, 1.5);
    }
});

// Observe the two passes without a GPU. Keep a non-default output target to
// make accidental screen clears and stale targets visible to the tests.
function stage(camera, complete = true) {
    const scene = new THREE.Scene();
    const key = new THREE.DirectionalLight(0xffffff, 3);
    scene.add(key);
    const output = new THREE.WebGLRenderTarget(1, 1);
    let current = output;
    const frames = [];
    const size = new THREE.Vector2(540, 720);
    const renderer = {
        extensions: { has: () => false },
        capabilities: { maxSamples: 4 },
        getDrawingBufferSize: (out) => out.copy(size),
        getRenderTarget: () => current,
        setRenderTarget: (to) => (current = to),
        getContext: () => ({
            FRAMEBUFFER_COMPLETE: 1,
            checkFramebufferStatus: () => (complete ? 1 : 0),
        }),
        render: (s) => frames.push({ to: current, scene: s }),
    };
    const pass = portrait(renderer, scene, camera, key);
    return { scene, key, output, size, frames, pass };
}

test("portrait: contact pass unprojects the two camera types after zoom and resize", () => {
    for (const camera of [
        new THREE.OrthographicCamera(-0.75, 0.75, 1, -1, 0.01, 40),
        new THREE.PerspectiveCamera(22, 0.75, 0.05, 20),
    ]) {
        const { scene, key, output, size, frames, pass } = stage(camera);
        assert.equal(scene.children.length, 3);
        assert.equal(key.intensity, 1.43);
        for (const zoom of [1, 1.2]) {
            camera.zoom = zoom;
            camera.updateProjectionMatrix();
            pass.render();
            const [base, result] = frames.splice(0);
            assert.equal(base.scene, scene);
            assert.equal(result.to, output);
            const u = result.scene.children[0].material.uniforms;
            assert.equal(u.image.value, base.to.texture);
            assert.equal(u.depthImage.value, base.to.depthTexture);
            assert.equal(base.to.width, size.x);
            assert.equal(base.to.height, size.y);
            assert.deepEqual(u.pixel.value.toArray(), [1 / size.x, 1 / size.y]);
            const { x, y, z, w } = u.projection.value;
            for (const depth of [1.5, 4]) {
                const p = new THREE.Vector3(0.1, 0.1, -depth).project(camera);
                const metres = (z - p.z * w) / (x - p.z * y);
                assert.ok(Math.abs(metres - depth) < 1e-10);
                const scale = 0.1 / (w - y * metres);
                assert.ok(Math.abs(u.focal.value.x * scale - p.x / 2) < 1e-10);
                assert.ok(Math.abs(u.focal.value.y * scale - p.y / 2) < 1e-10);
            }
            size.multiplyScalar(2);
        }
        pass.dispose();
        assert.deepEqual(scene.children, [key]);
        assert.equal(key.intensity, 3);
        output.dispose();
    }
});

test("portrait: an unsupported depth target falls back to direct lighting", () => {
    const { scene, output, frames, pass } = stage(
        new THREE.PerspectiveCamera(),
        false,
    );
    pass.render();
    pass.render();
    assert.equal(frames.length, 2);
    for (const draw of frames) {
        assert.equal(draw.to, output);
        assert.equal(draw.scene, scene);
        assert.equal(draw.scene.children.length, 3);
    }
    pass.dispose();
    output.dispose();
});
