// The installed and selected Companion the T3 Companion tests start from.
import assert from "node:assert/strict";
import { viewport as displayViewport } from "../companion-geometry.mjs";
import { installJob, open, playing, refresh } from "../pack-session.mjs";
import { openSection } from "../../support/settings-nav.mjs";

export const id = "companion@0.2.3";
export const template = "template@0.1.0";
export const approval = {
    state: "approval",
    id: "companion-approval",
    prompt: "Allow the local action?",
    accept_label: "Allow",
    deny_label: "Deny",
};
export const presentations = [
    [{ state: "ready", message: "Ready" }, "idle"],
    [{ state: "connecting" }, "connecting"],
    [{ state: "connected" }, "listening"],
    [{ state: "listening" }, "listening"],
    [{ state: "thinking" }, "thinking"],
    [{ state: "speaking" }, "speaking"],
    [{ state: "muted" }, "muted"],
    [
        {
            state: "link_code",
            user_code: "TEST-CODE",
            verification_uri: "https://127.0.0.1/activate",
            expires_at_unix: 1795174200,
        },
        "setup",
    ],
    [approval, "approval"],
    [{ state: "error", message: "Local action failed", relink: true }, "error"],
];

export const settings = (page) =>
    page.getByRole("button", { name: "Settings", exact: true });
export const back = (page) =>
    page.getByRole("button", { name: "Back", exact: true });
export const selection = (page) =>
    page.getByLabel("Screen pack", { exact: true });
export const save = (page) =>
    page.getByRole("button", { name: "Use screen pack", exact: true });

export async function download(f, sha256) {
    await openSection(f.page, "Install from a link");
    await f.page.getByLabel("Pack HTTPS URL", { exact: true }).fill(f.peer.url);
    await f.page.getByLabel("Pack SHA-256", { exact: true }).fill(sha256);
    await f.page
        .getByRole("button", { name: "Download pack", exact: true })
        .click();
}

export async function saved(page) {
    await page
        .getByText(
            "Screen pack saved. Appearance updates without restarting the bridge.",
            { exact: true },
        )
        .waitFor();
}

export function openCompanion(t, viewport) {
    const archivePath = process.env.SCREEN_COMPANION_ARCHIVE;
    const initialState = presentations[0][0];
    assert.ok(archivePath, "suite owner must supply a Companion archive");
    return open(t, { archivePath, template, viewport, initialState });
}

export async function installCompanion(f) {
    const { page } = f;
    await playing(page, "idle.webm", template);
    await settings(page).click();
    await refresh(page);
    await download(f, f.sha256);
    await page.waitForFunction(
        () => window.packRevision === 1,
        undefined,
        installJob,
    );
    await refresh(page);
}

export async function useCompanion(page) {
    await selection(page).selectOption(id);
    await save(page).click();
    await saved(page);
    await back(page).click();
    await playing(page, "idle.webm", id);
}

export const withSelected = (check) => async (t) => {
    const f = await openCompanion(t, displayViewport);
    await installCompanion(f);
    await useCompanion(f.page);
    await check(f);
};
