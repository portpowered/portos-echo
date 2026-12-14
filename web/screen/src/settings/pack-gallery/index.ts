import { element, rowSummary } from "../forms";
import { InstallError, activate, galleryUrl } from "./install";

interface ReleasePack {
    id: string;
    name: string;
    version: string;
    license: string;
}
interface Catalog {
    revision: number;
    packs: ReleasePack[];
}

const namePattern = /^[a-z][a-z0-9-]{0,47}$/;
const versionPattern = /^\d+\.\d+\.\d+(?:-[a-z\d]+(?:\.[a-z\d]+)*)?$/i;
function pack(value: unknown): value is ReleasePack {
    if (!value || typeof value !== "object") return false;
    const row = value as Partial<ReleasePack>;
    return (
        typeof row.name === "string" &&
        namePattern.test(row.name) &&
        typeof row.version === "string" &&
        versionPattern.test(row.version) &&
        typeof row.license === "string" &&
        row.license.length > 0 &&
        row.id === `${row.name}@${row.version}`
    );
}

function decode(value: unknown): Catalog {
    if (value && typeof value === "object") {
        const data = value as Partial<Catalog> & { version?: unknown };
        if (
            data.version === 1 &&
            typeof data.revision === "number" &&
            Number.isSafeInteger(data.revision) &&
            data.revision > 0 &&
            Array.isArray(data.packs) &&
            data.packs.every(pack)
        )
            return { revision: data.revision, packs: data.packs };
    }
    throw new Error("Invalid pack gallery");
}

type Failure = "pairing" | "missing" | "offline" | "unavailable";
const messages: Record<Failure, string> = {
    pairing: "Screen pairing was lost. Pair the screen again to browse packs.",
    missing: "The latest release does not include a screen-pack gallery.",
    offline: "No network connection. Connect to Wi-Fi to browse screen packs.",
    unavailable: "The screen-pack gallery is unavailable. Try again.",
};

async function browse(
    actions: string,
    signal: AbortSignal,
): Promise<Catalog | Failure> {
    try {
        const response = await fetch(galleryUrl(actions), {
            signal,
            redirect: "error",
            referrerPolicy: "no-referrer",
        });
        if (response.status === 401) return "pairing";
        if (response.status === 404) return "missing";
        if (response.status === 502) {
            const error: unknown = await response.json();
            if (
                error &&
                typeof error === "object" &&
                "reason" in error &&
                error.reason === "offline"
            )
                return "offline";
        }
        return response.ok ? decode(await response.json()) : "unavailable";
    } catch {
        return "unavailable";
    }
}

function card(
    { id, name, version, license }: ReleasePack,
    revision: number,
    actions: string,
    install: (id: string, revision: number, title: string) => void,
) {
    const item = element("li");
    item.className = "pack-card";
    const title = `${name.charAt(0).toUpperCase()}${name.slice(1)} ${version}`;
    const still = element("div");
    still.className = "pack-preview";
    const image = element("img");
    image.alt = `${title} preview`;
    image.loading = "lazy";
    image.referrerPolicy = "no-referrer";
    image.addEventListener(
        "error",
        () => image.replaceWith(element("span", "Preview unavailable")),
        { once: true },
    );
    const url = galleryUrl(actions, `/preview/${encodeURIComponent(id)}`);
    url.searchParams.set("revision", String(revision));
    image.src = url.href;
    still.append(image);
    const add = element("button", "Install");
    add.type = "button";
    add.addEventListener("click", () => install(id, revision, title));
    item.append(still, element("h3", title), element("p", license), add);
    return { id, node: item, title, add };
}

