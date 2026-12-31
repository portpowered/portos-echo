// Signing a service in: on the phone, with a key, and with the user's own app.
import { test } from "node:test";
import assert from "node:assert/strict";
import { calls as allCalls } from "../../browser.mjs";
import { response } from "../../support/settings.mjs";
import {
    answer,
    body,
    connectionsPage,
    reads,
    saved,
    signin,
    writes,
} from "./fixture.mjs";

const PATH = "/settings/v2/connections";
const button = (page, name) => page.getByRole("button", { name, exact: true });
const card = (page, name) => page.getByRole("dialog", { name, exact: true });
const focused = (control) =>
    control.evaluate((node) => node === document.activeElement);
const connect = (name, auth) => [
    "POST",
    PATH,
    { operation: "connect", version: 2, name, auth },
];
const cancel = ["POST", PATH, { operation: "cancel", version: 2 }];

test("connections: a phone sign-in shows its code and countdown, polls while it waits, and says how it ended", async (t) => {
    const page = await connectionsPage(t, body());
    await button(page, "Linear Phone or key").tap();
    const dialog = card(page, "Connect Linear");
    await button(page, "Sign in on your phone").tap();
    await dialog.getByText("Getting the code…", { exact: true }).waitFor();
    // The bridge has no code yet: the page keeps asking.
    await page.clock.runFor(2000);
    await dialog.getByText("Getting the code…", { exact: true }).waitFor();
    await answer(page, body([], { signin: signin("linear", "signin") }));
    await dialog.getByRole("img", { name: "Sign-in code" }).waitFor();
    assert.match(await dialog.innerText(), /Expires in 4:5\d/);
    // The address carries the sign-in's state: it is only drawn as the code.
    assert.equal(
        (await page.content()).includes("phone.example.invalid"),
        false,
    );
    // Tab stays on the card, and only the phone can sign in there.
    await page.keyboard.press("Tab");
    assert.equal(await focused(dialog.getByRole("button")), true);
    assert.equal(await button(page, "Type it here").count(), 0);
    const before = await reads(page);
    await page.clock.runFor(3000);
    assert.equal(await reads(page), before + 3);

    // The phone is done: the bridge checks the service, then knows.
    await answer(page, body([saved("linear", "checking")]));
    assert.equal(await dialog.isVisible(), true);
    await answer(page, body([saved("linear", "connected")]));
    await dialog.getByText("Linear is connected", { exact: true }).waitFor();
    const settled = await reads(page);
    await page.clock.runFor(4000);
    assert.equal(await dialog.isVisible(), false);
    assert.equal(await reads(page), settled);
    assert.equal(await button(page, "Linear Phone or key").count(), 0);
    assert.deepEqual(await writes(page), [connect("linear", "oauth")]);
});

test("connections: a sign-in that waits for a conversation to end still gets its code", async (t) => {
    const page = await connectionsPage(t, body());
    const dialog = card(page, "Connect Notion");
    const waits = dialog.getByText(
        "The code comes when the conversation ends.",
    );
    const queued = body([saved("notion", "pending")]);
    await button(page, "Notion Phone").tap();
    // The bridge saves the service at once, and signs it in later.
    await answer(page, queued);
    await waits.waitFor();
    await page.clock.runFor(120_000);
    assert.equal(await waits.isVisible(), true);
    const signedOut = [saved("notion", "needs_signin")];
    await answer(page, body(signedOut, { signin: signin("notion", "signin") }));
    await dialog.getByRole("img", { name: "Sign-in code" }).waitFor();
    // The phone is done a moment before the service says so.
    await answer(page, body(signedOut));
    assert.equal(await dialog.getByText("did not connect").count(), 0);
    await answer(page, body([saved("notion", "connected")]));
    await dialog.getByText("Notion is connected", { exact: true }).waitFor();
});

test("connections: a sign-in already waiting for its code shows it when it comes", async (t) => {
    const page = await connectionsPage(t, body([saved("notion", "pending")]));
    await page.getByText("Ready after the conversation ends").waitFor();
    await page.clock.runFor(60_000);
    await answer(
        page,
        body([saved("notion", "needs_signin")], {
            signin: signin("notion", "signin"),
        }),
    );
    await card(page, "Connect Notion")
        .getByRole("img", { name: "Sign-in code" })
        .waitFor();
});

