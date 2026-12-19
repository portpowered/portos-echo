// Render snapshots people can look at: every screen state at 960x600 for the
// default face, a full-page avatar fixture and Settings. PNGs land in
// test-results/screenshots/render/; each set is compared, as one contact
// sheet, with its committed reference in references/.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import {
    openScreen,
    emit,
    hold,
    faceBoxes,
    surfaces,
    intersects,
    shoot,
    width,
} from "./harness.mjs";
import { sheet, matchReference } from "./sheet.mjs";
import { glideRuns } from "./glide.mjs";
import { settingsBody, settingsLook, token } from "./settings.mjs";
import { openSection } from "../support/settings-nav.mjs";
import { connectUrl } from "../fixtures.mjs";
import { checkLook, describeFindings } from "./look.mjs";

const generated = process.env.SCREEN_PACK_DEFAULT_FIXTURE;
assert.ok(generated, "suite owner must prepare default@0.3.0");
const id = "default@0.3.0";
const dir = join(generated, id);
const manifest = JSON.parse(await readFile(join(dir, "pack.json"), "utf8"));
const card = "The bridge could not complete the last request.";
// [render name, frame, clip, held clip frame]
const STATES = [
    ["ready", { state: "ready", message: "Echo Live ready" }, "idle", 0],
    ["connecting", { state: "connecting" }, "connecting", 0],
    ["connected", { state: "connected" }, "wake", 0],
    ["listening", { state: "listening" }, "listening", 0],
    ["thinking", { state: "thinking" }, "thinking", 22],
    ["speaking", { state: "speaking" }, "speaking", 31],
    ["muted", { state: "muted" }, "muted", 0],
    [
        "link-code",
        {
            state: "link_code",
            user_code: "DEMO-CODE",
            verification_uri: "https://example.invalid/verify",
            expires_at_unix: Date.parse("2026-11-21T09:50:00Z") / 1000,
        },
        "setup",
        0,
    ],
    [
        "approval",
        {
            state: "approval",
            id: "approval-1",
            prompt: "Allow the synthetic fixture to finish its request?",
            accept_label: "Allow",
            deny_label: "Deny",
        },
        "approval",
        0,
    ],
    ["error", { state: "error", message: card, relink: true }, "error", 0],
    [
        "connect",
        {
            state: "connect",
            attempt_id: "attempt-1",
            service: "Notion",
            authorization_url: connectUrl,
            expires_at_unix: Date.parse("2026-11-21T09:45:52Z") / 1000,
            muted: false,
        },
        "idle",
        0,
    ],
    [
        "connect-done",
        {
            state: "connect_done",
            service: "Notion",
            connected: true,
            muted: false,
        },
        "idle",
        0,
    ],
    [
        "connect-failed",
        {
            state: "connect_done",
            service: "Notion",
            connected: false,
            muted: false,
        },
        "idle",
        0,
    ],
    // Last: the held emote clip never ends, so no state after it settles.
    [
        "happy",
        { state: "emotion", name: "happy", frame_ms: 80, frames: ["a", "b"] },
        "happy",
        16,
    ],
];
const CARDS = ["approval", "error"];
// A device code is ChatGPT's side card (2026-12-18): untitled, beside a
// face that moves aside, over the clock and date as every side card is.
const SIDE = ["link-code"];
// A connection's sign-in shows its words in the card, titled by itself.
const CONNECT = ["connect", "connect-done", "connect-failed"];