export function packGallery(
    actions: string,
    lifetime: AbortSignal,
    openWifi: (() => void) | undefined,
    readActive: (
        signal: AbortSignal,
        refresh?: boolean,
    ) => Promise<string | null>,
) {
    const section = element("details");
    section.className = "settings-section pack-gallery";
    const label = element("label", "Search screen packs");
    const search = element("input");
    search.type = "text";
    search.setAttribute("role", "searchbox");
    search.autocomplete = "off";
    search.spellcheck = false;
    label.append(search);
    label.hidden = true;
    const status = element("p");
    status.setAttribute("aria-live", "polite");
    status.setAttribute("aria-atomic", "true");
    const list = element("ul");
    list.className = "pack-gallery-list";
    list.setAttribute("aria-label", "Release screen packs");
    const progress = element("p");
    progress.setAttribute("aria-live", "polite");
    progress.setAttribute("aria-atomic", "true");
    progress.hidden = true;
    const retry = element("button", "Retry");
    retry.type = "button";
    retry.hidden = true;
    const wifi = element("button", "Open Wi-Fi settings");
    wifi.type = "button";
    wifi.hidden = true;
    if (openWifi) wifi.addEventListener("click", openWifi);
    section.append(
        rowSummary("Pack gallery", {
            hint: "Browse and install packs from the latest release.",
        }),
        label,
        status,
        wifi,
        retry,
        progress,
        list,
    );

    let pending: AbortController | undefined;
    let cards: ReturnType<typeof card>[] = [];
    let active: string | null = null;
    let running: string | undefined;
    function setActive(id: string | null) {
        active = id;
        for (const entry of cards) {
            const selected = entry.id === active;
            entry.add.textContent = selected ? "Active" : "Install";
            entry.add.setAttribute(
                "aria-label",
                `${selected ? "Active" : "Install"} ${entry.title}`,
            );
            // Keep focus on the button across progress and selection changes.
            entry.add.setAttribute(
                "aria-disabled",
                String(selected || running !== undefined),
            );
        }
    }
    async function install(id: string, revision: number, title: string) {
        if (running !== undefined || active === id || lifetime.aborted) return;
        running = id;
        setActive(active);
        progress.hidden = false;
        progress.textContent = `Installing ${title}…`;
        try {
            const applied = await activate(actions, revision, id, lifetime);
            if (lifetime.aborted) return;
            setActive(applied);
            progress.textContent = `${title} is active.`;
            // The receipt is authoritative. A later read also reflects a
            // selection committed by another paired view in the meantime.
            await readActive(lifetime, true).catch(() => undefined);
        } catch (error) {
            if (lifetime.aborted) return;
            progress.textContent =
                error instanceof InstallError
                    ? error.message
                    : "Could not confirm the screen pack installation. Refresh packs to check the active pack.";
            if (error instanceof InstallError && error.refreshGallery) {
                retry.textContent = "Refresh gallery";
                retry.hidden = false;
            }
        } finally {
            running = undefined;
            if (!lifetime.aborted) setActive(active);
        }
    }
    function filter() {
        const term = search.value.trim().toLowerCase();
        const visible = cards.filter(({ title }) =>
            title.toLowerCase().includes(term),
        );
        list.replaceChildren(...visible.map(({ node }) => node));
        status.textContent =
            visible.length === 0
                ? cards.length === 0
                    ? "No screen packs in this release"
                    : "No matching screen packs"
                : visible.length === 1
                  ? "1 screen pack"
                  : `${visible.length} screen packs`;
    }
    async function load() {
        if (lifetime.aborted) return;
        pending?.abort();
        const request = new AbortController();
        pending = request;
        label.hidden = retry.hidden = wifi.hidden = true;
        retry.textContent = "Retry";
        if (!running) progress.hidden = true;
        list.replaceChildren();
        status.textContent = "Loading screen packs…";
        const result = await browse(actions, request.signal);
        const current =
            typeof result === "string"
                ? undefined
                : await readActive(request.signal).catch(() => undefined);
        if (request.signal.aborted || lifetime.aborted || !section.open) return;
        pending = undefined;
        if (typeof result === "string") {
            status.textContent = messages[result];
            wifi.hidden = result !== "offline" || !openWifi;
            retry.hidden = result === "pairing";
            return;
        }
        cards = result.packs.map((entry) =>
            card(
                entry,
                result.revision,
                actions,
                (...args) => void install(...args),
            ),
        );
        setActive(running || current === undefined ? active : current);
        label.hidden = false;
        filter();
    }
    section.addEventListener("toggle", () => {
        if (section.open) void load();
        else pending?.abort();
    });
    retry.addEventListener("click", () => void load());
    search.addEventListener("input", filter);
    lifetime.addEventListener("abort", () => pending?.abort(), { once: true });
    return { section, setActive };
}
