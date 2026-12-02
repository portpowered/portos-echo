import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { test } from "node:test";
import { open, refresh, token } from "../pack-session.mjs";

const api = "/_screen/pack-gallery/v1";
const releases = "/portpowered/portos-echo/releases";
const latest = `${releases}/latest/download/screenpacks.json`;
const tagged = `${releases}/download/v0.3.0/`;
const index = `${tagged}screenpacks.json`;
const ready = { state: "ready", message: "Ready" };
const exact = { exact: true };
const status = (page, text) => page.getByText(text, exact);
const button = (page, name) => page.getByRole("button", { name, ...exact });
const cards = (page) =>
    page
        .getByRole("list", { name: "Release screen packs" })
        .getByRole("listitem");
const browse = (page) => page.locator(".pack-gallery > summary");

function gate() {
    let release;
    const wait = new Promise((resolve) => (release = resolve));
    return { wait, release };
}

async function session(t) {
    const root = process.env.SCREEN_PACK_GALLERY_FIXTURE;
    const names = ["screenpacks.json", "default-0.3.0", "companion-0.2.2"];
    const indexBytes = await readFile(join(root, names[0]));
    const stills = new Map();
    for (const name of names.slice(1)) {
        const filename = `${name}.preview.png`;
        stills.set(tagged + filename, await readFile(join(root, filename)));
    }
    const behavior = { mode: "normal", hold: null };
    const handle = (request, response) => {
        const path = request.url;
        if (path === latest) {
            if (behavior.mode === "missing") {
                response.writeHead(404).end();
            } else {
                response.writeHead(302, { Location: index }).end();
            }
        } else if (path === index) {
            if (behavior.mode === "malformed") {
                response.end("upstream-only parser detail {");
            } else if (behavior.mode === "empty") {
                response.end(JSON.stringify({ version: 1, packs: [] }));
            } else if (behavior.hold) {
                const { entered, leave } = behavior.hold;
                entered.release();
                void leave.wait.then(() => response.end(indexBytes));
            } else {
                response.end(indexBytes);
            }
        } else if (stills.has(path)) {
            if (behavior.mode === "preview" && path.includes("companion"))
                response.writeHead(404).end();
            else
                response
                    .writeHead(200, { "Content-Type": "image/png" })
                    .end(stills.get(path));
        } else {
            return false;
        }
        return true;
    };
    const f = await open(t, {
        archivePath: process.env.SCREEN_COMPANION_ARCHIVE,
        template: "template@0.1.0",
        viewport: { width: 960, height: 600 },
        initialState: ready,
        gallery: handle,
    });
    await button(f.page, "Settings").click();
    return { ...f, behavior };
}

async function search(page, term) {
    await page.getByLabel("Search screen packs", exact).fill(term);
}

test("B01/B02 paired release gallery loads and filters exact cards", async (t) => {
    const { page, peer, outside, behavior } = await session(t);
    const entered = gate();
    const leave = gate();
    behavior.hold = { entered, leave };
    t.after(leave.release);
    await browse(page).click();
    await entered.wait;
    await status(page, "Loading screen packs…").waitFor();
    leave.release();
    behavior.hold = null;
    await status(page, "2 screen packs").waitFor();
    const searchBox = page.getByRole("searchbox", {
        name: "Search screen packs",
    });
    await searchBox.focus();
    const keyboard = page.getByRole("group", { name: "On-screen keyboard" });
    await button(keyboard, "c").click();
    assert.equal(await searchBox.inputValue(), "c");
    await button(keyboard, "Done").click();
    await search(page, "COMPa");
    await status(page, "1 screen pack").waitFor();
    assert.equal(await cards(page).count(), 1);
    assert.equal(
        await cards(page).getByRole("heading").textContent(),
        "Companion 0.2.2",
    );
    assert.equal(await cards(page).getByText("Apache-2.0", exact).count(), 1);
    const preview = page.getByRole("img", { name: "Companion 0.2.2 preview" });
    await preview.scrollIntoViewIfNeeded();
    assert.equal(
        await preview.evaluate(async (img) => {
            await img.decode();
            return img.naturalWidth;
        }),
        768,
    );
    assert.deepEqual(peer.requests.slice(0, 2), [latest, index]);
    await search(page, "no-such-pack");
    await status(page, "No matching screen packs").waitFor();
    assert.equal(await cards(page).count(), 0);
    await search(page, "");
    assert.equal(await cards(page).count(), 2);
    await browse(page).click();
    behavior.mode = "empty";
    await browse(page).click();
    await status(page, "No screen packs in this release").waitFor();
    assert.equal(await cards(page).count(), 0);
    assert.deepEqual(outside, []);
    console.log(
        "B01/B02 initial=2 filtered=1 companion_width=768 restored=2 no_match=0 empty=0 remote_browser_requests=0",
    );
});

test("B03 offline link focuses Wi-Fi and Retry loads the release", async (t) => {
    const { page, peer } = await session(t);
    await peer.close();
    await browse(page).click();
    await status(
        page,
        "No network connection. Connect to Wi-Fi to browse screen packs.",
    ).waitFor();
    const wifiLink = button(page, "Open Wi-Fi settings");
    await wifiLink.focus();
    await wifiLink.press("Enter");
    const wifi = page.locator(".wifi-settings");
    assert.equal(await wifi.evaluate((node) => node.open), true);
    assert.equal(
        await wifi
            .locator("summary")
            .evaluate((summary) => summary === document.activeElement),
        true,
    );
    await status(page, "Advanced").waitFor();
    await peer.resume();
    await button(page, "Retry").click();
    await status(page, "2 screen packs").waitFor();
    assert.deepEqual(peer.requests.slice(0, 2), [latest, index]);
    console.log(
        "B03 offline=true wifi_open=true wifi_focused=true retry_cards=2",
    );
});

