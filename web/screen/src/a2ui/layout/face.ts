// The face beside a side card (owner 2026-12-05): while a side card is open
// the pack's stage slides left, at its own size, so its face sits in the free
// space left of the card, never past the presentation's left edge; it slides
// back when the card closes. A whole-screen surface still makes it the badge.
//
// Every move of the stage, into the side, back, to and from the badge, is one
// glide from wherever it is drawn at that moment: a move that interrupts
// another starts from the current position, and a change that ends where the
// face already is does nothing, so a replaced card or a reopened stream never
// snaps it. The glide animates the stage's `translate` and `scale` (the badge
// pins its box and transform with !important, which an animation cannot
// override); its resting place is the stylesheet's (surface.css).

interface Rect {
    x: number;
    y: number;
    width: number;
    height: number;
}

/** A box of the page in CSS px, or none while it is not shown. */
function measure(node: Element): Rect | undefined {
    if (!node.getClientRects().length) return undefined;
    const { x, y, width, height } = node.getBoundingClientRect();
    return width > 0 && height > 0 ? { x, y, width, height } : undefined;
}

const MOVE = 280;
const ID = "surface-face";
/** The custom property surface.css shifts the stage by on the side. */
const SHIFT = "--surface-face-shift";
/** The stage's backdrop, for the strip it leaves (surface.css). */
const FILL = "--surface-face-fill";

const stageOf = (host: HTMLElement) =>
    host.querySelector<HTMLElement>(":scope > .pack-stage");

/** The stage's resting `translate`, in px. */
function translated(node: HTMLElement): [number, number] {
    const value = getComputedStyle(node).translate;
    if (!value || value === "none") return [0, 0];
    const [x = 0, y = 0] = value.split(" ").map((v) => Number.parseFloat(v));
    return [x || 0, y || 0];
}

/** The face's artwork in `media`, as fractions of its frame: where its
 *  pixels differ from its top-left corner's (the backdrop the face is drawn
 *  on). A pack's picture fills the stage, so the face is the part of it that
 *  is drawn; none while it cannot be read (not decoded yet, or another
 *  origin's). */
let probe: HTMLCanvasElement | undefined;
function artwork(media: CanvasImageSource): Rect | undefined {
    try {
        probe ??= Object.assign(document.createElement("canvas"), {
            width: 160,
            height: 100,
        });
        const { width, height } = probe;
        const context = probe.getContext("2d", { willReadFrequently: true });
        if (!context) return undefined;
        context.clearRect(0, 0, width, height);
        context.drawImage(media, 0, 0, width, height);
        const { data } = context.getImageData(0, 0, width, height);
        let [left, top, right, bottom] = [width, height, 0, 0];
        for (let i = 0; i < data.length; i += 4) {
            let far = false;
            for (let c = 0; c < 4; c++)
                far ||= Math.abs(data[i + c]! - data[c]!) >= 32;
            if (!far) continue;
            const x = (i / 4) % width;
            const y = Math.floor(i / 4 / width);
            left = Math.min(left, x);
            top = Math.min(top, y);
            right = Math.max(right, x + 1);
            bottom = Math.max(bottom, y + 1);
        }
        if (right <= left) return undefined;
        return {
            x: left / width,
            y: top / height,
            width: (right - left) / width,
            height: (bottom - top) / height,
        };
    } catch {
        return undefined;
    }
}

/** Where the face is drawn inside the stage `box`: its artwork in its
 *  picture, contained; the whole picture while the artwork cannot be read;
 *  the whole box while no picture has a size yet. */
function drawn(node: HTMLElement, box: Rect): Rect {
    for (const media of node.querySelectorAll<
        HTMLImageElement | HTMLVideoElement
    >(":scope > :is(img, video):not(.pack-mouth, [hidden], [data-leaving])")) {
        const width =
            media instanceof HTMLVideoElement
                ? media.videoWidth
                : media.naturalWidth;
        const height =
            media instanceof HTMLVideoElement
                ? media.videoHeight
                : media.naturalHeight;
        if (!width || !height) continue;
        const scale = Math.min(box.width / width, box.height / height);
        const picture = {
            x: box.x + (box.width - width * scale) / 2,
            y: box.y + (box.height - height * scale) / 2,
            width: width * scale,
            height: height * scale,
        };
        const art = artwork(media);
        return art
            ? {
                  x: picture.x + art.x * picture.width,
                  y: picture.y + art.y * picture.height,
                  width: art.width * picture.width,
                  height: art.height * picture.height,
              }
            : picture;
    }
    return box;
}

