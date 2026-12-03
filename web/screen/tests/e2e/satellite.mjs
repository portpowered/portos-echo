// A loopback Wyoming satellite: it answers the bridge's describe, wakes it with
// the recorded wake-word pipeline, and acknowledges every reply it plays.
import { once } from "node:events";
import { readFile } from "node:fs/promises";
import { createServer } from "node:net";

const wakeRow = new URL(
    "../../../../tests/fixtures/wyoming/wake-word.jsonl",
    import.meta.url,
);

export async function satellite(t) {
    const lines = (await readFile(wakeRow, "utf8")).trim().split("\n");
    const pipeline = JSON.parse(lines[1]).header.data;
    let socket;
    let connected;
    const ready = new Promise((resolve) => (connected = resolve));
    const seen = [];
    const waiters = [];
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
                const extra = header.data_length
                    ? JSON.parse(
                          input.subarray(end + 1, end + 1 + header.data_length),
                      )
                    : {};
                input = input.subarray(length);
                receive(header, { ...header.data, ...extra });
            }
        });
    });
    function send(type, data = {}) {
        socket.write(JSON.stringify({ type, data }) + "\n");
    }
    /** The wake-word pipeline, or a bridge-requested run when `requestId`. */
    function run(requestId) {
        send(
            "run-pipeline",
            requestId
                ? { ...pipeline, requestId, wake_word_name: "" }
                : pipeline,
        );
        send("audio-start", { rate: 16000, width: 2, channels: 1 });
        send("audio-stop");
    }
    function receive(header, data) {
        seen.push(header.type);
        if (header.type === "describe") {
            send("info", { satellite: { name: "synthetic" } });
            connected();
        }
        // A reply ends with audio-stop and a cut with a flush; either way the
        // device reports what it played.
        if (header.type === "audio-stop" || header.type === "hassmic-flush")
            send("played");
        // A session the bridge starts (a screen action after the call ended)
        // asks the device to run; it runs as it would on a wake.
        if (header.type === "hassmic-start-run") run(data.requestId);
        for (const waiter of waiters.splice(0)) waiter();
    }
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    t.after(() => {
        socket?.destroy();
        server.close();
    });
    return {
        port: server.address().port,
        ready,
        /** Every Wyoming event type the bridge sent, in order. */
        seen,
        /** The recorded wake: run-pipeline, then an empty utterance. */
        wake() {
            run();
        },
        /** Resolves when the bridge has sent `count` events of `type`. */
        async received(type, count = 1) {
            while (seen.filter((kind) => kind === type).length < count)
                await new Promise((resolve) => waiters.push(resolve));
        },
    };
}
