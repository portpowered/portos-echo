import type { CaptionLang, CaptionSegment } from "../model";
import { decodeCaption } from "../decoder";
import type { StreamEvents } from "../transport";
import { Captions, type ShownLine } from "./captions";

// Han characters are unified: the language picks the glyph forms.
const LANGS: Record<CaptionLang, string> = {
    und: "",
    ja: "ja",
    "zh-hans": "zh-Hans",
    "zh-hant": "zh-Hant",
    ko: "ko",
};
// The strip's gap to the page's sides and bottom, and to the clock it keeps
// clear of.
const EDGE_PX = 24;
const BOTTOM_PX = 16;
const GAP_PX = 12;
// How long the strip fades before its text goes.
export const FADE_MS = 150;
const CLOCKS = ".pack-clock, .pack-date, .home-clock";

// Segments become text nodes and ruby elements, never markup: caption text
// is always inert.
export function segmentNodes(segments: readonly CaptionSegment[]): Node[] {
    return segments.map((segment) => {
        if (segment.kind === "text")
            return document.createTextNode(segment.text);
        const ruby = document.createElement("ruby");
        const open = document.createElement("rp");
        const reading = document.createElement("rt");
        const close = document.createElement("rp");
        open.textContent = "(";
        reading.textContent = segment.reading;
        close.textContent = ")";
        ruby.append(segment.text, open, reading, close);
        return ruby;
    });
}

function lineNode(shown: ShownLine): HTMLElement {
    const node = document.createElement("p");
    node.className = "caption-line";
    node.dataset.line = String(shown.line);
    const lang = LANGS[shown.lang];
    if (lang) node.lang = lang;
    node.append(...segmentNodes(shown.segments));
    return node;
}

// Keep clear of a clock along the bottom: a clock in a bottom corner (wholly
// on one side of the centre line) leaves the strip the width between the
// corners; a clock across the centre line lifts the strip above it.
function place(strip: HTMLElement): void {
    const width = window.innerWidth;
    const height = window.innerHeight;
    let bottom = BOTTOM_PX;
    let left = EDGE_PX;
    let right = EDGE_PX;
    for (const clock of document.querySelectorAll<HTMLElement>(CLOCKS)) {
        const box = clock.getBoundingClientRect();
        if (!box.width || !box.height || box.top < height / 2) continue;
        if (box.left >= width / 2)
            right = Math.max(right, width - box.left + GAP_PX);
        else if (box.right <= width / 2)
            left = Math.max(left, box.right + GAP_PX);
        else bottom = Math.max(bottom, height - box.top + GAP_PX);
    }
    strip.style.bottom = `${bottom}px`;
    strip.style.left = `${left}px`;
    strip.style.right = `${right}px`;
}

function overflows(strip: HTMLElement): boolean {
    const first = strip.firstElementChild;
    return first instanceof HTMLElement && first.offsetTop < -1;
}

export function mountCaptions(root: HTMLElement, stream: StreamEvents) {
    const strip = document.createElement("div");
    strip.className = "caption-strip";
    strip.setAttribute("aria-hidden", "true");
    root.append(strip);
    let fading: ReturnType<typeof setTimeout> | undefined;
    function show(lines: readonly ShownLine[]): void {
        clearTimeout(fading);
        fading = undefined;
        if (!lines.length) {
            // The words leave with the fade; the strip is empty at once.
            strip.removeAttribute("data-shown");
            fading = setTimeout(() => strip.replaceChildren(), FADE_MS);
            return;
        }
        strip.replaceChildren(...lines.map(lineNode));
        strip.toggleAttribute(
            "data-ruby",
            lines.some((line) => line.segments.some((s) => s.kind === "ruby")),
        );
        place(strip);
        // Two sentences that need more than two lines: the older one goes
        // whole rather than showing its tail. One sentence that needs more
        // keeps its newest words. The strip packs its lines to the bottom, so
        // what does not fit overflows above the top (never scrollable).
        while (strip.childElementCount > 1 && overflows(strip))
            strip.firstElementChild?.remove();
        strip.setAttribute("data-shown", "");
    }
    const captions = new Captions(show);
    const received = (event: MessageEvent) => {
        try {
            captions.receive(decodeCaption(event.data));
        } catch {
            /* A malformed caption shows nothing. */
        }
    };
    // A new stream replays no captions: what showed is stale.
    const opened = () => captions.reset();
    const resized = () => {
        if (strip.hasAttribute("data-shown")) place(strip);
    };
    stream.addEventListener("caption", received as EventListener);
    stream.addEventListener("open", opened);
    window.addEventListener("resize", resized);
    return {
        dispose(): void {
            stream.removeEventListener("caption", received as EventListener);
            stream.removeEventListener("open", opened);
            window.removeEventListener("resize", resized);
            captions.reset();
            clearTimeout(fading);
            strip.remove();
        },
    };
}
