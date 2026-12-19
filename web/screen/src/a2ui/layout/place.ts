// Where an open surface goes (design 2026-12-02-a2ui-screen.md, section 4.3;
// owner 2026-12-05). How its parts come in and move is motion.ts.
//
// A createSurface's `metadata.extensions.echo_placement` (contract
// `a2ui::page::Placement`) asks for "side", "full" or "auto" (the default).
// On the side, the surface is a card on the right: from SIDE_START (45%)
// across to the right edge of the gear's column, from under the gear's row
// down to the captions band (or to near the bottom when captions are off).
// Its header row holds its title and its close button, centred under the
// gear. The card lies over the face's stage, above it; the face keeps its
// size and slides left into the free space beside the card (face.ts). On the whole screen the face shrinks to a
// badge in the top-left corner and the surface takes the rest below the
// badge and the gear. A side or auto surface whose content does not fit the
// slot moves to the whole screen: nothing is ever cut off. A side card that
// holds a list with pictures (owner 2026-12-05, "Up next") is the exception:
// it takes the right column's whole height and scrolls inside. A surface whose
// root is a Gallery, WebVideo or Map is the whole screen whatever it asks
// (surface.css).
//
// ChatGPT's sign-in (owner 2026-12-07) is a side card of the page's own,
// laid here as a side surface is (`lay`, `signinSlot`).

import { mark } from "../basic/pictures";
import { faceWidth, slide } from "./face";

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
/** With captions on, a surface ends at most this far above the bottom:
 *  inside a side card's 12 px padding and 2 px border its words end exactly
 *  at the captions band, the bottom 120 px (design 4.3 and its T5 rubric),
 *  and a whole-screen surface's 16 px keep them above it. With captions off
 *  it ends GAP above the bottom. */
export const BAND = 106;
/** An A2UI side card's left edge, as a share of the presentation's width
 *  (owner 2026-12-05): 432 px of the Echo's 960, so the card is 516 px wide
 *  and lies over part of the face, above it. A native card (an approval, an
 *  error) keeps the pack's own card slot (packs/layout.ts); the sign-in
 *  cards, ChatGPT's and the link code's, take this slot too. */
export const SIDE_START = 45;
/** A narrower side slot is no slot: the surface takes the whole screen. */
export const SIDE_MIN = 280;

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
 * badge and the gear, and ending above the captions band while `captions`
 * are on (as the side slot does), so its words are never under the band.
 */
export function place(
    width: number,
    height: number,
    gear: Rect | undefined,
    captions: boolean,
): Rect {
    const top =
        Math.max(BADGE.y + BADGE.height, gear ? gear.y + gear.height : 0) + GAP;
    const bottom = height - (captions ? BAND : GAP);
    return {
        x: GAP,
        y: Math.round(top),
        width: width - 2 * GAP,
        height: Math.max(0, Math.round(bottom - top)),
    };
}

/**
 * The side slot in a `height`-tall viewport: from `left` to the right edge
 * of the gear's `column`, from a GAP under the gear's row down to the
 * captions band, or to a GAP above the bottom while `captions` are off; none
 * when it is too narrow to hold a card. The card's header row holds its
 * close button under the gear (surface.css). A side card is as tall as its
 * content, up to the slot's height.
 */
export function side(
    height: number,
    left: number,
    column: Rect,
    captions: boolean,
): Rect | undefined {
    const top = column.y + column.height + GAP;
    const bottom = height - (captions ? BAND : GAP);
    const slot = {
        x: Math.round(left),
        y: Math.round(top),
        width: Math.round(column.x + column.width - left),
        height: Math.max(0, Math.round(bottom - top)),
    };
    return slot.width >= SIDE_MIN ? slot : undefined;
}

/** The gear's right-edge column, from the page's corner tokens
 *  (screen.css), so a side card ends on its edge even with no gear. */
export function column(width: number): Rect {
    const style = getComputedStyle(document.documentElement);
    const px = (name: string) =>
        Number.parseFloat(style.getPropertyValue(name)) || 0;
    const size = px("--corner-size");
    return {
        x: width - px("--corner-edge") - size,
        y: px("--corner-top"),
        width: size,
        height: size,
    };
}