/** How wide the face is drawn, when it is a picture's artwork narrower than
 *  the stage; none for a scenic stage, a model or a face not read yet. */
export function faceWidth(host: HTMLElement): number | undefined {
    const node = stageOf(host);
    if (!node || node.hasAttribute("data-scenic")) return undefined;
    const box = measure(node);
    const face = box && drawn(node, box);
    return box && face && face.width < box.width ? face.width : undefined;
}

/**
 * How far left the face goes beside a side card whose left edge is `left`,
 * over the presentation `area`: its centre to the middle of the free space
 * left of the card, but its left edge never past the area's. Zero or less.
 * A pack's stage often fills the page; its face, the artwork drawn in it,
 * still has room to go (device check, 2026-12-05).
 */
function shift(host: HTMLElement, area: Rect, left: number): number {
    const node = stageOf(host);
    const box = node && measure(node);
    if (!node || !box) return 0;
    const [x] = translated(node);
    const face = drawn(node, { ...box, x: box.x - x });
    const centre = face.x + face.width / 2;
    const wanted = (area.x + left) / 2 - centre;
    return Math.round(Math.min(0, Math.max(wanted, area.x - face.x)));
}

/** Slides the face beside a side card whose left edge is `left` over the
 *  presentation `area`, or back with none. The stage's backdrop follows it
 *  over the strip it leaves (a shadow, surface.css), so a pack whose
 *  backdrop is not the page's shows no seam. */
export function slide(host: HTMLElement, area?: Rect, left?: number): void {
    const node = stageOf(host);
    if (!node || !area || left === undefined) {
        host.style.removeProperty(SHIFT);
        host.style.removeProperty(FILL);
        return;
    }
    host.style.setProperty(SHIFT, `${shift(host, area, left)}px`);
    host.style.setProperty(FILL, getComputedStyle(node).backgroundColor);
}

/** Glides the face through every change `change` makes to the page. */
export function facer(host: HTMLElement) {
    let depth = 0;
    let from: { node: HTMLElement; rect: Rect } | undefined;
    function begin(): void {
        const node = stageOf(host);
        const rect = node && measure(node);
        from = node && rect ? { node, rect } : undefined;
        // Measured where it is drawn; the rest is measured at rest.
        for (const animation of node?.getAnimations() ?? [])
            if (animation.id === ID) animation.cancel();
    }
    function end(still: boolean): void {
        const start = from;
        from = undefined;
        if (!start || still || !start.node.isConnected) return;
        const { node, rect } = start;
        const to = measure(node);
        if (!to) return;
        const near = (a: number, b: number) => Math.abs(a - b) < 0.5;
        if (
            near(rect.x, to.x) &&
            near(rect.y, to.y) &&
            near(rect.width, to.width) &&
            near(rect.height, to.height)
        )
            return;
        // With the origin at the stage's top-left, its drawn top-left is
        // L + translate + scale * f, where f is its transform's offset.
        const style = getComputedStyle(node);
        const matrix = new DOMMatrixReadOnly(
            style.transform === "none" ? undefined : style.transform,
        );
        const [tx, ty] = translated(node);
        const sx = rect.width / to.width;
        const sy = rect.height / to.height;
        const left = to.x - tx - matrix.e;
        const top = to.y - ty - matrix.f;
        const animation = node.animate(
            [
                {
                    transformOrigin: "0 0",
                    translate: `${rect.x - left - sx * matrix.e}px ${rect.y - top - sy * matrix.f}px`,
                    scale: `${sx} ${sy}`,
                },
                {
                    transformOrigin: "0 0",
                    translate: `${tx}px ${ty}px`,
                    scale: "1 1",
                },
            ],
            { duration: MOVE, easing: "ease-out" },
        );
        animation.id = ID;
    }
    /** Runs `change`, then glides the face from where it was drawn before
     *  to where it rests after; `still` (reduced motion) moves it at once.
     *  Nested calls glide once, for the outermost change. */
    return function moved<T>(change: () => T, still: boolean): T {
        if (depth++ === 0) begin();
        try {
            return change();
        } finally {
            if (--depth === 0) end(still);
        }
    };
}
