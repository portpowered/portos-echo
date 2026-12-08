import { test } from "node:test";
import assert from "node:assert/strict";
import {
    decodeFrame,
    decodeState,
    decodeAction,
    encode,
} from "../dist/lib/decoder.js";
import {
    states,
    actionWires,
    recoveryStates,
    recoveryActions,
    frame,
} from "./fixtures.mjs";

test("all published Rust fixture states, frames and actions round trip exact bytes", () => {
    for (const wire of [...states, ...recoveryStates]) {
        assert.equal(encode(decodeState(wire)), wire);
        assert.equal(encode(decodeFrame(frame(7, wire))), frame(7, wire));
    }
    for (const wire of [...actionWires, ...recoveryActions])
        assert.equal(encode(decodeAction(wire)), wire);
    assert.equal(
        encode(decodeAction('{"action":"dismiss","metadata":42}')),
        '{"action":"dismiss"}',
    );
    assert.throws(() => decodeAction('{"action":"unknown"}'));
});

test("setup steps and actions use their published wire names", () => {
    const wire =
        '{"state":"setup","wifi":"unavailable","chatgpt":"done","portos":"todo"}';
    assert.equal(encode(decodeFrame(frame(1, wire))), frame(1, wire));
    assert.throws(() => decodeState(wire.replace("unavailable", "unknown")));
    for (const action of ["setup_wifi", "setup_chatgpt", "setup_portos"]) {
        const touch = JSON.stringify({ action });
        assert.equal(encode(decodeAction(touch)), touch);
    }
});
