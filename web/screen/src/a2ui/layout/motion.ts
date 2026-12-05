// How an open surface's parts come in, go and move (design
// 2026-12-02-a2ui-screen.md, section 4.3, Reveal; owner 2026-12-05). New parts
// enter one after another; after an update a removed part fades and folds
// away in its old place, a part that stays glides to its new place (FLIP)
// and a side card's height follows its content, all with the Web Animations
// API. With prefers-reduced-motion everything changes at once.

import { measure, type Rect } from "./place";

/** Each part enters this long after the one above it, over ENTER ms. */
export const STAGGER = 70;
export const ENTER = 240;
/** A part that stays glides, one that goes fades and folds, and the card's
 *  height follows its content, over MOVE ms, ease-out. */
export const MOVE = 240;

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

/** How the open surface looked just before an update: where it was, its
 *  card's box, each part's box, and a still copy of each part, drawn in its
 *  place if the update removes it (the renderer empties a removed part). */
export interface Before {
    placed: string | undefined;
    card: Rect;
    rects: Map<Element, Rect>;
    copies: Map<Element, HTMLElement>;
}

/** `node`'s computed styles, worn by `copy`. */
function wear(copy: HTMLElement | SVGElement, node: Element): void {
    const style = getComputedStyle(node);
    for (const name of style)
        copy.style.setProperty(name, style.getPropertyValue(name));
}

/** A still copy of `node`: plain elements wearing its computed styles, so no
 *  component draws it again. A picture or a drawing is copied as it is,
 *  wearing its own styles too. */
function still(node: Element): HTMLElement {
    const copy = document.createElement("div");
    wear(copy, node);
    for (const child of node.childNodes) {
        if (child.nodeType === Node.TEXT_NODE) copy.append(child.cloneNode());
        else if (
            child instanceof HTMLImageElement ||
            child instanceof SVGElement
        ) {
            const drawn = child.cloneNode(true) as HTMLElement | SVGElement;
            wear(drawn, child);
            copy.append(drawn);
        } else if (child instanceof Element) copy.append(still(child));
    }
    return copy;
}

/** The surface as it looks now, before an update; none while it is not
 *  shown. */
export function capture(node: HTMLElement, view: Element): Before | undefined {
    const card = measure(node);
    if (!card) return undefined;
    const rects = new Map<Element, Rect>();
    const copies = new Map<Element, HTMLElement>();
    for (const part of parts(view)) {
        const rect = measure(part);
        if (!rect) continue;
        rects.set(part, rect);
        copies.set(part, still(part));
    }
    return { placed: node.dataset.placed, card, rects, copies };
}

const GLIDE = { duration: MOVE, easing: "ease-out" } as const;

/**
 * After an update, change smoothly from `before` (owner 2026-12-05): a part
 * the update removed fades and folds away in its old place before it leaves,
 * a part that stayed glides from its old place to its new one (FLIP), and
 * the side card's height follows its content. A surface that moved between
 * the side and the whole screen fades in where it now is instead. New parts
 * enter by `reveal`. Returns the card's own animation, which the next
 * placement cancels before it measures. Nothing moves with `still`.
 */
export function glide(
    node: HTMLElement,
    view: Element,
    before: Before,
    stillness: boolean,
): Animation | undefined {
    if (stillness) return undefined;
    const card = measure(node);
    if (!card) return undefined;
    if (before.placed !== node.dataset.placed)
        return node.animate({ opacity: [0, 1] }, GLIDE);
    const now = new Set(parts(view));
    for (const [part, rect] of before.rects) {
        if (now.has(part)) {
            const at = measure(part);
            const dx = rect.x - (at?.x ?? rect.x);
            const dy = rect.y - (at?.y ?? rect.y);
            if (Math.abs(dx) < 1 && Math.abs(dy) < 1) continue;
            for (const box of boxes(part))
                box.animate(
                    {
                        transform: [`translate(${dx}px, ${dy}px)`, "none"],
                    },
                    GLIDE,
                );
            continue;
        }
        const copy = before.copies.get(part);
        if (!copy) continue;
        copy.classList.add("surface-leaving");
        copy.setAttribute("aria-hidden", "true");
        copy.inert = true;
        Object.assign(copy.style, {
            position: "absolute",
            margin: "0",
            left: `${rect.x - card.x - node.clientLeft}px`,
            top: `${rect.y - card.y - node.clientTop}px`,
            width: `${rect.width}px`,
            height: `${rect.height}px`,
            overflow: "hidden",
            pointerEvents: "none",
            transform: "none",
            animation: "none",
        });
        node.append(copy);
        const leaving = copy.animate(
            { opacity: [1, 0], height: [`${rect.height}px`, "0px"] },
            { ...GLIDE, fill: "forwards" },
        );
        const gone = () => copy.remove();
        leaving.finished.then(gone, gone);
    }
    if (node.dataset.placed !== "side") return undefined;
    if (Math.abs(before.card.height - card.height) < 1) return undefined;
    return node.animate(
        { height: [`${before.card.height}px`, `${card.height}px`] },
        GLIDE,
    );
}
