import { element } from "../forms";

// A row of cards that swipes sideways, with a button for each direction. A
// page of one card sits in the middle of the row, between its neighbours; a
// page of several fills it. One card takes Tab, and the arrow keys go along
// the cards. `go` is asked for a card by a key or a button; `show` brings it.
export function carousel(
    label: string,
    cards: HTMLButtonElement[],
    perPage: number,
    go: (index: number, focus: boolean) => void,
    paged?: (page: number, pages: number) => void,
) {
    const rail = element("div");
    rail.className = "pack-rail";
    rail.setAttribute("role", "group");
    rail.setAttribute("aria-label", label);
    const previous = element("button", "Previous");
    const next = element("button", "Next");
    previous.type = next.type = "button";
    const pages = Math.max(1, Math.ceil(cards.length / perPage));
    let current = 0;
    const page = () => Math.floor(current / perPage);

    function mark() {
        cards.forEach((card, index) => {
            card.tabIndex = index === current ? 0 : -1;
        });
        previous.setAttribute("aria-disabled", String(page() === 0));
        next.setAttribute("aria-disabled", String(page() === pages - 1));
        paged?.(page(), pages);
    }
    // Scroll the rail only. scrollIntoView can also move the Settings panel.
    function scroll() {
        const card = cards[page() * perPage]?.getBoundingClientRect();
        if (!card) return;
        const viewport = rail.getBoundingClientRect();
        rail.scrollBy({
            left:
                perPage > 1
                    ? card.left - viewport.left
                    : card.left +
                      card.width / 2 -
                      viewport.left -
                      viewport.width / 2,
        });
    }
    function turn(pageChange: number) {
        const target = page() + pageChange;
        if (target >= 0 && target < pages) go(target * perPage, false);
    }

    cards.forEach((card, index) => {
        card.addEventListener("keydown", (event) => {
            if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
            event.preventDefault();
            const target = index + (event.key === "ArrowLeft" ? -1 : 1);
            if (cards[target]) go(target, true);
        });
    });
    previous.addEventListener("click", () => turn(-1));
    next.addEventListener("click", () => turn(1));
    // A swipe turns the page too; the last page may be a short one.
    if (perPage > 1)
        rail.addEventListener("scroll", () => {
            const end = rail.scrollWidth - rail.clientWidth;
            if (end <= 0) return;
            const width = rail.clientWidth;
            const swiped =
                rail.scrollLeft >= end - 1
                    ? pages - 1
                    : Math.min(pages - 1, Math.round(rail.scrollLeft / width));
            if (swiped === page()) return;
            current = swiped * perPage;
            mark();
        });
    rail.append(...cards);
    return {
        rail,
        previous,
        next,
        /** Makes a card the current one; -1 keeps it and stays in place. */
        show(index: number) {
            if (index !== -1) current = index;
            mark();
            if (index !== -1) scroll();
        },
    };
}
