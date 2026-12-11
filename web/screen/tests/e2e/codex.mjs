// The loopback provider behind the bridge's embedded Codex. It plays both
// services Codex calls: the Live voice session (the call offer answered by
// live_remote, its sideband with delegations, transcripts and appended texts)
// and the Responses model behind the delegated runner (one function call per
// scripted tool, then a closing message). Nothing leaves 127.0.0.1.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { createServer } from "node:http";
import { createInterface } from "node:readline";

const SIDEBAND = "/v1/live/rtc_local";
const ACCEPT = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
// The bridge's quiet wake-time snapshot reaches the call as a developer
// text; the wire carries no role, so the fake drops it from `texts()`.
const QUIET = "[Wake-time context:";
// Codex's own default tools (B2) sit ahead of the bridge's catalog; `tools()`
// reports only what the bridge declares.
const CODEX_OWN = new Set([
    "request_user_input",
    "get_goal",
    "create_goal",
    "update_goal",
]);

function deferred() {
    let resolve;
    const promise = new Promise((done) => (resolve = done));
    return { promise, resolve };
}

function body(request) {
    return new Promise((resolve, reject) => {
        const chunks = [];
        request.on("data", (chunk) => chunks.push(chunk));
        request.on("end", () => resolve(Buffer.concat(chunks).toString()));
        request.on("error", reject);
    });
}

/** One unmasked server text frame. */
function frame(opcode, data) {
    const payload = Buffer.from(data);
    const length = payload.length;
    const header =
        length < 126
            ? Buffer.from([0x80 | opcode, length])
            : length < 65536
              ? Buffer.from([0x80 | opcode, 126, length >> 8, length & 255])
              : Buffer.concat([
                    Buffer.from([0x80 | opcode, 127]),
                    (() => {
                        const size = Buffer.alloc(8);
                        size.writeBigUInt64BE(BigInt(length));
                        return size;
                    })(),
                ]);
    return Buffer.concat([header, payload]);
}

/** Parse whole client frames from `buffer`; returns the unread rest. */
function frames(buffer, deliver) {
    for (;;) {
        if (buffer.length < 2) return buffer;
        const opcode = buffer[0] & 15;
        let length = buffer[1] & 127;
        let offset = 2;
        if (length === 126) {
            if (buffer.length < 4) return buffer;
            length = buffer.readUInt16BE(2);
            offset = 4;
        } else if (length === 127) {
            if (buffer.length < 10) return buffer;
            length = Number(buffer.readBigUInt64BE(2));
            offset = 10;
        }
        const masked = (buffer[1] & 128) !== 0;
        const mask = masked ? buffer.subarray(offset, offset + 4) : null;
        if (masked) offset += 4;
        if (buffer.length < offset + length) return buffer;
        const data = Buffer.from(buffer.subarray(offset, offset + length));
        if (mask) for (let i = 0; i < data.length; i++) data[i] ^= mask[i % 4];
        deliver(opcode, data);
        buffer = buffer.subarray(offset + length);
    }
}

/** The runner's tool output as the bridge answered it. */
function toolResult(output) {
    let items = output;
    if (typeof output === "string") {
        try {
            items = JSON.parse(output);
        } catch {
            items = null;
        }
    }
    const contentItems =
        Array.isArray(items) && items.every((item) => "text" in item)
            ? items.map((item) => ({ text: item.text }))
            : [{ text: String(output) }];
    // Responses carries no success flag: the bridge's refusals answer
    // `{"error": ...}` and its transport failures plain text.
    let success = false;
    try {
        const value = JSON.parse(contentItems[0].text);
        success = !(value && typeof value === "object" && "error" in value);
    } catch {
        success = false;
    }
    return { contentItems, success };
}

function stream(identity, items) {
    const events = [
        {
            type: "response.created",
            response: { id: identity, status: "in_progress", output: [] },
        },
        ...items.map((item, index) => ({
            type: "response.output_item.done",
            output_index: index,
            item,
        })),
        {
            type: "response.completed",
            response: { id: identity, status: "completed", output: items },
        },
    ];
    return events
        .map(
            (event) =>
                `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`,
        )
        .join("");
}

function liveRemote(t, remoteBinary, offer) {
    const child = spawn(remoteBinary, [], {
        stdio: ["pipe", "pipe", "inherit"],
    });
    t.after(() => child.stdin.end());
    const events = createInterface({ input: child.stdout })[
        Symbol.asyncIterator
    ]();
    child.stdin.write(JSON.stringify({ offer }) + "\n");
    const answer = events.next().then(({ value }) => JSON.parse(value).answer);
    const ready = (async () => {
        await answer;
        for (let next; !(next = await events.next()).done;)
            if (JSON.parse(next.value).event === "remote.ready") return;
        throw new Error("live_remote exited before media readiness");
    })();
    // A call the bridge abandons never becomes ready; only `live` awaits it.
    ready.catch(() => {});
    // After readiness each `remote.spoke` line ends the oldest burst.
    const bursts = [];
    ready.then(
        async () => {
            for (let next; !(next = await events.next()).done;)
                if (JSON.parse(next.value).event === "remote.spoke")
                    bursts.shift()?.resolve();
        },
        () => {},
    );
    /** Resolves once the burst's frames are on the wire to the bridge. */
    function speak(frames) {
        const burst = deferred();
        bursts.push(burst);
        child.stdin.write(JSON.stringify({ speak: frames }) + "\n");
        return burst.promise;
    }
    return { child, answer, ready, speak };
}