test("B04 a missing index and malformed metadata have distinct safe feedback", async (t) => {
    const { page, behavior } = await session(t);
    behavior.mode = "missing";
    await browse(page).click();
    await status(
        page,
        "The latest release does not include a screen-pack gallery.",
    ).waitFor();
    assert.equal(await cards(page).count(), 0);
    await status(page, "Advanced").waitFor();
    behavior.mode = "malformed";
    await button(page, "Retry").click();
    await status(
        page,
        "The screen-pack gallery is unavailable. Try again.",
    ).waitFor();
    assert.equal(await cards(page).count(), 0);
    assert.equal(
        await page
            .getByText("upstream-only parser detail", { exact: false })
            .count(),
        0,
    );
    await status(page, "Advanced").waitFor();
    console.log("B04 missing=404 malformed=502 leaked_details=0");
});

test("B05 a failed preview leaves the card and its action available", async (t) => {
    const { page, behavior } = await session(t);
    behavior.mode = "preview";
    await browse(page).click();
    await status(page, "2 screen packs").waitFor();
    await search(page, "companion");
    await status(page, "1 screen pack").waitFor();
    await cards(page).scrollIntoViewIfNeeded();
    await status(page, "Preview unavailable").waitFor();
    await button(page, "Add Companion 0.2.2 from URL").click();
    await page.getByLabel("Pack HTTPS URL", exact).waitFor();
    console.log("B05 preview=unavailable filtered=1 advanced_action=visible");
});

test("B06 pairing and Origin are checked before any gallery fetch", async (t) => {
    const { page, peer, origin } = await session(t);
    for (const path of [api, `${api}/preview/companion@0.2.2`]) {
        const url = (pairing) => `${origin}${path}?token=${pairing}&revision=1`;
        const wrongPair = await fetch(url("unpaired"));
        const wrongOrigin = await fetch(url(token), {
            headers: { Origin: "http://127.0.0.1:1" },
        });
        assert.equal(wrongPair.status, 401);
        assert.equal(wrongOrigin.status, 403);
    }
    await page.route(`**${api}?*`, (route) => {
        const url = new URL(route.request().url());
        url.searchParams.set("token", "unpaired");
        return route.continue({ url: url.href });
    });
    await browse(page).click();
    await status(
        page,
        "Screen pairing was lost. Pair the screen again to browse packs.",
    ).waitFor();
    assert.deepEqual(peer.requests, []);
    console.log("B06 pairing=401 origin=403 upstream_requests=0");
});

test("B07 Back cancels a stalled browse and reopen reads a fresh catalog", async (t) => {
    const { page, peer, behavior } = await session(t);
    const entered = gate();
    const leave = gate();
    behavior.hold = { entered, leave };
    t.after(leave.release);
    await browse(page).click();
    await entered.wait;
    await status(page, "Loading screen packs…").waitFor();
    const aborted = page.waitForEvent(
        "requestfailed",
        (request) => new URL(request.url()).pathname === api,
    );
    await button(page, "Back").click();
    await aborted;
    leave.release();
    behavior.hold = null;
    assert.equal(await cards(page).count(), 0);
    await button(page, "Settings").click();
    await browse(page).click();
    await status(page, "2 screen packs").waitFor();
    assert.equal(peer.requests.filter((url) => url === latest).length, 2);
    console.log(
        "B07 canceled=true closed_cards=0 reopened_cards=2 catalog_requests=2",
    );
});

test("B08 the collapsed Advanced form keeps the manual request and refusal", async (t) => {
    const { page, peer, api: request } = await session(t);
    const advanced = status(page, "Advanced");
    const url = page.getByLabel("Pack HTTPS URL", exact);
    const digest = page.getByLabel("Pack SHA-256", exact);
    await advanced.waitFor();
    assert.equal(await url.isVisible(), false);
    await advanced.press("Enter");
    const active = (await request("/screen-packs/v1")).active;
    assert.equal(active, "template@0.1.0");
    await url.fill(peer.url);
    await digest.fill("0".repeat(64));
    const [queued] = await Promise.all([
        page.waitForResponse(
            (response) =>
                new URL(response.url()).pathname === "/screen-packs/v1/install",
        ),
        button(page, "Download pack").click(),
    ]);
    assert.equal(queued.status(), 202);
    assert.deepEqual(queued.request().postDataJSON(), {
        version: 1,
        url: peer.url,
        sha256: "0".repeat(64),
    });
    const { job } = await queued.json();
    await status(
        page,
        `Download ${job} queued. Refresh packs to check progress.`,
    ).waitFor();
    // Refresh only after the worker has published this job's terminal receipt.
    const receipt = await page.evaluate(
        async ({ token, job }) => {
            const signal = AbortSignal.timeout(5000);
            for (;;) {
                const response = await fetch(
                    `/screen-packs/v1?token=${token}`,
                    {
                        signal,
                    },
                );
                if (!response.ok) throw new Error("Catalog unavailable");
                const receipt = (await response.json()).jobs.find(
                    ({ id, status }) =>
                        id === job &&
                        (status === "failed" || status === "installed"),
                );
                if (receipt) return receipt;
            }
        },
        { token, job },
    );
    assert.deepEqual(receipt, {
        id: job,
        status: "failed",
        reason: "checksum_mismatch",
    });
    await refresh(page);
    await status(page, `Download ${job}: failed (checksum mismatch)`).waitFor();
    assert.equal((await request("/screen-packs/v1")).active, active);
    assert.deepEqual(peer.requests, [new URL(peer.url).pathname]);
    console.log(
        "B08 advanced_collapsed=true manual_post=202 reason=checksum_mismatch active=template@0.1.0",
    );
});
