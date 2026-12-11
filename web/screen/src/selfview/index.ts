// The self-view (design 2026-12-09-wakes-loops-media-bus.md, section 4.8):
// the screen app overlays the live camera preview, a TextureView above the
// WebView, in a corner rectangle. The page reserves and frames that
// rectangle: a subtle border and a small "Camera" label, drawn from the
// frame's `self_view` alone (the page posts nothing for it), or from an open
// surface's `CameraView` (camera-view.ts) when the frame says nothing.
//
// There is one tile. The bridge turns a `CameraView` into `self_view`, and
// then the frame decides: `visible: false` hides the tile even while the
// surface still holds its `CameraView` (shutter, mute), and nothing is ever
// drawn twice.
//
// The clock and the date sit bottom right (owner). A bottom tile that would
// cover them moves up until it sits above them. `window.echoSelfView()` says
// where the tile is, in CSS px (dp in the screen app's WebView), or null.
import type { Corner, SelfView, SelfViewSize } from "../model";

/** The tile's sizes in CSS px, as the contract's `SelfViewSize` in dp. */
export const SIZES: Record<SelfViewSize, { width: number; height: number }> = {
    small: { width: 240, height: 180 },
    medium: { width: 320, height: 240 },
};
/** The gap to the screen's edges and to the clock: the `--space-4` token. */
export const MARGIN_PX = 16;
const CLOCKS = ".pack-clock, .pack-date, .home-clock";

export interface Spec {
    corner: Corner;
    size: SelfViewSize;
}

export interface Rect {
    x: number;
    y: number;
    width: number;
    height: number;
}

declare global {
    interface Window {
        echoSelfView?: () => Rect | null;
    }
}

// The open surfaces' CameraView components, newest last.
const claims = new Map<Element, Spec>();
const listeners = new Set<() => void>();

/** A `CameraView` asks for the tile (`spec`) or lets it go (undefined). */
export function claim(owner: Element, spec: Spec | undefined): void {
    const had = claims.get(owner);
    if (had?.corner === spec?.corner && had?.size === spec?.size) return;
    claims.delete(owner);
    if (spec) claims.set(owner, spec);
    for (const listener of listeners) listener();
}

/** What the tile shows: the frame's `self_view` when it has one, else the
 *  newest `CameraView` on a surface that is not hidden (a state that covers
 *  surfaces hides it), else nothing. */
export function shown(view: SelfView | undefined): Spec | undefined {
    if (view) return view.visible ? view : undefined;
    return [...claims]
        .filter(([owner]) => !owner.closest("[hidden]"))
        .map(([, spec]) => spec)
        .pop();
}

const meets = (a: Rect, b: Rect) =>
    a.x < b.x + b.width &&
    b.x < a.x + a.width &&
    a.y < b.y + b.height &&
    b.y < a.y + a.height;

/** The words of each clock and date showing under `host`; `watch` sees
 *  each one, so the tile moves again when its words do. */
function clocks(host: HTMLElement, watch: ResizeObserver): Rect[] {
    return [...host.querySelectorAll<HTMLElement>(CLOCKS)].flatMap((node) => {
        watch.observe(node);
        if (!node.checkVisibility({ visibilityProperty: true })) return [];
        const range = document.createRange();
        range.selectNodeContents(node);
        const { x, y, width, height } = range.getBoundingClientRect();
        return width && height ? [{ x, y, width, height }] : [];
    });
}

/**
 * Where the tile goes for `spec` on a `width` by `height` screen: its corner,
 * MARGIN_PX from both edges. A bottom tile that comes within MARGIN_PX of a
 * clock box moves up to MARGIN_PX above the highest one it meets, never
 * above the top margin.
 */
export function placeTile(
    spec: Spec,
    width: number,
    height: number,
    avoid: readonly Rect[],
): Rect & { raised: boolean } {
    const size = SIZES[spec.size];
    const x = spec.corner.endsWith("left")
        ? MARGIN_PX
        : width - MARGIN_PX - size.width;
    const top = spec.corner.startsWith("top");
    const y = top ? MARGIN_PX : height - MARGIN_PX - size.height;
    const near = {
        x: x - MARGIN_PX,
        y: y - MARGIN_PX,
        width: size.width + 2 * MARGIN_PX,
        height: size.height + 2 * MARGIN_PX,
    };
    const hit = top ? [] : avoid.filter((box) => meets(near, box));
    if (!hit.length) return { x, y, ...size, raised: false };
    const above = Math.min(...hit.map((box) => box.y)) - MARGIN_PX;
    return {
        x,
        y: Math.max(MARGIN_PX, Math.floor(above - size.height)),
        ...size,
        raised: true,
    };
}

/** The tile on `root`, clear of the clocks under `host`. */
export function mountSelfView(root: HTMLElement, host: HTMLElement) {
    const tile = document.createElement("div");
    tile.className = "self-view";
    tile.hidden = true;
    tile.setAttribute("role", "img");
    tile.setAttribute("aria-label", "Camera self-view");
    const label = document.createElement("span");
    label.className = "self-view-label";
    label.textContent = "Camera";
    tile.append(label);
    root.append(tile);
    let frame: SelfView | undefined;
    let placed: Rect | null = null;

    function place(): void {
        const spec = shown(frame);
        tile.hidden = !spec;
        placed = null;
        if (!spec) return;
        const { raised, ...rect } = placeTile(
            spec,
            window.innerWidth,
            window.innerHeight,
            clocks(host, sizes),
        );
        tile.dataset.corner = spec.corner;
        tile.dataset.size = spec.size;
        tile.classList.toggle("self-view-raised", raised);
        tile.style.left = `${rect.x}px`;
        tile.style.top = `${rect.y}px`;
        tile.style.width = `${rect.width}px`;
        tile.style.height = `${rect.height}px`;
        placed = rect;
    }

    // A pack's clock comes and goes with the pack, and an open surface hides
    // it (a class on the host); a covering state hides the surface; a new
    // window size moves the corners.
    const mutations = new MutationObserver(place);
    mutations.observe(host, {
        childList: true,
        attributes: true,
        attributeFilter: ["class", "hidden"],
    });
    const covers = new MutationObserver(place);
    covers.observe(host, {
        subtree: true,
        attributes: true,
        attributeFilter: ["hidden"],
    });
    const sizes = new ResizeObserver(place);
    sizes.observe(host);
    listeners.add(place);
    window.addEventListener("resize", place);
    window.echoSelfView = () => placed && { ...placed };

    return {
        /** The frame's `self_view`, drawn after the page laid the frame. */
        update(view: SelfView | undefined): void {
            frame = view;
            place();
        },
        dispose(): void {
            mutations.disconnect();
            covers.disconnect();
            sizes.disconnect();
            listeners.delete(place);
            window.removeEventListener("resize", place);
            delete window.echoSelfView;
            tile.remove();
        },
    };
}
