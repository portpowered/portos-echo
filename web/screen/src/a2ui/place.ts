// Where an open surface goes and how its parts come in (design
// 2026-12-02-a2ui-screen.md, section 4.3; owner 2026-12-05).
//
// A createSurface's `metadata.extensions.echo_placement` (contract
// `a2ui::page::Placement`) asks for "side", "full" or "auto" (the default).
// On the side, the surface takes the pack's right-side card slot, the one a
// link code or an approval uses, from under the gear down to the captions
// band, and the face stays full size on its left. On the whole screen the
// face shrinks to a badge in the top-left corner and the surface takes the
// rest below the badge and the gear. A side or auto surface whose content
// does not fit the slot moves to the whole screen: nothing is ever cut off.
// A surface whose root is a Gallery, WebVideo or Map is the whole screen
// whatever it asks (surface.css).

export interface Rect {
    x: number;
    y: number;
    width: number;
    height: number;
}

/** What a surface asks for, and where the page put it (`echo.placed`). */
export type Placement = "side" | "full" | "auto";
export type Placed = "side" | "full" | "overflow" | "no_slot";
export const PLACEMENT = "echo_placement";
/** Why a side surface found no slot: the presentation had no box, no pack
 *  face was shown, or the slot was too narrow. */
export type SlotMiss = "no_area" | "no_stage" | "narrow";
/** What `echo.placed` says besides the placement, for the trace: with
 *  `no_slot`, why and what the page measured; always, the box the surface
 *  was given (0 when it has none), so a placed surface nobody can see shows. */
export interface PlacedDetail {
    slot_miss?: SlotMiss;
    area_w?: number;
    area_h?: number;
    left?: number;
    surface_w?: number;
    surface_h?: number;
}

/** The face badge: top left, the stage's 16:10 shape at 15%. */
export const BADGE: Rect = { x: 12, y: 12, width: 144, height: 90 };
export const GAP = 12;
/** A side card ends at most this far above the bottom: inside its 12 px
 *  padding and 2 px border its words end at the captions band, the bottom
 *  120 px (surface.css). */
const BAND = 106;
/** The side slot's left edge, as a share of the pack's area, when the pack
 *  names no card slot beside its stage, and the furthest right it starts
 *  when the pack's card slot is further right: the slot is at least the
 *  right 40%, 372 px of the Echo's 960. A card slot at 70% would leave 276 px,
 *  too narrow for a tile (dots 1.6.0 on the Echo, 2026-12-05). */
export const SIDE_LEFT = 60;
/** A narrower side slot is no slot: the surface takes the whole screen. */
export const SIDE_MIN = 280;
/** Each part enters this long after the one above it, over ENTER ms. */
export const STAGGER = 70;
export const ENTER = 240;

/** A box of the page in CSS px, or none while it is not shown. */
export function measure(node: Element | null): Rect | undefined {
    if (!node || !node.getClientRects().length) return undefined;
    const { x, y, width, height } = node.getBoundingClientRect();
    if (width <= 0 || height <= 0) return undefined;
    return { x, y, width, height };
}

export const meets = (a: Rect, b: Rect) =>
    a.x < b.x + b.width &&
    b.x < a.x + a.width &&
    a.y < b.y + b.height &&
    b.y < a.y + a.height;

/** The placement a surface's metadata asks for; anything else is auto. */
export function asked(metadata: unknown): Placement {
    const value = (
        metadata as { extensions?: Record<string, unknown> } | undefined
    )?.extensions?.[PLACEMENT];
    return value === "side" || value === "full" ? value : "auto";
}

/**
 * The whole-screen rectangle in a `width` x `height` viewport, clear of the
 * badge and the gear.
 */
export function place(
    width: number,
    height: number,
    gear: Rect | undefined,
): Rect {
    const top =
        Math.max(BADGE.y + BADGE.height, gear ? gear.y + gear.height : 0) + GAP;
    const bottom = height - GAP;
    return {
        x: GAP,
        y: Math.round(top),
        width: width - 2 * GAP,
        height: Math.max(0, Math.round(bottom - top)),
    };
}

