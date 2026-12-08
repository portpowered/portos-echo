import { test } from "node:test";
import assert from "node:assert/strict";
import {
    Player,
    stateName,
    source,
    SPEAK_START_MS,
    SPEAK_HOLD_MS,
    THINK_START_MS,
    peakTime,
} from "../../dist/lib/packs/player.js";

const clip = (name, mode = "loop") => ({
    webm: `${name}.webm`,
    mp4: `${name}.mp4`,
    mode,
});
// A manual clock: timers run only when the test advances it.
function harness(character) {
    const calls = [];
    let now = 0;
    let timers = [];
    const schedule = (run, ms) => {
        const timer = { at: now + ms, run };
        timers.push(timer);
        return () => {
            timers = timers.filter((t) => t !== timer);
        };
    };
    const player = new Player(
        character,
        (value) => calls.push(value),
        schedule,
    );
    const advance = (ms) => {
        now += ms;
        for (const timer of timers.filter((t) => t.at <= now)) {
            timers = timers.filter((t) => t !== timer);
            timer.run();
        }
    };
    const shown = () => calls.at(-1).clip?.webm;
    return {
        player,
        calls,
        advance,
        shown,
        end: () => player.ended(calls.at(-1).ticket),
    };
}
const states = (names) =>
    Object.fromEntries(names.map((s) => [s, { clip: clip(s) }]));

test("pack player: every state cuts at once, without waiting for the clip to end", () => {
    const { player, shown, end, advance } = harness({
        rest: "rest.png",
        states: states([
            "idle",
            "wake",
            "listening",
            "thinking",
            "speaking",
            "approval",
            "error",
            "muted",
        ]),
    });
    player.update({ state: "ready" });
    assert.equal(shown(), "idle.webm");
    for (const [state, expected] of [
        ["listening", "listening.webm"],
        ["thinking", "thinking.webm"],
        ["connected", "wake.webm"],
        ["muted", "muted.webm"],
        ["ready", "idle.webm"],
        ["approval", "approval.webm"],
        ["error", "error.webm"],
    ]) {
        player.update({ state });
        // Thinking alone waits THINK_START_MS, so quick work never shows it.
        if (state === "thinking") advance(THINK_START_MS);
        assert.equal(shown(), expected, `${state} shows at once`);
    }
    // Loops replay on their own ended event.
    end();
    assert.equal(shown(), "error.webm");
    // Speaking reached from idle mid-loop starts after SPEAK_START_MS: the
    // 16 s idle loop never holds the mouth back.
    player.update({ state: "ready" });
    player.update({ state: "speaking" });
    assert.equal(shown(), "idle.webm");
    advance(SPEAK_START_MS);
    assert.equal(shown(), "speaking.webm");
    assert.equal(stateName({ state: "connected" }), "wake");
    assert.equal(stateName({ state: "ready" }), "idle");
    assert.equal(stateName({ state: "link_code" }), "setup");
    const setup = (wifi, chatgpt) =>
        stateName({ state: "setup", wifi, chatgpt, portos: "done" });
    assert.equal(setup("done", "done"), "idle");
    assert.equal(setup("done", "todo"), "disabled");
    assert.equal(setup("todo", "done"), "disabled");
});

test("sign-out cuts to the disabled clip or filtered rest until sign-in finishes", () => {
    for (const signedOut of ["open_ai_relink", "open_ai_signin"]) {
        assert.equal(stateName({ state: signedOut }), "disabled");
        for (const custom of [false, true]) {
            const { player, shown, calls } = harness({
                rest: "rest.png",
                states: {
                    ...states(custom ? ["disabled", "speaking"] : ["speaking"]),
                    idle: { clip: clip("idle"), exit: clip("exit") },
                },
            });
            player.update({ state: "ready" });
            player.update({ state: signedOut });
            assert.equal(calls.at(-1).disabled, true);
            assert.equal(shown(), custom ? "disabled.webm" : undefined);
            player.update({ state: "speaking" });
            assert.equal(calls.at(-1).disabled, undefined);
            assert.equal(shown(), "speaking.webm");
        }
    }
});

