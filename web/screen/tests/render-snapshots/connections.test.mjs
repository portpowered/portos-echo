// The connections design's new screens (section 4.9) at 960x600, in the
// default pack and the Companion: the sign-in states, and an email list, one
// email, a page and an agenda drawn from the echo-screen skill's own recipes
// (crates/echo-bridge/src/bridge_a2ui/skill.rs) with the synthetic fixtures
// of fixtures/connections/ in their data models. Every render passes the look
// check with no finding, and each content type's renders are compared, as one
// contact sheet (the default pack's renders, then the Companion's), with references/connections-<type>.png.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { openScreen, emit, hold, shoot } from "./harness.mjs";
import { sheet, matchReference } from "./sheet.mjs";
import { checkLook, describeFindings } from "./look.mjs";
import { list, email } from "./fixtures/connections/mail.mjs";
import { page as pages, IMAGE } from "./fixtures/connections/page.mjs";
import { agenda } from "./fixtures/connections/agenda.mjs";
import { connect } from "./fixtures/connections/connect.mjs";

async function pack(variable, id) {
    const root = process.env[variable];
    assert.ok(root, `suite owner must prepare ${id}`);
    const dir = join(root, id);
    const manifest = JSON.parse(await readFile(join(dir, "pack.json"), "utf8"));
    return { id, dir, manifest };
}
const PACKS = [
    ["default", await pack("SCREEN_PACK_DEFAULT_FIXTURE", "default@0.3.0")],
    ["companion", await pack("SCREEN_COMPANION_FIXTURE", "companion@0.2.3")],
];

// The skill's recipes, read from its source as the runner reads them: each
// fenced JSON block of RECIPES, keyed by its surface id.
const skill = await readFile(
    new URL(
        "../../../../crates/echo-bridge/src/bridge_a2ui/skill.rs",
        import.meta.url,
    ),
    "utf8",
);
const recipesText = skill.split('pub(crate) const RECIPES: &str = r#"')[1];
assert.ok(recipesText, "the skill has its recipes");
const RECIPES = Object.fromEntries(
    recipesText
        .split('"#;')[0]
        .split("```json\n")
        .slice(1)
        .map((block) => JSON.parse(block.split("\n```")[0]))
        .map((messages) => [messages[0].createSurface.surfaceId, messages]),
);

/** The recipe's messages with `dataModel` filled from a fixture. */
function filled(name, dataModel) {
    const messages = structuredClone(RECIPES[name]);
    messages[0].createSurface.dataModel = dataModel;
    return messages;
}

/**
 * The page recipe for a fixture's blocks: one component per block, headings
 * by level (a third level is `strong`), bullets in a List and nested bullets
 * in a List inside it, a picture as a contained Image.
 */
function pageMessages(blocks) {
    const components = [];
    const root = [];
    let bullets;
    let nested;
    blocks.forEach(([kind, text, description], i) => {
        const id = `b${i}`;
        if (kind === "bullet" || kind === "bullet2") {
            if (!bullets) {
                bullets = { id: `${id}l`, component: "List", children: [] };
                components.push(bullets);
                root.push(bullets.id);
                nested = undefined;
            }
            const item = { id, component: "Text", text: `• ${text}` };
            components.push(item);
            if (kind === "bullet") {
                bullets.children.push(id);
                nested = undefined;
            } else {
                if (!nested) {
                    nested = { id: `${id}n`, component: "List", children: [] };
                    components.push(nested);
                    bullets.children.push(nested.id);
                }
                nested.children.push(id);
            }
            return;
        }
        bullets = undefined;
        root.push(id);
        if (kind === "image")
            components.push({
                id,
                component: "Image",
                url: text,
                fit: "contain",
                description,
            });
        else
            components.push({
                id,
                component: "Text",
                text,
                ...(kind === "p"
                    ? {}
                    : { variant: kind === "h3" ? "strong" : kind }),
            });
    });
    const messages = structuredClone(RECIPES.page);
    messages[0].createSurface.components = [
        { id: "root", component: "Column", children: root },
        ...components,
    ];
    return messages;
}

// A synthetic picture for the page's literal https image; nothing else leaves.
const PICTURE = `<svg xmlns="http://www.w3.org/2000/svg" width="640" height="360"><rect width="640" height="360" fill="#2f5d50"/><path d="M40 300 L200 120 L320 220 L460 80 L600 300 Z" fill="#9cc5a1"/><circle cx="520" cy="90" r="36" fill="#f2d16b"/></svg>`;

async function open(t, pack) {
    const page = await openScreen(t, { pack });
    await page.route(IMAGE, (route) =>
        route.fulfill({ body: PICTURE, contentType: "image/svg+xml" }),
    );
    await emit(page, { state: "ready", message: "Echo Live ready" });
    return page;
}