/**
 * The side slot in a `width` x `height` viewport: from `left` to the right
 * edge, under the gear and above the captions band; none when it is too
 * narrow to hold a card. A side card is as tall as its content, up to the
 * slot's height.
 */
export function side(
    width: number,
    height: number,
    left: number,
    gear: Rect | undefined,
): Rect | undefined {
    const top = (gear ? gear.y + gear.height : BADGE.y) + GAP;
    const slot = {
        x: Math.round(left),
        y: Math.round(top),
        width: Math.round(width - GAP - left),
        height: Math.max(0, Math.round(height - BAND - top)),
    };
    return slot.width >= SIDE_MIN ? slot : undefined;
}

/**
 * The face beside a side surface: the stage's own box, as large as fits left
 * of the slot and never larger than it was, centred in that room.
 */
export function beside(stage: Rect, slot: Rect): Rect {
    const room = slot.x - 2 * GAP;
    const scale = Math.min(1, room / stage.width);
    const width = stage.width * scale;
    const height = stage.height * scale;
    return {
        x: Math.round(GAP + (room - width) / 2),
        y: Math.round(stage.y + (stage.height - height) / 2),
        width: Math.round(width),
        height: Math.round(height),
    };
}

const component = (node: Element) =>
    node.localName.includes("-") && node.localName !== "a2ui-surface";

/** The components under `node` whose nearest component ancestor it is. */
function children(node: Element): Element[] {
    return [...node.children].flatMap((child) =>
        component(child) ? [child] : children(child),
    );
}

/**
 * The surface's top-level parts, top to bottom: the root's own components,
 * with each of a list's items a part of its own. A root with none is one part.
 */
export function parts(view: Element): Element[] {
    const root = [...view.children].find(component);
    if (!root) return [];
    const found = children(root).flatMap((part) =>
        part.localName === "a2ui-list" ? children(part) : [part],
    );
    return found.length ? found : [root];
}

/** What draws a part: itself, or for a box-less wrapper its own children. */
function boxes(node: Element): Element[] {
    const display = getComputedStyle(node).display;
    if (display !== "contents" && display !== "inline") return [node];
    return [...node.children].flatMap(boxes);
}

/** Our catalog's whole-screen media, which is there at once. */
const MEDIA = /^echo-(gallery|web-video|map)$/;

/**
 * Bring in the parts not yet `seen`, one after another: a short fade and
 * slide, STAGGER ms apart. Parts already on screen never enter again. With
 * `still` (prefers-reduced-motion) they appear at once. Returns how many
 * entered. A part settles down into place: a part held below its place
 * would add to the surface's scroll height and read as an overflow.
 */
export function reveal(
    view: Element,
    seen: WeakSet<Element>,
    still: boolean,
): number {
    let entered = 0;
    for (const part of parts(view)) {
        if (seen.has(part)) continue;
        seen.add(part);
        if (still || MEDIA.test(part.localName)) continue;
        for (const box of boxes(part))
            box.animate(
                [
                    { opacity: 0, transform: "translateY(-12px)" },
                    { opacity: 1, transform: "none" },
                ],
                {
                    duration: ENTER,
                    delay: entered * STAGGER,
                    easing: "ease-out",
                    fill: "backwards",
                },
            );
        entered++;
    }
    return entered;
}

/** True when the surface's content needs more room than its box gives. */
export function overflows(view: HTMLElement): boolean {
    return (
        view.scrollHeight > view.clientHeight + 1 ||
        view.scrollWidth > view.clientWidth + 1
    );
}

/** An open surface as the placer sees it. */
export interface Placing {
    node: HTMLElement;
    view: HTMLElement;
    asked: Placement;
    placed: Placed;
    /** Why the last decision found no slot, and what it measured. */
    missed?: PlacedDetail | undefined;
}

