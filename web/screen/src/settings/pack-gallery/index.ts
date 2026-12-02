import { settingsUrl } from "../api";
import { element } from "../forms";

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

function galleryUrl(actions: string, suffix = "") {
    const url = new URL(settingsUrl(actions));
    url.pathname = `/_screen/pack-gallery/v1${suffix}`;
    return url;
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
    addManually: () => void,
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
    const add = element("button", "Add from URL");
    add.type = "button";
    add.setAttribute("aria-label", `Add ${title} from URL`);
    add.addEventListener("click", addManually);
    item.append(still, element("h3", title), element("p", license), add);
    return item;
}

export function packGallery(
    actions: string,
    lifetime: AbortSignal,
    openWifi: (() => void) | undefined,
    addManually: () => void,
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
    const retry = element("button", "Retry");
    retry.type = "button";
    retry.hidden = true;
    const wifi = element("button", "Open Wi-Fi settings");
    wifi.type = "button";
    wifi.hidden = true;
    if (openWifi) wifi.addEventListener("click", openWifi);
    section.append(
        element("summary", "Screen packs"),
        label,
        status,
        wifi,
        retry,
        list,
    );

    let pending: AbortController | undefined;
    let cards: { node: HTMLLIElement; title: string }[] = [];
    function filter() {
        const term = search.value.trim().toLowerCase();
        const visible = cards.filter(({ title }) => title.includes(term));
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
        list.replaceChildren();
        status.textContent = "Loading screen packs…";
        const result = await browse(actions, request.signal);
        if (request.signal.aborted || lifetime.aborted || !section.open) return;
        pending = undefined;
        if (typeof result === "string") {
            status.textContent = messages[result];
            wifi.hidden = result !== "offline" || !openWifi;
            retry.hidden = result === "pairing";
            return;
        }
        cards = result.packs.map((entry) => ({
            node: card(entry, result.revision, actions, addManually),
            title: `${entry.name} ${entry.version}`.toLowerCase(),
        }));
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
    return section;
}
