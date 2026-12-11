// Every basic catalog component on the side card at 960x600 in the default
// pack (owner 2026-12-05; design 2026-12-02-a2ui-screen.md, 4.3): one small
// surface per component (fixtures/components.mjs) and the skill's Top items
// recipe. Each render passes the look check, the face aside (the side card
// lies over the face by design), and the renders are compared as two contact
// sheets: references/a2ui-side-content.png and a2ui-side-controls.png.
// Gallery, WebVideo and Map take the whole screen; their references are the
// A2UI end-to-end test's (tests/e2e/references/catalog/).
//
// The self-view tile (design 2026-12-09-wakes-loops-media-bus.md, 4.8; plan
// Task 13), at the harness's fixed clock time: the rectangle the screen app
// lays its camera preview over, framed with a "Camera" label, from the
// frame's `self_view` or from a `CameraView` surface. Each render is compared
// with its reference in references/self-view/.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import {
    openScreen,
    emit,
    hold,
    shoot,
    intersects,
    width,
} from "./harness.mjs";
import { sheet, matchReference } from "./sheet.mjs";
import { checkLook, describeFindings } from "./look.mjs";
import { LIST_FIXTURES, componentSurface } from "./fixtures/components.mjs";

const root = process.env.SCREEN_PACK_DEFAULT_FIXTURE;
assert.ok(root, "suite owner must prepare default@0.3.0");
const dir = join(root, "default@0.3.0");
const PACK = {
    id: "default@0.3.0",
    dir,
    manifest: JSON.parse(await readFile(join(dir, "pack.json"), "utf8")),
};

// The skill's Top items recipe, as the runner reads it.
const skill = await readFile(
    new URL(
        "../../../../crates/echo-bridge/src/bridge_a2ui/skill.rs",
        import.meta.url,
    ),
    "utf8",
);
const TOP = skill
    .replaceAll("\r\n", "\n")
    .split('pub(crate) const RECIPES: &str = r#"')[1]
    .split('"#;')[0]
    .split("```json\n")
    .slice(1)
    .map((block) => JSON.parse(block.split("\n```")[0]))
    .find((messages) => messages[0].createSurface.surfaceId === "top")[0];

const SHEETS = {
    "a2ui-side-content": [
        "Top items",
        "Text",
        "Image",
        "Icon",
        "Video",
        "AudioPlayer",
        "Row",
        "Column",
        "List",
        "Card",
        "Divider",
    ],
    "a2ui-side-controls": [
        "Tabs",
        "Modal",
        "Button",
        "TextField",
        "CheckBox",
        "ChoicePicker",
        "Slider",
        "DateTimeInput",
    ],
    // Pictures in lists: explicit rows, picks and a templated list.
    "a2ui-side-lists": LIST_FIXTURES,
};

const send = (page, message) =>
    page.evaluate(
        (data) =>
            window.streams
                .find((stream) => stream.url.includes("a2ui=1"))
                .dispatchEvent(new MessageEvent("a2ui", { data })),
        JSON.stringify({ version: "1.0", ...message }),
    );

for (const [name, cases] of Object.entries(SHEETS))
    test(`components: ${name} on the side card passes the look check`, async (t) => {
        const page = await openScreen(t, { pack: PACK });
        await emit(page, { state: "ready", message: "Echo Live ready" });
        const renders = [];
        const findings = [];
        let open;
        for (const component of cases) {
            const message =
                component === "Top items"
                    ? structuredClone(TOP)
                    : componentSurface(component);
            const id = message.createSurface.surfaceId;
            if (open) await send(page, { deleteSurface: { surfaceId: open } });
            await send(page, message);
            open = id;
            await page.waitForFunction(
                (id) =>
                    document.querySelector(
                        `.pack-surface[data-surface-id="${id}"][data-placed]:not(.surface-measuring)`,
                    ),
                id,
            );
            await page.evaluate(() => document.fonts.ready);
            // Every picture has loaded or failed (data: URLs, nothing leaves).
            await page.waitForFunction(() =>
                [...document.querySelectorAll(".pack-surface img")].every(
                    (img) => img.complete,
                ),
            );
            await hold(page, PACK.manifest.character.states.idle.clip.webm, 0);
            assert.equal(
                await page.evaluate(
                    () =>
                        document.querySelector(".pack-surface").dataset.placed,
                ),
                "side",
                component,
            );
            const label = `${name} ${component}`;
            findings.push(
                ...describeFindings(
                    label,
                    await checkLook(page, { face: false }),
                ),
            );
            const slug = component.toLowerCase().replaceAll(" ", "-");
            renders.push(await shoot(page, `${name}-${slug}`));
        }
        for (const line of findings) console.log(line);
        // The side card's sheets are in references/a2ui/.
        await matchReference(name, await sheet(renders), "a2ui/");
        assert.deepEqual(findings, []);
    });

// The packs on the Echo keep the clock and the date bottom right (owner);
// these slots are the Dots pack's (scripts/packs/voice/build.py).
const CORNER = structuredClone(PACK);
Object.assign(CORNER.manifest.layout.slots, {
    clock: { x: 95, y: 77, font_scale: 2 },
    date: { x: 95, y: 69, font_scale: 0.8 },
});
const IDLE = PACK.manifest.character.states.idle.clip.webm;
const ECHO = "urn:portos:echo:a2ui:catalog:v1";
const MARGIN = 16;