/** A side card's left edge over the presentation `area`: SIDE_START of it. */
const sideLeft = (area: Rect) => area.x + (SIDE_START / 100) * area.width;

/** The clocks a side card hides only when it meets them, as a native card
 *  does (packs/layout.ts). */
const CLOCKS = ":scope > :is(.pack-clock, .pack-date, .home-clock)";

/**
 * Lays `node` as a side card into `rect` over the presentation `host` (owner
 * 2026-12-05): the face slides left beside it (face.ts), and a clock or date
 * it meets steps aside (surface.css). A `fitted` card is as tall as its
 * content, up to the rect; otherwise it takes the rect's whole height. An
 * A2UI side card and the ChatGPT sign-in card are both laid here.
 */
export function lay(
    host: HTMLElement,
    node: HTMLElement,
    rect: Rect,
    fitted: boolean,
): void {
    host.classList.add("surface-side");
    const area = measure(host);
    if (area) slide(host, area, rect.x);
    else slide(host);
    const style = node.style;
    style.left = `${rect.x}px`;
    style.top = `${rect.y}px`;
    style.width = `${rect.width}px`;
    style.height = fitted ? "" : `${rect.height}px`;
    style.maxHeight = fitted ? `${rect.height}px` : "";
    const card = measure(node) ?? rect;
    const clocks = [...host.querySelectorAll(CLOCKS)].map(measure);
    host.classList.toggle(
        "surface-over-clock",
        clocks.some((clock) => !!clock && meets(clock, card)),
    );
}

/** Takes a side card's marks off `host`: the face slides back and the clock
 *  and the date return. */
export function unlay(host: HTMLElement): void {
    host.classList.remove("surface-side", "surface-over-clock");
    slide(host);
}

/**
 * The ChatGPT sign-in's side card (owner 2026-12-07): in the side slot over
 * `host`, as an A2UI side card, over a pack's face or the plain page. No
 * voice runs while it shows, so it keeps no captions band. A page too narrow
 * for the slot gives it the whole width. None while `host` is not shown.
 */
export function signinSlot(host: HTMLElement): Rect | undefined {
    const area = measure(host);
    if (!area) return undefined;
    const right = column(window.innerWidth);
    // The card yields to a face wider than the free space (a figure's), so
    // the face beside it stays clear of it, while it keeps SIDE_MIN.
    const face = faceWidth(host);
    const left = Math.min(
        Math.max(sideLeft(area), face ? area.x + face + 2 * GAP : 0),
        right.x + right.width - SIDE_MIN,
    );
    return (
        side(window.innerHeight, left, right, false) ??
        side(window.innerHeight, area.x + GAP, right, false)
    );
}

/** The card wears the pack's colours: its stage background and its clock's
 *  text colour. A page with no pack keeps the screen's own. The clock may be
 *  hidden while the card is open, but keeps its colour. */
