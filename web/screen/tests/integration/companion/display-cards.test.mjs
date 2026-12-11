// The Companion fills the display and leaves room for native content while
// she speaks and beside the approval and error cards. One file per group, so
// the Companion groups run side by side.
import { test } from "node:test";
import {
    checkCompanionDisplay,
    displayGroups,
} from "../companion-geometry.mjs";
import { withSelected } from "./session.mjs";

test(
    "T3 Companion visible art fills the display while leaving room for native content: speaking, approval and error",
    withSelected((f) => checkCompanionDisplay(f, displayGroups.cards)),
);
