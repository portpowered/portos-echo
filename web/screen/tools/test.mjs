import { spawn, spawnSync } from "node:child_process";
import { globSync } from "node:fs";
import { mkdir, writeFile, mkdtemp, rm } from "node:fs/promises";
import { availableParallelism, cpus, tmpdir } from "node:os";
import { join } from "node:path";

const root = new URL("../../../", import.meta.url);

// A child process's exit, with its stdout and stderr when they are piped.
function finished(child) {
    let output = "";
    child.stdout?.setEncoding("utf8").on("data", (data) => (output += data));
    child.stderr?.setEncoding("utf8").on("data", (data) => (output += data));
    return new Promise((resolve) => {
        child.on("error", (error) => resolve({ error, output }));
        child.on("close", (status) => resolve({ status, output }));
    });
}

await mkdir("test-results", { recursive: true });
// The page tests need no binary, so they run while Cargo builds the fixtures.
// The bridge is the development build that main's warm build cache holds: it
// serves this commit's dist/screen.js from the checkout, so nothing recompiles.
// Embedding the bundle (ECHO_SCREEN_BUNDLE, as release dists do) recompiled
// echo-screen-server and echo-bridge in every run.
const fixture = finished(
    spawn(
        "cargo",
        [
            "build",
            "--offline",
            "--locked",
            "-p",
            "echo-screen-server",
            "--example",
            "screen_fixture",
            "-p",
            "echo-bridge",
            "--bin",
            "echo-bridge",
            "--example",
            "screen_pack_fixture",
            // The A2UI e2e tests (make e2e-a2ui) run this bridge too.
            "--example",
            "live_remote",
        ],
        { cwd: root, stdio: "inherit" },
    ),
);
// Fixture preparation belongs to the suite owner. Integration tests consume
// prebuilt executables and generated data; they never compile a binary.
// Each generated pack comes from its environment variable when that is set,
// and otherwise from the shared build, which is made once per source hash and
// encoder version (scripts/screen_fixture_packs.py) and reused by every
// screen test, the A2UI e2e tests and the Companion hold test.
const staged = {
    SCREEN_PACK_FIXTURE: process.env.SCREEN_PACK_FIXTURE,
    SCREEN_PACK_EYES_FIXTURE: process.env.SCREEN_PACK_EYES_FIXTURE,
    SCREEN_PACK_DEFAULT_FIXTURE: process.env.SCREEN_PACK_DEFAULT_FIXTURE,
    SCREEN_COMPANION_ARCHIVE: process.env.SCREEN_COMPANION_ARCHIVE,
};
let shared;
if (Object.values(staged).includes(undefined)) {
    const packs = spawnSync(
        "python3",
        ["-B", "scripts/screen_fixture_packs.py"],
        {
            cwd: root,
            encoding: "utf8",
            stdio: ["ignore", "pipe", "inherit"],
        },
    );
    if (packs.error) throw packs.error;
    if (packs.status !== 0) throw new Error("Screen fixture packs failed");
    shared = packs.stdout.trim();
}
const fixtures = {
    SCREEN_PACK_FIXTURE: staged.SCREEN_PACK_FIXTURE ?? join(shared, "0.1.0"),
    SCREEN_PACK_EYES_FIXTURE:
        staged.SCREEN_PACK_EYES_FIXTURE ?? join(shared, "0.2.0"),
    SCREEN_PACK_DEFAULT_FIXTURE:
        staged.SCREEN_PACK_DEFAULT_FIXTURE ?? join(shared, "0.3.0"),
    SCREEN_COMPANION_ARCHIVE:
        staged.SCREEN_COMPANION_ARCHIVE ??
        join(shared, "companion", "companion-0.2.3.screenpack.tar.gz"),
    // The generated Companion, when its archive is the shared build's.
    ...(staged.SCREEN_COMPANION_ARCHIVE === undefined && {
        SCREEN_COMPANION_FIXTURE: join(shared, "companion"),
    }),
};
// Test files are independent: each has its own browser, server, ports and
// temporary directories. One file runs on each processor; the fixture build
// holds one processor until it ends.
const slots = availableParallelism();
// Processor time over every processor, busy and idle, in milliseconds.
const processorTime = () =>
    cpus().reduce(
        ([busy, idle], { times }) => [
            busy + times.user + times.nice + times.sys + times.irq,
            idle + times.idle,
        ],
        [0, 0],
    );