export function theme(host: HTMLElement, node: HTMLElement): void {
    const stage = host.querySelector<HTMLElement>(".pack-stage");
    const clock = host.querySelector(".pack-clock");
    const background = stage?.style.backgroundColor;
    if (background)
        node.style.setProperty("--a2ui-color-background", background);
    if (clock)
        node.style.setProperty(
            "--a2ui-color-on-background",
            getComputedStyle(clock).color,
        );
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
/** True when `view` holds a list with pictures: two or more items that
 *  pair a picture with words, in whatever shape (basic/pictures.ts). */
const pictured = (view: HTMLElement) => mark(view).rows >= 2;
/** A clock or date the pack draws: shown, visible and not empty. The
 *  surface's own hiding (surface-over-clock) is lifted before asking. */
function drawn(node: Element): Rect | undefined {
    const box = measure(node);
    const style = getComputedStyle(node);
    return box &&
        style.visibility === "visible" &&
        Number(style.opacity) > 0 &&
        node.textContent?.trim()
        ? box
        : undefined;
}
/** Marks a card with more below its bottom edge, so it fades there. */
function more(node: HTMLElement, view: HTMLElement): void {
    node.toggleAttribute(
        "data-more",
        node.hasAttribute("data-pictures") &&
            view.scrollTop + view.clientHeight < view.scrollHeight - 1,
    );
}
const watched = new WeakSet<HTMLElement>();
const gear = () => measure(document.querySelector(".corner-control"));

/**
 * Calls `arrange` when the window resizes and when a pack's stage mounts in
 * `host`, the first after a reload or a new pack's: a surface the bridge
 * replayed before the stage was up had no side slot, and has one now.
 * Returns what stops both.
 */
export function rearrange(host: HTMLElement, arrange: () => void): () => void {
    const staged = (record: MutationRecord) =>
        [...record.addedNodes].some(
            (node) => node instanceof Element && node.matches(".pack-stage"),
        );
    const stage = new MutationObserver((records) => {
        if (records.some(staged)) arrange();
    });
    stage.observe(host, { childList: true });
    window.addEventListener("resize", arrange);
    return () => {
        stage.disconnect();
        window.removeEventListener("resize", arrange);
    };
}

/** Lays out the open surface over the page's presentation `host`; `captions`
 *  says whether the captions strip is on, so the side slot keeps its band. */
export function placer(host: HTMLElement, captions: () => boolean) {
    // The side slot: from SIDE_START across the presentation to the right
    // edge of the gear's column; none without a pack face to lie over.
    function slot(): Found {
        const area = measure(host);
        if (!area) return { miss: { slot_miss: "no_area" } };
        const size = {
            area_w: Math.round(area.width),
            area_h: Math.round(area.height),
        };
        if (!host.querySelector(".pack-stage"))
            return { miss: { slot_miss: "no_stage", ...size } };
        const left = sideLeft(area);
        const rect = side(
            window.innerHeight,
            left,
            column(window.innerWidth),
            captions(),
        );
        if (rect) return { rect };
        return {
            miss: { slot_miss: "narrow", ...size, left: Math.round(left) },
        };
    }
    /** A list with pictures runs from the side slot's top down to a GAP
     *  above a clock or date the pack draws under it, or above the bottom
     *  without one. Captions may lie over its foot (owner 2026-12-05). */
    function reach(slot: Rect): Rect {
        let bottom = window.innerHeight - GAP;
        host.classList.remove("surface-over-clock");
        for (const node of host.querySelectorAll(CLOCKS)) {
            const clock = drawn(node);
            if (
                clock &&
                clock.y > slot.y &&
                clock.x < slot.x + slot.width &&
                slot.x < clock.x + clock.width
            )
                bottom = Math.min(bottom, clock.y - GAP);
        }
        return { ...slot, height: Math.max(0, Math.round(bottom - slot.y)) };
    }
    /** Size and place `open` where it is now; a covered one is not shown. */
    function apply(open: Placing, covered: boolean): void {
        const sided =
            open.placed === "side" && !covered ? slot().rect : undefined;
        const tall = !!sided && pictured(open.view);
        open.node.toggleAttribute("data-pictures", tall);
        open.node.dataset.placed = sided ? "side" : "full";
        // A side card is as tall as its content, up to the slot; a list with
        // pictures and a whole-screen surface take their whole rectangle.
        if (sided) lay(host, open.node, tall ? reach(sided) : sided, !tall);
        else {
            unlay(host);
            const rect = place(
                window.innerWidth,
                window.innerHeight,
                gear(),
                captions(),
            );
            const style = open.node.style;
            style.left = `${rect.x}px`;
            style.top = `${rect.y}px`;
            style.width = `${rect.width}px`;
            style.height = `${rect.height}px`;
            style.maxHeight = "";
        }
        const { node, view } = open;
        if (!watched.has(view)) {
            watched.add(view);
            view.addEventListener("scroll", () => more(node, view), {
                passive: true,
            });
        }
        more(node, view);
    }
    /** Where `open` goes now. A side surface that overflows the slot moves
     *  to the whole screen, and stays there, unless it is a list with
     *  pictures, which scrolls in its card; one with no slot takes the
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
        const scrolls = open.node.hasAttribute("data-pictures");
        return overflows(open.view) && !scrolls ? "overflow" : "side";
    }
    return { apply, decide };
}
