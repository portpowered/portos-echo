// Where an open surface goes (design 2026-12-02-a2ui-screen.md, section 4.3).
// The pack's face shrinks to a badge in the top-left corner; the surface
// takes the rest of the screen below the badge and the gear. The clock and
// the date are hidden while a surface is open (owner 2026-12-04), so the
// surface takes their space too (surface.css). A surface whose
// root is a Gallery, WebVideo or Map ignores this rectangle: it is the whole
// screen (surface.css).

export interface Rect {
    x: number;
    y: number;
    width: number;
    height: number;
}

/** The face badge: top left, the stage's 16:10 shape at 15%. */
export const BADGE: Rect = { x: 12, y: 12, width: 144, height: 90 };
export const GAP = 12;

/** A box of the page in CSS px, or none while it is not shown. */
export function measure(node: Element | null): Rect | undefined {
    if (!node || !node.getClientRects().length) return undefined;
    const { x, y, width, height } = node.getBoundingClientRect();
    if (width <= 0 || height <= 0) return undefined;
    return { x, y, width, height };
}

/**
 * The surface's rectangle in a `width` x `height` viewport, clear of the badge
 * and the gear.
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
