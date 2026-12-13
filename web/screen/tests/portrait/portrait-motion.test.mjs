import { test } from "node:test";
import assert from "node:assert/strict";
import { vrmModel } from "../support/vrm-model.mjs";
import { loadVrm } from "../vrm/load.mjs";
import {
    createPlayer,
    portraitTiming,
    readProfile,
} from "../../dist/lib/vrm/portrait/player.js";

const bones = Object.fromEntries(
    [
        "leftUpperArm",
        "leftLowerArm",
        "leftHand",
        "rightUpperArm",
        "rightLowerArm",
        "rightHand",
        "head",
    ].map((k) => [k, [0, 0, 0]]),
);
const profile = {
    version: 1,
    frame: { height: 1.8, width: 1.65, center: 0.85 },
    poses: [
        { label: "rest", bones, expressions: {}, lean: [0, 0, 0] },
        {
            label: "bow",
            bones: { ...bones, head: [16, 0, 1] },
            expressions: { blink: 1 },
            lean: [5, 0, 0],
        },
        {
            label: "cheer",
            bones: { ...bones, leftUpperArm: [0, 0, 28] },
            expressions: { happy: 1 },
            lean: [-2, 0, 1],
        },
    ],
    rest: 0,
};

test("The portrait wave lifts promptly, reaches both sides twice and settles before lowering", () => {
    const sample = (at) =>
        portraitTiming({ label: "wave", wave: 7.2 }, at, {
            duration_ms: 1900,
            loop: false,
        });
    assert.equal(sample(0).travel, 608);
    assert.equal(sample(608).sweep, 0);
    for (const [i, at] of [808, 1208, 1608, 2008].entries()) {
        const { returning, sweep } = sample(at);
        assert.equal(returning, false);
        assert.ok(Math.abs(sweep - (-1) ** i) < 1e-10);
    }
    assert.equal(sample(2207).returning, false);
    assert.equal(sample(2208).returning, true);
    assert.ok(Math.abs(sample(2208).sweep) < 1e-10);
    assert.equal(sample(4000).returning, true);
});

test("Every pose holds 1.6 s once reached, however short its emote", () => {
    const wave = { label: "wave", wave: 7.2 };
    // The built-in surprised lasts 900 ms: its pose used to fall at 594 ms,
    // before a viewer could read it (owner, 2026-12-12).
    const surprised = { duration_ms: 900, loop: false };
    assert.equal(
        portraitTiming({ label: "surprised" }, 0, surprised).travel,
        288,
    );
    assert.equal(
        portraitTiming({ label: "surprised" }, 1887, surprised).returning,
        false,
    );
    assert.equal(
        portraitTiming({ label: "surprised" }, 1888, surprised).returning,
        true,
    );
    // An authored 3.6 s motion reaches in 1150 ms, then holds.
    const present = { duration_ms: 3600, loop: false };
    assert.equal(
        portraitTiming({ label: "present" }, 2749, present).returning,
        false,
    );
    assert.equal(
        portraitTiming({ label: "present" }, 2750, present).returning,
        true,
    );
    // A long one keeps its own two-thirds.
    const long = { duration_ms: 6000, loop: false };
    assert.equal(portraitTiming({ label: "bow" }, 3959, long).returning, false);
    assert.equal(portraitTiming({ label: "bow" }, 3960, long).returning, true);
    const track = { duration_ms: 1900, loop: false };
    for (const pose of [undefined, { label: "wave" }, { label: "bow" }]) {
        assert.equal(portraitTiming(pose, 2207, track).returning, false);
        assert.equal(portraitTiming(pose, 2208, track).returning, true);
    }
    assert.equal(
        portraitTiming(wave, 1984, { duration_ms: 1200, loop: false })
            .returning,
        true,
    );
    // A looping emote's pose holds for as long as the show lasts.
    const loop = { ...track, loop: true };
    for (const at of [1254, 1899, 5000])
        assert.equal(portraitTiming(wave, at, loop).returning, false);
    assert.deepEqual(
        portraitTiming(wave, 1900, loop),
        portraitTiming(wave, 0, loop),
    );
});

