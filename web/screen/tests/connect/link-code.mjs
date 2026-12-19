// T1: the Port OS link code with a QR code (MCP connections Task 12). The
// code is checked against the library's own module matrix: no decoder
// dependency.
import { test } from "node:test";
import assert from "node:assert/strict";
import qrcode from "qrcode-generator";
import { pageFor, emit, calls } from "../browser.mjs";
import { frame } from "../fixtures.mjs";

const NOW = 1_800_000_000;
const VERIFY = "https://example.invalid/verify";
const COMPLETE = `${VERIFY}?user_code=DEMO-CODE`;

function expectedModules(url) {
    const code = qrcode(0, "L");
    code.addData(url);
    code.make();
    const count = code.getModuleCount();
    const dark = [];
    for (let row = 0; row < count; row++)
        for (let col = 0; col < count; col++)
            if (code.isDark(row, col)) dark.push(`${col},${row}`);
    return { count, dark };
}

async function drawnModules(page) {
    return page.locator(".link-qr svg").evaluate((svg) => ({
        count: Number(svg.dataset.modules),
        dark: [
            ...svg
                .querySelector("path")
                .getAttribute("d")
                .matchAll(/M(\d+) (\d+)h1v1h-1z/g),
        ].map(([, col, row]) => `${col},${row}`),
    }));
}

const linkCode = (complete) =>
    JSON.stringify({
        state: "link_code",
        user_code: "DEMO-CODE",
        verification_uri: VERIFY,
        ...(complete ? { verification_uri_complete: complete } : {}),
        expires_at_unix: NOW + 540,
    });

/** The sign-in card's boxes, rounded to CSS px: [x, y, width, height]. */
const card = (page) =>
    page.evaluate(() => {
        const box = (node) => {
            if (!node) return null;
            const { x, y, width, height } = node.getBoundingClientRect();
            return [x, y, width, height].map(Math.round);
        };
        const card = document.querySelector(".signin-card");
        const code = card.querySelector(".device-code");
        return {
            card: box(card),
            qr: box(card.querySelector(".link-qr svg")),
            words: [...card.querySelectorAll(".details p")].map(box),
            buttons: [...card.querySelectorAll("button")].map(box),
            looks: [...card.querySelectorAll("button")].map((button) => [
                getComputedStyle(button).borderTopLeftRadius,
                getComputedStyle(button).backgroundColor,
            ]),
            code: code && [
                getComputedStyle(code).fontSize,
                getComputedStyle(code).fontWeight,
                getComputedStyle(code).userSelect,
            ],
            fits: [card, card.querySelector(".details")].every(
                (node) => node.scrollHeight <= node.clientHeight,
            ),
        };
    });

test("link_code shows a QR of the complete URI, else of the verification URI, and the code, on ChatGPT's card", async (t) => {
    const page = await pageFor(t, undefined, false, undefined, {
        viewport: { width: 960, height: 600 },
    });
    await page.clock.setSystemTime(NOW * 1000);
    for (const [seq, complete, url] of [
        [1, COMPLETE, COMPLETE],
        [2, undefined, VERIFY],
    ]) {
        await emit(page, frame(seq, linkCode(complete)));
        const signin = page.getByRole("region", { name: "Link Port OS" });
        assert.equal(await signin.getByRole("button").count(), 0);
        assert.equal(await page.locator("svg").count(), 1);
        assert.equal(await signin.locator(".details .link-qr svg").count(), 1);
        // ChatGPT's card, its look and its parts: no title, the QR, then the
        // code, where to type it and the expiry.
        assert.equal(await page.locator("h1").count(), 0);
        assert.deepEqual(await page.locator(".details p").allTextContents(), [
            "DEMO-CODE",
            VERIFY,
            "Expires in 9 min",
        ]);
        const expected = expectedModules(url);
        assert.deepEqual(await drawnModules(page), expected);
        const { qr, words, code, fits } = await card(page);
        assert.deepEqual(code, ["28px", "700", "text"]);
        // Modules of at least 4 px inside the 4-module quiet zone, whole.
        assert.ok(qr[2] / (expected.count + 8) >= 4, `QR ${qr[2]} px`);
        assert.equal(qr[2], qr[3]);
        assert.ok(
            words.every(([, y]) => y >= qr[1] + qr[3]),
            "words under",
        );
        assert.equal(fits, true);
    }

    // A stale code is never left to scan; the words stay to say it expired.
    await page.clock.runFor(540000);
    assert.equal(await page.locator(".link-qr").count(), 0);
    assert.deepEqual(await page.locator(".details p").allTextContents(), [
        "DEMO-CODE",
        VERIFY,
        "Expired",
    ]);
    await emit(page, frame(3));
    assert.equal(await page.locator(".link-qr").count(), 0);
    assert.deepEqual(await calls(page), []);
});