// The QR code: one code of the whole URL, modules of at least 4 px inside
// its 4-module quiet zone, clear of the face and every native surface.
async function checkQr(page, label, faces) {
    const qr = page.locator(".connect-qr svg");
    assert.equal(await qr.count(), 1, `${label} connect: one QR`);
    const box = await qr.boundingBox();
    const modules = Number(await qr.getAttribute("data-modules"));
    const viewBox = await qr.getAttribute("viewBox");
    assert.equal(viewBox, `-4 -4 ${modules + 8} ${modules + 8}`);
    const module = box.width / (modules + 8);
    assert.ok(module >= 4, `${label} connect: ${module} px modules`);
    assert.ok(!intersects(faces.face, box), `${label} connect: face clears QR`);
    for (const [surface, other] of Object.entries(await surfaces(page)))
        assert.ok(
            !intersects(box, other),
            `${label} connect: QR clears ${surface}`,
        );
    const text = await page.evaluate(() => document.body.textContent);
    assert.equal(text.includes("example.test"), false, `${label} URL hidden`);
    console.log(
        `RENDER ${label} connect QR ${JSON.stringify({ ...box, modules, module })}`,
    );
}

async function checkState(page, name, label) {
    const text = await page.locator("main").innerText();
    assert.doesNotMatch(
        text,
        /speaking|echo live ready|\bready\b|\bstart\b/i,
        `${label} ${name}: no state text`,
    );
    const native = await surfaces(page);
    const side = SIDE.includes(name);
    if (side) native.side = await page.locator(".signin-card").boundingBox();
    assert.ok(
        native.gear && (side || (native.clock && native.date)),
        `${name} chrome`,
    );
    assert.ok(native.side || !side, `${name} side card`);
    assert.equal(
        !!native.card,
        CARDS.includes(name) || CONNECT.includes(name),
        `${name} card`,
    );
    assert.equal(!!native.heading, CARDS.includes(name), `${name} heading`);
    // Time and date share one centre line along the bottom.
    const centre = (box) => box.x + box.width / 2;
    for (const key of ["clock", "date"])
        assert.ok(
            !native[key] || Math.abs(centre(native[key]) - width / 2) <= 1,
            `${name} ${key}`,
        );
    const faces = await faceBoxes(page);
    const boxes = Object.entries(native);
    for (const [surface, box] of boxes) {
        assert.ok(
            box.x >= 0 && box.y >= 0 && box.x + box.width <= width,
            `${label} ${name}: ${surface} inside the page`,
        );
        if (name !== "muted")
            assert.ok(
                !intersects(faces.face, box),
                `${label} ${name}: face clears ${surface}`,
            );
        for (const [other, prior] of boxes)
            if (other < surface)
                assert.ok(
                    !intersects(box, prior),
                    `${label} ${name}: ${surface} clears ${other}`,
                );
    }
    return faces;
}

async function renderStates(t, pack, label) {
    const page = await openScreen(t, { pack });
    const renders = [];
    let rest;
    for (const [name, state, clip, frame] of STATES) {
        await emit(page, state);
        await hold(page, `${clip}.webm`, frame);
        if (state.state === "link_code") {
            const details = page.locator(".details");
            assert.deepEqual(await details.locator("p").allTextContents(), [
                state.user_code,
                state.verification_uri,
                "Expires in 9 min",
            ]);
            assert.doesNotMatch(await details.innerText(), /\d{10}/);
            assert.equal(await details.locator("a").count(), 0);
        }
        const faces = await checkState(page, name, label);
        // The look check runs on every state; what it finds here is reported
        // (MCP connections Task 15), not failed.
        const qr = state.authorization_url ?? state.verification_uri;
        const look = await checkLook(page, { qr });
        for (const line of describeFindings(`${label} ${name}`, look))
            console.log(line);
        if (name === "ready") rest = faces;
        if (name === "connect") await checkQr(page, label, faces);
        renders.push(await shoot(page, `${label}-${name}`));
    }
    await matchReference(label, await sheet(renders));
    return rest;
}

test("render: the default face dominates every state, with time, gear and cards clear of it", async (t) => {
    const rest = await renderStates(t, { id, dir, manifest }, "default");
    // Round eyes, each at least 220 CSS px across, the pair spanning 60-70%.
    for (const eye of [rest.left, rest.right]) {
        assert.ok(eye.width >= 220, `eye ${eye.width} px wide`);
        const aspect = eye.width / eye.height;
        assert.ok(Math.abs(aspect - 1) <= 0.05, `eye aspect ${aspect}`);
    }
    const span = (rest.right.x + rest.right.width - rest.left.x) / width;
    assert.ok(span >= 0.6 && span <= 0.7, `eye pair spans ${span}`);
    console.log(`RENDER default eyes ${JSON.stringify(rest)}`);
});

