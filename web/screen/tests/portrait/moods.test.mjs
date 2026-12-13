import { test } from "node:test";
import assert from "node:assert/strict";
import {
    applyMood,
    moodDetails,
    eyeShape,
    mouthLift,
} from "../../src/vrm/portrait/moods.ts";

test("Pose fits, speech cues, gaze and blink stay independent of the expression", () => {
    const channels = {
        fit03: 0.25,
        fit05: 0.75,
        blink: 0.6,
        blinkLeft: 0.35,
        lookRight: 0.21,
        aa: 0.5,
    };
    const pose = Object.freeze({ ...channels, happy: 1 });
    for (const mode of [
        "angry",
        "happy",
        "sad",
        "annoyed",
        "confused",
        "surprised",
    ]) {
        const out = applyMood(pose, { [mode]: 1 });
        for (const [key, value] of Object.entries(channels))
            assert.equal(out[key], value);
        assert.equal(out.happy, mode === "happy" ? 1 : 0);
        assert.equal(out.surprised, mode === "surprised" ? 1 : 0);
    }
    assert.deepEqual(pose, { ...channels, happy: 1 });
    assert.equal(applyMood(pose), pose);
    assert.equal(
        applyMood(pose, { angry: -1, confused: Infinity, sad: NaN }),
        pose,
    );
});

test("Transitions retain the unclaimed fraction of an authored pose and bound competing weights", () => {
    const pose = { surprised: 1 };
    const blend = applyMood(pose, { happy: 0.25, angry: 0.25 });
    assert.equal(blend.surprised, 0.5);
    assert.equal(blend.happy, 0.25);
    assert.equal(blend.angry, 0.25);
    const normalized = applyMood(pose, { angry: 2, sad: 1 });
    assert.equal(normalized.sad, 0.5);
    assert.equal(normalized.angry, 0.5);
    assert.equal(normalized.surprised, 0);
    assert.equal(moodDetails(pose), undefined);
});

test("Scowling, downcast, skeptical and puzzled eyes have distinct geometry", () => {
    const cues = (mode) => moodDetails(applyMood({}, { [mode]: 1 }));
    const angry = eyeShape(cues("angry"), true);
    const sad = eyeShape(cues("sad"), true);
    const annoyed = eyeShape(cues("annoyed"), true);
    const left = eyeShape(cues("confused"), true);
    const right = eyeShape(cues("confused"), false);
    assert.ok(angry.slope > 0 && sad.slope < 0);
    assert.ok(sad.round > angry.round);
    assert.ok(annoyed.glance > 0 && annoyed.narrow > angry.narrow);
    assert.ok(left.round > right.round && left.lift > right.lift);
    const confused = cues("confused");
    assert.equal(mouthLift(confused, 0), 0);
    assert.ok(mouthLift(confused, -1) < mouthLift(confused, 1));
    assert.ok(mouthLift(cues("sad"), 1) < 0);
});
