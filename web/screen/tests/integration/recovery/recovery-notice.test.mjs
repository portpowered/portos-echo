import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { after, before, test } from "node:test";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { chromium } from "playwright";

const bridge = fileURLToPath(
    new URL("../../../../../target/debug/echo-bridge", import.meta.url),
);
const exec = promisify(execFile);
const token = "synthetic-screen-pair";
const warning = "bridge.toml: started from the last-known-good copy";
let browser;

before(async () => {
    browser = await chromium.launch({
        args: ["--disable-background-networking", "--no-proxy-server"],
    });
});
after(() => browser?.close());

// The real bridge probes this loopback satellite; it never opens a Live call.
async function satellite(t) {
    let socket;
    const server = createServer((peer) => {
        socket = peer;
        let input = Buffer.alloc(0);
        peer.on("data", (chunk) => {
            input = Buffer.concat([input, chunk]);
            for (let end; (end = input.indexOf(10)) !== -1;) {
                const header = JSON.parse(input.subarray(0, end));
                const length =
                    end +
                    1 +
                    (header.data_length ?? 0) +
                    (header.payload_length ?? 0);
                if (input.length < length) break;
                input = input.subarray(length);
                if (header.type === "describe") {
                    peer.write(
                        '{"type":"info","data":{"satellite":{"name":"synthetic"}}}\n',
                    );
                }
            }
        });
    });
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    t.after(() => {
        socket?.destroy();
        server.close();
    });
    return {
        port: server.address().port,
        mute(muted) {
            socket.write(
                JSON.stringify({ type: "hassmic-mute", data: { muted } }) +
                    "\n",
            );
        },
    };
}

async function installation(t) {
    const root = await mkdtemp(join(tmpdir(), "echo-recovery-notice-"));
    t.after(() => rm(root, { recursive: true, force: true }));
    const peer = await satellite(t);
    const config = join(root, "bridge.toml");
    const app = join(root, "app-server");
    await writeFile(
        config,
        [
            "[echo]",
            "host = '127.0.0.1'",
            "wyoming_port = " + peer.port,
            "[live]",
            "mode = 'api_key'",
            "credential_file = 'live-key'",
            "[agent]",
            "[mcp]",
            "[screen]",
            "listen = '127.0.0.1:0'",
            "pairing_token_file = 'screen-token'",
            "[audit]",
            "log_dir = 'audit'",
            "[codex]",
            "binary = '" + app + "'",
            "home = '" + join(root, "codex") + "'",
            "",
        ].join("\n"),
    );
    await writeFile(join(root, "screen-token"), token, { mode: 0o600 });
    await writeFile(join(root, "live-key"), "synthetic-api-key", {
        mode: 0o600,
    });
    await writeFile(
        app,
        [
            "#!" + process.execPath,
            "const { createInterface } = require('node:readline');",
            "const replies = {",
            "    initialize: {},",
            "    'account/login/start': { type: 'apiKey' },",
            "    'account/read': { account: { type: 'apiKey' }, requiresOpenaiAuth: true },",
            "    'thread/realtime/listVoices': { voices: { v3: ['cove'] } },",
            "};",
            "createInterface({ input: process.stdin }).on('line', (line) => {",
            "    const { id, method } = JSON.parse(line);",
            "    if (method === 'initialized') return;",
            "    if (!Object.hasOwn(replies, method)) process.exit(2);",
            "    process.stdout.write(JSON.stringify({ id, result: replies[method] }) + '\\n');",
            "});",
            "",
        ].join("\n"),
        { mode: 0o700 },
    );
    return { root, config, peer };
}

