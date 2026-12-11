// The Companion's face: one colour, only her mouth moving, and lip-sync. One file per group, so the Companion groups run side by side.
import { test } from "node:test";
import { checkSteadyColour, checkStillBody } from "../companion-geometry.mjs";
import { checkCompanionLips } from "../companion-lips.mjs";
import { withSelected } from "./session.mjs";

test(
    "T3 Companion keeps one colour through the blink, the mouth shapes and the still",
    withSelected(checkSteadyColour),
);

test(
    "T3 Companion changes only her mouth while she speaks",
    withSelected(checkStillBody),
);

test(
    "T3 Companion moves her mouth with lip-sync samples from the screen server",
    withSelected(checkCompanionLips),
);
