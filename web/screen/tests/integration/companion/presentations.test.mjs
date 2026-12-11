// The installed Companion plays every state's clip at 960x600 with nothing
// over her, a transparent Ready tap and a scrollable approval.
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdir } from "node:fs/promises";
import { visibleCharacterBoxes } from "../companion-geometry.mjs";
import { activeVideo, playing } from "../pack-session.mjs";
import {
    approval,
    id,
    installCompanion,
    openCompanion,
    presentations,
    useCompanion,
} from "./session.mjs";

const screenshots = "test-results/screenshots";
const viewport = { width: 960, height: 600 };

async function geometry(page, state) {
    // The layout is checked once the glide from the previous clip has ended
    // and the new clip has left the neutral frame it opens on.
    await page.waitForFunction(
        (selector) =>
            document.querySelector(selector)?.currentTime >= 0.4 &&
            !document.querySelector(".pack-stage video[data-leaving]"),
        activeVideo,
    );
    const art = await visibleCharacterBoxes(page);
    assert.ok(art.length, `${state}: decoded character is visible`);
    const characters = art.map((box) => ({ label: "character", ...box }));
    // The character fills the display's height, with text beside her head and
    // shoulders: each box is checked against her pixels in its own rows.
    const beside = async ({ top, bottom }) =>
        (await visibleCharacterBoxes(page, { top, bottom })).map((box) => ({
            label: "character",
            ...box,
        }));
    const { slots, buttons } = await page.evaluate(() => {
        const visible = (selector) =>
            [...document.querySelectorAll(selector)]
                .filter((element) => element.getClientRects().length)
                .map((element) => ({
                    label: element.className || element.textContent,
                    ...element.getBoundingClientRect().toJSON(),
                }));
        return {
            slots: visible(".screen-pack [data-pack-slot]"),
            buttons: visible(".screen-pack button, .settings-gear"),
        };
    });
    const overlap = (a, b) =>
        a.left < b.right &&
        b.left < a.right &&
        a.top < b.bottom &&
        b.top < a.bottom;
    const boxes = [...characters, ...slots, ...buttons];
    const { width, height } = viewport;
    for (const { left, top, right, bottom, label } of boxes)
        assert.ok(
            left >= 0 && top >= 0 && right <= width && bottom <= height,
            `${state}: ${label} bounds=${[left, top, right, bottom]}`,
        );
    // Ready's transparent hit area intentionally spans the pack content.
    const paintedButtons = buttons.filter(
        (button) => state !== "ready" || button.label !== "home-tap",
    );
    for (const [i, a] of slots.entries()) {
        // Time and date are drawn over the character, bottom right.
        const over = ["pack-clock", "pack-date"].includes(a.label);
        for (const b of [
            ...(over ? [] : await beside(a)),
            ...slots.slice(i + 1),
            ...paintedButtons,
        ]) {
            // The approval and error actions are native children of their card.
            if (
                ["approval", "error"].includes(state) &&
                a.label.includes("details") &&
                paintedButtons.includes(b) &&
                b.label !== "settings-gear"
            )
                continue;
            assert.ok(
                !overlap(a, b),
                `${state}: ${a.label} overlaps ${JSON.stringify(b)}`,
            );
        }
    }
    for (const button of paintedButtons)
        assert.ok(
            (await beside(button)).every(
                (character) => !overlap(button, character),
            ),
            `${state}: ${button.label} overlaps character`,
        );
    if (["ready", "connected"].includes(state)) {
        for (const label of ["pack-clock", "pack-date"]) {
            const box = slots.find((slot) => slot.label === label);
            assert.ok(
                box.top >= 0.7 * height &&
                    Math.abs(box.right - 0.96 * width) <= 2,
                `${state}: ${label} box=${JSON.stringify(box)}`,
            );
        }
    }
    console.log(`B2 art state=${state} boxes=${JSON.stringify(art)} overlap=0`);
}

