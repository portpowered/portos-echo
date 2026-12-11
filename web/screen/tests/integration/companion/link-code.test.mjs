// The Companion beside Link Code. One file per group, so the Companion groups run side by side.
import { test } from "node:test";
import { checkHeldLinkCode } from "../companion-geometry.mjs";
import { withSelected } from "./session.mjs";

test(
    "T3 Companion Link Code stays centered through natural replays",
    withSelected(checkHeldLinkCode),
);
