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
export const SHIFT = "--surface-face-shift";

const stageOf = (host: HTMLElement) =>
    host.querySelector<HTMLElement>(":scope > .pack-stage");

/** The stage's resting `translate`, in px. */
function translated(node: HTMLElement): [number, number] {
    const value = getComputedStyle(node).translate;
    if (!value || value === "none") return [0, 0];
    const [x = 0, y = 0] = value.split(" ").map((v) => Number.parseFloat(v));
    return [x || 0, y || 0];
}

/** Where the face is drawn inside the stage `box`: its picture, contained,
 *  or the whole box while no picture has a size yet. */
function drawn(node: HTMLElement, box: Rect): Rect {
    for (const media of node.querySelectorAll<
        HTMLImageElement | HTMLVideoElement
    >(":scope > :is(img, video):not(.pack-mouth, [hidden])")) {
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
        return {
            x: box.x + (box.width - width * scale) / 2,
            y: box.y + (box.height - height * scale) / 2,
            width: width * scale,
            height: height * scale,
        };
    }
    return box;
}

/**
 * How far left the face goes beside a side card whose left edge is `left`,
 * over the presentation `area`: its centre to the middle of the free space
 * left of the card, but its left edge never past the area's. Zero or less.
 */
export function shift(host: HTMLElement, area: Rect, left: number): number {
    const node = stageOf(host);
    const box = node && measure(node);
    if (!node || !box) return 0;
    const [x] = translated(node);
    const face = drawn(node, { ...box, x: box.x - x });
    const centre = face.x + face.width / 2;
    const wanted = (area.x + left) / 2 - centre;
    return Math.round(Math.min(0, Math.max(wanted, area.x - face.x)));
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
