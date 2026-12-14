import assert from "node:assert/strict";
import { mkdir, readFile, readdir, rmdir } from "node:fs/promises";
import { join } from "node:path";
import { test } from "node:test";
import { installJob, playing, token } from "../pack-session.mjs";
import { openSection, openTab } from "../../support/settings-nav.mjs";
import {
    advanced,
    api,
    browse,
    button,
    cards,
    companion,
    companionArchive,
    defaultPack,
    gate,
    search,
    session,
    status,
} from "./session.mjs";

const companionButton = "Install Companion 0.2.3";
const galleryPosts = (request) =>
    new URL(request.url()).pathname === `${api}/install` &&
    request.method() === "POST";
const galleryReceipts = (request) =>
    new URL(request.url()).pathname.startsWith(`${api}/jobs/`);
const installed = (snapshot) => snapshot.installed.map(({ id }) => id);
const selection = (page) => page.getByLabel("Screen pack", { exact: true });
const archiveRequests = (f) =>
    f.peer.requests.filter((path) => path === companionArchive);
const overlay = (f) => join(f.home, "settings.toml");
const files = async (f) => (await readdir(join(f.home, "screens"))).sort();

async function post(f, path, body, pairing = token, headers = {}) {
    return fetch(`${f.origin}${path}?token=${pairing}`, {
        method: "POST",
        headers: { "Content-Type": "application/json", ...headers },
        body: JSON.stringify(body),
    });
}

async function paired(t) {
    const f = await session(t, defaultPack);
    assert.equal((await f.api("/screen-packs/v1")).active, defaultPack);
    return f;
}

async function openGallery(page) {
    await openTab(page, "Display");
    await browse(page).click();
    await status(page, "2 screen packs").waitFor();
}

async function tap(page, statusCode = 202) {
    const [admission] = await Promise.all([
        page.waitForResponse((response) => galleryPosts(response.request())),
        button(page, companionButton).click(),
    ]);
    assert.equal(admission.status(), statusCode);
    return admission;
}

async function receipt(f, admission, expected) {
    const { job, version } = await admission.json();
    assert.equal(version, 1);
    assert.match(job, /^[0-9]+$/);
    const value = await f.api(`${api}/jobs/${job}`);
    assert.deepEqual(value, { version: 1, ...expected });
    return job;
}

function stall(t, f) {
    const entered = gate();
    const leave = gate();
    f.behavior.archiveHold = { entered, leave };
    t.after(leave.release);
    return { entered, leave };
}

function observePosts(page) {
    const posts = [];
    page.on("request", (request) => {
        if (galleryPosts(request)) posts.push(request.postDataJSON());
    });
    return posts;
}

test("I01/I07 one tap switches the rendered and persisted pack and agrees on reopen", async (t) => {
    const f = await paired(t);
    const { page } = f;
    const posts = observePosts(page);
    await openGallery(page);
    await button(page, "Active Default 0.3.0").waitFor();
    await search(page, "COMPa");
    assert.equal(await cards(page).count(), 1);
    const admission = await tap(page);
    await status(page, "Companion 0.2.3 is active.").waitFor(installJob);
    await receipt(f, admission, {
        status: "applied",
        active: companion,
        reason: null,
    });
    await page.waitForFunction(
        (expected) =>
            document.querySelector("#screen-pack-selection")?.value ===
            expected,
        companion,
    );
    const value = await f.api("/screen-packs/v1");
    assert.equal(value.active, companion);
    assert.equal(value.revision, 1);
    assert.deepEqual(installed(value), [companion, defaultPack]);
    assert.match(
        await readFile(overlay(f), "utf8"),
        /^screen_pack = "companion@0\.2\.3"$/m,
    );
    assert.deepEqual(archiveRequests(f), [companionArchive]);
    assert.deepEqual(posts, [{ version: 1, revision: 1, id: companion }]);
    await button(page, "Back").click();
    assert.equal(await playing(page, "idle.webm", companion), "idle.webm");
    assert.equal(await page.evaluate(() => window.packRevision), 1);
    await button(page, "Settings").click();
    await openGallery(page);
    await button(page, "Active Companion 0.2.3").waitFor();
    await advanced(page).waitFor();
    await openSection(page, "Screen pack");
    await button(page, "Load screen packs").click();
    await status(page, "Screen packs loaded").waitFor();
    assert.equal(await selection(page).inputValue(), companion);
    assert.equal(
        await selection(page).locator('option[value=""]').textContent(),
        "Disable screen packs",
    );
    assert.deepEqual(archiveRequests(f), [companionArchive]);
    assert.equal(posts.length, 1);
    console.log(
        "I01/I07 filtered=1 posts=1 archives=1 active=default@0.3.0->companion@0.2.3 persisted=true reload=1 reopened=true",
    );
});