const before = processorTime();
const counts = ["tests", "pass", "fail", "cancelled", "skipped", "todo"];
// One file's tests; its output is printed together when it ends. The A2UI
// e2e tests drive the whole bridge and keep their own longer timeout (make
// e2e-a2ui-tests).
async function file(env, path) {
    const started = Date.now();
    const timeout = path.startsWith("tests/e2e/") ? 120000 : 30000;
    const result = await finished(
        spawn(process.execPath, ["--test", `--test-timeout=${timeout}`, path], {
            env,
            stdio: ["ignore", "pipe", "pipe"],
        }),
    );
    const seconds = ((Date.now() - started) / 1000).toFixed(1);
    result.output += `ℹ file ${path} ${seconds}s\n`;
    process.stdout.write(result.output);
    return result;
}
const packRoot = await mkdtemp(join(tmpdir(), "screen-pack-test-"));
const results = [];
try {
    const galleryAssets = join(packRoot, "gallery");
    const gallery = spawnSync(
        "python3",
        [
            "-B",
            "tests/test_screenpacks_index.py",
            "--fixture",
            join(
                fixtures.SCREEN_PACK_DEFAULT_FIXTURE,
                "default-0.3.0.screenpack.tar.gz",
            ),
            fixtures.SCREEN_COMPANION_ARCHIVE,
            "--browse-assets",
            galleryAssets,
        ],
        { cwd: root, stdio: "inherit" },
    );
    if (gallery.error) throw gallery.error;
    if (gallery.status !== 0) throw new Error("Release gallery fixture failed");
    const env = {
        ...process.env,
        ...fixtures,
        SCREEN_PACK_GALLERY_FIXTURE: galleryAssets,
        // The default pack the A2UI e2e bridge installs.
        E2E_SCREEN_PACK:
            process.env.E2E_SCREEN_PACK ??
            join(fixtures.SCREEN_PACK_DEFAULT_FIXTURE, "default@0.3.0"),
    };
    // Each list once, the slowest files first (about 20 to 45 s each on a
    // four-processor runner) so that no long file starts last.
    const files = (...patterns) => [
        ...new Set(patterns.flatMap((pattern) => globSync(pattern).sort())),
    ];
    const pages = files(
        "tests/groups/*.test.mjs",
        "tests/render.test.mjs",
        "tests/render-snapshots/*.test.mjs",
        "tests/*.test.mjs",
        "tests/captions/*.test.mjs",
        "tests/vrm/*.test.mjs",
        "tests/portrait/*.test.mjs",
        "tests/budget/*.test.mjs",
    );
    // The A2UI e2e tests (make e2e-a2ui-tests) start the same bridge, so they
    // join the integration tests; the video file, about 30 s, goes first.
    const integration = files(
        "tests/e2e/catalog/video.test.mjs",
        "tests/integration/pack-gallery/install.test.mjs",
        "tests/integration/companion/*.test.mjs",
        "tests/integration/**/*.test.mjs",
        "tests/e2e/*.test.mjs",
        "tests/e2e/catalog/*.test.mjs",
    );
    let built;
    let free = slots - 1;
    const wake = [];
    const take = async () => {
        while (free === 0) await new Promise((resolve) => wake.push(resolve));
        free--;
    };
    const give = () => {
        free++;
        wake.shift()?.();
    };
    fixture.then((result) => {
        built = result;
        give();
    });
    // The integration tests start the fixture binaries, so they run as soon
    // as the build ends, ahead of the remaining page tests.
    const next = () =>
        built?.status === 0 && integration.length > 0
            ? integration.shift()
            : pages.shift();
    const running = [];
    for (;;) {
        await take();
        const path = next();
        if (path === undefined) {
            give();
            if (built === undefined) {
                await fixture;
                continue;
            }
            break;
        }
        running.push(
            file(env, path).then((result) => {
                give();
                return result;
            }),
        );
    }
    results.push(...(await Promise.all(running)));
    if (built.error) throw built.error;
    if (built.status !== 0)
        results.push({ status: built.status ?? 1, output: "" });
} finally {
    await rm(packRoot, { recursive: true, force: true });
}
// The totals over every file, as one run of node --test would print them.
const total = Object.fromEntries(counts.map((name) => [name, 0]));
for (const { output } of results)
    for (const [, name, value] of output.matchAll(/^ℹ (\w+) (\d+)$/gm))
        if (name in total) total[name] += Number(value);
const transcript =
    results.map(({ output }) => output).join("") +
    `ℹ files ${results.length}\n` +
    counts.map((name) => `ℹ ${name} ${total[name]}\n`).join("");
const [busy, idle] = processorTime().map((time, i) => time - before[i]);
const usage = `ℹ processors ${slots} busy ${Math.round((100 * busy) / (busy + idle))}%\n`;
process.stdout.write(
    transcript.slice(transcript.lastIndexOf("ℹ files")) + usage,
);
await writeFile("test-results/summary.txt", transcript + usage);
for (const { error, status } of results) {
    if (error) throw error;
    if (status !== 0) process.exit(status ?? 1);
}
await import("./coverage.mjs");