export async function provider(t, remoteBinary) {
    // Every Live call the bridge started, in order: a new run starts another.
    const calls = [];
    const texts = [];
    // The quiet wake-time contexts of retained calls, in order.
    const quiet = [];
    const failures = [];
    const listeners = [];
    let tools;
    // What the runner's model was told on its latest request.
    let runner = [];
    // Every tool the runner's model called, in order.
    const called = [];
    let current;
    let nextDelegation = 0;
    // Delegations the bridge ended before Codex handed back, and how to see that.
    const ended = new Set();
    let settle;
    const changed = () => {
        for (const listener of listeners.splice(0)) listener();
    };
    const waitFor = async (ready) => {
        while (!ready())
            await new Promise((resolve) => listeners.push(resolve));
    };

    function respond(response, code, data, headers = {}) {
        response.writeHead(code, {
            "Content-Length": Buffer.byteLength(data),
            ...headers,
        });
        response.end(data);
    }

    async function startCall(request, response) {
        const { sdp, session } = JSON.parse(await body(request));
        const call = {
            ...liveRemote(t, remoteBinary, sdp),
            instructions: session?.instructions,
            sideband: deferred(),
            answered: deferred(),
        };
        calls.push(call);
        // A text start's text opens the call as the history's user turn.
        for (const item of session?.initial_items ?? []) {
            if (item.role === "user") {
                texts.push(item.content.map((part) => part.text).join(""));
            }
        }
        changed();
        respond(response, 201, await call.answer, {
            "Content-Type": "application/sdp",
            Location: SIDEBAND,
        });
        call.answered.resolve();
    }

    function model(request, response, text) {
        const input = JSON.parse(text);
        // A Live text start's text runs as the agent's own turn before the
        // call starts (#591): it closes at once, with no tool call.
        const delegation = current ?? {
            id: "text-turn",
            calls: [],
            results: [],
            steps: 0,
            issued: new Set(),
        };
        tools = (input.tools ?? [])
            .filter((tool) => tool.type === "function")
            .map((tool) => tool.name)
            .filter((name) => !CODEX_OWN.has(name));
        runner = [
            input.instructions,
            ...input.input
                .filter((item) => item.role === "developer")
                .flatMap((item) => item.content.map((part) => part.text)),
        ];
        const prefix = delegation.id + "-call-";
        const outputs = input.input.filter(
            (item) =>
                item.type === "function_call_output" &&
                item.call_id.startsWith(prefix),
        );
        for (const output of outputs.slice(delegation.results.length))
            delegation.results.push(toolResult(output.output));
        const index = delegation.results.length;
        const step = delegation.steps++;
        // A repeated request for the same step is not another call.
        if (index < delegation.calls.length && !delegation.issued.has(index)) {
            delegation.issued.add(index);
            called.push(delegation.calls[index][0]);
        }
        const item =
            index < delegation.calls.length
                ? {
                      type: "function_call",
                      id: "fc-" + delegation.id + "-" + index,
                      call_id: prefix + index,
                      name: delegation.calls[index][0],
                      arguments: JSON.stringify(delegation.calls[index][1]),
                      status: "completed",
                  }
                : {
                      type: "message",
                      id: "msg-" + delegation.id,
                      role: "assistant",
                      status: "completed",
                      content: [
                          {
                              type: "output_text",
                              text: "Done.",
                              annotations: [],
                          },
                      ],
                  };
        respond(response, 200, stream(`${delegation.id}-${step}`, [item]), {
            "Content-Type": "text/event-stream",
        });
    }

    function sidebandMessage(value) {
        if (value.type === "session.context.append") {
            const text = value.content.map((item) => item.text).join("");
            (text.startsWith(QUIET) ? quiet : texts).push(text);
            changed();
        } else if (value.type === "delegation.context.append") {
            if (current?.id === value.delegation_item_id) {
                const done = current;
                current = undefined;
                done.appended.resolve();
            } else if (!ended.has(value.delegation_item_id))
                failures.push("append for an unknown delegation");
        }
    }

    function sideband(request, socket, head) {
        const call = calls.at(-1);
        if (request.url !== SIDEBAND || !call) {
            failures.push("unexpected upgrade " + request.url);
            return socket.destroy();
        }
        const key = createHash("sha1")
            .update(request.headers["sec-websocket-key"] + ACCEPT)
            .digest("base64");
        socket.write(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n" +
                `Connection: Upgrade\r\nSec-WebSocket-Accept: ${key}\r\n\r\n`,
        );
        const send = (value) => socket.write(frame(1, JSON.stringify(value)));
        send({ type: "session.started", session: { id: "local-media" } });
        let pending = Buffer.from(head);
        socket.on("data", (chunk) => {
            pending = frames(
                Buffer.concat([pending, chunk]),
                (opcode, data) => {
                    if (opcode === 1)
                        sidebandMessage(JSON.parse(data.toString()));
                    else if (opcode === 9) socket.write(frame(10, data));
                    else if (opcode === 8) socket.end(frame(8, data));
                },
            );
        });
        socket.on("error", () => {});
        call.send = send;
        call.sideband.resolve(send);
    }

    const server = createServer(async (request, response) => {
        if (
            request.method === "POST" &&
            request.url.includes("/realtime/calls")
        )
            return startCall(request, response);
        const text = await body(request);
        if (request.method === "POST" && request.url === "/v1/responses")
            return model(request, response, text);
        respond(response, 403, "{}");
    });
    server.on("connect", (_request, socket) =>
        socket.end("HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n"),
    );
    server.on("upgrade", sideband);
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    const origin = `http://127.0.0.1:${server.address().port}`;
    t.after(() => {
        server.closeAllConnections();
        server.close();
        assert.deepEqual(failures, [], "the provider saw only scripted turns");
    });

    async function live(count = 1) {
        await waitFor(() => calls.length >= count);
        const call = calls.at(-1);
        await call.ready;
        return call.sideband.promise;
    }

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
        /** Resolves once call `count` has its answer back from the provider. */
        async answered(count) {
            await waitFor(() => calls.length >= count);
            await calls[count - 1].answered.promise;
        },
        /** Resolves when the latest Live call has media and its sideband. */
        async connected(count) {
            await live(count);
        },
        /** The function tools the runner offered its model, last turn. */
        tools: () => tools,
        /** The tools the runner's model called, in order. */
        called: () => [...called],
        /**
         * Every instruction text the Live calls and the runner's latest
         * model request carried: what the models are told before a tool call.
         */
        instructions: () =>
            [...calls.map((call) => call.instructions), ...runner]
                .filter((text) => typeof text === "string")
                .join("\n"),
        /** Every user text the bridge gave a call, opening or appended, in order. */
        texts: () => [...texts],
        /** Every quiet wake-time context the bridge appended, in order. */
        quiet: () => [...quiet],
        /** Resolves once the bridge has appended `count` user texts. */
        async appended(count) {
            await waitFor(() => texts.length >= count);
            return [...texts];
        },
        /**
         * `ended(id)` resolves once the bridge has seen delegation `id` end:
         * to `{ completed, answers }` with the bridge's answers, so a turn the
         * bridge interrupts (end_session) settles without a hand-back.
         */
        settleWith(ended) {
            settle = ended;
        },
        /**
         * The voice model delegates the user's words; the runner's model
         * calls each tool in order, then closes the turn. Resolves with the
         * bridge's answers once Codex appends the result to the call, or
         * once the bridge interrupts the turn before that.
         */
        async delegate(words, calls) {
            assert.equal(current, undefined, "one delegation at a time");
            const send = await live();
            const id = "delegation-" + nextDelegation++;
            current = {
                id,
                calls,
                results: [],
                steps: 0,
                issued: new Set(),
                appended: deferred(),
            };
            const { appended, results } = current;
            send({
                type: "delegation.created",
                item: {
                    type: "delegation",
                    target: "client",
                    id,
                    content: [{ type: "input_text", text: words }],
                },
            });
            // Codex clears its active hand-off before the bridge sees the turn
            // end; a delegation sent sooner would lose its hand-off.
            const resolved = settle ? await settle(id) : null;
            if (resolved && !resolved.completed) {
                if (current?.id === id) current = undefined;
                ended.add(id);
                assert.equal(
                    resolved.answers.length,
                    calls.length,
                    "every call answered",
                );
                return resolved.answers;
            }
            await appended.promise;
            assert.equal(results.length, calls.length, "every call answered");
            return results;
        },
        /**
         * The voice model speaks: a transcript and a short burst of audio.
         * Resolves once the audio has left live_remote for the bridge.
         */
        speak(text, frames = 25) {
            const call = calls.at(-1);
            assert.ok(call?.send, "speak on a connected call");
            const { send } = call;
            send({ type: "output_transcript.added", item: { text } });
            send({
                type: "turn.done",
                turn: { role: "assistant", transcript: text },
            });
            return call.speak(frames);
        },
    };
}
