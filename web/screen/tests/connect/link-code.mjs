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

test("link_code shows a QR of the complete URI, else of the verification URI, and the code", async (t) => {
    const page = await pageFor(t, undefined, false, undefined, {
        viewport: { width: 960, height: 600 },
    });
    await page.clock.setSystemTime(NOW * 1000);
    for (const [seq, complete, url] of [
        [1, COMPLETE, COMPLETE],
        [2, undefined, VERIFY],
    ]) {
        await emit(page, frame(seq, linkCode(complete)));
        assert.equal(
            await page.getByRole("button", { name: "Cancel" }).count(),
            0,
        );
        assert.equal(await page.locator("svg").count(), 1);
        assert.equal(await page.locator(".details .link-qr svg").count(), 1);
        // The words stay as they were: the code, where to type it, the expiry.
        assert.deepEqual(await page.locator(".details p").allTextContents(), [
            "DEMO-CODE",
            VERIFY,
            "Expires in 9 min",
        ]);
        const expected = expectedModules(url);
        assert.deepEqual(await drawnModules(page), expected);
        // Modules of at least 4 px inside the 4-module quiet zone, in the card.
        const qr = await page.locator(".link-qr svg").boundingBox();
        assert.ok(qr.width / (expected.count + 8) >= 4, `QR ${qr.width} px`);
        assert.equal(Math.round(qr.width), Math.round(qr.height));
        const card = await page.locator(".details").boundingBox();
        assert.ok(qr.x >= card.x && qr.x + qr.width <= card.x + card.width);
        assert.ok(qr.y >= card.y && qr.y + qr.height <= card.y + card.height);
        // Beside the words, whole: nothing scrolls or clips the code.
        const words = await page.locator(".details p").last().boundingBox();
        assert.ok(qr.x >= words.x + words.width, "QR beside the words");
        assert.equal(
            await page
                .locator(".details")
                .evaluate((node) => node.scrollHeight <= node.clientHeight),
            true,
        );
        assert.ok(qr.y + qr.height <= 600);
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

/** The sign-in card's boxes, rounded to CSS px: [x, y, width, height]. */
const card = (page) =>
    page.evaluate(() => {
        const box = (node) => {
            if (!node) return null;
            const { x, y, width, height } = node.getBoundingClientRect();
            return [x, y, width, height].map(Math.round);
        };
        const card = document.querySelector(".signin-card");
        const code = card.querySelector(".openai-code");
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

// The Echo Show 5's 960x480 screen and the Show 8's 960x600: the setup card,
// ChatGPT's sign-in card and the link code's card each show whole, nothing
// under the screen's edge or scrolled out of its box.
test("setup, sign-in and link-code cards fit 960x480 and 960x600", async (t) => {
    for (const height of [480, 600]) {
        const page = await pageFor(t, undefined, true, undefined, {
            viewport: { width: 960, height },
        });
        await page.clock.setSystemTime(NOW * 1000);
        const whole = async (box, label) => {
            const at = await box.boundingBox();
            assert.ok(at.y >= 0 && at.y + at.height <= height, label);
            const hidden = await box.evaluate((node) =>
                [node, ...node.querySelectorAll("*")].some(
                    (part) => part.scrollHeight > part.clientHeight + 1,
                ),
            );
            assert.equal(hidden, false, `${label}: scrolled at ${height}`);
            return at;
        };
        const setup = (wifi) =>
            JSON.stringify({
                state: "setup",
                wifi,
                chatgpt: "todo",
                portos: "todo",
                muted: false,
            });
        for (const [seq, wifi] of [
            [1, "done"],
            [2, "todo"],
        ]) {
            await emit(page, frame(seq, setup(wifi)));
            const card = page.getByRole("region", { name: "Set up your Echo" });
            const box = await whole(card, `setup ${wifi}`);
            for (const button of await card.getByRole("button").all()) {
                const at = await button.boundingBox();
                assert.ok(at.y + at.height <= box.y + box.height, wifi);
                assert.ok(at.height >= 44, `${wifi}: ${at.height} px`);
            }
        }
        await emit(
            page,
            frame(
                3,
                JSON.stringify({
                    state: "open_ai_signin",
                    attempt_id: "attempt-1",
                    user_code: "DEMO-CODE",
                    verification_uri: VERIFY,
                    expires_at_unix: NOW + 540,
                    muted: false,
                }),
            ),
        );
        await whole(
            page.getByRole("region", { name: "ChatGPT sign-in" }),
            "sign-in",
        );
        await emit(page, frame(4, linkCode(COMPLETE)));
        const code = await whole(page.locator(".details"), "link code");
        const qr = await page.locator(".link-qr svg").boundingBox();
        assert.ok(qr.y + qr.height <= code.y + code.height, `QR at ${height}`);
    }
});
