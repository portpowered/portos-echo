// `Gallery` (our catalog): full-screen pictures, cover-fit unless the agent
// asks for `contain`, the caption and the source
// host at the top (the captions strip covers the bottom), "n of m", swipe and
// Next/Back. A move stays in the page: it sets the bound index and tells the
// page, which reports `echo.gallery` so the bridge keeps the data model.
import { A2uiLitElement } from "@a2ui/lit";
import { html, nothing } from "lit";
import { imageUrl } from "./basic/image";

export interface GalleryImage {
    url: string;
    caption?: string;
    source?: string;
}

interface GalleryProps {
    images?: GalleryImage[];
    index?: number;
    setIndex?: (index: number) => void;
    fit?: "contain" | "cover";
}

/** The event a move sends up to the page, with the new index. */
export const GALLERY_EVENT = "echo-gallery";
/** A swipe moves when the finger travels this far across. */
const SWIPE = 48;

/** The source's host name, or nothing for what is not a URL. */
export function host(source: string | undefined): string {
    if (!source) return "";
    try {
        return new URL(source).hostname.replace(/^www\./, "");
    } catch {
        return "";
    }
}

export class EchoGallery extends A2uiLitElement {
    static tagName = "echo-gallery";
    private shown = 0;
    private seen: number | undefined;
    private from: number | undefined;

    private get props(): GalleryProps | undefined {
        return this.controller?.props as GalleryProps | undefined;
    }

    /** The picture shown now, from 0. */
    get index(): number {
        return this.shown;
    }

    /** Move by `delta` pictures; false at either end. */
    step(delta: number): boolean {
        const count = this.props?.images?.length ?? 0;
        const next = Math.min(Math.max(this.shown + delta, 0), count - 1);
        if (count === 0 || next === this.shown) return false;
        this.shown = next;
        this.props?.setIndex?.(next);
        this.requestUpdate();
        this.dispatchEvent(
            new CustomEvent(GALLERY_EVENT, {
                bubbles: true,
                composed: true,
                detail: { index: next },
            }),
        );
        return true;
    }

    private down = (event: PointerEvent) => {
        this.from = event.clientX;
    };

    private up = (event: PointerEvent) => {
        const from = this.from;
        this.from = undefined;
        if (from === undefined) return;
        const moved = event.clientX - from;
        if (Math.abs(moved) >= SWIPE) this.step(moved < 0 ? 1 : -1);
    };

    render() {
        const props = this.props;
        const images = props?.images ?? [];
        if (!images.length) return nothing;
        // A new bound index (a replay, or the agent) moves the picture.
        const bound = Math.trunc(Number(props?.index ?? 0)) || 0;
        if (bound !== this.seen) {
            this.seen = bound;
            this.shown = bound;
        }
        this.shown = Math.min(Math.max(this.shown, 0), images.length - 1);
        const current = images[this.shown];
        if (!current) return nothing;
        const source = host(current.source);
        // The picture fills the screen; the agent may ask for all of it.
        const fit = props?.fit === "contain" ? "contain" : "cover";
        return html`<figure
            class="echo-gallery"
            @pointerdown=${this.down}
            @pointerup=${this.up}
            @pointercancel=${() => (this.from = undefined)}
        >
            ${images.map(
                (image, index) =>
                    html`<img
                        class="echo-gallery-image"
                        src=${imageUrl(image.url)}
                        referrerpolicy="no-referrer"
                        alt=${image.caption ?? ""}
                        draggable="false"
                        style="object-fit: ${fit}"
                        ?hidden=${index !== this.shown}
                    />`,
            )}
            <figcaption class="echo-gallery-top">
                <span class="echo-gallery-text">
                    ${
                        current.caption
                            ? html`<span class="echo-gallery-caption"
                                  >${current.caption}</span
                              >`
                            : nothing
                    }
                    ${
                        source
                            ? html`<span class="echo-gallery-source"
                                  >${source}</span
                              >`
                            : nothing
                    }
                </span>
                <span class="echo-gallery-count"
                    >${this.shown + 1} of ${images.length}</span
                >
            </figcaption>
            <button
                type="button"
                class="echo-gallery-move echo-gallery-back"
                aria-label="Back"
                ?disabled=${this.shown === 0}
                @click=${() => this.step(-1)}
            >
                ‹
            </button>
            <button
                type="button"
                class="echo-gallery-move echo-gallery-next"
                aria-label="Next"
                ?disabled=${this.shown === images.length - 1}
                @click=${() => this.step(1)}
            >
                ›
            </button>
        </figure>`;
    }
}
