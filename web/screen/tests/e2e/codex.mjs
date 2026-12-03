// Use the same loopback HTTP and sideband provider as the pinned media tests.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(
    new URL(
        "../../../../crates/echo-bridge/tests/pinned_media/provider.py",
        import.meta.url,
    ),
);

function peer(t, executable, args, env) {
    const child = spawn(executable, args, {
        env,
        stdio: ["pipe", "pipe", "inherit"],
    });
    const exited = once(child, "close");
    const lines = createInterface({ input: child.stdout });
    const events = lines[Symbol.asyncIterator]();
    t.after(async () => {
        child.stdin.end();
        assert.deepEqual(await exited, [0, null]);
    });
    return {
        send(message) {
            child.stdin.write(JSON.stringify(message) + "\n");
        },
        async next() {
            const row = await events.next();
            assert.equal(
                row.done,
                false,
                `${executable} exited before its receipt`,
            );
            const message = JSON.parse(row.value);
            assert.equal(message.failure, undefined);
            return message;
        },
    };
}

export async function provider(t, remoteBinary) {
    const backend = peer(t, "python3", [script], {
        PATH: process.env.PATH,
        PYTHONDONTWRITEBYTECODE: "1",
    });
    const { origin } = await backend.next();
    assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
    let remote;
    return {
        origin,
        environment(home) {
            return {
                HOME: home,
                CODEX_REFRESH_TOKEN_URL_OVERRIDE: origin + "/token",
                HTTP_PROXY: origin,
                HTTPS_PROXY: origin,
                ALL_PROXY: origin,
                http_proxy: origin,
                https_proxy: origin,
                all_proxy: origin,
                NO_PROXY: "127.0.0.1",
                no_proxy: "127.0.0.1",
            };
        },
        async connected() {
            const { offer } = await backend.next();
            remote = peer(t, remoteBinary, [], {});
            remote.send({ offer });
            const { answer } = await remote.next();
            backend.send({ answer });
            assert.deepEqual(await remote.next(), { event: "remote.ready" });
        },
        async delegate(words) {
            backend.send({ browser_turn: words });
            return backend.next();
        },
        speak(frames = 25) {
            backend.send({ browser_reply: true });
            remote.send({ speak: frames });
        },
    };
}
