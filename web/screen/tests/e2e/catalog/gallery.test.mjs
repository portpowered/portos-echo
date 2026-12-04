// `make e2e-a2ui`, step 6: our Gallery on the real bridge (design 6.2): four
// pictures from the loopback image server in one runner request, Next by
// touch with no round trip, Next by voice through screen_control, and the
// rubric and reference of the drawn gallery.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import {
    IMAGES,
    call,
    finish,
    images,
    render,
    rest,
    rewake,
    rows,
    traced,
    wake,
} from "../stubs.mjs";
import { assertRubric, holdFace, layout, matchReference } from "../rubric.mjs";
import { height, launchBrowser, openPage, width, world } from "../world.mjs";
import { counted, gallery } from "./parts.mjs";

let browser;
before(async () => (browser = await launchBrowser()));
after(() => browser?.close());

test("a gallery of four pictures moves by touch in the page and by voice", async (t) => {
    const bridge = await world(t);
    const stub = await images(t);
    const { page, aborted, posted } = await openPage(t, browser, bridge, {
        stubs: { [IMAGES]: stub.route },
    });
    await page.locator('[data-ui-state="ready"]').waitFor();
    await wake(bridge);
    const calls = () => bridge.codex.called().length;
    assert.deepEqual(await render(bridge, gallery()), {
        success: true,
        value: { surface_id: "pandas" },
    });
    assert.equal(calls(), 1, "one runner request drew the gallery");
    await posted((message) => message.action?.name === "echo.rendered");
    await page.waitForFunction(
        () =>
            [...document.querySelectorAll(".echo-gallery-image")].filter(
                (image) => image.complete && image.naturalWidth > 0,
            ).length === 4,
    );
    await counted(page, "1 of 4");
    assert.equal(
        await page.locator(".echo-gallery-source").textContent(),
        "wiki.e2e.test",
    );
    // Next by touch: the page moves and tells the bridge; no model hears it.
    const texts = bridge.codex.texts().length;
    await page.getByRole("button", { name: "Next" }).click();
    await counted(page, "2 of 4");
    const moved = await posted(
        (message) => message.action?.name === "echo.gallery",
    );
    assert.deepEqual(moved.action.context, { index: 1 });
    const trace = await traced(
        bridge,
        (row) => row.event === "a2ui.action" && row.name === "echo.gallery",
    );
    assert.deepEqual(
        rows(trace, "a2ui.action").map((row) => [row.name, row.routed]),
        [["echo.gallery", "bridge"]],
    );
    assert.equal(calls(), 1, "a touch makes no runner request");
    assert.equal(bridge.codex.texts().length, texts);
    assert.equal(stub.paths.length, 4, "no picture is fetched again");
    // The rubric and the reference on the face at rest, two of four.
    await rest(bridge, page);
    await holdFace(page);
    const numbers = await assertRubric(page, "gallery");
    // The picture is the screen: the element and what it draws, cover-fit.
    const screen = { x: 0, y: 0, width, height };
    assert.deepEqual(numbers.picture.box, screen, "the picture's box");
    assert.equal(numbers.picture.fit, "cover");
    const drawn = numbers.picture.drawn;
    assert.ok(
        drawn.x <= 0 &&
            drawn.y <= 0 &&
            drawn.x + drawn.width >= width &&
            drawn.y + drawn.height >= height,
        `the picture covers the screen: ${JSON.stringify(drawn)}`,
    );
    console.log(
        "gallery picture",
        JSON.stringify(numbers.picture),
        "hidden",
        numbers.hidden.join(" "),
    );
    console.log(
        "gallery rubric",
        JSON.stringify(numbers.surface),
        numbers.fill,
        numbers.colours,
        numbers.texts
            .map((text) => `${text.size}px/${text.contrast.toFixed(1)}`)
            .join(" "),
    );
    await matchReference(page, "catalog/gallery");
    // Next by voice, in a new run on the retained call.
    await rewake(bridge);
    assert.deepEqual(await call(bridge, "screen_control", { action: "next" }), {
        success: true,
        value: {
            surface_id: "pandas",
            component: "Gallery",
            sent: "gallery.next",
        },
    });
    await counted(page, "3 of 4");
    const answered = await posted(
        (message) => message.rendererFunctionResponse,
    );
    assert.equal(answered.rendererFunctionResponse.value, true);
    // A replay keeps the picture the bridge last heard of.
    await traced(
        bridge,
        (row) => row.event === "a2ui.action" && row.name === "echo.gallery",
        2,
    );
    await page.reload();
    await counted(page, "3 of 4");
    // The replayed surface can arrive before the reloaded pack mounts its
    // stage; the stage is hidden under a full-screen picture, so wait for it
    // to be attached rather than visible.
    await page.locator(".pack-stage").waitFor({ state: "attached" });
    // Close: the face is whole again and the clock, date and gear are back.
    await page.getByRole("button", { name: "Close" }).click();
    await page.locator(".pack-surface").waitFor({ state: "detached" });
    const face = await layout(page);
    assert.deepEqual(face.stage, { x: 0, y: 0, width, height });
    assert.deepEqual(
        await page.evaluate(() =>
            [".pack-stage", ".pack-clock", ".pack-date", ".corner-control"].map(
                (selector) =>
                    getComputedStyle(document.querySelector(selector))
                        .visibility,
            ),
        ),
        ["visible", "visible", "visible", "visible"],
    );
    assert.deepEqual(aborted, []);
    await finish(bridge);
    await bridge.stop();
});