test("render: a full-page avatar keeps the floating gear and the clock usable", async (t) => {
    const fixture = structuredClone(manifest);
    fixture.name = "fullpage";
    // A visible full-bleed backdrop proves the stage covers the whole page.
    fixture.layout.stage = {
        anchor: { x: 50, y: 50 },
        scale: 2,
        background: "#1d3557",
    };
    const pack = { id: "fullpage@1.0.0", dir, manifest: fixture };
    await renderStates(t, pack, "fullpage");
});

test("render: idle to speaking glides from any point of the idle loop, five times", async (t) => {
    const page = await openScreen(t, { pack: { id, dir, manifest } });
    const runs = await glideRuns(page, emit, hold);
    for (const run of runs) {
        // The new clip eases in while the old one fades out above it.
        assert.equal(run.glides, 2, JSON.stringify(run));
        assert.ok(run.jump <= 24, `centroid jumped ${JSON.stringify(run)}`);
        assert.equal(run.ended, "speaking.webm", JSON.stringify(run));
    }
    console.log(`RENDER glide ${JSON.stringify(runs)}`);
});

async function settingsLayout(page) {
    const panel = page.getByRole("region", { name: "Settings", exact: true });
    await panel.getByRole("tablist", { name: "Settings categories" }).waitFor();
    await panel.locator('.settings-fields[aria-busy="false"]').waitFor();
    return panel.evaluate((node) => {
        const rect = (selector) =>
            node.querySelector(selector).getBoundingClientRect();
        const titleBottom = rect(".settings-header").bottom;
        // The rail and the Accounts tab's rows start together.
        const accountsTop = rect(".settings-body").top;
        const status = rect(':scope > [role="status"]');
        return {
            accountsGap: accountsTop - titleBottom,
            statusTopGap: status.top - titleBottom,
            statusHeight: status.height,
            statusBottomGap: accountsTop - status.bottom,
        };
    });
}

function assertCompactSettings({ accountsGap, statusHeight }) {
    assert.equal(statusHeight, 0);
    assert.ok(
        accountsGap >= 0 && accountsGap <= 24,
        `Accounts gap: ${accountsGap} CSS px`,
    );
}

test("render: Settings with linked, unlinked and link-required accounts", async (t) => {
    const renders = [];
    for (const status of ["linked", "unconfigured", "link_required"]) {
        const page = await openScreen(t, {
            pack: { id, dir, manifest },
            settings: settingsBody(status),
        });
        await page.getByRole("button", { name: "Settings", exact: true }).tap();
        const layout = await settingsLayout(page);
        console.log(`RENDER Settings ${status} ${JSON.stringify(layout)}`);
        assertCompactSettings(layout);
        await page.getByRole("region", { name: "Port OS" }).waitFor();
        assert.doesNotMatch(
            await page.locator("main").innerText(),
            /settings loaded/i,
        );
        if (status === "linked") {
            await openSection(page, "Tasks and search");
            await page
                .getByLabel("Web search", { exact: true })
                .scrollIntoViewIfNeeded();
        }
        renders.push(await shoot(page, `settings-${status}`));
    }
    await matchReference("settings", await sheet(renders));
});

