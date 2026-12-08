import { spawnSync } from "node:child_process";
import { mkdir, writeFile, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

await mkdir("test-results", { recursive: true });
const fixture = spawnSync(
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
    {
        cwd: new URL("../../../", import.meta.url),
        stdio: "inherit",
        env: {
            ...process.env,
            ECHO_SCREEN_BUNDLE: fileURLToPath(
                new URL("../dist/screen.js", import.meta.url),
            ),
        },
    },
);
if (fixture.error) throw fixture.error;
if (fixture.status !== 0) process.exit(fixture.status ?? 1);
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
            cwd: new URL("../../../", import.meta.url),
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
const packRoot = await mkdtemp(join(tmpdir(), "screen-pack-test-"));
let result;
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
        { cwd: new URL("../../../", import.meta.url), stdio: "inherit" },
    );
    if (gallery.error) throw gallery.error;
    if (gallery.status !== 0) throw new Error("Release gallery fixture failed");
    result = spawnSync(
        process.execPath,
        [
            "--test",
            "--test-timeout=30000",
            "--test-concurrency=2",
            "tests/*.test.mjs",
            "tests/captions/*.test.mjs",
            "tests/vrm/*.test.mjs",
            "tests/integration/**/*.test.mjs",
            "tests/render-snapshots/*.test.mjs",
        ],
        {
            encoding: "utf8",
            env: {
                ...process.env,
                ...fixtures,
                SCREEN_PACK_GALLERY_FIXTURE: galleryAssets,
            },
        },
    );
} finally {
    await rm(packRoot, { recursive: true, force: true });
}
const transcript = `${result.stdout ?? ""}${result.stderr ?? ""}`;
process.stdout.write(transcript);
await writeFile("test-results/summary.txt", transcript);
if (result.error) throw result.error;
if (result.status !== 0) process.exit(result.status ?? 1);
await import("./coverage.mjs");
