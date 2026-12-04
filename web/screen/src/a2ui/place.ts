// Where an open surface goes (design 2026-12-02-a2ui-screen.md, section 4.3).
// The pack's face shrinks to a badge in the top-left corner; the surface
// takes the rest of the screen below the badge and the gear, and stops short
// of the pack's clock and date, whichever edge they sit on. A surface whose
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
 * The surface's rectangle in a `width` x `height` viewport, clear of the badge,
 * the gear and each fixed box in `keepClear` (the clock and the date). A box in
 * the lower half moves the bottom edge up; one in the upper half moves the top
 * edge down.
 */
export function place(
    width: number,
    height: number,
    gear: Rect | undefined,
    keepClear: (Rect | undefined)[],
): Rect {
    let top =
        Math.max(BADGE.y + BADGE.height, gear ? gear.y + gear.height : 0) + GAP;
    let bottom = height - GAP;
    for (const box of keepClear) {
        if (!box) continue;
        if (box.y + box.height / 2 > height / 2)
            bottom = Math.min(bottom, box.y - GAP);
        else top = Math.max(top, box.y + box.height + GAP);
    }
    return {
        x: GAP,
        y: Math.round(top),
        width: width - 2 * GAP,
        height: Math.max(0, Math.round(bottom - top)),
    };
}
