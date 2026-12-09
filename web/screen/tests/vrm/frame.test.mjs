// The camera frames a VTuber bust: the head big, a little room above the hair,
// the bottom edge across the upper chest; centred on a narrow stage, left of
// centre on a wide one (the Echo's page is 16:10), at the same height either way.
import { test } from "node:test";
import assert from "node:assert/strict";
import { BUST, frameBust, WIDE_X } from "../../dist/lib/vrm/util.js";

const figure = { x: 0.02, z: -0.01, head: 1.35, torso: 0.55 };
const fov = 22;
const tan = Math.tan((fov * Math.PI) / 360);
// The frame's edges at the figure's depth, in world units.
function edges(aspect) {
    const at = frameBust(figure, aspect, fov);
    const half = (at.z - figure.z) * tan;
    return {
        top: at.y + half,
        bottom: at.y - half,
        width: 2 * half * aspect,
        // Where the figure's centre lands, as a fraction of the width.
        across: 0.5 - (at.x - figure.x) / (2 * half * aspect),
    };
}
const near = (a, b) => Math.abs(a - b) < 1e-9;

test("frame: the bust runs from just above the hair to the upper chest", () => {
    for (const aspect of [1280 / 800, 2, 1]) {
        const e = edges(aspect);
        assert.ok(near(e.top, figure.head + 0.53 * figure.torso), `${aspect}`);
        assert.ok(
            near(e.bottom, figure.head - 0.55 * figure.torso),
            `${aspect}`,
        );
    }
    assert.deepEqual(BUST, { above: 0.53, below: 0.55, width: 1 });
});

test("frame: a wide page puts the figure left of centre", () => {
    assert.ok(near(edges(1280 / 800).across, WIDE_X));
    assert.ok(near(edges(2).across, WIDE_X));
});

test("frame: a narrow stage stays centred and keeps the shoulders in", () => {
    for (const aspect of [1.2, 1, 0.6]) {
        const e = edges(aspect);
        assert.equal(e.across, 0.5);
        // The shoulders span about 0.45 torso; the frame is a torso wide.
        assert.ok(e.width >= figure.torso - 1e-9, `${aspect}`);
        // Narrower than the bust is tall, it widens, keeping the top edge.
        assert.ok(near(e.top, figure.head + 0.53 * figure.torso), `${aspect}`);
    }
    assert.ok(edges(0.6).bottom < edges(1).bottom);
});