test("I02 checksum mismatch leaves selection, revision and installed bytes alone", async (t) => {
    const f = await paired(t);
    const { page } = f;
    const seeded = await post(f, "/screen-packs/v1/selection", {
        version: 1,
        screen_pack: defaultPack,
    });
    assert.equal(seeded.status, 200);
    const old = await f.api("/screen-packs/v1");
    const oldOverlay = await readFile(overlay(f), "utf8");
    const oldFiles = await files(f);
    f.behavior.mode = "checksum";
    await openGallery(page);
    const admission = await tap(page);
    await status(
        page,
        "Checksum mismatch. The screen pack was not installed.",
    ).waitFor();
    await receipt(f, admission, {
        status: "failed",
        active: null,
        reason: "checksum_mismatch",
    });
    assert.deepEqual(await f.api("/screen-packs/v1"), old);
    assert.equal(await readFile(overlay(f), "utf8"), oldOverlay);
    assert.deepEqual(await files(f), oldFiles);
    assert.deepEqual(archiveRequests(f), [companionArchive]);
    assert.equal(await page.evaluate(() => window.packRevision), 0);
    await button(page, "Back").click();
    assert.equal(await playing(page, "idle.webm", defaultPack), "idle.webm");
    console.log(
        "I02 checksum_mismatch active=default@0.3.0 revision=0 overlay=unchanged installed=unchanged reloads=0 staging=0",
    );
});

test("I03 stale snapshot and invalid or unauthorized admission stay local", async (t) => {
    const f = await paired(t);
    const { page } = f;
    await openGallery(page);
    f.behavior.mode = "updated";
    const current = await f.api(api);
    assert.equal(current.revision, 2);
    const body = { version: 1, revision: current.revision, id: companion };
    for (const [expected, input, pairing, headers] of [
        [400, { ...body, sha256: "0".repeat(64) }],
        [401, body, "unpaired"],
        [403, body, token, { Origin: "http://127.0.0.1:1" }],
        [413, { ...body, id: "a".repeat(66_000) }],
        [415, body, token, { "Content-Type": "text/plain" }],
        [422, { ...body, id: "other@1.0.0" }],
    ]) {
        const response = await post(
            f,
            `${api}/install`,
            input,
            pairing,
            headers,
        );
        assert.equal(response.status, expected);
    }
    assert.equal(
        (await fetch(`${f.origin}${api}/jobs/888?token=${token}`)).status,
        404,
    );
    await tap(page, 409);
    await status(
        page,
        "The gallery changed. Refresh the gallery and try again.",
    ).waitFor();
    assert.deepEqual(archiveRequests(f), []);
    assert.equal((await f.api("/screen-packs/v1")).active, defaultPack);
    await button(page, "Refresh gallery").click();
    await cards(page).getByText("MIT", { exact: true }).waitFor();
    console.log(
        "I03 stale=409 invalid=400 pairing=401 origin=403 size=413 content_type=415 missing=422 archives=0 active=default@0.3.0",
    );
});

test("I04 progress suppresses second click and the shared queue refuses a fifth job", async (t) => {
    const f = await paired(t);
    const { page } = f;
    const posts = observePosts(page);
    const { entered } = stall(t, f);
    await openGallery(page);
    const admission = await tap(page);
    await entered.wait;
    await status(page, "Installing Companion 0.2.3…").waitFor();
    await receipt(f, admission, {
        status: "downloading",
        active: null,
        reason: null,
    });
    const install = button(page, companionButton);
    assert.equal(await install.getAttribute("aria-disabled"), "true");
    await install.evaluate((node) => node.click());
    const body = { version: 1, revision: 1, id: companion };
    for (const expected of [202, 202, 202, 503]) {
        assert.equal((await post(f, `${api}/install`, body)).status, expected);
    }
    assert.equal(posts.length, 1);
    assert.deepEqual(archiveRequests(f), [companionArchive]);
    assert.equal((await f.api("/screen-packs/v1")).active, defaultPack);
    await f.drain();
    console.log(
        "I04 browser_posts=1 downloading=1 queued=3 full=503 active=default@0.3.0",
    );
});

