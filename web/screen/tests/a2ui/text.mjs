// Long content on the open surface (MCP connections Task 14): the Echo's Text
// variants draw h1 to h3 as headings above the body and strong in bold; a long
// surface scrolls by voice one panel height at a time, and a scroll, by touch
// or by voice, reports echo.scroll so the bridge counts it as a touch for the
// idle close.
import { test } from "node:test";
import assert from "node:assert/strict";
import { ECHO, a2ui, open, until } from "./fixture.mjs";

const BASIC = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json";
const PARAGRAPH =
    "A long page stands in for a document the user asked to see, with " +
    "enough paragraphs that it runs past the bottom of the surface.";

const posts = (page) => page.evaluate(() => window.posts);
const rendered = (page, surfaceId) =>
    until(
        page,
        (id) =>
            window.posts.some(
                (m) =>
                    m.action?.name === "echo.rendered" &&
                    m.action.surfaceId === id,
            ),
        surfaceId,
    );

/** A basic-catalog surface: a Column of Texts, each `[variant, text]`. */
function page(surfaceId, texts) {
    const ids = texts.map((_, i) => `t${i}`);
    return {
        createSurface: {
            surfaceId,
            catalogId: BASIC,
            components: [
                { id: "root", component: "Column", children: ids },
                ...texts.map(([variant, text], i) => ({
                    id: ids[i],
                    component: "Text",
                    text,
                    ...(variant ? { variant } : {}),
                })),
            ],
        },
    };
}

test("a2ui text: h1 to h3 are headings above the body, strong is bold, h4 is refused", async (t) => {
    const view = await open(t);
    await a2ui(
        view,
        page("doc", [
            ["h1", "Plan"],
            ["h2", "Goals"],
            ["h3", "Details"],
            [null, PARAGRAPH],
            ["strong", "Unread: the weekly notes"],
        ]),
    );
    await rendered(view, "doc");
    const drawn = await view.evaluate(() =>
        [...document.querySelectorAll(".pack-surface .a2ui-text")].map(
            (node) => {
                const shown = node.firstElementChild ?? node;
                const style = getComputedStyle(shown);
                return {
                    tag: shown.tagName.toLowerCase(),
                    size: parseFloat(style.fontSize),
                    weight: Number(style.fontWeight),
                    fits: node.scrollWidth <= node.clientWidth + 1,
                };
            },
        ),
    );
    assert.deepEqual(
        drawn.map((text) => text.tag),
        ["h1", "h2", "h3", "span", "span"],
    );
    const [h1, h2, h3, body, strong] = drawn;
    assert.ok(body.size >= 20, `body text is ${body.size} px`);
    assert.ok(
        h1.size > h2.size && h2.size > h3.size && h3.size > body.size,
        `heading sizes ${h1.size}, ${h2.size}, ${h3.size} over ${body.size}`,
    );
    assert.equal(strong.size, body.size);
    assert.ok(strong.weight >= 700 && body.weight < 600);
    assert.ok(drawn.every((text) => text.fits));
    // A variant beyond the Echo's is a validation failure, as before.
    await a2ui(view, page("bad", [["h4", "Too deep"]]));
    await until(view, () => window.posts.some((m) => m.error));
    const failed = (await posts(view)).find((m) => m.error).error;
    assert.equal(failed.code, "VALIDATION_FAILED");
    assert.equal(failed.surfaceId, "bad");
});

test("a2ui text: a long surface scrolls by voice one panel height and reports a scroll", async (t) => {
    const view = await open(t);
    await a2ui(
        view,
        page("long", [
            ["h1", "A long page"],
            ...Array.from({ length: 40 }, () => [null, PARAGRAPH]),
        ]),
    );
    await rendered(view, "long");
    const panel = () =>
        view.evaluate(() => {
            const node = document.querySelector(".pack-surface > a2ui-surface");
            return {
                top: node.scrollTop,
                height: node.clientHeight,
                full: node.scrollHeight,
                wide: node.scrollWidth > node.clientWidth,
            };
        });
    const start = await panel();
    assert.equal(start.top, 0);
    assert.ok(start.full > start.height * 2, "the page needs three panels");
    assert.equal(start.wide, false);
    const call = (name, id, surfaceId = "long") =>
        a2ui(view, {
            callRendererFunction: {
                surfaceId,
                functionCallId: id,
                callFunction: { "@call": name, "@catalogId": ECHO },
            },
        });
    const answered = (id) =>
        until(
            view,
            (id) =>
                window.posts.some(
                    (m) => m.rendererFunctionResponse?.functionCallId === id,
                ),
            id,
        );
    // The browser delivers a scroll event in its next rendering step, on a real
    // frame the paused clock does not run, so the test waits for the event
    // itself. The page's own listener sees it first and reports at once.
    await view.evaluate(() => {
        const node = document.querySelector(".pack-surface > a2ui-surface");
        window.voiceScrolled = new Promise((resolve) =>
            node.addEventListener("scroll", () => resolve(), { once: true }),
        );
    });
    await call("surface.scrollDown", "d1");
    await answered("d1");
    assert.equal((await panel()).top, start.height);
    await call("surface.scrollDown", "d2");
    await answered("d2");
    assert.equal((await panel()).top, start.height * 2);
    await call("surface.scrollUp", "u1");
    await answered("u1");
    assert.equal((await panel()).top, start.height);
    await call("surface.scrollUp", "u2");
    await call("surface.scrollUp", "u3");
    await call("surface.scrollDown", "elsewhere", "other");
    await answered("elsewhere");
    const answers = (await posts(view))
        .filter((m) => m.rendererFunctionResponse)
        .map((m) => [
            m.rendererFunctionResponse.functionCallId,
            m.rendererFunctionResponse.value,
        ]);
    // At the top a scroll up moves nothing; another surface's call is false.
    assert.deepEqual(answers, [
        ["d1", true],
        ["d2", true],
        ["u1", true],
        ["u2", true],
        ["u3", false],
        ["elsewhere", false],
    ]);
    // The voice scrolls were one report; a touch scroll inside the next five
    // seconds adds none, and the first one after them reports again.
    const scrolls = async () =>
        (await posts(view)).filter((m) => m.action?.name === "echo.scroll");
    await view.evaluate(() => window.voiceScrolled);
    assert.equal((await scrolls()).length, 1);
    assert.equal((await scrolls())[0].action.surfaceId, "long");
    // A touch scroll resolves once the page has seen its scroll event.
    const touch = (top) =>
        view.evaluate(
            (top) =>
                new Promise((resolve) => {
                    const node = document.querySelector(
                        ".pack-surface > a2ui-surface",
                    );
                    node.addEventListener("scroll", () => resolve(), {
                        once: true,
                    });
                    node.scrollTop = top;
                }),
            top,
        );
    await touch(40);
    await view.clock.runFor(1000);
    assert.equal((await scrolls()).length, 1);
    await view.clock.runFor(5000);
    await touch(80);
    assert.equal((await scrolls()).length, 2);
});