test("ChatGPT's sign-in is one side card: first its prompt, then the QR at its top, the code, the address and the countdown small under it", async (t) => {
    const page = await pageFor(t, undefined, false, undefined, {
        viewport: { width: 960, height: 600 },
    });
    await page.clock.setSystemTime(NOW * 1000);
    await emit(
        page,
        frame(
            1,
            JSON.stringify({
                state: "open_ai_relink",
                message: "Sign in to ChatGPT.",
                starting: false,
                muted: false,
            }),
        ),
    );
    // The side slot, as an A2UI side card's: from 45% of the width (432) to
    // the gear column's edge (948), under the gear's row; as tall as its
    // prompt and its button. No title anywhere.
    const prompt = await card(page);
    assert.deepEqual(prompt.card.slice(0, 3), [432, 96, 516]);
    assert.ok(prompt.card[3] < 160, `prompt card ${prompt.card}`);
    assert.equal(await page.getByRole("heading").count(), 0);
    await emit(
        page,
        frame(
            2,
            JSON.stringify({
                state: "open_ai_signin",
                attempt_id: "attempt-1",
                user_code: "DEMO-CODE",
                verification_uri: VERIFY,
                expires_at_unix: NOW + 300,
                muted: false,
            }),
        ),
    );
    assert.equal(await page.locator(".signin-card").count(), 1);
    assert.equal(await page.getByRole("heading").count(), 0);
    assert.equal(await page.locator("svg").count(), 1);
    assert.equal(
        await page.locator(".details .link-qr svg").getAttribute("aria-label"),
        "ChatGPT sign-in code",
    );
    assert.deepEqual(await drawnModules(page), expectedModules(VERIFY));
    assert.deepEqual(await page.locator(".details p").allTextContents(), [
        "DEMO-CODE",
        VERIFY,
        "Expires in 5 min",
    ]);
    const shown = await card(page);
    // The same slot, now its whole height: down to 12 px above the bottom.
    assert.deepEqual(shown.card, [432, 96, 516, 492]);
    // The QR is the card's main part: square, at its top inside the 12 px
    // padding and 2 px border, centred, as large as the card leaves it.
    const [x, y, size, height] = shown.qr;
    assert.equal(size, height);
    assert.equal(y, 96 + 14);
    assert.ok(Math.abs(x + size / 2 - (432 + 516 / 2)) <= 1, `QR ${shown.qr}`);
    assert.ok(size >= 280, `QR ${size} px`);
    // Under it, small: the code (bold, selectable), the address, the time.
    for (const words of shown.words) assert.ok(words[1] >= y + size);
    assert.deepEqual(shown.code, ["28px", "700", "text"]);
    assert.ok(shown.words.slice(1).every((words) => words[3] <= 30));
    // Two compact buttons under the words, side by side: 44 px targets.
    const last = shown.words.at(-1);
    for (const [, top, width, tall] of shown.buttons) {
        assert.ok(top >= last[1] + last[3]);
        assert.ok(tall >= 44 && tall < 64 && width >= 44, `${shown.buttons}`);
    }
    assert.equal(shown.buttons[0][1], shown.buttons[1][1]);
    // Settings buttons: pills, Cancel secondary, Get a new code primary.
    const [cancel, renew] = shown.looks;
    assert.deepEqual([cancel[0], renew[0]], ["999px", "999px"]);
    assert.notEqual(cancel[1], renew[1]);
    assert.ok(shown.fits);
    // A stale code is never left to scan: the QR, the code and the controls
    // go, and the card is as tall as what it still says.
    await page.clock.runFor(300000);
    assert.equal(await page.locator(".link-qr").count(), 0);
    assert.deepEqual(await page.locator(".details p").allTextContents(), [
        "Expired",
    ]);
    const expired = await card(page);
    assert.deepEqual(expired.buttons, []);
    assert.deepEqual(expired.card.slice(0, 3), [432, 96, 516]);
    assert.ok(expired.card[3] < 100, `expired card ${expired.card}`);
});

