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

// Tells this page's reports from another page's.
const PAGE_ID = Math.floor(Math.random() * 1_000_000);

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

// Bright-pixel centroid in the source's own pixels; undefined when unreadable.
export function centroid(
    canvas: HTMLCanvasElement,
    image: CanvasImageSource,
    width: number,
    height: number,
): { x: number; y: number } | undefined {
    try {
        const context = canvas.getContext("2d", { willReadFrequently: true });
        if (!context || !width || !height) return;
        context.clearRect(0, 0, canvas.width, canvas.height);
        context.drawImage(image, 0, 0, canvas.width, canvas.height);
        const { data } = context.getImageData(
            0,
            0,
            canvas.width,
            canvas.height,
        );
        let x = 0;
        let y = 0;
        let count = 0;
        for (let i = 0; i < data.length; i += 4) {
            if (data[i + 3]! < 128) continue;
            if (Math.max(data[i]!, data[i + 1]!, data[i + 2]!) < 128) continue;
            const pixel = i / 4;
            x += pixel % canvas.width;
            y += Math.floor(pixel / canvas.width);
            count++;
        }
        if (!count) return;
        return {
            x: ((x / count + 0.5) * width) / canvas.width,
            y: ((y / count + 0.5) * height) / canvas.height,
        };
    } catch {
        return undefined;
    }
}

// What paints at the face's centre, topmost first, then every picture in
// the document. The centre is the clip's bright-pixel centre, else its box's.
export function paints(
    stage: HTMLElement,
    canvas: HTMLCanvasElement,
    video: HTMLVideoElement,
) {
    const box = video.getBoundingClientRect();
    const area = box.width ? box : stage.getBoundingClientRect();
    let x = area.x + area.width / 2;
    let y = area.y + area.height / 2;
    const { videoWidth, videoHeight } = video;
    const centre = centroid(canvas, video, videoWidth, videoHeight);
    if (centre && box.width && box.height) {
        const scale = Math.min(
            box.width / videoWidth,
            box.height / videoHeight,
        );
        x = box.x + (box.width - videoWidth * scale) / 2 + centre.x * scale;
        y = box.y + (box.height - videoHeight * scale) / 2 + centre.y * scale;
    }
    const page = {
        page_id: PAGE_ID,
        visibility_state: document.visibilityState,
    };
    const point_x = Math.max(0, Math.round(x));
    const point_y = Math.max(0, Math.round(y));
    return [
        {
            probe: "point" as const,
            ...page,
            point_x,
            point_y,
            ...fit(under(stage, point_x, point_y)),
        },
        { probe: "media" as const, ...page, ...fit(media()) },
    ];
}
