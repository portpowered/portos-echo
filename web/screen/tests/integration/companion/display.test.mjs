// The Companion fills the display and leaves room for native content, from
// Ready to the Link Code card and back. One file per group, so the Companion
// groups run side by side.
import { test } from "node:test";
import {
    checkCompanionDisplay,
    displayGroups,
} from "../companion-geometry.mjs";
import { withSelected } from "./session.mjs";

test(
    "T3 Companion visible art fills the display while leaving room for native content: Ready and Link Code",
    withSelected((f) => checkCompanionDisplay(f, displayGroups.home)),
);
