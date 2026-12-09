// Her idle variations (src/vrm/motion/idle.ts), driven on a fake 30 fps
// clock: only while she is idle and free, 8-20 s apart, never the same twice
// in a row, cut at once by any other state, an emote or lip sync, and never
// while she sleeps.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
    IDLES,
    IDLE_CUT_MS,
    IDLE_EVERY_MS,
    Idler,
} from "../../dist/lib/vrm/motion/idle.js";

const FRAME_MS = 33;

// Runs the idler from `from` for `ms` with `drive(t)`; returns each frame.
function run(idler, from, ms, drive) {
    const frames = [];
    for (let t = from; t < from + ms; t += FRAME_MS) {
        const out = idler.update(t, drive(t));
        frames.push({ t, name: idler.playing, weight: out?.weight ?? 0 });
    }
    return frames;
}
const idle = () => ({ state: "idle", busy: false });

// Each variation's start and end, from the frames.
function plays(frames) {
    const out = [];
    let prev;
    for (const f of frames) {
        if (f.name && f.name !== prev?.name)
            out.push({ name: f.name, start: f.t });
        if (!f.name && prev?.name) out.at(-1).end = f.t;
        prev = f;
    }
    return out;
}

test("idle: a few short variations, each easing in and out of her pose", () => {
    assert.ok(IDLES.length >= 5 && IDLES.length <= 6);
    assert.equal(new Set(IDLES.map((d) => d.name)).size, IDLES.length);
    for (const def of IDLES) {
        assert.ok(def.duration_ms >= 2000 && def.duration_ms <= 5000);
        assert.deepEqual(def.keyframes[0], { t_ms: 0 }, def.name);
        assert.deepEqual(def.keyframes.at(-1), { t_ms: def.duration_ms });
    }
});

test("idle: 8-20 s apart, never the same twice in a row, at any seed", () => {
    for (const seed of [1, 2, 3, 7, 42]) {
        const frames = run(new Idler(seed), 0, 10 * 60_000, idle);
        const seen = plays(frames);
        assert.ok(seen.length >= 25, `${seed}: ${seen.length}`);
        let before = 0;
        for (const [i, play] of seen.entries()) {
            const gap = play.start - before;
            assert.ok(
                gap >= IDLE_EVERY_MS[0] && gap <= IDLE_EVERY_MS[1] + FRAME_MS,
                `${seed}: gap ${gap}`,
            );
            if (i) assert.notEqual(play.name, seen[i - 1].name);
            before = play.end ?? Infinity;
        }
        assert.equal(new Set(seen.map((p) => p.name)).size, IDLES.length);
        // Each blends in from nothing and back out to nothing.
        const first = frames.find((f) => f.name);
        assert.ok(first.weight < 0.25);
        const peak = Math.max(...frames.map((f) => f.weight));
        assert.ok(peak > 0.99);
    }
});

test("idle: only an idle, free character gets them; a sleeping one never", () => {
    for (const drive of [
        () => ({ state: "sleeping", busy: false }),
        () => ({ state: "listening", busy: false }),
        () => ({ state: "thinking", busy: false }),
        () => ({ state: "speaking", busy: false }),
        () => ({ state: "error", busy: false }),
        () => ({ state: "muted", busy: false }),
        // Idle, but an emote shows or the mouth moves, on and off.
        () => ({ state: "idle", busy: true }),
        (t) => ({ state: "idle", busy: t % 6000 < 5000 }),
    ]) {
        const frames = run(new Idler(1), 0, 5 * 60_000, drive);
        assert.ok(frames.every((f) => !f.name && f.weight === 0));
    }
});

test("idle: speaking, listening, an emote or lip sync cuts one at once", () => {
    for (const cut of [
        { state: "speaking", busy: false },
        { state: "listening", busy: false },
        { state: "sleeping", busy: false },
        { state: "idle", busy: true },
    ]) {
        const idler = new Idler(3);
        const frames = run(idler, 0, 60_000, idle);
        // Halfway into the first one.
        const first = plays(frames)[0];
        const def = IDLES.find((d) => d.name === first.name);
        const at = first.start + def.duration_ms / 2;
        const replay = new Idler(3);
        run(replay, 0, at, idle);
        assert.equal(replay.playing, first.name);
        const after = run(replay, at, 30_000, () => cut);
        // Gone within the cut, never back while it lasts.
        const live = after.filter((f) => f.weight > 0);
        assert.ok(
            live.every((f) => f.t - at < IDLE_CUT_MS),
            cut.state,
        );
        assert.ok(after.at(-1).t - at > 29_000 && !after.at(-1).name);
        assert.ok(after.slice(10).every((f) => !f.name && f.weight === 0));
        // Free again, the wait starts over: nothing for at least 8 s.
        const back = after.at(-1).t + FRAME_MS;
        const again = plays(run(replay, back, 30_000, idle));
        assert.ok(again[0].start - back >= IDLE_EVERY_MS[0]);
    }
});
