// The VRM budget: a 1 GB Echo (navigator.deviceMemory 1) draws her lean, at
// lower frame caps and with each image's longest edge capped; every Echo
// lets the decoded images go once the GPU has them.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
    Mesh,
    MeshBasicMaterial,
    Object3D,
    ShaderMaterial,
    Texture,
} from "three";
import { budgetFor, CAPS } from "../../dist/lib/vrm/budget/budget.js";
import {
    capTextures,
    releaseImages,
    sceneTextures,
} from "../../dist/lib/vrm/budget/textures.js";

test("budget: lean from deviceMemory 1 or less, full otherwise", () => {
    for (const memory of [0.25, 0.5, 1])
        assert.deepEqual(budgetFor(memory), {
            lean: true,
            fps: { active: 15, idle: 10, sleeping: 5 },
            maxTexture: 1024,
            samples: 0,
        });
    // The Echo Show 8 reports 2; a browser without the API is not lean.
    for (const memory of [2, 4, 8, undefined])
        assert.deepEqual(budgetFor(memory), {
            lean: false,
            fps: { active: 30, idle: 20, sleeping: 10 },
            maxTexture: Infinity,
            samples: 4,
        });
    assert.equal(budgetFor(1).fps, CAPS.lean);
    assert.equal(budgetFor(2).fps, CAPS.full);
});

// A decoded image that records being closed.
const picture = (width, height) => ({
    width,
    height,
    closed: false,
    close() {
        this.closed = true;
    },
});

function figure() {
    const big = new Texture(picture(2048, 1024));
    const small = new Texture(picture(512, 512));
    // GLTFLoader clones a texture per use: both share one image.
    const shared = big.clone();
    const mtoon = new ShaderMaterial({
        uniforms: { shade: { value: shared } },
    });
    const scene = new Object3D();
    scene.add(
        new Mesh(undefined, new MeshBasicMaterial({ map: big })),
        new Mesh(undefined, [new MeshBasicMaterial({ map: small }), mtoon]),
    );
    return { scene, big, small, shared };
}

test("textures: a lean budget caps each image's longest edge, once per image", async () => {
    const { scene, big, small, shared } = figure();
    const textures = sceneTextures(scene);
    assert.deepEqual(
        new Set(textures),
        new Set([big, small, shared]),
        "the uniforms' textures count",
    );
    const original = big.image;
    const version = big.source.version;
    const calls = [];
    const scaled = await capTextures(textures, 1024, async (image, w, h) => {
        calls.push([image.width, image.height, w, h]);
        return picture(w, h);
    });
    assert.equal(scaled, 1);
    assert.deepEqual(calls, [[2048, 1024, 1024, 512]]);
    assert.equal(original.closed, true);
    assert.deepEqual([big.image.width, big.image.height], [1024, 512]);
    assert.equal(shared.image, big.image);
    // Marked for upload once, at the new size.
    assert.equal(big.source.version, version + 1);
    assert.deepEqual([small.image.width, small.image.height], [512, 512]);
});

test("textures: every texture uploads, then its decoded image goes", () => {
    const { scene, big, small, shared } = figure();
    const images = [big.image, small.image];
    const uploaded = [];
    const freed = releaseImages(
        { initTexture: (texture) => uploaded.push(texture) },
        sceneTextures(scene),
    );
    assert.deepEqual(new Set(uploaded), new Set([big, small, shared]));
    assert.equal(freed, (2048 * 1024 + 512 * 512) * 4);
    assert.deepEqual(
        images.map((image) => image.closed),
        [true, true],
    );
    // The size stays for three.js; the pixels are gone.
    assert.deepEqual(big.image, { width: 2048, height: 1024 });
    assert.equal(shared.image, big.image);
});
