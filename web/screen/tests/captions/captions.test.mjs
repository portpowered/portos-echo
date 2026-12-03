// Caption timing on a manual clock: the shared sender clock, the queue that
// waits for each caption's sound, clears and the two-line window.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
    Captions,
    captionEvents,
    SHOWN_LINES,
} from "../../dist/lib/captions/captions.js";
import {
    SenderClock,
    CLOCK_JUMP_MS,
} from "../../dist/lib/captions/sender-clock.js";
import { decodeCaption } from "../../dist/lib/decoder.js";

const line = (sent, at, number, text, lang = "und") =>
    decodeCaption(
        JSON.stringify({
            sent_ms: sent,
            at_ms: at,
            body: {
                kind: "line",
                line: number,
                lang,
                segments: [{ kind: "text", text }],
                done: false,
            },
        }),
    );
const clear = (sent, at) =>
    decodeCaption(
        JSON.stringify({ sent_ms: sent, at_ms: at, body: { kind: "clear" } }),
    );

// A manual clock starting at 1000 ms: timers run only as the test advances.
function harness() {
    let now = 1000;
    let timers = [];
    const shown = [];
    const schedule = (run, ms) => {
        const timer = { at: now + ms, run };
        timers.push(timer);
        return () => {
            timers = timers.filter((t) => t !== timer);
        };
    };
    const captions = new Captions(
        (lines) =>
            shown.push([
                now,
                lines.map((item) => item.segments.map((s) => s.text).join("")),
            ]),
        () => now,
        schedule,
    );
    const advance = (ms) => {
        const end = now + ms;
        for (;;) {
            const [next] = timers
                .filter((t) => t.at <= end)
                .sort((a, b) => a.at - b.at);
            if (!next) break;
            timers = timers.filter((t) => t !== next);
            now = next.at;
            next.run();
        }
        now = end;
    };
    return { captions, shown, advance };
}

test("captions: the decoder takes the merged contract and refuses what it does not name", () => {
    assert.deepEqual(line(5, 9, 0, "Hello."), {
        sent_ms: 5n,
        at_ms: 9n,
        body: {
            kind: "line",
            line: 0n,
            lang: "und",
            segments: [{ kind: "text", text: "Hello." }],
            done: false,
        },
    });
    for (const wire of [
        '{"sent_ms":1,"at_ms":1,"body":{"kind":"shout"}}',
        '{"sent_ms":1,"at_ms":1,"body":{"kind":"line","line":0,"lang":"fr","segments":[],"done":true}}',
        '{"sent_ms":1,"at_ms":1,"body":{"kind":"line","line":0,"lang":"und","segments":[{"kind":"html","text":"<b>"}],"done":true}}',
        '{"sent_ms":-1,"at_ms":1,"body":{"kind":"clear"}}',
    ])
        assert.throws(() => decodeCaption(wire), wire);
    assert.equal(
        captionEvents("http://127.0.0.1:16900/events?token=t&mouth=1"),
        "http://127.0.0.1:16900/events?token=t&mouth=1&captions=1",
    );
});

test("captions: the sender clock keeps the quickest transit and restarts on a jump", () => {
    const clock = new SenderClock();
    assert.equal(clock.learn(100n, 1050), false);
    assert.equal(clock.due(200n), 1150);
    assert.equal(clock.learn(200n, 1140), false);
    assert.equal(clock.due(300n), 1240, "a quicker message moves the offset");
    assert.equal(clock.learn(300n, 1300), false);
    assert.equal(clock.due(300n), 1240, "a slower one does not");
    assert.equal(clock.learn(10n, 1300 + CLOCK_JUMP_MS), true);
    assert.equal(clock.due(10n), 1300 + CLOCK_JUMP_MS);
});

test("captions: each line shows when its sound is heard, and a newer copy replaces it", () => {
    const { captions, shown, advance } = harness();
    // Sent at 1000 on both clocks: heard 180 ms later.
    captions.receive(line(1000, 1180, 0, "Hello"));
    advance(179);
    assert.deepEqual(shown, []);
    advance(1);
    assert.deepEqual(shown, [[1180, ["Hello"]]]);
    captions.receive(line(1180, 1250, 0, "Hello there."));
    captions.receive(line(1180, 1400, 1, "Second."));
    advance(300);
    assert.deepEqual(shown.slice(1), [
        [1250, ["Hello there."]],
        [1400, ["Hello there.", "Second."]],
    ]);
});

test("captions: at most the last two sentences show, newest last", () => {
    const { captions, shown, advance } = harness();
    for (let n = 0; n < 4; n++)
        captions.receive(line(1000, 1000 + 10 * n, n, `S${n}.`));
    advance(100);
    assert.equal(SHOWN_LINES, 2);
    assert.deepEqual(shown.at(-1)[1], ["S2.", "S3."]);
    assert.ok(shown.every(([, lines]) => lines.length <= 2));
});

test("captions: a clear drops what waits for its sound, so cut words never show", () => {
    const { captions, shown, advance } = harness();
    captions.receive(line(1000, 1100, 0, "Shown."));
    advance(100);
    captions.receive(line(1100, 1500, 1, "Cut away."));
    captions.receive(clear(1100, 1110));
    advance(1000);
    assert.deepEqual(shown, [
        [1100, ["Shown."]],
        [1110, []],
    ]);
});

test("captions: events keep their order, a restarted numbering starts afresh and reset empties", () => {
    const { captions, shown, advance } = harness();
    captions.receive(line(1000, 1300, 5, "Late."));
    captions.receive(line(1000, 1100, 6, "Never before late."));
    advance(300);
    assert.deepEqual(shown, [[1300, ["Late.", "Never before late."]]]);
    captions.receive(line(1300, 1300, 0, "New run."));
    advance(0);
    assert.deepEqual(shown.at(-1), [1300, ["New run."]]);
    captions.receive(line(1300, 1900, 1, "Waiting."));
    captions.reset();
    advance(1000);
    assert.deepEqual(shown.at(-1), [1300, []]);
    assert.equal(shown.length, 3);
});