test("Only bounded, complete authored motions opt into full-body framing", () => {
    assert.equal(readProfile(profile), profile);
    for (const value of [
        null,
        {},
        { version: 2 },
        { rest: 6 },
        { poses: [null] },
        { poses: Array(25).fill(profile.poses[0]) },
        { poses: [profile.poses[0], profile.poses[0]] },
        { frame: { ...profile.frame, height: Infinity } },
        { poses: [{ ...profile.poses[0], lean: [NaN, 0, 0] }] },
        {
            poses: [
                {
                    ...profile.poses[1],
                    bones: { ...bones, leftHand: [0, -1000, 0] },
                },
            ],
        },
        { follow: [{ bone: "head", angles: [5, 1, 1] }] },
        { aliases: { happy: "wave" } },
        { aliases: { "Thumbs up": "cheer" } },
        { aliases: ["cheer"] },
        {
            aliases: Object.fromEntries(
                Array.from({ length: 65 }, (_, i) => [`a${i}`, "bow"]),
            ),
        },
    ]) {
        assert.equal(
            readProfile(
                value && Object.keys(value).length
                    ? { ...profile, ...value }
                    : value,
            ),
            undefined,
        );
    }
});

test("A pack's aliases send other emotes to its nearest authored pose", async () => {
    const aliased = { ...profile, aliases: { happy: "cheer", nod: "bow" } };
    assert.equal(readProfile(aliased), aliased);
    const player = createPlayer(await loadVrm(vrmModel("1.0")), aliased);
    assert.deepEqual(
        ["cheer", "happy", "nod", "rest", "shrug", undefined].map(player.find),
        [2, 2, 1, 0, -1, -1],
    );
    // Without aliases, only a pose's own name finds it.
    const plain = createPlayer(await loadVrm(vrmModel("1.0")), profile);
    assert.deepEqual(["bow", "nod"].map(plain.find), [1, -1]);
});

test("The head and body lead at different rates, then return to the same ground scale", async () => {
    const vrm = await loadVrm(vrmModel("1.0"));
    assert.equal(createPlayer(vrm, undefined), undefined);
    const player = createPlayer(vrm, profile);
    const spine = vrm.humanoid.getNormalizedBoneNode("spine");
    const head = vrm.humanoid.getNormalizedBoneNode("head");
    const scale = vrm.scene.scale.clone();
    player.sample(0, 1, 0.125, 0, { still: true });
    assert.ok(spine.rotation.x > 0);
    assert.ok(head.rotation.x < 0); // Counter-tilt as the trunk leans into the bow.
    assert.ok(vrm.scene.scale.y < scale.y);
    player.sample(0, 1, 1, 0, { still: true });
    assert.ok(head.rotation.x > 0.25);
    assert.ok(vrm.scene.scale.equals(scale));
    assert.equal(vrm.expressionManager.getValue("blink"), 1);
    player.sample(1, 1, 1, 0, { blink: 0, speech: { key: "aa", amount: 0.8 } });
    assert.equal(vrm.expressionManager.getValue("blink"), 0);
    assert.equal(vrm.expressionManager.getValue("aa"), 0.8);
    player.sample(1, 1, 1, 0, { still: true });
    assert.equal(vrm.expressionManager.getValue("aa"), 0);
    assert.equal(vrm.expressionManager.getValue("blink"), 1);
});

test("Interruption captures the current body scale, expression mix and joint rotations", async () => {
    const vrm = await loadVrm(vrmModel("1.0"));
    const player = createPlayer(vrm, profile);
    function snapshot() {
        return [
            vrm.scene.scale.toArray(),
            ...["spine", "head", "leftUpperArm"].map((k) =>
                vrm.humanoid.getNormalizedBoneNode(k).quaternion.toArray(),
            ),
            vrm.expressionManager.getValue("happy"),
        ];
    }
    for (const t of [0.125, 0.43, 0.76, 0.99]) {
        player.sample(1, 2, t, 1, { still: true });
        const before = snapshot();
        player.capture();
        player.reach(0, 0, 1, { still: true });
        const expected = before.flat();
        assert.ok(
            snapshot()
                .flat()
                .every((n, i) => Math.abs(n - expected[i]) < 1e-12),
        );
    }
});