test("I05 transfer and settings failures report fixed feedback and retry", async (t) => {
    const f = await paired(t);
    const { page } = f;
    f.behavior.mode = "transfer";
    await openGallery(page);
    const first = await tap(page);
    await status(
        page,
        "Could not download or install the screen pack. Try again.",
    ).waitFor();
    await receipt(f, first, {
        status: "failed",
        active: null,
        reason: "install_failed",
    });
    f.behavior.mode = "normal";
    await mkdir(overlay(f));
    const second = await tap(page);
    await status(
        page,
        "Could not save the screen pack selection. Try again.",
    ).waitFor();
    await receipt(f, second, {
        status: "failed",
        active: null,
        reason: "selection_failed",
    });
    const value = await f.api("/screen-packs/v1");
    assert.equal(value.active, defaultPack);
    assert.equal(value.revision, 0);
    assert.deepEqual(await files(f), [defaultPack]);
    await rmdir(overlay(f));
    await tap(page);
    await status(page, "Companion 0.2.3 is active.").waitFor(installJob);
    assert.deepEqual(archiveRequests(f), Array(3).fill(companionArchive));
    console.log(
        "I05 transfer=install_failed settings=selection_failed retained=default@0.3.0 retry=companion@0.2.3",
    );
});

test("I06 revocation during TLS transfer blocks activation and reclaims staging", async (t) => {
    const f = await paired(t);
    const { page } = f;
    const seeded = await post(f, "/screen-packs/v1/selection", {
        version: 1,
        screen_pack: defaultPack,
    });
    assert.equal(seeded.status, 200);
    const old = await readFile(overlay(f), "utf8");
    const { entered, leave } = stall(t, f);
    await openGallery(page);
    const admission = await tap(page);
    const { job } = await admission.json();
    await entered.wait;
    await f.revoke();
    leave.release();
    const denied = await fetch(`${f.origin}${api}/jobs/${job}?token=${token}`);
    assert.equal(denied.status, 401);
    await f.drain();
    assert.equal(await readFile(overlay(f), "utf8"), old);
    assert.deepEqual(await files(f), [defaultPack]);
    console.log(
        "I06 revoked=401 persisted=default@0.3.0 installed=unchanged staging=0",
    );
});

test("I08 Back stops browser polling while the admitted job and stored voice text survive", async (t) => {
    const f = await paired(t);
    const { page } = f;
    const posts = observePosts(page);
    const { entered, leave } = stall(t, f);
    const draft = "Keep these synthetic voice instructions.";
    const voice = page.getByLabel("voice.md", { exact: true });
    await openSection(page, "Voice instructions");
    await voice.fill(draft);
    await button(page, "Save voice.md").click();
    await status(
        page,
        "Saved. Changes apply to the next conversation.",
    ).waitFor();
    await openGallery(page);
    const polling = page.waitForResponse((response) =>
        galleryReceipts(response.request()),
    );
    await tap(page);
    await entered.wait;
    assert.equal((await polling).status(), 200);
    await button(page, "Back").click();
    await button(page, "Settings").waitFor();
    const later = [];
    page.on("request", (request) => {
        if (galleryReceipts(request)) later.push(request.url());
    });
    leave.release();
    assert.equal(await playing(page, "idle.webm", companion), "idle.webm");
    await button(page, "Settings").click();
    await openGallery(page);
    await button(page, "Active Companion 0.2.3").waitFor();
    await openSection(page, "Voice instructions");
    await voice.waitFor();
    assert.equal(await voice.inputValue(), draft);
    assert.equal(posts.length, 1);
    assert.deepEqual(later, []);
    assert.deepEqual(archiveRequests(f), [companionArchive]);
    console.log(
        "I08 back=true polls_after_close=0 posts=1 active=companion@0.2.3 voice_text=retained",
    );
});
