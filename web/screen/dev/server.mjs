import { createServer } from "node:http";
import { readdir, readFile } from "node:fs/promises";
import { bind, createHandler } from "./handler.mjs";

const assets = {};
for (const [route, name, type] of [
    ["/", "index.html", "text/html"],
    ["/screen.js", "screen.js", "text/javascript"],
    ["/tokens.css", "tokens.css", "text/css"],
    ["/screen.css", "screen.css", "text/css"],
    [
        "/fonts/manrope-latin-wght-normal.woff2",
        "fonts/manrope-latin-wght-normal.woff2",
        "font/woff2",
    ],
]) {
    assets[route] = {
        type,
        body: await readFile(new URL(`../dist/${name}`, import.meta.url)),
    };
}
const pictures = new URL("../dist/connections/", import.meta.url);
for (const name of await readdir(pictures))
    assets[`/connections/${name}`] = {
        type: "image/svg+xml",
        body: await readFile(new URL(name, pictures)),
    };
const handler = createHandler(assets);
const server = createServer((request, response) => {
    void handler.handle(request, response).catch(() => {
        response.writeHead(500);
        response.end();
    });
});
const shutdown = bind(server, handler, (message, code) => {
    console.log(message);
    if (code) process.exitCode = code;
});
process.once("SIGINT", shutdown);
process.once("SIGTERM", shutdown);