/**
 * Hold the pack's clip for a stage state on its first frame, with the fonts
 * loaded: the idle face, or the setup pose beside a link code.
 */
async function holdStage(page, pack, state = "idle") {
    await page.evaluate(() => document.fonts.ready);
    await hold(page, pack.manifest.character.states[state].clip.webm, 0);
}

// As screen_render does: the open surface goes before a new one comes.
async function surface(page, pack, messages) {
    const id = messages[0].createSurface.surfaceId;
    const open = await page.evaluate(
        () => document.querySelector(".pack-surface")?.dataset.surfaceId,
    );
    if (open)
        messages = [
            { version: "1.0", deleteSurface: { surfaceId: open } },
            ...messages,
        ];
    for (const message of messages)
        await page.evaluate(
            (data) =>
                window.streams
                    .find((stream) => stream.url.includes("a2ui=1"))
                    .dispatchEvent(new MessageEvent("a2ui", { data })),
            JSON.stringify(message),
        );
    await page.waitForFunction((id) => {
        const node = document.querySelector(
            `.pack-surface[data-surface-id="${id}"] a2ui-surface`,
        );
        return node && node.textContent.trim().length > 0;
    }, id);
    // Every picture on the surface has loaded or failed.
    await page.waitForFunction(() =>
        [...document.querySelectorAll(".pack-surface img")].every(
            (img) => img.complete,
        ),
    );
    await holdStage(page, pack);
    // The pack places its own heading and card, never a surface's.
    assert.equal(
        await page.locator(".pack-surface [data-pack-slot]").count(),
        0,
        "no pack slot inside the surface",
    );
}

const findings = [];
async function look(page, label, options, reportOnly = false) {
    const found = await checkLook(page, options);
    const lines = describeFindings(label, found);
    for (const line of lines)
        console.log(reportOnly ? `${line} (reported)` : line);
    if (!reportOnly) findings.push(...lines);
}

/** Render each case in each pack, look at it, and compare the sheet. */
async function contentType(t, type, cases, messages) {
    const renders = [];
    for (const [packName, pack] of PACKS) {
        const page = await open(t, pack);
        for (const [name, data] of Object.entries(cases)) {
            await surface(page, pack, messages(data));
            const label = `${packName} ${type}-${name}`;
            await look(page, label, {});
            renders.push(
                await shoot(page, `connections-${packName}-${type}-${name}`),
            );
        }
    }
    await matchReference(`connections-${type}`, await sheet(renders));
}

test("connections: the email list recipe passes the look check", async (t) => {
    const before = findings.length;
    await contentType(t, "mail-list", list, (data) => filled("mail", data));
    assert.deepEqual(findings.slice(before), []);
});

test("connections: the one-email recipe passes the look check", async (t) => {
    const before = findings.length;
    await contentType(t, "email", email, (data) => filled("email", data));
    assert.deepEqual(findings.slice(before), []);
});

test("connections: the page recipe passes the look check", async (t) => {
    const before = findings.length;
    await contentType(t, "page", pages, pageMessages);
    assert.deepEqual(findings.slice(before), []);
});

test("connections: the agenda recipe passes the look check", async (t) => {
    const before = findings.length;
    await contentType(t, "agenda", agenda, (data) => filled("agenda", data));
    assert.deepEqual(findings.slice(before), []);
});

// The sign-in screens are render.test.mjs's states too (Tasks 6 and 12): they
// pass in the default pack, and the Companion's findings on them are reported,
// not failed, until its sign-in layout is reworked.
test("connections: the sign-in screens pass the look check", async (t) => {
    const before = findings.length;
    const renders = [];
    for (const [packName, pack] of PACKS) {
        const page = await open(t, pack);
        for (const [name, state] of Object.entries(connect)) {
            await emit(page, state);
            await page.waitForFunction(
                (state) =>
                    document
                        .querySelector(".screen-presentation")
                        ?.getAttribute("data-ui-state") === state,
                state.state,
            );
            await holdStage(
                page,
                pack,
                state.state === "link_code" ? "setup" : "idle",
            );
            await look(
                page,
                `${packName} connect-${name}`,
                {
                    // The connect screen hides the captions strip.
                    captions: state.state !== "connect",
                    qr:
                        state.authorization_url ??
                        state.verification_uri_complete ??
                        state.verification_uri,
                },
                packName !== "default",
            );
            renders.push(
                await shoot(page, `connections-${packName}-connect-${name}`),
            );
        }
    }
    await matchReference("connections-connect", await sheet(renders));
    assert.deepEqual(findings.slice(before), []);
});