test("render: Settings wears the Port OS tokens in Manrope and fits 960x600 and 1280x800", async (t) => {
    const page = await openScreen(t, {
        pack: { id, dir, manifest },
        settings: settingsBody("linked"),
    });
    await page.getByRole("button", { name: "Settings", exact: true }).tap();
    await settingsLayout(page);
    await openSection(page, "Tasks and search");
    for (const [width, height] of [
        [960, 600],
        [1280, 800],
    ]) {
        await page.setViewportSize({ width, height });
        const look = await settingsLook(page);
        console.log(
            `RENDER Settings tokens ${width}x${height} ${JSON.stringify(look)}`,
        );
        assert.deepEqual(look.families, ["Manrope"]);
        assert.deepEqual(look.manrope, ["200 800 loaded"]);
        assert.equal(look.primary, token("PRIMARY"));
        assert.equal(look.primary, "rgb(255, 218, 54)");
        assert.equal(look.primaryText, token("PRIMARY_FOREGROUND"));
        assert.equal(look.background, token("BACKGROUND"));
        assert.equal(look.foreground, token("FOREGROUND"));
        assert.equal(look.inputBorder, token("INPUT"));
        assert.equal(look.inputRadius, "6px");
        assert.equal(look.saveRadius, "999px");
        assert.deepEqual(look.outside, []);
        // Settings keeps its 24 px side margins and 12 px top edge, the rows
        // sit beside the rail and bleed to the screen's right edge; nothing
        // scrolls the page itself.
        assert.deepEqual(look.panel.slice(0, 3), [24, 12, width - 24]);
        assert.ok(look.panel[3] <= height, JSON.stringify(look.panel));
        assert.ok(look.fields[0] > 24 + 200, JSON.stringify(look.fields));
        assert.equal(look.fields[2], width);
        assert.ok(look.fields[3] <= height, JSON.stringify(look.fields));
        assert.deepEqual(look.page, [width, height]);
    }
});

test("render: keyboard Settings keeps status above Accounts and returns to the live Link Code", async (t) => {
    const settings = settingsBody("linked");
    settings.body.restart_pending = true;
    const page = await openScreen(t, {
        pack: { id, dir, manifest },
        settings,
        pauseClock: true,
    });
    const challenge = STATES.find(([name]) => name === "link-code")[1];
    await emit(page, challenge);
    const lines = page.locator(".details p");
    assert.equal(await lines.last().textContent(), "Expires in 9 min");

    const gear = page.getByRole("button", { name: "Settings", exact: true });
    await page.keyboard.press("Tab");
    assert.equal(
        await gear.evaluate((node) => node === document.activeElement),
        true,
    );
    await page.keyboard.press("Enter");
    const back = page.getByRole("button", { name: "Back", exact: true });
    assert.equal(
        await back.evaluate((node) => node === document.activeElement),
        true,
    );

    const status = page
        .getByRole("region", { name: "Settings", exact: true })
        .getByRole("status");
    const populated = await settingsLayout(page);
    assert.equal(
        await status.innerText(),
        "Saved settings are waiting for a bridge restart.",
    );
    assert.equal(await status.isVisible(), true);
    console.log(`RENDER Settings restart pending ${JSON.stringify(populated)}`);
    assert.ok(populated.statusHeight > 0);
    assert.ok(populated.statusTopGap >= 0 && populated.statusBottomGap >= 0);

    await openSection(page, "Screen pack");
    await page
        .getByRole("button", { name: "Load screen packs", exact: true })
        .click();
    await status.filter({ hasText: /^Screen packs loaded$/ }).waitFor();
    const refresh = page.getByRole("button", {
        name: "Refresh packs",
        exact: true,
    });
    const selection = page.getByLabel("Screen pack", { exact: true });
    await selection.selectOption("default");
    await page.clock.runFor(4000);
    assert.equal(await status.textContent(), "");
    assertCompactSettings(await settingsLayout(page));
    assert.equal(await selection.inputValue(), "default");
    assert.equal(
        await refresh.evaluate((node) => node === document.activeElement),
        true,
    );

    await page.clock.runFor(56000);
    await page.keyboard.press("Escape");
    // The pack selection was never saved, so leaving asks; this visit drops it.
    await page.getByRole("button", { name: "Don't save" }).click();
    assert.equal(
        await gear.evaluate((node) => node === document.activeElement),
        true,
    );
    assert.deepEqual(await lines.allTextContents(), [
        challenge.user_code,
        challenge.verification_uri,
        "Expires in 8 min",
    ]);
    assert.equal(await lines.last().isVisible(), true);
});
