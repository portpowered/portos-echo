// Pictures beside words (owner 2026-12-05, "Up next"): whatever shape the
// model gives an item that pairs one picture with words (a Row or a Column
// of an Image and Texts, in a Card, a Button or a List's template), the page
// marks it so surface.css draws it one way: the picture a 16:9 thumbnail at
// the left, the words on the right, the first a title and the rest quieter.
// An icon or an avatar is no thumbnail, and the surface's root is no item.
// Marks are redone on each layout, so a data-model update is marked too.

/** What the page counts for the trace: values never, structure only. */
export type Shape = {
    types: Record<string, number>;
    tree: string;
    images: number;
    picture_rows: number;
    dropped_icons: number;
};

const ITEM = "a2ui-basic-row, a2ui-basic-column";
const TEXT = "a2ui-basic-text";
const SMALL = /\ba2ui-image-(icon|avatar)\b/;

/** Marks each item of `view` that pairs one shown picture with words;
 *  returns how many pictures are shown and how many items it marked. */
export function mark(view: HTMLElement): { images: number; rows: number } {
    for (const node of view.querySelectorAll("[data-pick], [data-line]")) {
        node.removeAttribute("data-pick");
        node.removeAttribute("data-line");
    }
    const root = view.firstElementChild;
    let images = 0;
    let rows = 0;
    for (const image of view.querySelectorAll("a2ui-image")) {
        const img = image.querySelector("img");
        if (!img?.getAttribute("src")) continue;
        images += 1;
        const item = image.parentElement;
        if (
            SMALL.test(img.className) ||
            !item?.matches(ITEM) ||
            item === root ||
            item.querySelectorAll("a2ui-image").length !== 1
        )
            continue;
        const texts = [...item.querySelectorAll<HTMLElement>(TEXT)];
        if (!texts.length) continue;
        item.setAttribute("data-pick", "");
        texts.forEach((text, index) => {
            text.dataset.line =
                texts.length === 1 ? "only" : index ? "detail" : "title";
        });
        rows += 1;
    }
    return { images, rows };
}

/** A part's type from its tag: our catalog's tags only, never a value. */
function type(node: Element): string | undefined {
    const tag = node.tagName.toLowerCase();
    const name = /^(?:a2ui-basic-|a2ui-|echo-)([a-z-]+)$/.exec(tag)?.[1];
    if (!name || name === "surface") return undefined;
    return name
        .split("-")
        .map((word) => word[0]?.toUpperCase() + word.slice(1))
        .join("");
}

const LONGEST = 480;

/** The surface's component types, counted and as a tree in which the same
 *  part repeated is written once with its count: `List(Card(Row(Image,
 *  Column(Text,Text)))x3)`, cut at 480 characters; its pictures, its
 *  marked picture rows and the Icon names it dropped (`node`'s count). */
export function shape(node: HTMLElement, view: HTMLElement): Shape {
    const { images, rows } = mark(view);
    const types: Record<string, number> = {};
    const walk = (parent: Element): string[] => {
        const parts: string[] = [];
        for (const child of parent.children) {
            const name = type(child);
            const inner = walk(child);
            if (!name) {
                parts.push(...inner);
                continue;
            }
            types[name] = (types[name] ?? 0) + 1;
            parts.push(inner.length ? `${name}(${inner.join(",")})` : name);
        }
        const runs: string[] = [];
        let count = 0;
        parts.forEach((part, index) => {
            count += 1;
            if (parts[index + 1] === part) return;
            runs.push(count > 1 ? `${part}x${count}` : part);
            count = 0;
        });
        return runs;
    };
    const tree = walk(view).join(",");
    return {
        types,
        tree: tree.length > LONGEST ? tree.slice(0, LONGEST) : tree,
        images,
        picture_rows: rows,
        dropped_icons: Number(node.dataset.droppedIcons ?? 0),
    };
}
