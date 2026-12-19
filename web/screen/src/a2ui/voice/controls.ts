// The open surface's media and paging under voice and turn-taking (design
// 4.4): media pauses while the user speaks and resumes when the turn is over,
// and the bridge's own renderer functions ("next" or "previous" for the
// gallery, "pause" or "play" for media, "scroll down" or "scroll up" for a
// long page) are answered here, never by web_core.
import type { EchoGallery } from "../gallery";
import { pauseAll, playAll, resume, type Playable } from "../media";
import type { Body } from "../wire";

type Report = (name: string, surfaceId: string, context?: Body) => void;

const IDLE = new Set(["ready", "connected"]);
const GALLERY_TAG = "echo-gallery";
const STEPS: Record<string, number> = {
    "gallery.next": 1,
    "gallery.previous": -1,
};
/** Voice paging (`screen_control` `scroll_down` and `scroll_up`). */
const SCROLLS: Record<string, number> = {
    "surface.scrollDown": 1,
    "surface.scrollUp": -1,
};

/** Scroll the open surface by one panel height; true when it moved. */
function scrollPanel(node: HTMLElement, direction: number): boolean {
    const panel = node.querySelector<HTMLElement>("a2ui-surface");
    if (!panel) return false;
    const before = panel.scrollTop;
    panel.scrollTop = before + direction * panel.clientHeight;
    return panel.scrollTop !== before;
}

export function controls(report: Report) {
    // What the page paused for the user's turn, to resume once it is over.
    const held = new Set<Playable>();
    function pause(node: HTMLElement, surfaceId: string): boolean {
        held.clear();
        if (pauseAll(node).length)
            report("echo.media", surfaceId, {
                state: "paused",
                reason: "voice",
            });
        return true;
    }
    function play(node: HTMLElement, surfaceId: string): boolean {
        const resumed = held.size > 0;
        held.clear();
        if (playAll(node))
            report("echo.media", surfaceId, {
                state: resumed ? "resumed" : "playing",
                reason: "voice",
            });
        return true;
    }
    return {
        /** The surface closed: nothing is held for it any more. */
        clear(): void {
            held.clear();
        },
        /** Pause for the user's turn; resume at rest, or once the Echo has
         *  answered. A call that connects while the user still speaks keeps
         *  media paused, so its sound never joins their words. */
        turn(
            open: { id: string; node: HTMLElement },
            next: string,
            previous: string,
        ) {
            if (next === "listening") {
                for (const element of pauseAll(open.node)) held.add(element);
                if (held.size)
                    report("echo.media", open.id, {
                        state: "paused",
                        reason: "listening",
                    });
            } else if (
                IDLE.has(next) &&
                held.size &&
                (next === "ready" || previous === "speaking")
            ) {
                for (const element of held)
                    if (element.isConnected && element.paused) resume(element);
                held.clear();
                report("echo.media", open.id, { state: "resumed" });
            }
        },
        /** The function's value, or undefined when it is not one of ours.
         *  `node` is the surface the call names, when it is the open one. */
        answer(
            name: unknown,
            surfaceId: string,
            node: HTMLElement | undefined,
        ) {
            const step = STEPS[String(name)];
            const scroll = SCROLLS[String(name)];
            if (
                !step &&
                !scroll &&
                name !== "media.pause" &&
                name !== "media.play"
            )
                return undefined;
            if (!node) return false;
            if (scroll) return scrollPanel(node, scroll);
            if (step)
                return (
                    node.querySelector<EchoGallery>(GALLERY_TAG)?.step(step) ??
                    false
                );
            return name === "media.pause"
                ? pause(node, surfaceId)
                : play(node, surfaceId);
        },
    };
}