let seq = 0;
/** A ready frame, with `self_view` when one is given. */
const frame = (page, selfView) =>
    page.evaluate(
        (data) => window.streams[0].onmessage({ data }),
        JSON.stringify({
            seq: ++seq,
            state: { state: "ready", message: "Echo Live ready" },
            ...(selfView && { self_view: selfView }),
        }),
    );

/** The tiles showing, where the page says the tile is, and the words of the
 *  clock and the date. */
const look = (page) =>
    page.evaluate(() => {
        const words = (node) => {
            const range = document.createRange();
            range.selectNodeContents(node);
            const { x, y, width, height } = range.getBoundingClientRect();
            return { x, y, width, height };
        };
        const tiles = [...document.querySelectorAll(".self-view")];
        return {
            shown: tiles.filter((tile) => !tile.hidden).length,
            rect: window.echoSelfView(),
            raised: tiles.some((tile) =>
                tile.classList.contains("self-view-raised"),
            ),
            label: tiles[0]?.textContent,
            clocks: [".pack-clock", ".pack-date"]
                .map((selector) => document.querySelector(selector))
                .filter((node) => node?.checkVisibility())
                .map(words),
        };
    });

async function ready(t, selfView, pack = PACK) {
    const page = await openScreen(t, { pack });
    await frame(page, selfView);
    await page.locator(".pack-clock").waitFor();
    await hold(page, IDLE, 0);
    return page;
}

test("self-view: a small tile bottom right sits above the clock and the date", async (t) => {
    const page = await ready(
        t,
        { visible: true, corner: "bottom_right", size: "small" },
        CORNER,
    );
    const seen = await look(page);
    assert.equal(seen.shown, 1);
    assert.equal(seen.label, "Camera");
    assert.equal(seen.rect.x, width - MARGIN - 240);
    assert.deepEqual([seen.rect.width, seen.rect.height], [240, 180]);
    assert.ok(seen.clocks.length, "the pack's clock shows");
    for (const clock of seen.clocks)
        assert.ok(!intersects(seen.rect, clock), "the tile covers the clock");
    // The pack's clock sits bottom right, under where the tile would go.
    assert.equal(seen.raised, true);
    const top = Math.min(...seen.clocks.map((clock) => clock.y));
    const gap = top - (seen.rect.y + seen.rect.height);
    assert.ok(gap >= MARGIN && gap < MARGIN + 1, `gap ${gap}`);
    await matchReference(
        "self_view_bottom_right_small",
        await shoot(page, "self_view_bottom_right_small"),
        "self-view/",
    );
});

test("self-view: a medium tile top left; none when absent or not visible", async (t) => {
    const page = await ready(t, {
        visible: true,
        corner: "top_left",
        size: "medium",
    });
    const seen = await look(page);
    assert.equal(seen.shown, 1);
    assert.equal(seen.raised, false);
    assert.deepEqual(seen.rect, {
        x: MARGIN,
        y: MARGIN,
        width: 320,
        height: 240,
    });
    await matchReference(
        "self_view_top_left_medium",
        await shoot(page, "self_view_top_left_medium"),
        "self-view/",
    );
    await frame(page, { visible: false, corner: "top_left", size: "medium" });
    assert.deepEqual(
        [(await look(page)).shown, (await look(page)).rect],
        [0, null],
    );
    await frame(page);
    assert.equal((await look(page)).shown, 0);
});

test("self-view: a CameraView reserves the tile, drawn once with the frame's self_view", async (t) => {
    const page = await ready(t);
    assert.equal((await look(page)).shown, 0);
    const spec = { corner: "bottom_left", size: "medium" };
    await send(page, {
        createSurface: {
            surfaceId: "camera",
            catalogId: ECHO,
            components: [{ id: "root", component: "CameraView", ...spec }],
        },
    });
    await page.waitForFunction(() =>
        document.querySelector(
            '.pack-surface[data-surface-id="camera"][data-placed]:not(.surface-measuring)',
        ),
    );
    await hold(page, IDLE, 0);
    const seen = await look(page);
    assert.equal(seen.shown, 1);
    assert.deepEqual(seen.rect, {
        x: MARGIN,
        y: 600 - MARGIN - 240,
        width: 320,
        height: 240,
    });
    // The card itself is never drawn: the tile is the component. The face
    // keeps its place and the clock stays.
    assert.deepEqual(
        await page.evaluate(() => [
            document.querySelector(".pack-surface").checkVisibility(),
            getComputedStyle(document.querySelector(".pack-stage")).translate,
            document
                .querySelector(".pack-clock")
                .checkVisibility({ visibilityProperty: true }),
        ]),
        [false, "none", true],
    );
    await matchReference(
        "camera_view_component",
        await shoot(page, "camera_view_component"),
        "self-view/",
    );
    // The bridge resolves the component into self_view: still one tile.
    await frame(page, { visible: true, ...spec });
    assert.deepEqual((await look(page)).shown, 1);
    assert.deepEqual((await look(page)).rect, seen.rect);
    // The frame decides: shutter or mute hides it under an open CameraView.
    await frame(page, { visible: false, ...spec });
    assert.equal((await look(page)).shown, 0);
    // With no self_view, the component draws it; closing the surface ends it.
    await frame(page);
    assert.equal((await look(page)).shown, 1);
    await send(page, { deleteSurface: { surfaceId: "camera" } });
    await page.locator(".pack-surface").waitFor({ state: "detached" });
    assert.equal((await look(page)).shown, 0);
});