async function start(t, { root, config }) {
    const trace = join(root, "trace");
    await rm(trace, { force: true });
    const child = spawn(
        bridge,
        [
            "--config",
            config,
            "--trace",
            trace,
            "--health-listen",
            "127.0.0.1:0",
            "--live-loopback",
            "http://127.0.0.1:1",
            "--model-loopback",
            "http://127.0.0.1:1",
        ],
        { cwd: root, stdio: ["pipe", "pipe", "inherit"] },
    );
    const exited = once(child, "close");
    t.after(async () => {
        if (child.exitCode === null) child.stdin.end();
        await exited;
    });
    const lines = createInterface({ input: child.stdout });
    let ready = false;
    for await (const line of lines) {
        if (JSON.parse(line).event === "bridge.ready") {
            ready = true;
            break;
        }
    }
    assert.ok(ready, "bridge never became ready");
    const rows = (await readFile(trace, "utf8"))
        .trimEnd()
        .split("\n")
        .map((line) => JSON.parse(line));
    assert.equal(rows.filter((row) => row.event === "bridge.ready").length, 1);
    const address = rows.find(
        (row) => row.event === "screen.listening",
    ).address;
    assert.match(address, /^127\.0\.0\.1:\d+$/);
    return {
        origin: "http://" + address,
        async stop() {
            child.stdin.end();
            assert.deepEqual(await exited, [0, null]);
        },
    };
}

function dismissRequest(page, origin, authorized) {
    const query = authorized ? "?token=" + token : "";
    return page.request.post(origin + "/actions" + query, {
        data: { action: "dismiss" },
    });
}

for (const input of ["pointer", "keyboard"]) {
    test(
        "recovery notice clears by " + input + " and stays cleared",
        async (t) => {
            const setup = await installation(t);
            const first = await start(t, setup);
            await first.stop();
            await writeFile(setup.config, "invalid [ toml\n");
            const { origin, stop } = await start(t, setup);
            const context = await browser.newContext({
                serviceWorkers: "block",
            });
            t.after(() => context.close());
            await context.route("**/*", (route) =>
                new URL(route.request().url()).origin === origin
                    ? route.continue()
                    : route.abort(),
            );
            const page = await context.newPage();
            page.setDefaultTimeout(5000);
            const query = new URLSearchParams({
                events: "/events?token=" + token,
                actions: "/actions?token=" + token,
            });
            await page.goto(origin + "/?" + query);
            const notice = page.getByText(warning, { exact: true });
            const dismiss = page.getByRole("button", {
                name: "Dismiss",
                exact: true,
            });
            const begin = page.getByRole("button", {
                name: "Begin session",
                exact: true,
            });
            const visible = page.locator("[data-ui-state]");
            await notice.waitFor();
            const denied = await dismissRequest(page, origin, false);
            assert.equal(denied.status(), 401);
            assert.equal(await notice.isVisible(), true);

            if (input === "keyboard") {
                await dismiss.focus();
                await page.keyboard.press("Enter");
            } else {
                await dismiss.click();
            }
            await begin.waitFor();
            if (input === "keyboard") {
                assert.equal(
                    await page.locator(":focus").getAttribute("aria-label"),
                    "Begin session",
                );
            }
            assert.equal(await notice.count(), 0);
            assert.equal(await dismiss.count(), 0);
            const ready = await visible.getAttribute("data-seq");
            assert.equal(
                (await dismissRequest(page, origin, true)).status(),
                204,
            );
            await page.reload();
            await begin.waitFor();
            assert.equal(await visible.getAttribute("data-seq"), ready);

            setup.peer.mute(true);
            const muted = page.locator('[data-ui-state="muted"]');
            await muted.waitFor();
            const muteSeq = await muted.getAttribute("data-seq");
            assert.equal(
                (await dismissRequest(page, origin, true)).status(),
                204,
            );
            await page.reload();
            await muted.waitFor();
            assert.equal(await muted.getAttribute("data-seq"), muteSeq);
            setup.peer.mute(false);
            await begin.waitFor();
            assert.equal(await notice.count(), 0);

            const kill = ["kill", "--config", setup.config];
            assert.equal(
                (await exec(bridge, kill, { cwd: setup.root })).stdout,
                "kill-switch: on\n",
            );
            await page.getByText(/Kill switch enabled/).waitFor();
            assert.equal(
                (await exec(bridge, [...kill, "--clear"], { cwd: setup.root }))
                    .stdout,
                "kill-switch: off\n",
            );
            await begin.waitFor();
            assert.equal(await notice.count(), 0);
            await stop();
            console.log(
                "recovery notice (" +
                    input +
                    "): 401 unpaired, Dismiss to Ready, duplicate and muted state preserved, reload and later Ready clear",
            );
        },
    );
}