async function checkReadyTap(f) {
    const tap = f.page.getByRole("button", {
        name: "Begin session",
        exact: true,
    });
    assert.deepEqual(
        await tap.evaluate((element) => {
            const style = getComputedStyle(element);
            return {
                background: style.backgroundColor,
                image: style.backgroundImage,
                border: style.borderWidth,
                shadow: style.boxShadow,
                text: element.textContent,
            };
        }),
        {
            background: "rgba(0, 0, 0, 0)",
            image: "none",
            border: "0px",
            shadow: "none",
            text: "",
        },
    );
    await tap.focus();
    await f.page.keyboard.press("Tab");
    await f.page.keyboard.press("Shift+Tab");
    assert.ok(
        await tap.evaluate((element) => {
            const { outlineStyle, outlineWidth } = getComputedStyle(element);
            return (
                element.matches(":focus-visible") &&
                outlineStyle === "solid" &&
                parseFloat(outlineWidth) > 0
            );
        }),
        "Ready tap area has a visible keyboard focus outline",
    );
    await f.page.keyboard.press("Enter");
    assert.deepEqual(await f.next(), {
        action: { action: "tap", target: "primary" },
    });
}

async function playPresentations(f) {
    const paths = [];
    for (const [state, role] of presentations) {
        await f.update(state);
        const file = await playing(f.page, `${role}.webm`, id);
        paths.push(`${state.state}=${file}`);
        await geometry(f.page, state.state);
        if (["ready", "approval", "link_code"].includes(state.state)) {
            await f.page.waitForFunction(
                (selector) =>
                    document.querySelector(selector)?.currentTime >= 0.5,
                activeVideo,
            );
            await f.page.screenshot({
                path: `${screenshots}/companion-${state.state}-960x600.png`,
            });
        }
        if (state.state === "ready") await checkReadyTap(f);
        if (state.state === "approval") {
            const long = {
                ...approval,
                id: "companion-long-approval",
                prompt: "Review this synthetic request before approving.\n".repeat(
                    18,
                ),
            };
            await f.update(long);
            const prompt = f.page.locator(".pack-approval > p");
            const allow = f.page.getByRole("button", {
                name: "Allow",
                exact: true,
            });
            assert.equal(
                await prompt.evaluate(
                    (element) => element.scrollHeight > element.clientHeight,
                ),
                true,
            );
            await prompt.hover();
            await f.page.mouse.wheel(0, 260);
            await f.page.waitForFunction(
                () =>
                    document.querySelector(".pack-approval > p").scrollTop > 0,
            );
            await allow.click({ trial: true });
            await prompt.focus();
            await f.page.keyboard.press("Tab");
            assert.equal(await f.page.locator(":focus").textContent(), "Allow");
            await f.page.keyboard.press("Enter");
            assert.deepEqual(await f.next(), {
                action: { action: "approve", id: long.id },
            });
        }
    }
    await f.update(presentations[0][0]);
    await playing(f.page, "idle.webm", id);
    await f.update({
        state: "emotion",
        name: "happy",
        frames: ["synthetic"],
        frame_ms: 50,
    });
    await playing(f.page, "happy.webm", id);
    // The face holds until the next state, then plays back to idle.
    await f.update(presentations[0][0]);
    await playing(f.page, "idle.webm", id);
    console.log(
        `B2 viewport=960x600 overlap=0 ${paths.join(" ")} ready_tap=transparent+focus+primary happy=held->idle long_approval=scroll+keyboard`,
    );
}

test("T3 Companion plays each state's clip at 960x600 with room for its native content", async (t) => {
    const f = await openCompanion(t, viewport);
    const { page } = f;
    const navigations = [];
    page.on("framenavigated", (frame) => {
        if (frame === page.mainFrame()) navigations.push(frame.url());
    });
    await mkdir(screenshots, { recursive: true });
    await installCompanion(f);
    await useCompanion(page);
    await playPresentations(f);
    assert.deepEqual(navigations, []);
    assert.deepEqual(f.outside, []);
    assert.deepEqual(f.peer.requests, ["/companion-0.2.3.screenpack.tar.gz"]);
});
