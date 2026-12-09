// The bounce on a fake clock: exact springs that settle the same at any frame
// rate, a voice that bobs her, small idle motion, and a sleeper who stays still.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
    Bounce,
    BOUNCE,
    Oscillator,
} from "../../dist/lib/vrm/motion/bounce.js";

// Runs a bounce at `fps` for `ms`; `drive(t)` gives the state and the voice.
function run(bounce, fps, from, ms, drive) {
    const dt = 1 / fps;
    const out = [];
    for (let t = from; t < from + ms; t += 1000 * dt)
        out.push(
            bounce.update(t, dt, {
                breath: 0,
                depth: 0,
                open: 0,
                energy: 0,
                ...drive(t),
            }),
        );
    return out;
}
const peak = (frames, key) => Math.max(...frames.map((m) => Math.abs(m[key])));

test("bounce: a spring's exact step is the same in one step or many", () => {
    const one = new Oscillator(3, 0.35);
    const many = new Oscillator(3, 0.35);
    one.kick(1);
    many.kick(1);
    one.step(0.2, 0.3);
    for (let i = 0; i < 30; i++) many.step(0.2, 0.01);
    assert.ok(Math.abs(one.x - many.x) < 1e-12);
    assert.ok(Math.abs(one.v - many.v) < 1e-12);
    // And it settles on the target, never past the first overshoot.
    let max = 0;
    for (let i = 0; i < 300; i++)
        max = Math.max(max, Math.abs(one.step(0.2, 0.01) - 0.2));
    assert.ok(Math.abs(one.x - 0.2) < 1e-4 && max < 0.1);
});

test("bounce: a hop is bounded, settles and looks the same at 10 or 30 fps", () => {
    const at = (fps) => {
        const b = new Bounce(3);
        run(b, fps, 0, 1000, () => ({ state: "speaking" }));
        b.emote(1000, "happy");
        return run(b, fps, 1000, 3000, () => ({ state: "speaking" }));
    };
    const fast = at(30);
    const slow = at(10);
    // About 0.025 torso high, squashing and stretching at most 3%.
    assert.ok(peak(fast, "lift") > 0.015 && peak(fast, "lift") < 0.04);
    assert.ok(peak(fast, "squash") <= BOUNCE.squashMax + 1e-12);
    assert.ok(
        Math.min(...fast.map((m) => m.squash)) >= -BOUNCE.stretchMax - 1e-12,
    );
    assert.ok(
        Math.abs(fast.at(-1).lift) < 1e-4 && Math.abs(slow.at(-1).lift) < 1e-4,
    );
    assert.ok(Math.abs(peak(fast, "lift") - peak(slow, "lift")) < 0.004);
    // The same seed, the same motion.
    assert.deepEqual(at(30), fast);
});

test("bounce: speaking bobs her gently with the syllables; idle stays small", () => {
    // A syllable every 200 ms: the mouth opens to 0.8 and closes.
    const voice = (t) => ({
        state: "speaking",
        open: t % 200 < 100 ? 0.8 : 0,
        energy: 0.6,
    });
    const talking = run(new Bounce(1), 30, 0, 4000, voice);
    const idle = run(new Bounce(1), 30, 0, 20000, () => ({
        state: "idle",
        breath: 1,
        depth: 1,
    }));
    // Owner 2026-12-08, "way too bouncy": about 0.005 torso and 0.3 degrees
    // of nod, where the first cut bobbed 0.014 and nodded 0.7.
    assert.ok(peak(talking, "lift") > 0.003 && peak(talking, "lift") < 0.0065);
    assert.ok(peak(talking, "nod") > 0.003 && peak(talking, "nod") < 0.007);
    assert.ok(peak(talking, "tilt") < 0.02);
    assert.ok(peak(idle, "lift") < 0.01 && peak(idle, "lift") > 0);
    assert.ok(peak(idle, "tilt") < 0.02 && peak(idle, "squash") === 0);
});

test("bounce: syllables kick at most every 250 ms, emphasis tilts every 1.5 s", () => {
    const b = new Bounce(2);
    let now = 0;
    const kicks = { bob: [], tilt: [] };
    for (const name of ["bob", "tilt"]) {
        const spring = b[name];
        const kick = spring.kick.bind(spring);
        spring.kick = (dv) => {
            kicks[name].push(now);
            kick(dv);
        };
    }
    // Wide syllables every 100 ms for 20 s: more than either rule allows.
    run(b, 30, 0, 20000, (t) => {
        now = t;
        return { state: "speaking", open: t % 100 < 50 ? 0.9 : 0, energy: 1 };
    });
    const gaps = (times) => times.slice(1).map((t, i) => t - times[i]);
    assert.ok(kicks.bob.length > 40);
    assert.ok(Math.min(...gaps(kicks.bob)) >= BOUNCE.syllableGapMs);
    assert.ok(kicks.tilt.length >= 4);
    assert.ok(Math.min(...gaps(kicks.tilt)) >= BOUNCE.tiltGapMs);
});

test("bounce: listening leans her in, then she settles back", () => {
    const b = new Bounce(1);
    run(b, 30, 0, 1000, () => ({ state: "idle" }));
    const lean = run(b, 30, 1000, 3000, () => ({ state: "listening" }));
    assert.ok(peak(lean, "lean") > 0.02 && peak(lean, "lean") < 0.06);
    assert.ok(Math.abs(lean.at(-1).lean) < 1e-3);
});

test("bounce: a sleeping character only breathes", () => {
    const b = new Bounce(1);
    run(b, 10, 0, 1000, () => ({ state: "sleeping" }));
    b.emote(1000, "happy");
    const voice = (t) => ({
        state: "sleeping",
        open: t % 200 < 100 ? 0.8 : 0,
        energy: 0.6,
        breath: Math.sin(t / 900),
        depth: 1,
    });
    const frames = run(b, 10, 1000, 10000, voice);
    for (const key of ["squash", "lean", "nod", "tilt"])
        assert.equal(peak(frames, key), 0, key);
    // The breath alone, softened: no bob, no hop.
    assert.ok(peak(frames, "lift") <= 0.6 * BOUNCE.breathLift + 1e-12);
});
