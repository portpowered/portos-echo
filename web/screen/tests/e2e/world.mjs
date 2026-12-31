// The full-stack world for `make e2e-a2ui`: the real echo-bridge binary with
// its in-process screen server and the page bundle built from this commit,
// headless Chromium at 960x600 on the paired screen URL, a loopback Wyoming
// satellite and embedded Codex talking to a loopback Live and model provider.
// The browser aborts any request off the bridge's origin
// unless a case routes that host to a loopback stub.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { cp, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";
import { provider } from "./codex.mjs";
import { satellite } from "./satellite.mjs";

export const width = 960;
export const height = 600;
export const shots = "test-results/screenshots/e2e";
const target = new URL("../../../../target/debug/", import.meta.url);
const bridgeBinary = fileURLToPath(new URL("echo-bridge", target));
const remoteBinary = fileURLToPath(new URL("examples/live_remote", target));
const PAIRING = "e2e-pairing-synthetic";

export async function launchBrowser() {
    return chromium.launch({
        headless: true,
        // The screen app lets media play without a gesture (design 4.3).
        args: [
            "--disable-background-networking",
            "--no-proxy-server",
            "--autoplay-policy=no-user-gesture-required",
        ],
    });
}

function config({ wyoming, codexHome, home, extra, screen, idleSeconds }) {
    return [
        "wake_earcon = false",
        "[home]",
        "dir = '" + home + "'",
        "agent_tools = false",
        "[echo]",
        "host = '127.0.0.1'",
        "wyoming_port = " + wyoming,
        "[live]",
        "mode = 'api_key'",
        "protocol = 'live'",
        "credential_file = 'live-key'",
        "session_idle_seconds = " + idleSeconds,
        "[agent]",
        "[mcp]",
        "[screen]",
        "listen = '127.0.0.1:0'",
        "pairing_token_file = 'screen-token'",
        ...(screen ?? []),
        "[audit]",
        "log_dir = 'audit'",
        "[codex]",
        "home = '" + codexHome + "'",
        "delegate_model = 'gpt-5.4'",
        "web_search = 'disabled'",
        ...(extra ?? []),
        "",
    ].join("\n");
}

/**
 * Parse the bridge's JSONL trace as read while the bridge may still be
 * writing it. Every newline-terminated line is a complete row and must parse.
 * The text after the last newline is a row still being written: it counts
 * only once it parses, and a later read picks it up otherwise.
 */
export function parseTrace(text) {
    const lines = text.split("\n");
    const tail = lines.pop() ?? "";
    const rows = lines.filter(Boolean).map((line) => JSON.parse(line));
    if (tail) {
        try {
            rows.push(JSON.parse(tail));
        } catch {
            // Partly written; the next read sees the whole row.
        }
    }
    return rows;
}

/** Read the bridge's JSONL trace. */
export async function readTrace(path) {
    return parseTrace(await readFile(path, "utf8").catch(() => ""));
}

/**
 * Start the satellite, provider and embedded bridge, ready to pair.
 * `extra` appends lines to bridge.toml; `screen` adds lines to its [screen].
 */