test("setup shares the Settings rows, gates account actions and clears on disconnect", async (t) => {
    const page = await pageFor(
        t,
        undefined,
        true,
        async (page) => {
            await page.evaluate(() => {
                document.documentElement.setAttribute(
                    "data-echo-screen-chrome",
                    "page",
                );
                const meta = document.createElement("meta");
                meta.name = "echo-wifi";
                meta.content = "v1";
                document.head.append(meta);
            });
        },
        { viewport: { width: 960, height: 600 } },
    );
    const show = (seq, wifi, chatgpt = "todo") =>
        emit(
            page,
            frame(
                seq,
                JSON.stringify({
                    state: "setup",
                    wifi,
                    chatgpt,
                    portos: "todo",
                    muted: true,
                }),
            ),
        );
    await emit(page, frame(1, '{"state":"muted"}'));
    await show(2, "todo");
    const setup = page.getByRole("region", { name: "Set up your Echo" });
    assert.equal(await setup.isVisible(), true);
    assert.equal(await page.locator(".band-muted").count(), 1);
    const host = await page.locator(".screen-presentation").boundingBox();
    assert.equal(
        Math.round((await setup.boundingBox()).x),
        Math.round(host.x + host.width * 0.45),
    );
    assert.deepEqual(
        await setup.locator(".settings-item-header h3").allTextContents(),
        ["Wi-Fi", "ChatGPT", "Port OS"],
    );
    const buttons = setup.locator(".settings-actions button");
    assert.deepEqual(
        await buttons.evaluateAll((nodes) =>
            nodes.map((n) => [n.disabled, n.className]),
        ),
        [
            [false, ""],
            [true, ""],
            [true, ""],
        ],
    );
    const click = (node) => node.evaluate((button) => button.click());
    await click(buttons.first());
    assert.equal(
        await page.locator(".wifi-settings").evaluate((n) => n.open),
        true,
    );
    await click(page.getByRole("button", { name: "Back", exact: true }));
    assert.equal(await setup.isVisible(), true);
    assert.equal(await buttons.nth(1).isDisabled(), true);
    await show(3, "unavailable");
    assert.deepEqual(await setup.locator("h3").allTextContents(), [
        "ChatGPT",
        "Port OS",
    ]);
    await click(buttons.first());
    await click(buttons.last());
    assert.deepEqual(
        (await calls(page))
            .filter((call) => new URL(call.url).pathname === "/actions")
            .map((call) => JSON.parse(call.body)),
        [
            { action: "setup_wifi" },
            { action: "setup_chatgpt" },
            { action: "setup_portos" },
        ],
    );
    await show(4, "done", "done");
    assert.deepEqual(
        await setup.locator(".settings-actions").allTextContents(),
        ["✓ Done", "✓ Done", "Link"],
    );
    await page.evaluate(() => window.streams[0].onerror());
    assert.equal(await setup.count(), 0);
    assert.equal(
        await page.locator(".screen-bridge-status").textContent(),
        "Waiting for bridge",
    );
});

test("only a setup-started Port OS challenge can be cancelled", async (t) => {
    const page = await pageFor(t);
    const state = { ...JSON.parse(linkCode()), attempt_id: "active" };
    await emit(page, frame(1, JSON.stringify(state)));
    await page
        .getByRole("button", { name: "Cancel" })
        .evaluate((button) => button.click());
    assert.deepEqual(JSON.parse((await calls(page))[0].body), {
        action: "cancel_portos_link",
        attempt_id: "active",
    });
});

// Sized from the screen it is on, not from a device name: the Echo Show 5's
// 960x480 and less its system bars (about 428 to 454 px), the Show 8's
// 960x600 and a portrait screen. The setup card and the one device-code card,
// ChatGPT's and Port OS's alike, each show whole: nothing under the screen's
// edge or scrolled out of its box, the QR whole at 4 px a module or more,
// the words and the buttons beside or under it, never on it.
const SIZES = [
    [960, 428],
    [960, 440],
    [960, 454],
    [960, 480],
    [960, 600],
    [600, 960],
];

