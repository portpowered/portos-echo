// parseTrace reads the bridge's JSONL trace while the bridge may still be
// writing it: a partly written last row waits for the next read, and a
// malformed complete row still fails.
import assert from "node:assert/strict";
import { test } from "node:test";
import { parseTrace } from "./world.mjs";

const one = JSON.stringify({ event: "bridge.ready" });
const two = JSON.stringify({ event: "screen.listening" });

test("every complete row parses", () => {
    assert.deepEqual(
        parseTrace(one + "\n" + two + "\n").map((row) => row.event),
        ["bridge.ready", "screen.listening"],
    );
    assert.deepEqual(parseTrace(""), []);
});

test("a partly written last row waits for the next read", () => {
    const partial = one + "\n" + two.slice(0, 12);
    assert.deepEqual(
        parseTrace(partial).map((row) => row.event),
        ["bridge.ready"],
    );
});

test("a whole last row still missing its newline counts", () => {
    assert.deepEqual(
        parseTrace(one + "\n" + two).map((row) => row.event),
        ["bridge.ready", "screen.listening"],
    );
});

test("a malformed complete row fails the read", () => {
    assert.throws(
        () => parseTrace(one + "\n" + "{not json\n" + two + "\n"),
        SyntaxError,
    );
    assert.throws(() => parseTrace(one + "\n" + "{not json\n"), SyntaxError);
});
