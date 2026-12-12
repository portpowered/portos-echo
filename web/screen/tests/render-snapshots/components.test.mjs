// Every basic catalog component on the side card at 960x600 in the default
// pack (owner 2026-12-05; design 2026-12-02-a2ui-screen.md, 4.3): one small
// surface per component (fixtures/components.mjs) and the skill's Top items
// recipe. Each render passes the look check, the face aside (the side card
// lies over the face by design), and the renders are compared as two contact
// sheets: references/a2ui-side-content.png and a2ui-side-controls.png.
// Gallery, WebVideo and Map take the whole screen; their references are the
// A2UI end-to-end test's (tests/e2e/references/catalog/).
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { openScreen, emit, hold, shoot } from "./harness.mjs";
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
        "../../../../crates/echo-bridge-endpoint/src/bridge_a2ui/skill.rs",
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

// CameraStream on the side card while it connects (the screen server never
// answers) and once it could not (the screen server refuses with 404): the
// tile, its label and the state line. One reference each, in references/a2ui/.
test("components: camera_stream_connecting and camera_stream_error on the side card", async (t) => {
    const page = await openScreen(t, { pack: PACK });
    await emit(page, { state: "ready", message: "Echo Live ready" });
    const held = () => {};
    await page.route("**/camera-stream/**", held);
    const findings = [];
    for (const [name, line] of [
        ["camera_stream_connecting", "Connecting..."],
        ["camera_stream_error", "Couldn't connect to the camera"],
    ]) {
        if (name === "camera_stream_error")
            await page.unroute("**/camera-stream/**", held);
        await send(page, {
            createSurface: {
                surfaceId: name,
                catalogId: "urn:portos:echo:a2ui:catalog:v1",
                metadata: { extensions: { echo_placement: "side" } },
                components: [
                    {
                        id: "root",
                        component: "CameraStream",
                        endpoint: "me/ep/AAAAAAAAAAAAAAAAAAAAAA",
                        label: "Front door",
                    },
                ],
            },
        });
        await page.waitForFunction(
            ([id, line]) =>
                document
                    .querySelector(
                        `.pack-surface[data-surface-id="${id}"][data-placed="side"]:not(.surface-measuring)`,
                    )
                    ?.querySelector(".echo-camera-state")
                    ?.textContent.trim() === line,
            [name, line],
        );
        await hold(page, PACK.manifest.character.states.idle.clip.webm, 0);
        findings.push(
            ...describeFindings(name, await checkLook(page, { face: false })),
        );
        await matchReference(
            name,
            await sheet([await shoot(page, name)]),
            "a2ui/",
        );
    }
    for (const line of findings) console.log(line);
    assert.deepEqual(findings, []);
});

test("image_from_local_media", async (t) => {
    const page = await openScreen(t, { pack: PACK });
    const imagePath = "/media/photos/test.jpg";
    const paired = `http://127.0.0.1:4173${imagePath}?token=render`;
    const galleryImage =
        "http://127.0.0.1:4173/media/images/test.jpg?token=render";
    const jpeg = await readFile(
        new URL("./fixtures/local-media.jpg", import.meta.url),
    );
    await page.route("**/media/*/test.jpg*", (route) =>
        route.fulfill({
            status: [paired, galleryImage].includes(route.request().url())
                ? 200
                : 401,
            body: jpeg,
            contentType: "image/jpeg",
        }),
    );
    await emit(page, { state: "ready", message: "Echo Live ready" });
    const gear = page.getByRole("button", { name: "Settings", exact: true });
    await gear.focus();
    const { createSurface } = componentSurface("Image");
    const component = createSurface.components.find(
        (part) => part.component === "Image",
    );
    component.description = "Saved camera picture";
    component.url = { path: "/photo" };
    createSurface.dataModel = { photo: imagePath };
    const reading = page.waitForResponse((response) =>
        response.url().includes(imagePath),
    );
    await send(page, { createSurface });
    const response = await reading;
    assert.equal(response.url(), paired);
    assert.equal(response.status(), 200);
    const picture = page.getByRole("img", { name: "Saved camera picture" });
    const dimensions = await picture.evaluate(async (image) => {
        await image.decode();
        return [image.naturalWidth, image.naturalHeight];
    });
    assert.deepEqual(dimensions, [320, 180]);
    assert.equal(
        await gear.evaluate((button) => document.activeElement === button),
        true,
    );
    await page
        .locator('.pack-surface[data-placed="side"]:not(.surface-measuring)')
        .waitFor();
    await hold(page, PACK.manifest.character.states.idle.clip.webm, 0);
    await matchReference(
        "image_from_local_media",
        await shoot(page, "image_from_local_media"),
        "a2ui/",
    );

    await send(page, { deleteSurface: { surfaceId: createSurface.surfaceId } });
    const gallery = componentSurface("Gallery").createSurface;
    gallery.components[0].images = [
        { url: "/media/images/test.jpg" },
        { url: "https://example.invalid/camera.jpg?size=320" },
        { url: "/media/photos/missing.jpg" },
    ];
    const requests = gallery.components[0].images.map(({ url }) =>
        page.waitForRequest((request) => request.url().includes(url)),
    );
    await send(page, { createSurface: gallery });
    const observed = await Promise.all(requests);
    assert.deepEqual(
        observed.map((request) => request.url()),
        [
            galleryImage,
            "https://example.invalid/camera.jpg?size=320",
            "http://127.0.0.1:4173/media/photos/missing.jpg?token=render",
        ],
    );
    assert.equal(observed[1].headers().referer, undefined);
    const next = page.getByRole("button", { name: "Next", exact: true });
    await next.focus();
    await page.keyboard.press("Enter");
    await page.getByText("2 of 3", { exact: true }).waitFor();
    await page.keyboard.press("Enter");
    assert.equal(
        await page.locator(".echo-gallery-count").textContent(),
        "3 of 3",
    );
    assert.equal(
        await page
            .locator(".echo-gallery-image:not([hidden])")
            .evaluate(async (image) => {
                await image.decode().catch(() => {});
                return image.naturalWidth;
            }),
        0,
    );
});
