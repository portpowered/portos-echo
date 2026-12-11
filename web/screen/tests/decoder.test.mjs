import { test } from "node:test";
import assert from "node:assert/strict";
import {
    decodeFrame,
    decodeState,
    parseLossless,
} from "../dist/lib/decoder.js";
import { frame } from "./fixtures.mjs";

test("u64 tokens stay exact in all three integer fields", () => {
    for (const n of [
        0n,
        9007199254740991n,
        9007199254740992n,
        9007199254740993n,
        18446744073709551615n,
    ]) {
        assert.equal(decodeFrame(frame(n)).seq, n);
        assert.equal(
            decodeState(
                `{"state":"link_code","user_code":"","verification_uri":"","expires_at_unix":${n}}`,
            ).expires_at_unix,
            n,
        );
        assert.equal(
            decodeState(
                `{"state":"emotion","name":"","frames":[],"frame_ms":${n}}`,
            ).frame_ms,
            n,
        );
    }
});
test("required field types, integer limits, unknown tags and malformed syntax reject", () => {
    for (const wire of [
        "",
        "{",
        "[1,]",
        '{"a" 1}',
        "{1:2}",
        "null x",
        "01",
        '"bad\n"',
        '{"seq":1,"state":{}}',
        '{"seq":0,"state":{"state":"unknown"}}',
        frame(1) + "\u00a0",
        ...[
            "-0",
            "-1",
            "1.5",
            "1e2",
            "18446744073709551616",
            '"1"',
            "null",
        ].map((n) => frame(n)),
    ])
        assert.throws(() => decodeFrame(wire));
    for (const wire of [
        '{"state":"ready"}',
        '{"state":"error","message":"x","relink":1}',
        '{"state":"emotion","name":"x","frame_ms":1,"frames":[1]}',
    ])
        assert.throws(() => decodeState(wire));
});
test("strings, escaped punctuation, ignored metadata and safe prototype keys", () => {
    const message = 'écho 🌈 "quoted"\nline \\ 9007199254740993';
    assert.equal(
        decodeState(
            JSON.stringify({ state: "ready", message, metadata: { seq: 2 } }),
        ).message,
        message,
    );
    assert.equal(parseLossless('{"__proto__":7}').__proto__, 7n);
    assert.deepEqual(parseLossless("[[],{},true,false,null,1.5,1e2]"), [
        [],
        Object.create(null),
        true,
        false,
        null,
        1.5,
        100,
    ]);
});
test("an optional field decodes when present, is left out when absent and keeps its type", () => {
    const base =
        '{"state":"link_code","user_code":"DEMO-CODE","verification_uri":"https://example.invalid/verify","expires_at_unix":1';
    assert.deepEqual(decodeState(`${base}}`), {
        state: "link_code",
        user_code: "DEMO-CODE",
        verification_uri: "https://example.invalid/verify",
        expires_at_unix: 1n,
    });
    const complete = "https://example.invalid/verify?user_code=DEMO-CODE";
    assert.equal(
        decodeState(`${base},"verification_uri_complete":"${complete}"}`)
            .verification_uri_complete,
        complete,
    );
    for (const value of ["1", "null", "[]"])
        assert.throws(() =>
            decodeState(`${base},"verification_uri_complete":${value}}`),
        );
    // Required fields stay required.
    assert.throws(() =>
        decodeState(
            '{"state":"link_code","user_code":"x","expires_at_unix":1,"verification_uri_complete":"x"}',
        ),
    );
});
test("a frame hides the clock only when Settings turned it off", () => {
    const state = '{"state":"ready","message":"Ready"}';
    assert.equal(decodeFrame(frame(1, state)).hide_clock, undefined);
    assert.equal(
        decodeFrame(`{"seq":1,"state":${state},"hide_clock":true}`).hide_clock,
        true,
    );
    assert.equal(
        decodeFrame(`{"seq":1,"state":${state},"hide_clock":false}`).hide_clock,
        false,
    );
    for (const value of ["null", '"yes"', "1"])
        assert.throws(() =>
            decodeFrame(`{"seq":1,"state":${state},"hide_clock":${value}}`),
        );
});

test("a frame preserves optional self-view settings and exact sequence", () => {
    const state = { state: "connected" };
    const base = '{"seq":18446744073709551615,"state":{"state":"connected"}';
    const legacy = { seq: 18446744073709551615n, state };
    assert.deepEqual(decodeFrame(`${base}}`), legacy);
    for (const self_view of [
        { visible: true, corner: "bottom_right", size: "small" },
        { visible: false, corner: "top_left", size: "medium" },
    ]) {
        const wire = `${base},"hide_clock":true,"self_view":${JSON.stringify(self_view)}}`;
        assert.deepEqual(decodeFrame(wire), {
            ...legacy,
            hide_clock: true,
            self_view,
        });
    }
    assert.throws(() =>
        decodeFrame(
            `${base},"self_view":{"visible":true,"corner":"bottom_left","size":"large"}}`,
        ),
    );
});
