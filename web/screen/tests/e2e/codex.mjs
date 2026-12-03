// The fake Codex app server, reached through codex-pipe.cjs. It plays both
// sides the bridge talks to through Codex: the Live voice session (realtime
// start, the media answer from live_remote, handoffs and spoken replies) and
// the delegated runner (turns and dynamic tool calls). It records every
// request so cases can assert what the bridge offered and answered.
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:net";
import { createInterface } from "node:readline";

const THREAD = "e2e-thread";

export async function fakeCodex(t, remoteBinary) {
    const requests = [];
    // Every request the fake Codex sent the bridge, by method.
    const sent = [];
    const pending = new Map();
    const listeners = [];
    let socket;
    let threadStart;
    let remote;
    // Every live_remote this call spawned: a restarted call spawns another.
    const remotes = [];
    let remoteReady;
    let nextId = 0;
    let nextTurn = 0;
    let attached;
    const connection = new Promise((resolve) => (attached = resolve));

    const server = createServer((peer) => {
        socket = peer;
        const lines = createInterface({ input: peer });
        let first = true;
        lines.on("line", (line) => {
            const message = JSON.parse(line);
            if (first) {
                first = false;
                attached(message.argv);
                return;
            }
            handle(message);
        });
    });
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    t.after(() => {
        for (const each of remotes) each.stdin.end();
        socket?.destroy();
        server.close();
    });

    function emit(value) {
        socket.write(JSON.stringify(value) + "\n");
    }
    function notify(method, params) {
        emit({ method, params: { threadId: THREAD, ...params } });
    }
    function reply(request, result) {
        emit({ id: request.id, result });
    }

    async function answer(offer) {
        remote = spawn(remoteBinary, [], {
            stdio: ["pipe", "pipe", "inherit"],
        });
        remotes.push(remote);
        const lines = createInterface({ input: remote.stdout });
        const events = lines[Symbol.asyncIterator]();
        remote.stdin.write(JSON.stringify({ offer }) + "\n");
        const { value } = await events.next();
        remoteReady = (async () => {
            for (let next; !(next = await events.next()).done;)
                if (JSON.parse(next.value).event === "remote.ready") return;
            throw new Error("live_remote exited before media readiness");
        })();
        return JSON.parse(value).answer;
    }

    async function handle(message) {
        if (!("method" in message)) {
            pending.get(message.id)?.(message);
            pending.delete(message.id);
            return;
        }
        requests.push({ method: message.method, params: message.params });
        for (const listener of listeners.splice(0)) listener();
        switch (message.method) {
            case "initialize":
                return reply(message, {});
            case "initialized":
                return undefined;
            case "account/read":
                return reply(message, {
                    account: { type: "apiKey" },
                    requiresOpenaiAuth: true,
                });
            case "account/login/start":
                return reply(message, { type: "apiKey" });
            case "thread/realtime/listVoices":
                return reply(message, { voices: { v3: ["cove"] } });
            case "thread/start":
                threadStart = message.params;
                return reply(message, { thread: { id: THREAD } });
            case "thread/realtime/start": {
                const sdp = await answer(message.params.transport.sdp);
                notify("thread/realtime/sdp", { sdp });
                return reply(message, {});
            }
            // A screen action's text, or a started session's first text.
            case "thread/realtime/appendText":
                return reply(message, {});
            case "turn/interrupt":
                reply(message, {});
                return notify("turn/completed", {
                    turn: { id: message.params.turnId, status: "interrupted" },
                });
            case "thread/realtime/stop":
                notify("thread/realtime/closed", {});
                return reply(message, {});
            default:
                throw new Error("fake Codex: unexpected " + message.method);
        }
    }

    // A request from Codex to the bridge; resolves with the bridge's answer.
    function request(method, params) {
        const id = "e2e-" + nextId++;
        sent.push(method);
        const answered = new Promise((resolve) => pending.set(id, resolve));
        emit({ id, method, params: { threadId: THREAD, ...params } });
        return answered;
    }

    return {
        port: server.address().port,
        connection,
        requests,
        sent,
        /** Every user text the bridge appended to the call, in order. */
        texts: () =>
            requests
                .filter(
                    (request) =>
                        request.method === "thread/realtime/appendText" &&
                        request.params.role === "user",
                )
                .map((request) => request.params.text),
        /** Resolves once the bridge has appended `count` user texts. */
        async appended(count) {
            while (this.texts().length < count)
                await new Promise((resolve) => listeners.push(resolve));
            return this.texts();
        },
        /**
         * Every instruction text the bridge sent at thread starts and Live
         * starts, joined: what the models are told before any tool call.
         */
        instructions: () =>
            requests
                .filter((request) =>
                    ["thread/start", "thread/realtime/start"].includes(
                        request.method,
                    ),
                )
                .map((request) =>
                    [
                        request.params.baseInstructions,
                        request.params.developerInstructions,
                        request.params.instructions,
                        request.params.prompt,
                    ]
                        .filter((text) => typeof text === "string")
                        .join("\n"),
                )
                .join("\n"),
        /** The dynamic tools the bridge offered at thread start. */
        tools: () => threadStart?.dynamicTools.map((tool) => tool.name),
        /** Resolves once the bridge has sent `method`. */
        async requested(method) {
            while (!requests.some((request) => request.method === method))
                await new Promise((resolve) => listeners.push(resolve));
        },
        /** Resolves when the Live media path is connected. */
        async connected() {
            await this.requested("thread/realtime/start");
            while (!remoteReady)
                await new Promise((resolve) => setTimeout(resolve, 10));
            await remoteReady;
        },
        /**
         * The voice model hands the user's words to a delegated runner, whose
         * turn makes each tool call in order. Returns the bridge's answers.
         */
        async delegate(words, calls) {
            const turn = "e2e-turn-" + nextTurn++;
            notify("thread/realtime/itemAdded", {
                item: {
                    type: "handoff_request",
                    handoff_id: "handoff-" + turn,
                    item_id: "item-" + turn,
                    input_transcript: words,
                    active_transcript: [],
                },
            });
            notify("turn/started", { turn: { id: turn } });
            const results = [];
            for (const [tool, args] of calls) {
                const answered = await request("item/tool/call", {
                    turnId: turn,
                    callId: "call-" + results.length + "-" + turn,
                    tool,
                    arguments: args,
                    namespace: null,
                });
                results.push(answered.result ?? answered.error);
            }
            notify("turn/completed", {
                turn: { id: turn, status: "completed" },
            });
            return results;
        },
        /** The voice model speaks: a transcript and a short burst of audio. */
        speak(text, frames = 25) {
            notify("thread/realtime/transcript/delta", {
                role: "assistant",
                delta: text,
            });
            notify("thread/realtime/transcript/done", {
                role: "assistant",
                text,
            });
            remote.stdin.write(JSON.stringify({ speak: frames }) + "\n");
        },
    };
}