test("pack player: the mouth moves through short reply gaps and closes once after a long silence", () => {
    const { player, calls, shown, advance } = harness({
        rest: "rest.png",
        states: states(["idle", "wake", "listening", "speaking"]),
    });
    player.update({ state: "listening" });
    player.update({ state: "connected" });
    assert.equal(shown(), "wake.webm");
    // A blip of audio shorter than the start delay never opens the mouth.
    player.update({ state: "speaking" });
    advance(SPEAK_START_MS - 20);
    player.update({ state: "connected" });
    advance(SPEAK_HOLD_MS * 2);
    assert.equal(shown(), "wake.webm");
    player.update({ state: "speaking" });
    advance(SPEAK_START_MS);
    assert.equal(shown(), "speaking.webm");
    const started = calls.length;
    // One reply with several gaps under the hold: the mouth keeps moving.
    for (const gap of [120, 300, 480, 250]) {
        player.update({ state: "connected" });
        advance(gap);
        player.update({ state: "speaking" });
        advance(400);
    }
    assert.equal(calls.length, started, "no clip change during short gaps");
    assert.equal(shown(), "speaking.webm");
    // A 1.5 s silence closes the mouth exactly once, after the hold.
    player.update({ state: "connected" });
    advance(SPEAK_HOLD_MS - 1);
    assert.equal(shown(), "speaking.webm");
    advance(1500 - SPEAK_HOLD_MS + 1);
    assert.equal(shown(), "wake.webm");
    assert.equal(calls.length, started + 1);
    // Listening (barge-in) cuts the mouth at once.
    player.update({ state: "speaking" });
    advance(SPEAK_START_MS);
    player.update({ state: "listening" });
    assert.equal(shown(), "listening.webm");
    // Run end: the awake face returns to idle with no mouth.
    player.update({ state: "speaking" });
    advance(SPEAK_START_MS);
    player.update({ state: "ready" });
    advance(SPEAK_HOLD_MS);
    assert.equal(shown(), "idle.webm");
});

test("pack player: an open session shows listening whenever she is not speaking", () => {
    // A pack with no wake clip, as Companion.
    const { player, calls, shown, advance } = harness({
        rest: "rest.png",
        states: states(["idle", "listening", "thinking", "speaking"]),
    });
    player.update({ state: "ready" });
    assert.equal(shown(), "idle.webm");
    // First turn: the wake, then the call connects while she still listens.
    player.update({ state: "listening" });
    assert.equal(shown(), "listening.webm");
    const listening = calls.length;
    player.update({ state: "connected" });
    assert.equal(calls.length, listening, "the listening clip plays on");
    player.update({ state: "speaking" });
    advance(SPEAK_START_MS);
    assert.equal(shown(), "speaking.webm");
    // The reply ends and the session waits for the next utterance.
    player.update({ state: "connected" });
    advance(SPEAK_HOLD_MS);
    assert.equal(shown(), "listening.webm");
    // Second turn, with a delegated task in it.
    player.update({ state: "thinking" });
    advance(THINK_START_MS);
    assert.equal(shown(), "thinking.webm");
    player.update({ state: "speaking" });
    advance(SPEAK_START_MS);
    assert.equal(shown(), "speaking.webm");
    player.update({ state: "connected" });
    advance(SPEAK_HOLD_MS);
    assert.equal(shown(), "listening.webm");
    // The session closes.
    player.update({ state: "ready" });
    assert.equal(shown(), "idle.webm");
});