test("connections: a sign-in can be cancelled, expires, and gives the bridge's reason when it fails", async (t) => {
    const waiting = body([], { signin: signin("notion", "signin") });
    // One started by voice shows as the tab opens.
    const page = await connectionsPage(t, waiting);
    const dialog = card(page, "Connect Notion");
    await dialog.getByRole("img", { name: "Sign-in code" }).waitFor();
    // The bridge still reports it for one read after the cancel.
    await page.keyboard.press("Escape");
    assert.equal(await dialog.isVisible(), false);
    await page.clock.runFor(1000);
    assert.equal(await dialog.isVisible(), false);
    await answer(page, body());
    assert.deepEqual(await writes(page), [cancel]);
    assert.equal(
        await page.getByRole("region", { name: "Settings" }).isVisible(),
        true,
    );

    await button(page, "Notion Phone").tap();
    await answer(page, waiting);
    await page.clock.runFor(300_000);
    await dialog
        .getByText("This code expired. Cancel, then try again.")
        .waitFor();
    assert.equal(await dialog.getByRole("img").count(), 0);
    await answer(page, body([], { message: "Notion refused the sign-in." }));
    await dialog.getByText("Notion refused the sign-in.").waitFor();
    await page.clock.runFor(4000);
    assert.equal(await focused(button(page, "Notion Phone")), true);
    assert.equal(
        await page.locator(".connection-message").textContent(),
        "Notion refused the sign-in.",
    );

    // A refused start says why on the card as well.
    await response(page, { version: 2, message: "Another one waits." }, 409);
    await button(page, "Notion Phone").tap();
    await dialog.getByText("Another one waits.", { exact: true }).waitFor();
    // Leaving Settings ends the card and its reads.
    await button(page, "Close").tap();
    await button(page, "Back").tap();
    const left = await reads(page);
    await page.clock.runFor(60_000);
    assert.equal(await reads(page), left);
});

test("connections: a key typed on the Echo is sent once and never shown again", async (t) => {
    const page = await connectionsPage(t, body());
    await button(page, "GitHub Key").tap();
    const dialog = card(page, "Connect GitHub");
    // Where to make a key comes first, and starts nothing.
    await dialog.getByRole("img", { name: "Setup page" }).waitFor();
    assert.deepEqual(await writes(page), []);
    await button(page, "Next").tap();
    const waiting = body([], { signin: signin("github", "key") });
    await answer(page, waiting);
    await dialog
        .getByText("Scan with your phone and paste the key there.")
        .waitFor();
    await button(page, "Type it here").tap();
    const key = dialog.getByLabel("Key", { exact: true });
    assert.equal(await key.getAttribute("type"), "password");
    // The page's own keyboard types it, below the card.
    const board = page.getByRole("group", { name: "On-screen keyboard" });
    await board.getByRole("button", { name: "k", exact: true }).tap();
    assert.equal(await key.inputValue(), "k");
    const [save, keys] = await Promise.all(
        [button(page, "Save"), board].map((node) => node.boundingBox()),
    );
    assert.ok(save.y + save.height <= keys.y, "the keyboard covers Save");
    // A poll meanwhile leaves the field as it is.
    await page.clock.runFor(1000);
    assert.equal(await key.inputValue(), "k");

    await response(page, { version: 2, message: "Not a GitHub key." }, 422);
    await key.fill("SYNTHETIC_VALUE_1");
    await button(page, "Save").tap();
    await dialog.getByRole("alert").getByText("Not a GitHub key.").waitFor();
    assert.equal(await key.inputValue(), "");
    await response(page, null, 204);
    await key.fill("SYNTHETIC_VALUE_2");
    await button(page, "Save").tap();
    await dialog.getByText("Checking…", { exact: true }).waitFor();
    await answer(
        page,
        body([saved("github", "pending", { auth: "key", key_set: true })]),
    );
    await dialog
        .getByText("Github is ready after the conversation ends")
        .waitFor();
    assert.equal((await page.content()).includes("SYNTHETIC_VALUE"), false);
    const sent = (await allCalls(page)).filter(({ body }) =>
        body?.includes("SYNTHETIC_VALUE_2"),
    );
    assert.equal(sent.length, 1);
    assert.deepEqual((await writes(page)).slice(-1), [
        ["PUT", `${PATH}/github/key`, { version: 2, key: "SYNTHETIC_VALUE_2" }],
    ]);
});

test("connections: an own app shows its notice and steps first, then takes its id and secret and signs in", async (t) => {
    const page = await connectionsPage(t, body());
    const slack = button(page, "Slack Set up once");
    await slack.tap();
    const dialog = card(page, "Connect Slack");
    await dialog
        .getByText("Your workspace admin may have to approve the app.")
        .waitFor();
    await dialog
        .getByText("1. Make your own app on the service's page.")
        .waitFor();
    await dialog.getByRole("img", { name: "Setup page" }).waitFor();
    // Leaving here tells the bridge nothing: nothing was started.
    await button(page, "Cancel").tap();
    assert.equal(await focused(slack), true);
    assert.deepEqual(await writes(page), []);
    await slack.tap();
    await button(page, "Next").tap();
    await answer(page, body([], { signin: signin("slack", "app") }));
    await button(page, "Type it here").tap();
    await dialog.getByLabel("Client id").fill("synthetic-id");
    await dialog.getByLabel("Client secret").fill("SYNTHETIC_VALUE");
    await button(page, "Save").tap();
    // With its app saved, the same card asks the phone to sign in.
    await answer(page, body([], { signin: signin("slack", "signin", "two") }));
    await dialog.getByText("Scan with your phone to sign in.").waitFor();
    assert.deepEqual(await writes(page), [
        connect("slack", "own_app"),
        [
            "PUT",
            `${PATH}/slack/app`,
            {
                version: 2,
                client_id: "synthetic-id",
                client_secret: "SYNTHETIC_VALUE",
            },
        ],
    ]);
});
