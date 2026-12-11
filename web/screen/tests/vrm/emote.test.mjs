// The emote player (src/vrm/emote.ts) and the pose debounce (src/vrm/pose.ts):
// pure functions of time, driven here by hand.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
    compile,
    ease,
    envelope,
    lead,
    mixNumber,
    readEmote,
    sample,
    setsBlink,
} from "../../dist/lib/vrm/emote.js";
import { Settle, poseOf } from "../../dist/lib/vrm/pose.js";

const emote = (keyframes, extra = {}) =>
    readEmote({
        format: 1,
        name: "probe",
        duration_ms: keyframes.at(-1).t_ms,
        keyframes,
        ...extra,
    });
const near = (actual, expected) =>
    assert.ok(Math.abs(actual - expected) < 1e-9, `${actual} != ${expected}`);

test("easings", () => {
    for (const kind of ["linear", "in", "out", "inOut", undefined]) {
        assert.equal(ease(kind, -1), 0);
        assert.equal(ease(kind, 2), 1);
    }
    near(ease("linear", 0.25), 0.25);
    near(ease("in", 0.5), 0.25);
    near(ease("out", 0.5), 0.75);
    near(ease("inOut", 0.25), 0.15625);
    near(ease(undefined, 0.25), 0.15625);
});

test("a bone eases between its own keys and holds outside them", () => {
    const tracks = compile(
        emote([
            { t_ms: 0, bones: { neck: [10, 0, 0] } },
            { t_ms: 400, bones: { head: [20, 0, 0] } },
            { t_ms: 800, ease: "linear", bones: { head: [40, 0, 0] } },
            { t_ms: 1000, expressions: { happy: 1 } },
        ]),
    );
    const at = (t) => sample(tracks, t).bones.get("head");
    // Before its first key and after its last, the head holds.
    assert.deepEqual(at(100), { from: [20, 0, 0], to: [20, 0, 0], u: 1 });
    assert.deepEqual(at(900), { from: [40, 0, 0], to: [40, 0, 0], u: 1 });
    // The segment eases as its later key says.
    assert.deepEqual(at(500), { from: [20, 0, 0], to: [40, 0, 0], u: 0.25 });
    // A keyframe that leaves the neck out does not stop it.
    assert.deepEqual(sample(tracks, 600).bones.get("neck").to, [10, 0, 0]);
});

test("an empty keyframe is the state pose on every channel", () => {
    const tracks = compile(
        emote([
            { t_ms: 0 },
            {
                t_ms: 500,
                bones: { head: [0, 30, 0] },
                expressions: { sad: 0.8 },
                look: { yaw: 10, pitch: 5 },
            },
            { t_ms: 1000 },
        ]),
    );
    const s = sample(tracks, 250);
    assert.deepEqual(s.bones.get("head").from, null);
    near(s.bones.get("head").u, 0.5);
    assert.deepEqual(s.look.to, { yaw: 10, pitch: 5 });
    const end = sample(tracks, 1000);
    assert.equal(end.bones.get("head").to, null);
    // A null end resolves to the state's own value.
    near(mixNumber(end.expressions.get("sad"), 0.2, 1), 0.2);
    near(mixNumber(sample(tracks, 500).expressions.get("sad"), 0.2, 0.5), 0.5);
});

test("an emote leads off the pose under it at its first keyframe that names a channel", () => {
    // The emote it replaced holds under it this long: a count never drops
    // to the state pose between two fingers.
    const peace = { right: "peace" };
    const count = emote([
        { t_ms: 0 },
        { t_ms: 350, hands: peace },
        { t_ms: 1500 },
    ]);
    assert.equal(lead(count), 350);
    // At least the blend-in, even when it names a channel at once.
    assert.equal(lead(emote([{ t_ms: 0, hands: peace }, { t_ms: 900 }])), 200);
    assert.equal(lead(emote([{ t_ms: 0 }, { t_ms: 900 }])), 200);
});

test("a looping emote repeats; a held one keeps its last keyframe", () => {
    const keyframes = [
        { t_ms: 0, bones: { head: [0, 0, 0] } },
        { t_ms: 1000, ease: "linear", bones: { head: [0, 40, 0] } },
    ];
    const held = compile(emote(keyframes));
    const looped = compile(emote(keyframes, { loop: true }));
    near(sample(held, 1250).bones.get("head").u, 1);
    near(sample(looped, 1250).bones.get("head").u, 0.25);
});

test("a show blends in over 200 ms and out over the 300 ms before its end", () => {
    near(envelope(0), 0);
    near(envelope(100), 0.5);
    near(envelope(200), 1);
    near(envelope(5000), 1);
    near(envelope(1000, 1300), 1);
    near(envelope(1150, 1300), 0.5);
    near(envelope(1300, 1300), 0);
    const tracks = compile(
        emote([
            { t_ms: 0, bones: { head: [10, 0, 0] } },
            { t_ms: 500, bones: { head: [10, 0, 0] } },
        ]),
    );
    assert.equal(sample(tracks, 2000, { end: 1900 }).weight, 0);
});