test("pack player: emote once, unknown frames fallback, idle/rest fallback and once state", () => {
    const { player, calls, end, shown } = harness({
        rest: "rest.png",
        states: { idle: { clip: clip("idle") } },
        emotes: { wave: clip("wave") },
    });
    player.update({ state: "muted" });
    assert.equal(shown(), "idle.webm");
    // A pack with neither a wake nor a listening clip keeps idle for Connected.
    const count = calls.length;
    player.update({ state: "connected" });
    assert.equal(calls.length, count);
    assert.equal(player.update({ state: "emotion", name: "wave" }), true);
    assert.equal(shown(), "wave.webm");
    end();
    assert.equal(shown(), "wave.webm", "the face holds while it shows");
    player.update({ state: "connected" });
    assert.equal(shown(), "wave.webm");
    end();
    assert.equal(shown(), "idle.webm");
    const after = calls.length;
    assert.equal(player.update({ state: "emotion", name: "missing" }), false);
    assert.equal(calls.length, after);
    assert.equal(player.update({ state: "emotion", name: "toString" }), false);
    const rest = harness({
        rest: "rest.png",
        states: { speaking: { clip: clip("speaking", "once") } },
    });
    rest.player.update({ state: "ready" });
    assert.equal(rest.calls.at(-1).clip, undefined);
    rest.player.update({ state: "speaking" });
    rest.advance(SPEAK_START_MS);
    assert.equal(rest.shown(), "speaking.webm");
    rest.end();
    assert.equal(rest.calls.at(-1).clip, undefined);
    rest.player.update({ state: "ready" });
    rest.advance(SPEAK_HOLD_MS);
    assert.equal(rest.calls.at(-1).clip, undefined);
});

test("pack player: enter/exit once, stale completion refused and reduced-motion state updates", () => {
    const { player, calls, end, shown, advance } = harness({
        rest: "rest.png",
        states: {
            idle: { clip: clip("idle"), exit: clip("idle-exit") },
            thinking: { clip: clip("thinking"), enter: clip("thinking-enter") },
            listening: {
                clip: clip("listening"),
                enter: clip("listening-enter"),
            },
            speaking: { clip: clip("speaking") },
        },
    });
    player.update({ state: "ready" });
    const stale = calls.at(-1).ticket;
    player.update({ state: "thinking" });
    advance(THINK_START_MS);
    assert.equal(shown(), "idle-exit.webm");
    end();
    assert.equal(shown(), "thinking-enter.webm");
    player.update({ state: "listening" });
    assert.equal(shown(), "listening-enter.webm");
    player.ended(stale);
    assert.equal(shown(), "listening-enter.webm");
    end();
    assert.equal(shown(), "listening.webm");
    player.update({ state: "thinking" }, true);
    assert.equal(shown(), "thinking-enter.webm");
    // Reduced motion applies every state at once, with no speaking timers.
    player.update({ state: "speaking" }, true);
    assert.equal(shown(), "speaking.webm");
    player.update({ state: "connected" }, true);
    assert.equal(shown(), "listening-enter.webm");
    assert.equal(source(clip("idle"), true), "idle.webm");
    assert.equal(source(clip("idle"), false), "idle.mp4");
    assert.equal(source({ mp4: "only.mp4", mode: "loop" }, true), "only.mp4");
    assert.equal(source({ webm: "only.webm", mode: "loop" }, false), undefined);
});

test("pack player: the runner's work shows thinking after 400 ms, eases out, and quick work never shows it", () => {
    const { player, calls, end, shown, advance } = harness({
        rest: "rest.png",
        states: {
            idle: { clip: clip("idle") },
            listening: { clip: clip("listening") },
            thinking: {
                clip: clip("thinking"),
                enter: clip("thinking-in"),
                exit: clip("thinking-out"),
            },
            speaking: { clip: clip("speaking") },
        },
        emotes: { wink: clip("wink", "once") },
    });
    player.update({ state: "listening" });
    // Work that ends inside 400 ms never draws the face.
    const quick = calls.length;
    player.update({ state: "thinking" });
    advance(THINK_START_MS - 1);
    player.update({ state: "listening" });
    advance(THINK_START_MS);
    assert.equal(calls.length, quick);
    assert.equal(shown(), "listening.webm");
    // Longer work eases in from the rest pose, holds, and eases out.
    player.update({ state: "thinking" });
    advance(THINK_START_MS);
    assert.equal(shown(), "thinking-in.webm");
    end();
    assert.equal(shown(), "thinking.webm");
    end();
    assert.equal(
        shown(),
        "thinking.webm",
        "the middle loops while the work runs",
    );
    // A show_emotion face wins, then the work's face comes back.
    assert.equal(player.update({ state: "emotion", name: "wink" }), true);
    assert.equal(shown(), "wink.webm");
    end();
    player.update({ state: "thinking" });
    assert.equal(shown(), "wink.webm");
    end();
    assert.equal(shown(), "thinking-in.webm");
    end();
    player.update({ state: "speaking" });
    advance(SPEAK_START_MS);
    assert.equal(shown(), "thinking-out.webm");
    end();
    assert.equal(shown(), "speaking.webm");
    // A pack without a thinking state keeps its idle face.
    const plain = harness({
        rest: "rest.png",
        states: { idle: { clip: clip("idle") } },
    });
    plain.player.update({ state: "ready" });
    plain.player.update({ state: "thinking" });
    plain.advance(THINK_START_MS);
    assert.equal(plain.shown(), "idle.webm");
});

