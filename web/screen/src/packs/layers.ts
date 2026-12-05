// What paints where the face is, for the bridge's trace: tag names, pack file
// names, CSS keywords and whole pixels, never page text. On the device a held
// face reported as shown and playing while the screen showed the idle clip
// (2026-12-05); these say which layer was on top.
export interface Layer {
    tag: string;
    // The element's id, else up to three of its classes joined by dots.
    name?: string;
    // The file a video, image or background image shows: its base name,
    // `blob`, `data`, `gradient` or `other`.
    file?: string;
    z: string;
    opacity: number;
    visibility: string;
    display: string;
    x: number;
    y: number;
    w: number;
    h: number;
    paused?: boolean;
    time_ms?: number;
}

// A trace row stays well under the bridge's 4 KiB limit.
export const LAYERS_MAX = 16;
const LAYERS_BYTES = 2800;

function basename(url: string): string | undefined {
    if (!url) return undefined;
    if (url.startsWith("blob:")) return "blob";
    if (url.startsWith("data:")) return "data";
    try {
        const name = new URL(url, location.href).pathname.split("/").pop();
        return name && /^[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}$/.test(name)
            ? name
            : "other";
    } catch {
        return "other";
    }
}

function shown(element: Element, style: CSSStyleDeclaration) {
    if (element instanceof HTMLVideoElement)
        return basename(element.dataset.clip ?? element.currentSrc);
    if (element instanceof HTMLImageElement)
        return basename(
            element.dataset.src ??
                element.getAttribute("src") ??
                element.currentSrc,
        );
    const image = style.backgroundImage;
    if (!image || image === "none") return undefined;
    const url = /url\(["']?([^"')]*)["']?\)/.exec(image)?.[1];
    return url === undefined ? "gradient" : basename(url);
}

function keyword(value: string): string {
    return /^[a-z-]{1,32}$/.test(value) ? value : "other";
}

export function layer(element: Element): Layer {
    const style = getComputedStyle(element);
    const box = element.getBoundingClientRect();
    const name =
        element.id || [...element.classList].slice(0, 3).join(".") || "";
    const file = shown(element, style);
    const opacity = Math.round(Number(style.opacity) * 100);
    const z = /^(auto|-?\d{1,10})$/.test(style.zIndex) ? style.zIndex : "other";
    const video = element instanceof HTMLVideoElement ? element : undefined;
    const time = video ? Math.round(video.currentTime * 1000) : NaN;
    return {
        tag: /^[a-z][a-z0-9-]{0,15}$/.test(element.localName)
            ? element.localName
            : "other",
        ...(/^[A-Za-z0-9_.-]{1,48}$/.test(name) ? { name } : {}),
        ...(file ? { file } : {}),
        z,
        opacity: Number.isFinite(opacity)
            ? Math.min(100, Math.max(0, opacity))
            : 100,
        visibility: keyword(style.visibility),
        display: keyword(style.display),
        x: Math.round(box.x),
        y: Math.round(box.y),
        w: Math.round(box.width),
        h: Math.round(box.height),
        ...(video ? { paused: video.paused } : {}),
        ...(Number.isFinite(time) && time >= 0 ? { time_ms: time } : {}),
    };
}

// At most LAYERS_MAX layers that fit in a row; `dropped` counts the rest.
export function fit(elements: Element[]): {
    layers: Layer[];
    dropped?: number;
} {
    const layers = elements.slice(0, LAYERS_MAX).map(layer);
    while (layers.length && JSON.stringify(layers).length > LAYERS_BYTES)
        layers.pop();
    const dropped = elements.length - layers.length;
    return dropped ? { layers, dropped } : { layers };
}

// Every element at the point, topmost first. The stage takes no pointer, so
// it is hit-tested only for this call.
export function under(stage: HTMLElement, x: number, y: number): Element[] {
    const before = stage.style.pointerEvents;
    stage.style.pointerEvents = "auto";
    try {
        return document.elementsFromPoint(x, y);
    } finally {
        stage.style.pointerEvents = before;
    }
}

// Every video, image and canvas in the document, and every element with a
// background image, in document order.
export function media(): Element[] {
    return [...document.querySelectorAll("*")].filter(
        (element) =>
            ["video", "img", "canvas"].includes(element.localName) ||
            getComputedStyle(element).backgroundImage !== "none",
    );
}
