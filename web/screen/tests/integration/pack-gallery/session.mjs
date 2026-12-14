import { readFile } from "node:fs/promises";
import { join } from "node:path";
import { open } from "../pack-session.mjs";
import { openTab, section } from "../../support/settings-nav.mjs";

export const api = "/_screen/pack-gallery/v1";
const releases = "/portpowered/portos-echo/releases";
export const latest = `${releases}/latest/download/screenpacks.json`;
const tagged = `${releases}/download/v0.3.0/`;
export const index = `${tagged}screenpacks.json`;
export const companionArchive = `${tagged}companion-0.2.3.screenpack.tar.gz`;
export const companion = "companion@0.2.3";
export const defaultPack = "default@0.3.0";
const ready = { state: "ready", message: "Ready" };
const exact = { exact: true };
export const status = (page, text) => page.getByText(text, exact);
export const button = (page, name) =>
    page.getByRole("button", { name, ...exact });
export const cards = (page) =>
    page
        .getByRole("list", { name: "Release screen packs" })
        .getByRole("listitem");
export const browse = (page) => page.locator(".pack-gallery > summary");
// The manual install row, under the gallery in the Display tab.
export const advanced = (page) => section(page, "Install from a link");

export function gate() {
    let release;
    const wait = new Promise((resolve) => (release = resolve));
    return { wait, release };
}

export async function session(t, installed = "template@0.1.0") {
    const root = process.env.SCREEN_PACK_GALLERY_FIXTURE;
    const names = ["screenpacks.json", "default-0.3.0", "companion-0.2.3"];
    const indexBytes = await readFile(join(root, names[0]));
    const archiveBytes = await readFile(process.env.SCREEN_COMPANION_ARCHIVE);
    const stills = new Map();
    for (const name of names.slice(1)) {
        const filename = `${name}.preview.png`;
        stills.set(tagged + filename, await readFile(join(root, filename)));
    }
    const behavior = { mode: "normal", hold: null, archiveHold: null };
    const replyIndex = () => {
        const catalog = JSON.parse(indexBytes);
        const companion = catalog.packs.find(
            ({ name }) => name === "companion",
        );
        if (behavior.mode === "checksum") companion.sha256 = "0".repeat(64);
        if (behavior.mode === "updated") companion.license = "MIT";
        return JSON.stringify(catalog);
    };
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
                void leave.wait.then(() => response.end(replyIndex()));
            } else {
                response.end(replyIndex());
            }
        } else if (path === companionArchive) {
            const send = () => {
                if (behavior.mode === "transfer") response.writeHead(404).end();
                else
                    response
                        .writeHead(200, {
                            "Content-Length": archiveBytes.length,
                        })
                        .end(archiveBytes);
            };
            if (behavior.archiveHold) {
                behavior.archiveHold.entered.release();
                void behavior.archiveHold.leave.wait.then(send);
            } else send();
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
        template: installed,
        installedRoot:
            installed === defaultPack
                ? process.env.SCREEN_PACK_DEFAULT_FIXTURE
                : undefined,
        viewport: { width: 960, height: 600 },
        initialState: ready,
        gallery: handle,
    });
    await button(f.page, "Settings").click();
    await openTab(f.page, "Display");
    return { ...f, behavior };
}

export async function search(page, term) {
    await page.getByLabel("Search screen packs", exact).fill(term);
}