test("pack player: a face rises to its peak, holds while it shows, then falls back into the next state", () => {
    const { player, calls, end, shown, advance } = harness({
        rest: "rest.png",
        states: states(["idle", "thinking", "speaking"]),
        emotes: {
            angry: { ...clip("angry", "once"), peak: 0.9 },
            sad: clip("sad", "once"),
        },
    });
    player.update({ state: "ready" });
    assert.equal(player.update({ state: "emotion", name: "angry" }), true);
    assert.equal(shown(), "angry.webm");
    assert.deepEqual(calls.at(-1).emote, { part: "rise", peak: 0.9 });
    // The rise ends on the peak frame, which stays up.
    const held = calls.length;
    end();
    advance(10_000);
    assert.equal(calls.length, held);
    // A repeated frame keeps holding: the clip never restarts from rest.
    assert.equal(player.update({ state: "emotion", name: "angry" }), true);
    assert.equal(calls.length, held);
    // Leaving the face plays the rest of the clip from the peak.
    player.update({ state: "speaking" });
    assert.equal(shown(), "angry.webm");
    assert.deepEqual(calls.at(-1).emote, { part: "fall", peak: 0.9 });
    const falling = calls.length;
    player.update({ state: "thinking" });
    advance(THINK_START_MS);
    assert.equal(calls.length, falling, "the fall plays out");
    end();
    assert.equal(shown(), "thinking.webm");
    assert.equal(calls.at(-1).emote, undefined);
    // Without a peak the stage holds the clip's midpoint.
    assert.equal(player.update({ state: "emotion", name: "sad" }), true);
    assert.deepEqual(calls.at(-1).emote, { part: "rise", peak: undefined });
    assert.equal(peakTime(undefined, 1.75), 0.875);
    assert.equal(peakTime(0.9, 1.75), 0.9);
    assert.equal(peakTime(5, 1.75), 1.75);
    assert.equal(peakTime(-1, 1.75), 0);
    assert.equal(peakTime(0.9, Number.NaN), undefined);
    // Another face replaces the held one from its own rest.
    assert.equal(player.update({ state: "emotion", name: "angry" }), true);
    assert.equal(shown(), "angry.webm");
    assert.equal(calls.at(-1).emote.part, "rise");
});

test("pack player: listening, error, approval, muted and setup cut a held face at once", () => {
    for (const urgent of [
        "listening",
        "error",
        "approval",
        "muted",
        "link_code",
        "open_ai_signin",
    ]) {
        const { player, shown, calls } = harness({
            rest: "rest.png",
            states: states(["idle", "listening", "speaking"]),
            emotes: { angry: clip("angry", "once") },
        });
        player.update({ state: urgent });
        const before = shown();
        player.update({ state: "emotion", name: "angry" });
        assert.equal(shown(), "angry.webm");
        // Even back to the state it held before, the face goes at once.
        player.update({ state: urgent });
        assert.equal(shown(), before, urgent);
        assert.equal(calls.at(-1).emote, undefined, urgent);
    }
    // Reduced motion draws the peak frame, and any state replaces it at once.
    const { player, calls, shown } = harness({
        rest: "rest.png",
        states: states(["idle", "speaking"]),
        emotes: { angry: clip("angry", "once") },
    });
    player.update({ state: "ready" }, true);
    player.update({ state: "emotion", name: "angry" }, true);
    assert.deepEqual(calls.at(-1).emote, { part: "rise", peak: undefined });
    player.update({ state: "speaking" }, true);
    assert.equal(shown(), "speaking.webm");
});
