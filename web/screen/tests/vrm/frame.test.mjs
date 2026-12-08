// The camera frames a bust: centred on a narrow stage, left of centre on a wide
// one (the Echo's page is 16:10), with the head at the same height either way.
import { test } from "node:test";
import assert from "node:assert/strict";
import { frameBust, WIDE_X } from "../../dist/lib/vrm/util.js";

const figure = { x: 0.02, z: -0.01, head: 1.35, torso: 0.55 };
const fov = 22;
// Where the figure's centre lands, as a fraction of the stage's width.
function across(aspect) {
    const at = frameBust(figure, aspect, fov);
    const height = 2 * (at.z - figure.z) * Math.tan((fov * Math.PI) / 360);
    return 0.5 - (at.x - figure.x) / (height * aspect);
}

test("frame: a wide page puts the figure left of centre", () => {
    assert.ok(Math.abs(across(1280 / 800) - WIDE_X) < 1e-9);
    assert.ok(Math.abs(across(2) - WIDE_X) < 1e-9);
});

test("frame: a narrow or square stage keeps the figure centred", () => {
    assert.equal(across(1), 0.5);
    assert.equal(across(1.2), 0.5);
    assert.equal(across(0.6), 0.5);
});

test("frame: the head height and bust size do not depend on the stage's side", () => {
    const wide = frameBust(figure, 1.6, fov);
    const square = frameBust(figure, 1, fov);
    assert.equal(wide.y, figure.head - figure.torso * 0.05);
    assert.equal(wide.y, square.y);
    assert.equal(wide.z, square.z);
});