async function whole(page, box, label) {
    const { width, height } = page.viewportSize();
    const at = await box.boundingBox();
    assert.ok(at.x >= 0 && at.x + at.width <= width, label);
    assert.ok(at.y >= 0 && at.y + at.height <= height, label);
    const hidden = await box.evaluate((node) =>
        [node, ...node.querySelectorAll("*")].some(
            (part) => part.scrollHeight > part.clientHeight + 1,
        ),
    );
    assert.equal(hidden, false, `${label}: scrolled at ${width}x${height}`);
    return at;
}

const inside = (a, b) =>
    a.x >= b.x - 0.5 &&
    a.y >= b.y - 0.5 &&
    a.x + a.width <= b.x + b.width + 0.5 &&
    a.y + a.height <= b.y + b.height + 0.5;
const apart = (a, b) =>
    a.x + a.width <= b.x + 0.5 ||
    b.x + b.width <= a.x + 0.5 ||
    a.y + a.height <= b.y + 0.5 ||
    b.y + b.height <= a.y + 0.5;

async function deviceCard(page, name, url, label) {
    const region = page.getByRole("region", { name });
    const box = await whole(page, region, label);
    const qr = await region.locator(".link-qr svg").boundingBox();
    const modules = expectedModules(url).count + 8;
    assert.ok(qr.width / modules >= 4, `${label}: QR ${qr.width} px`);
    assert.ok(inside(qr, box), `${label}: QR inside`);
    for (const part of [
        ...(await region.locator(".details p").all()),
        ...(await region.getByRole("button").all()),
    ]) {
        const at = await part.boundingBox();
        assert.ok(inside(at, box) && apart(at, qr), `${label}: ${at.y}`);
    }
    for (const button of await region.getByRole("button").all())
        assert.ok((await button.boundingBox()).height >= 44, label);
    return { box, qr };
}

test("the setup card and the device-code card fit 960x428 to 960x600 and a portrait screen", async (t) => {
    const signin = `${VERIFY}/codex/device`;
    const link = `${VERIFY}/oauth/device/?user_code=DEMO-CODE`;
    const shapes = {};
    for (const [width, height] of SIZES) {
        const size = `${width}x${height}`;
        const page = await pageFor(t, undefined, true, undefined, {
            viewport: { width, height },
        });
        await page.clock.setSystemTime(NOW * 1000);
        for (const [seq, wifi] of [
            [1, "done"],
            [2, "todo"],
        ]) {
            const setup = {
                state: "setup",
                ...{ wifi, chatgpt: "todo", portos: "todo", muted: false },
            };
            await emit(page, frame(seq, JSON.stringify(setup)));
            const card = page.getByRole("region", { name: "Set up your Echo" });
            const box = await whole(page, card, `setup ${size}`);
            for (const button of await card.getByRole("button").all()) {
                const at = await button.boundingBox();
                assert.ok(inside(at, box) && at.height >= 44, size);
            }
        }
        const code = {
            user_code: "DEMO-CODE",
            expires_at_unix: NOW + 540,
            attempt_id: "attempt-1",
        };
        const chatgpt = { state: "open_ai_signin", muted: false };
        await emit(
            page,
            frame(
                3,
                JSON.stringify({
                    ...chatgpt,
                    ...code,
                    verification_uri: signin,
                }),
            ),
        );
        const a = await deviceCard(
            page,
            "ChatGPT sign-in",
            signin,
            `ChatGPT ${size}`,
        );
        // A setup-started Port OS code, its address as long as Port OS's own.
        await emit(
            page,
            frame(
                4,
                JSON.stringify({ ...JSON.parse(linkCode(link)), ...code }),
            ),
        );
        const b = await deviceCard(
            page,
            "Link Port OS",
            link,
            `Port OS ${size}`,
        );
        // One card: the same box, the QR as large and in the same column
        // as ChatGPT's (its words' height may move it up or down).
        assert.deepEqual(
            [b.box.x, b.box.y, b.box.width, b.box.height, b.qr.x, b.qr.width],
            [a.box.x, a.box.y, a.box.width, a.box.height, a.qr.x, a.qr.width],
        );
        const words = await page.locator(".device-code-words").boundingBox();
        shapes[size] = words.x >= b.qr.x + b.qr.width ? "beside" : "under";
    }
    // A short screen sets the words beside the QR; a tall card, under it.
    assert.deepEqual(shapes, {
        "960x428": "beside",
        "960x440": "beside",
        "960x454": "beside",
        "960x480": "beside",
        "960x600": "under",
        "600x960": "under",
    });
});