export async function world(
    t,
    { extra, screen, simClock = false, idleSeconds = 120 } = {},
) {
    const root = await mkdtemp(join(tmpdir(), "echo-e2e-a2ui-"));
    t.after(() => rm(root, { recursive: true, force: true }));
    const peer = await satellite(t);
    const codex = await provider(t, remoteBinary);
    const codexHome = join(root, "codex");
    // The generated default pack, as the Echo shows its face.
    const home = join(root, "home");
    const pack = process.env.E2E_SCREEN_PACK;
    assert.ok(pack, "E2E_SCREEN_PACK names the generated default pack");
    await mkdir(join(home, "screens"), { recursive: true });
    await cp(pack, join(home, "screens", basename(pack)), { recursive: true });
    await writeFile(
        join(home, "settings.toml"),
        "screen_pack='" + basename(pack) + "'\n",
    );
    const configPath = join(root, "bridge.toml");
    await writeFile(
        configPath,
        config({
            wyoming: peer.port,
            codexHome,
            home,
            extra,
            screen,
            idleSeconds,
        }),
    );
    await writeFile(join(root, "screen-token"), PAIRING, { mode: 0o600 });
    await writeFile(join(root, "live-key"), "synthetic-api-key", {
        mode: 0o600,
    });
    const tracePath = join(root, "trace");
    const child = spawn(
        bridgeBinary,
        [
            "--config",
            configPath,
            "--trace",
            tracePath,
            "--health-listen",
            "127.0.0.1:0",
            "--live-loopback",
            codex.origin,
            "--model-loopback",
            codex.origin,
            ...(simClock ? ["--sim-clock", "--sim-epoch", "1795254060"] : []),
        ],
        {
            cwd: root,
            env: codex.environment(root),
            stdio: ["pipe", "pipe", "inherit"],
        },
    );
    const exited = once(child, "close");
    let closed = false;
    codex.settleWith(async (id) => {
        for (; !closed; await delay(20)) {
            const rows = (await readTrace(tracePath)).filter(
                (row) => row.delegation_id === id,
            );
            const resolved = rows.find(
                (row) => row.event === "delegation.resolved",
            );
            if (resolved)
                return {
                    completed: resolved.outcome === "completed",
                    answers: rows
                        .filter((row) => row.event === "delegation.tool")
                        .map((row) => row.response),
                };
        }
        return null;
    });
    t.after(async () => {
        closed = true;
        if (child.exitCode === null) child.stdin.end();
        await exited;
    });
    const lines = createInterface({ input: child.stdout });
    const events = lines[Symbol.asyncIterator]();
    async function expectEvent(name) {
        for (let next; !(next = await events.next()).done;) {
            const event = JSON.parse(next.value);
            if (event.event === name) return event;
        }
        assert.fail("the bridge exited before " + name);
    }
    await expectEvent("bridge.ready");
    if (!simClock) lines.close();
    await peer.ready;
    const rows = await readTrace(tracePath);
    const address = rows.find(
        (row) => row.event === "screen.listening",
    )?.address;
    assert.match(address ?? "", /^127\.0\.0\.1:\d+$/);
    return {
        root,
        origin: "http://" + address,
        pairing: PAIRING,
        satellite: peer,
        codex,
        trace: () => readTrace(tracePath),
        async advance(milliseconds) {
            assert.ok(simClock);
            child.stdin.write(
                JSON.stringify({ action: "advance_clock", milliseconds }) +
                    "\n",
            );
            assert.equal(
                (await expectEvent("bridge.clock_advanced")).milliseconds,
                milliseconds,
            );
        },
        async stop() {
            child.stdin.end();
            assert.deepEqual(await exited, [0, null]);
        },
    };
}

/**
 * Open the paired page as the screen app does. Requests off the bridge's
 * origin are aborted unless `stubs` maps their origin to a route handler;
 * `aborted` lists every aborted URL so a case can assert it stayed empty;
 * `streams` lists the query of every events stream the page opened;
 * `posted` resolves to the first message the page posted to /a2ui/actions
 * that `match` accepts. `init` runs in the page before its own scripts.
 */
export async function openPage(
    t,
    browser,
    bridge,
    { stubs = {}, init, fakeTimers = false } = {},
) {
    const context = await browser.newContext({
        viewport: { width, height },
        locale: "en-US",
        timezoneId: "UTC",
        hasTouch: true,
        serviceWorkers: "block",
    });
    t.after(() => context.close());
    // The page's date is fixed for screenshots; timers and media keep running.
    const time = Date.parse("2026-11-21T09:41:00Z");
    if (fakeTimers) await context.clock.install({ time });
    else await context.clock.setFixedTime(time);
    if (init) await context.addInitScript(init);
    const aborted = [];
    const streams = [];
    const messages = [];
    const waiters = [];
    await context.route("**/*", (route) => {
        const url = new URL(route.request().url());
        if (url.origin === bridge.origin) {
            if (url.pathname === "/events") streams.push(url.search);
            if (url.pathname === "/a2ui/actions") {
                messages.push(route.request().postDataJSON());
                for (const waiter of waiters.splice(0)) waiter();
            }
            return route.continue();
        }
        const stub = stubs[url.origin];
        if (stub) return stub(route);
        aborted.push(url.origin);
        return route.abort();
    });
    const page = await context.newPage();
    page.setDefaultTimeout(10000);
    const query = new URLSearchParams({
        events: "/events?token=" + PAIRING,
        actions: "/actions?token=" + PAIRING,
    });
    await page.goto(bridge.origin + "/?" + query);
    // The first state frame arrives on the a2ui=1 stream: the page is attached,
    // so a wake after this is offered the screen tools (design 4.4).
    await page.locator("[data-ui-state]").waitFor();
    await page.evaluate(() => document.fonts.ready);
    async function posted(match) {
        for (;;) {
            const found = messages.find(match);
            if (found) return found;
            await new Promise((resolve) => waiters.push(resolve));
        }
    }
    return { page, aborted, streams, messages, posted };
}

export async function shoot(page, name) {
    await mkdir(dirname(`${shots}/${name}.png`), { recursive: true });
    return page.screenshot({ path: `${shots}/${name}.png` });
}