test("hands switch at their key and blend over 150 ms", () => {
    const tracks = compile(
        emote([
            { t_ms: 0, hands: { left: "open" } },
            { t_ms: 400, hands: { left: "fist", right: "point" } },
            { t_ms: 1000 },
        ]),
    );
    assert.deepEqual(sample(tracks, 300).hands.get("left"), {
        from: "open",
        to: "open",
        u: 1,
    });
    assert.deepEqual(sample(tracks, 475).hands.get("left"), {
        from: "open",
        to: "fist",
        u: 0.5,
    });
    assert.deepEqual(sample(tracks, 600).hands.get("left").u, 1);
    // The right hand's first key holds before it; the empty keyframe returns
    // it to the state's hand.
    assert.equal(sample(tracks, 100).hands.get("right").to, "point");
    assert.deepEqual(sample(tracks, 1075).hands.get("right"), {
        from: "point",
        to: null,
        u: 0.5,
    });
});

test("lip sync owns the visemes while she speaks; an emote's blink holds hers", () => {
    const tracks = compile(
        emote([
            { t_ms: 0, expressions: { aa: 1, oh: 0.5, happy: 1 } },
            { t_ms: 500, expressions: { blink: 1 } },
        ]),
    );
    const quiet = sample(tracks, 100);
    assert.deepEqual([...quiet.expressions.keys()].sort(), [
        "aa",
        "blink",
        "happy",
        "oh",
    ]);
    const speaking = sample(tracks, 100, { speaking: true });
    assert.deepEqual([...speaking.expressions.keys()].sort(), [
        "blink",
        "happy",
    ]);
    assert.ok(setsBlink(quiet));
    assert.ok(!setsBlink(sample(tracks, 0)), "no blink at zero weight");
    const plain = compile(
        emote([{ t_ms: 0, expressions: { sad: 1 } }, { t_ms: 500 }]),
    );
    assert.ok(!setsBlink(sample(plain, 100)));
});

test("a definition the page cannot use is nothing to play", () => {
    assert.equal(readEmote(null), undefined);
    assert.equal(readEmote({ format: 2 }), undefined);
    assert.equal(emote([{ t_ms: 0 }]), undefined);
    assert.equal(emote([{ t_ms: 0 }, { t_ms: 0 }]), undefined);
    assert.equal(
        readEmote({
            format: 1,
            name: "Bad Name",
            duration_ms: 500,
            keyframes: [{ t_ms: 0 }, { t_ms: 500 }],
        }),
        undefined,
    );
    // Limits clamp; unknown bones, expressions, shapes and eases drop.
    const read = emote(
        [
            {
                t_ms: 0,
                ease: "bounce",
                bones: {
                    head: [200, 0, -200],
                    leftUpperLeg: [10, 0, 0],
                    neck: [1],
                },
                expressions: { happy: 3, smirk: 1 },
                look: { yaw: 90, pitch: -90 },
                hands: { left: "claw", right: "peace" },
            },
            { t_ms: 500 },
        ],
        { loop: "yes" },
    );
    assert.deepEqual(read.keyframes[0], {
        t_ms: 0,
        bones: { head: [80, 0, -80] },
        expressions: { happy: 1 },
        look: { yaw: 40, pitch: -30 },
        hands: { right: "peace" },
    });
    assert.equal(read.loop, false);
});

test("poses follow the pack states, debounced like the clip player", () => {
    assert.equal(poseOf("wake"), "listening");
    assert.equal(poseOf("approval"), "listening");
    assert.equal(poseOf("disabled"), "sleeping");
    assert.equal(poseOf("setup"), "idle");
    let now = 0;
    const timers = [];
    const shown = [];
    const settle = new Settle(
        (pose) => shown.push(`${now}:${pose}`),
        (run, ms) => {
            const timer = { at: now + ms, run };
            timers.push(timer);
            return () => timers.splice(timers.indexOf(timer), 1);
        },
    );
    const advance = (ms) => {
        const until = now + ms;
        for (;;) {
            const next = timers.sort((a, b) => a.at - b.at)[0];
            if (!next || next.at > until) break;
            timers.shift();
            now = next.at;
            next.run();
        }
        now = until;
    };
    settle.update("idle");
    settle.update("speaking");
    advance(99);
    assert.equal(settle.pose, "idle");
    advance(1);
    // A gap under 500 ms keeps her speaking; listening is urgent.
    settle.update("idle");
    advance(400);
    settle.update("speaking");
    advance(500);
    settle.update("listening");
    // Thinking shows only once it has lasted 400 ms.
    settle.update("thinking");
    advance(399);
    settle.update("listening");
    settle.update("thinking");
    advance(400);
    settle.dispose();
    assert.deepEqual(shown, [
        "0:idle",
        "100:speaking",
        "1000:listening",
        "1799:thinking",
    ]);
});
