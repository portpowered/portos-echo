// The page cases' world for `make e2e-a2ui` while the bridge cannot yet render
// (design section 7, step 4): the production screen server and settings owner
// in `screen_pack_fixture`, the generated default pack, and the page in
// headless Chromium at 960x600. The test plays the bridge: it sends A2UI
// messages with their replay exactly as the bridge will, and reads back every
// message the page posted to /a2ui/actions. Step 5 runs these cases through
// the real bridge and its fake runner instead.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { cp, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { height, width } from "./world.mjs";

const PAIRING = "synthetic-pack-pair";
const fixture = fileURLToPath(
    new URL(
        "../../../../target/debug/examples/screen_pack_fixture",
        import.meta.url,
    ),
);

/** Start the screen server with the default pack selected. */
export async function screen(t) {
    const root = await mkdtemp(join(tmpdir(), "echo-e2e-screen-"));
    t.after(() => rm(root, { recursive: true, force: true }));
    const pack = process.env.E2E_SCREEN_PACK;
    assert.ok(pack, "E2E_SCREEN_PACK names the generated default pack");
    const home = join(root, "home");
    await mkdir(join(home, "screens"), { recursive: true });
    await cp(pack, join(home, "screens", basename(pack)), { recursive: true });
    await writeFile(
        join(home, "settings.toml"),
        "screen_pack='" + basename(pack) + "'\n",
    );
    const child = spawn(fixture, [], { stdio: ["pipe", "pipe", "inherit"] });
    const exited = once(child, "exit");
    t.after(() => {
        if (child.exitCode === null) child.kill();
    });
    // Replies come in order; what the page posts can arrive between them.
    const replies = [];
    const waiting = [];
    const page = [];
    const pageWaiters = [];
    createInterface({ input: child.stdout }).on("line", (line) => {
        const value = JSON.parse(line);
        if ("page" in value) {
            page.push(value.page);
            for (const waiter of pageWaiters.splice(0)) waiter();
            return;
        }
        const waiter = waiting.shift();
        if (waiter) waiter(value);
        else replies.push(value);
    });
    // A fixture that exits (a message the contract refused) fails the case.
    let gone;
    const ended = exited.then(() => {
        gone = new Error("the screen fixture exited");
        for (const waiter of [...waiting.splice(0), ...pageWaiters.splice(0)])
            waiter();
    });
    void ended;
    const reply = () =>
        replies.length
            ? Promise.resolve(replies.shift())
            : gone
              ? Promise.reject(gone)
              : new Promise((resolve) => waiting.push(resolve)).then(
                    (value) => {
                        if (value === undefined) throw gone;
                        return value;
                    },
                );
    const command = (value) => child.stdin.write(JSON.stringify(value) + "\n");
    command({ home, ca: join(root, "absent-ca.pem") });
    const { ready } = await reply();
    assert.ok(Number.isInteger(ready));
    command({ state: { state: "ready", message: "" } });
    assert.deepEqual(await reply(), { sent: true });
    return {
        origin: `http://127.0.0.1:${ready}`,
        pairing: PAIRING,
        page,
        async state(state) {
            command({ state });
            assert.deepEqual(await reply(), { sent: true });
        },
        /** Send one message and the replay it leaves; resolves to the streams that took it. */
        async send(message, replay = [message]) {
            command({ a2ui: { message, replay } });
            const { a2ui } = await reply();
            return a2ui;
        },
        /** The first message the page posted that `match` accepts. */
        async posted(match) {
            for (;;) {
                const found = page.find(match);
                if (found) return found;
                if (gone) throw gone;
                await new Promise((resolve) => pageWaiters.push(resolve));
            }
        },
        async stop() {
            command({ stop: true });
            assert.deepEqual(await reply(), {
                stopped: true,
                restart_requested: false,
            });
            assert.deepEqual(await exited, [0, null]);
        },
    };
}

/** Open the paired page as the screen app does; `aborted` lists refused origins. */
export async function openScreen(t, browser, server, { init } = {}) {
    const context = await browser.newContext({
        viewport: { width, height },
        locale: "en-US",
        timezoneId: "UTC",
        hasTouch: true,
        serviceWorkers: "block",
    });
    t.after(() => context.close());
    await context.clock.setFixedTime(Date.parse("2026-11-21T09:41:00Z"));
    if (init) await context.addInitScript(init);
    const aborted = [];
    const streams = [];
    await context.route("**/*", (route) => {
        const url = new URL(route.request().url());
        if (url.origin === server.origin) {
            if (url.pathname === "/events") streams.push(url.search);
            return route.continue();
        }
        aborted.push(url.origin);
        return route.abort();
    });
    const page = await context.newPage();
    page.setDefaultTimeout(10000);
    const query = new URLSearchParams({
        events: "/events?token=" + server.pairing,
        actions: "/actions?token=" + server.pairing,
    });
    await page.goto(server.origin + "/?" + query);
    await page.evaluate(() => document.fonts.ready);
    return { page, aborted, streams };
}
