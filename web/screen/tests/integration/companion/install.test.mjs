// The Companion from install to rollback: the download, selection, a refused
// checksum that keeps the selection and bytes, and a keyboard rollback. Its
// clips play in presentations.test.mjs and playback.test.mjs.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile, readdir } from "node:fs/promises";
import { join } from "node:path";
import { refresh, token } from "../pack-session.mjs";
import {
    back,
    download,
    id,
    installCompanion,
    openCompanion,
    save,
    saved,
    selection,
    settings,
    template,
    useCompanion,
} from "./session.mjs";

const viewport = { width: 960, height: 600 };

async function installedBytes(home) {
    const pack = join(home, "screens", id);
    const hash = createHash("sha256");
    for (const file of (await readdir(pack)).sort()) {
        hash.update(file);
        hash.update(await readFile(join(pack, file)));
    }
    return hash.digest("hex");
}

test("T3 Companion installs, selects, decodes, preserves selection on failure, and rolls back", async (t) => {
    const f = await openCompanion(t, viewport);
    const { page, home } = f;
    const navigations = [];
    page.on("framenavigated", (frame) => {
        if (frame === page.mainFrame()) navigations.push(frame.url());
    });
    await installCompanion(f);
    assert.equal((await f.api("/screen-packs/v1")).active, template);
    const preview = page.getByRole("img", { name: "companion rest pose" });
    await preview.scrollIntoViewIfNeeded();
    assert.equal(
        await preview.evaluate(async (img) => {
            await img.decode();
            return img.naturalWidth;
        }),
        768,
    );
    await useCompanion(page);
    assert.equal(
        await readFile(join(home, "settings.toml"), "utf8"),
        `screen_pack = "${id}"\n`,
    );
    console.log(
        `B1 digest=${f.sha256} automatic=${template} installed=${id} selected=${id} preview=decoded`,
    );

    const installed = await installedBytes(home);
    await settings(page).click();
    await refresh(page);
    const [queued] = await Promise.all([
        page.waitForResponse(
            (response) =>
                new URL(response.url()).pathname ===
                    "/screen-packs/v1/install" &&
                response.request().method() === "POST",
        ),
        download(f, "0".repeat(64)),
    ]);
    assert.equal(queued.status(), 202);
    const { job: jobId } = await queued.json();
    const result = await page.evaluate(
        async ({ token, jobId }) => {
            const signal = AbortSignal.timeout(5000);
            for (;;) {
                const response = await fetch(
                    `/screen-packs/v1?token=${token}`,
                    {
                        cache: "no-store",
                        signal,
                    },
                );
                if (!response.ok)
                    throw new Error(`Pack catalog returned ${response.status}`);
                const { jobs } = await response.json();
                const job = jobs.find(({ id }) => id === jobId);
                if (job?.status === "failed" || job?.status === "installed")
                    return job;
                await new Promise((resolve) => requestAnimationFrame(resolve));
            }
        },
        { token, jobId },
    );
    assert.equal(result.status, "failed");
    assert.equal(result.reason, "checksum_mismatch");
    await refresh(page);
    // The panel exposes the refusal as a job, independently of the active pack.
    await page
        .getByText(`Download ${jobId}: failed (checksum mismatch)`, {
            exact: true,
        })
        .waitFor();
    const catalog = await f.api("/screen-packs/v1");
    assert.equal(catalog.active, id);
    assert.equal(
        catalog.jobs.filter((job) => job.reason === "checksum_mismatch").length,
        1,
    );
    assert.equal(await installedBytes(home), installed);
    assert.equal(
        await readFile(join(home, "settings.toml"), "utf8"),
        `screen_pack = "${id}"\n`,
    );
    console.log(
        "B4 checksum_mismatch selected=companion@0.2.3 bytes=preserved",
    );

    await selection(page).focus();
    await page.keyboard.press("Shift+Tab");
    await page.keyboard.press("Tab");
    assert.equal(
        await selection(page).evaluate((element) =>
            element.matches(":focus-visible"),
        ),
        true,
    );
    await page.keyboard.press("End");
    assert.equal(await selection(page).inputValue(), "");
    await page.keyboard.press("Tab");
    assert.equal(
        await save(page).evaluate(
            (element) => element === document.activeElement,
        ),
        true,
    );
    await page.keyboard.press("Enter");
    await saved(page);
    await back(page).click();
    await page.locator(".screen-pack").waitFor({ state: "detached" });
    assert.equal(
        await readFile(join(home, "settings.toml"), "utf8"),
        'screen_pack = ""\n',
    );
    assert.equal((await f.api("/settings/v1")).restart_pending, false);
    assert.deepEqual(navigations, []);
    assert.deepEqual(f.outside, []);
    assert.deepEqual(
        f.peer.requests,
        Array(2).fill("/companion-0.2.3.screenpack.tar.gz"),
    );
    console.log(
        "B5 keyboard=visible selection=empty navigation=0 restart_requests=0",
    );
});
