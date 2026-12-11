// A picture, a video or a map takes the whole screen (owner request
// 2026-12-04; design 2026-12-02-a2ui-screen.md, 4.3): while a Gallery,
// WebVideo or Map is the open surface's root, the surface covers the page edge
// to edge and the face, the clock and the date step aside. The captions strip
// stays. Everything comes back as it was when the surface closes, however it
// closes; a text surface keeps the badge layout and hides the clock and date.
import { test } from "node:test";
import assert from "node:assert/strict";
import { send } from "../packs/fixture.mjs";
import { a2ui, create, open, picture, until } from "./fixture.mjs";

const BASIC = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";

/** The surface's box, the shown picture's box and fit, and the pack's parts. */
const measure = (page) =>
    page.evaluate(() => {
        // Where the face rests: its glide to and from the badge, finished
        // (./side.mjs checks the glide).
        for (const animation of document
            .querySelector(".pack-stage")
            ?.getAnimations() ?? [])
            if (animation.id === "surface-face") animation.finish();
        const box = (node) => {
            if (!node) return null;
            const { x, y, width, height } = node.getBoundingClientRect();
            return { x, y, width, height };
        };
        const part = (selector) => {
            const node = document.querySelector(selector);
            return node
                ? {
                      box: box(node),
                      visibility: getComputedStyle(node).visibility,
                  }
                : null;
        };
        const image = document.querySelector(
            ".echo-gallery-image:not([hidden])",
        );
        const surface = document.querySelector(".pack-surface");
        const style = surface && getComputedStyle(surface);
        return {
            surface: box(surface),
            frame: style && {
                border: style.borderTopWidth,
                radius: style.borderTopLeftRadius,
                padding: style.paddingTop,
            },
            picture: image && {
                ...box(image),
                fit: getComputedStyle(image).objectFit,
                position: getComputedStyle(image).objectPosition,
            },
            stage: part(".pack-stage"),
            clock: part(".pack-clock"),
            date: part(".pack-date"),
        };
    });

const pictures = (fit) =>
    create(
        "pics",
        [
            {
                id: "root",
                component: "Gallery",
                ...(fit && { fit }),
                images: [
                    { url: picture("#c33"), caption: "Red" },
                    { url: picture("#33c"), caption: "Blue" },
                ],
            },
        ],
        {},
    );

/** The pack page with its face drawn, and its parts at rest. */
async function rest(t) {
    const page = await open(t);
    await page.locator(".pack-stage").waitFor();
    await page.locator(".pack-clock").waitFor();
    return { page, face: await measure(page) };
}

const SCREEN = { x: 0, y: 0, width: 1280, height: 800 };
const HIDDEN = ["hidden", "hidden", "hidden"];
const parts = (numbers) =>
    [numbers.stage, numbers.clock, numbers.date].map((part) => part.visibility);

async function rendered(page, n) {
    await until(
        page,
        (n) =>
            window.posts.filter((m) => m.action?.name === "echo.rendered")
                .length === n,
        n,
    );
}

test("a2ui fullscreen: a gallery covers the screen until its close control", async (t) => {
    const { page, face } = await rest(t);
    assert.deepEqual(parts(face), ["visible", "visible", "visible"]);
    await a2ui(page, pictures());
    await page.locator(".echo-gallery-count", { hasText: "1 of 2" }).waitFor();
    await rendered(page, 1);
    const open = await measure(page);
    console.log("fullscreen gallery", JSON.stringify(open));
    assert.deepEqual(open.surface, SCREEN, "the surface is the screen");
    assert.deepEqual(open.frame, {
        border: "0px",
        radius: "0px",
        padding: "0px",
    });
    assert.deepEqual(open.picture, {
        ...SCREEN,
        fit: "cover",
        position: "50% 50%",
    });
    assert.deepEqual(parts(open), HIDDEN, "face, clock and date step aside");
    // The captions strip stays over the picture while the agent speaks.
    await page.evaluate(() =>
        window.streams[0].dispatchEvent(
            new MessageEvent("caption", {
                data: JSON.stringify({
                    sent_ms: 0,
                    at_ms: 0,
                    body: {
                        kind: "line",
                        line: 0,
                        lang: "und",
                        segments: [{ kind: "text", text: "Two pandas." }],
                        done: true,
                    },
                }),
            }),
        ),
    );
    await page.clock.runFor(1);
    assert.deepEqual(
        await page
            .locator(".caption-strip")
            .evaluate((node) => [
                node.hasAttribute("data-shown"),
                getComputedStyle(node).visibility,
                node.closest(".screen-presentation") === null,
            ]),
        [true, "visible", true],
    );
    // The agent may still ask for the whole picture.
    await a2ui(page, {
        updateComponents: {
            surfaceId: "pics",
            components: pictures("contain").createSurface.components,
        },
    });
    await until(
        page,
        () =>
            getComputedStyle(
                document.querySelector(".echo-gallery-image:not([hidden])"),
            ).objectFit === "contain",
    );
    await page.getByRole("button", { name: "Close" }).click();
    await page.locator(".pack-surface").waitFor({ state: "detached" });
    const closed = await measure(page);
    assert.deepEqual(
        [closed.stage, closed.clock, closed.date],
        [face.stage, face.clock, face.date],
        "the face, clock and date are back where they were",
    );
});

test("a2ui fullscreen: covering states and the bridge's close restore the pack; text keeps the badge", async (t) => {
    const { page, face } = await rest(t);
    await a2ui(page, pictures());
    await rendered(page, 1);
    assert.deepEqual(parts(await measure(page)), HIDDEN);
    // A native card steps the surface aside: the face is whole for it. An
    // emote no longer does (owner 2026-12-05, ./side.mjs).
    await send(page, 1, {
        state: "error",
        message: "Something went wrong",
        relink: false,
    });
    await page.locator(".pack-surface[hidden]").waitFor({ state: "attached" });
    const covered = await measure(page);
    assert.equal(parts(covered)[0], "visible");
    assert.deepEqual(covered.stage, face.stage);
    await send(page, 2, { state: "ready", message: "Ready" });
    await page.locator(".pack-surface:not([hidden])").waitFor();
    assert.deepEqual((await measure(page)).surface, SCREEN);
    // The idle and voice closes arrive as the bridge's delete.
    await a2ui(page, { deleteSurface: { surfaceId: "pics" } });
    await page.locator(".pack-surface").waitFor({ state: "detached" });
    const closed = await measure(page);
    assert.deepEqual(
        [closed.stage, closed.clock, closed.date],
        [face.stage, face.clock, face.date],
    );
    // A whole-screen text card keeps the badge layout: the face as the
    // badge; the clock and the date hide while it is open (owner 2026-12-04,
    // ./clock.mjs). A side card is ./side.mjs.
    await a2ui(page, {
        createSurface: {
            surfaceId: "card",
            catalogId: BASIC,
            metadata: { extensions: { echo_placement: "full" } },
            components: [{ id: "root", component: "Text", text: "Hello" }],
        },
    });
    await rendered(page, 2);
    const card = await measure(page);
    assert.equal(card.surface.x, 12, "the card leaves the edge");
    assert.equal(card.frame.border, "2px");
    assert.deepEqual(card.stage.box, { x: 12, y: 12, width: 144, height: 90 });
    assert.deepEqual(parts(card), ["visible", "hidden", "hidden"]);
    assert.equal(
        await page.evaluate(() => window.posts.filter((m) => m.error).length),
        0,
        "no render error",
    );
});
