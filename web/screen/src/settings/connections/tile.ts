import { element } from "../forms";

// A service's picture from the screen's own files; the page has no internet.
// Without one, or when it does not load, its first letter stands in. The name
// is always written beside it, so the tile itself says nothing.
export function tile(name: string, picture?: string) {
    const box = element("span");
    box.className = "connection-tile";
    box.setAttribute("aria-hidden", "true");
    const letter = () => {
        const [first = "?"] = Array.from(name.trim());
        box.replaceChildren(first.toUpperCase());
    };
    if (!picture) {
        letter();
        return box;
    }
    const image = element("img");
    image.alt = "";
    image.addEventListener("error", letter, { once: true });
    image.src = `connections/${picture}.svg`;
    box.append(image);
    return box;
}
