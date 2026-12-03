// The bridge launches this as its Codex app server. It only pipes JSON-RPC
// lines to the full-stack test, which plays the Live session and the runner.
// The bridge clears the child's environment, so the test's port comes from
// the wrapper script the test writes, which sets it before importing this.
import { connect } from "node:net";

const port = Number(globalThis.echoE2eCodexPort);
const socket = connect(port, "127.0.0.1");
socket.on("connect", () => {
    socket.write(JSON.stringify({ argv: process.argv.slice(2) }) + "\n");
    process.stdin.pipe(socket);
    socket.pipe(process.stdout);
});
socket.on("error", () => process.exit(3));
socket.on("close", () => process.exit(0));
