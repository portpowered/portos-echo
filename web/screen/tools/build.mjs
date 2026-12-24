import {
    copyFile,
    mkdir,
    readdir,
    readFile,
    rm,
    writeFile,
} from "node:fs/promises";
import { build } from "esbuild";
import { tokensCss } from "./tokens.mjs";

await mkdir("dist", { recursive: true });
await rm(new URL("../test-results/coverage", import.meta.url), {
    recursive: true,
    force: true,
});
await build({
    entryPoints: ["src/bootstrap.ts"],
    bundle: true,
    format: "iife",
    target: "es2020",
    sourcemap: true,
    outfile: "dist/screen.js",
});
// The VRM character (ADR 0054): three.js and its runtime, loaded by the page
// only for a pack whose character is a VRM model.
await build({
    entryPoints: ["src/vrm/runtime.ts"],
    bundle: true,
    format: "iife",
    target: "es2020",
    minify: true,
    legalComments: "eof",
    outfile: "dist/vrm.js",
});
// The VRM layers the node tests drive; they share three.js from node_modules.
await build({
    entryPoints: [
        "src/vrm/emote.ts",
        "src/vrm/pose.ts",
        "src/vrm/apply.ts",
        "src/vrm/util.ts",
        "src/vrm/machine.ts",
        "src/vrm/body.ts",
        "src/vrm/face.ts",
        "src/vrm/motion/bounce.ts",
        "src/vrm/motion/idle.ts",
        "src/vrm/portrait/player.ts",
        "src/vrm/portrait/reach.ts",
        "src/vrm/portrait/cage.ts",
        "src/vrm/portrait/cage-data.ts",
        "src/vrm/portrait/lighting.ts",
        "src/vrm/budget/budget.ts",
        "src/vrm/budget/textures.ts",
    ],
    outdir: "dist/lib/vrm",
    platform: "neutral",
    format: "esm",
    bundle: true,
    external: ["three", "three/*", "@pixiv/three-vrm"],
});
await build({
    entryPoints: [
        "src/decoder.ts",
        "src/state.ts",
        "src/transport.ts",
        "src/packs/player.ts",
        "src/packs/mouth.ts",
        "src/captions/captions.ts",
        "src/captions/sender-clock.ts",
    ],
    outdir: "dist/lib",
    platform: "neutral",
    format: "esm",
    bundle: true,
});
await mkdir("dist/fonts", { recursive: true });
for (const file of ["index.html", "fonts/manrope-latin-wght-normal.woff2"])
    await copyFile(`src/${file}`, `dist/${file}`);
// The Connections cards' logos; NOTICE.md beside them holds sources and terms.
await rm("dist/connections", { recursive: true, force: true });
await mkdir("dist/connections", { recursive: true });
for (const file of await readdir("assets/connections"))
    if (file.endsWith(".svg"))
        await copyFile(
            `assets/connections/${file}`,
            `dist/connections/${file}`,
        );
const styles = await Promise.all(
    [
        "screen.css",
        "chrome/screen.css",
        "a2ui/surface.css",
        "a2ui/catalog.css",
    ].map((file) => readFile(`src/${file}`, "utf8")),
);
await writeFile("dist/screen.css", styles.join("\n"));
await writeFile("dist/tokens.css", await tokensCss());