/** The side slot, or why there is none and what was measured. */
interface Found {
    rect?: Rect;
    miss?: PlacedDetail;
}

/** Our catalog's whole-screen roots (surface.css). */
const MEDIA_ROOT =
    ":scope > a2ui-surface > :is(echo-gallery, echo-web-video, echo-map)";
/** The clocks a side surface hides only when it meets them, as a native card
 *  does (layout.ts). */
const CLOCKS = ":scope > :is(.pack-clock, .pack-date, .home-clock)";
const gear = () => measure(document.querySelector(".corner-control"));

/** Lays out the open surface over the page's presentation `host`. */
export function placer(host: HTMLElement) {
    // The side slot: the pack's card slot beside its stage (layout.ts gives
    // its left edge as --pack-side-x) or the right 40%, whichever is wider;
    // none without a pack face to sit beside.
    function slot(): Found {
        const area = measure(host);
        if (!area) return { miss: { slot_miss: "no_area" } };
        const size = {
            area_w: Math.round(area.width),
            area_h: Math.round(area.height),
        };
        if (!host.querySelector(".pack-stage"))
            return { miss: { slot_miss: "no_stage", ...size } };
        const share = Number.parseFloat(
            host.style.getPropertyValue("--pack-side-x"),
        );
        const left =
            area.x +
            (Math.min(Number.isFinite(share) ? share : SIDE_LEFT, SIDE_LEFT) /
                100) *
                area.width;
        const rect = side(window.innerWidth, window.innerHeight, left, gear());
        if (rect) return { rect };
        return {
            miss: { slot_miss: "narrow", ...size, left: Math.round(left) },
        };
    }
    // The face beside the slot, from the stage's own box with no surface:
    // the classes come off and back on before anything is drawn.
    function face(rect: Rect): void {
        const stage = host.querySelector(".pack-stage");
        host.classList.remove("surface-side", "surface-open");
        const natural = measure(stage);
        host.classList.add("surface-side", "surface-open");
        if (!natural) return;
        for (const [key, value] of Object.entries(beside(natural, rect)))
            host.style.setProperty(`--side-face-${key}`, `${value}px`);
    }
    /** Size and place `open` where it is now; a covered one is not shown. */
    function apply(open: Placing, covered: boolean): void {
        const sided =
            open.placed === "side" && !covered ? slot().rect : undefined;
        host.classList.toggle("surface-side", !!sided);
        open.node.dataset.placed = sided ? "side" : "full";
        if (sided) face(sided);
        const rect =
            sided ?? place(window.innerWidth, window.innerHeight, gear());
        const style = open.node.style;
        style.left = `${rect.x}px`;
        style.top = `${rect.y}px`;
        style.width = `${rect.width}px`;
        // A side card is as tall as its content, up to the slot; a
        // whole-screen surface takes its whole rectangle.
        style.height = sided ? "" : `${rect.height}px`;
        style.maxHeight = sided ? `${rect.height}px` : "";
        const card = (sided && measure(open.node)) || rect;
        const clocks = [...host.querySelectorAll(CLOCKS)].map(measure);
        host.classList.toggle(
            "surface-over-clock",
            !!sided && clocks.some((clock) => !!clock && meets(clock, card)),
        );
    }
    /** Where `open` goes now. A side surface that overflows the slot moves
     *  to the whole screen, and stays there; one with no slot takes the
     *  whole screen too (`apply`), never nothing. */
    function decide(open: Placing): Placed {
        open.missed = undefined;
        if (open.node.querySelector(MEDIA_ROOT) || open.asked === "full")
            return "full";
        if (open.placed === "overflow") return "overflow";
        const found = slot();
        if (!found.rect) {
            open.missed = found.miss;
            return "no_slot";
        }
        open.placed = "side";
        apply(open, false);
        return overflows(open.view) ? "overflow" : "side";
    }
    return { apply, decide };
}
