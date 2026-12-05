// Agent-driven screen content (ADR 0044; design 2026-12-02-a2ui-screen.md,
// section 4.3). The bridge sends A2UI 1.0 messages as the named `a2ui` event
// to a stream that opted in with `a2ui=1`; @a2ui/web_core checks and applies
// them and @a2ui/lit draws the one open surface. What the page sends back
// (actions, its own `echo.*` reports, renderer errors) goes to
// `/a2ui/actions`. The page never navigates: `openUrl` is not in its catalog,
// links do nothing, and a surface that fails to draw is dropped.
import {
    MessageProcessor,
    STRICT_VALIDATION,
    type OutboundMessageListener,
    type SurfaceModel,
} from "@a2ui/web_core";
import { injectBasicCatalogStyles } from "@a2ui/web_core/catalogs/basic/v1";
// Defines the `a2ui-surface` element.
import "@a2ui/lit";
import type { A2uiSurface } from "@a2ui/lit";
import type { UiState } from "../model";
import type { StreamEvents } from "../transport";
import { echoCatalog } from "./catalog";
import { GALLERY_EVENT, type EchoGallery } from "./gallery";
import { FAILED_EVENT, setSettingsUrl } from "./map";
import { pauseAll, playAll, resume, watch, type Playable } from "./media";
import {
    asked,
    measure,
    placer,
    reveal,
    type Placed,
    type Placing,
} from "./place";
import { screenCatalog } from "./text";
import { MEDIA_EVENT, REFUSED_EVENT } from "./webvideo";

export const EVENT = "a2ui";
const VERSION = "1.0";
/** Error codes the page sends besides A2UI's own (contract `a2ui::page`). */
export const RENDER_FAILED = "RENDER_FAILED";
export const EMBED_REFUSED = "EMBED_REFUSED";
/** States that show a native card: the surface steps aside. A face (an
 *  emote) does not cover it (owner 2026-12-05): beside a side surface the face
 *  shows at full size, above a whole-screen one in its badge. */
const COVERED = new Set([
    "link_code",
    "approval",
    "error",
    "open_ai_relink",
    "open_ai_signin",
    "connect",
    "connect_done",
]);
const IDLE = new Set(["ready", "connected"]);
const REDUCED = "(prefers-reduced-motion: reduce)";
const GALLERY_TAG = "echo-gallery";
/** Voice paging (`screen_control` `scroll_down` and `scroll_up`). */
const SCROLLS: Record<string, number> = {
    "surface.scrollDown": 1,
    "surface.scrollUp": -1,
};
/** A scroll is reported at once, then at most this often while it goes on. */
const SCROLL_REPORT_MS = 5000;

/** The events URL with the A2UI opt-in, as `mouth=1` opts into lip sync. */
export function a2uiEvents(events: string): string {
    const url = new URL(events);
    url.searchParams.set("a2ui", "1");
    return url.href;
}

/** `/a2ui/actions` beside the paired actions URL, with the same pairing. */
export function a2uiActions(actions: string): string {
    const url = new URL(actions);
    url.pathname = "/a2ui/actions";
    return url.href;
}

/** `/a2ui/settings` beside it: the page's Maps key, for a paired page only. */
export function a2uiSettings(actions: string): string {
    const url = new URL(actions);
    url.pathname = "/a2ui/settings";
    return url.href;
}

type Outbound = Parameters<OutboundMessageListener>[0];
type Body = Record<string, unknown>;

/** Only the fields the contract reads; anything else would be refused. */
function pick(source: object, keys: string[]): Body {
    const body: Body = {};
    for (const key of keys) {
        const value = (source as Body)[key];
        if (value !== undefined) body[key] = value;
    }
    return body;
}

/** The message as the bridge reads it, or none for what it refuses. */
export function wire(message: Outbound): Body | undefined {
    if ("action" in message)
        return {
            version: VERSION,
            action: pick(message.action, [
                "name",
                "surfaceId",
                "sourceComponentId",
                "timestamp",
                "context",
                "userMessage",
                "metadata",
            ]),
        };
    if ("error" in message)
        return {
            version: VERSION,
            error: pick(message.error, [
                "code",
                "message",
                "surfaceId",
                "path",
                "functionCallId",
            ]),
        };
    if ("rendererFunctionResponse" in message)
        return {
            version: VERSION,
            rendererFunctionResponse: message.rendererFunctionResponse,
        };
    // callAgentFunction is refused in the first cut.
    return undefined;
}

/** Scroll the open surface by one panel height; true when it moved. */
function scrollPanel(node: HTMLElement, direction: number): boolean {
    const panel = node.querySelector<HTMLElement>("a2ui-surface");
    if (!panel) return false;
    const before = panel.scrollTop;
    panel.scrollTop = before + direction * panel.clientHeight;
    return panel.scrollTop !== before;
}

/** Wait until every Lit element under `node` has drawn; rejects on a fault. */
async function settle(node: Node): Promise<void> {
    const update = (node as { updateComplete?: Promise<unknown> })
        .updateComplete;
    if (update) await update;
    for (const child of [...node.childNodes]) await settle(child);
}

interface Open extends Placing {
    id: string;
    /** Where the bridge last heard it was. */
    reported?: Placed;
    /** Parts already on screen: they never enter again. */
    seen: WeakSet<Element>;
}

export function mountA2ui(
    host: HTMLElement,
    actions: string,
    stream: StreamEvents,
) {
    const target = a2uiActions(actions);
    setSettingsUrl(a2uiSettings(actions));
    let disposed = false;
    let state = "ready";
    let open: Open | undefined;
    const held = new Set<Playable>();
    function post(body: Body | undefined): void {
        if (!body || disposed) return;
        void fetch(target, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify(body),
        }).catch(() => {});
    }
    function report(name: string, surfaceId: string, context: Body = {}) {
        post({
            version: VERSION,
            action: {
                name,
                surfaceId,
                sourceComponentId: "echo.page",
                timestamp: new Date().toISOString(),
                context,
            },
        });
    }
    let styled = false;
    const processor = new MessageProcessor(
        [screenCatalog(), echoCatalog()],
        undefined,
        {
            validationConfig: STRICT_VALIDATION,
            outboundListener: (message) => post(wire(message)),
            unifiedOutbound: true,
            reportErrorsOnly: true,
        },
    );
    /** Forget a surface here; the bridge's own delete for it is then a no-op. */
    function drop(surfaceId: string): void {
        if (processor.getSurface(surfaceId))
            processor.processMessages({
                version: VERSION,
                deleteSurface: { surfaceId },
            });
    }
    const layout = placer(host);
    function relayout(): void {
        if (open) layout.apply(open, COVERED.has(state));
    }
    // Place the open surface, tell the bridge where it went when that
    // changed, and bring in its new parts. A covered surface waits.
    function arrange(): void {
        const current = open;
        if (!current || COVERED.has(state)) return;
        current.placed = layout.decide(current);
        relayout();
        current.node.classList.remove("surface-measuring");
        if (current.placed !== current.reported) {
            current.reported = current.placed;
            const box = measure(current.node);
            report("echo.placed", current.id, {
                placement: current.placed,
                ...current.missed,
                surface_w: Math.round(box?.width ?? 0),
                surface_h: Math.round(box?.height ?? 0),
            });
        }
        reveal(current.view, current.seen, matchMedia(REDUCED).matches);
    }
    // The surface wears the pack's colours: its stage background and its
    // clock's text colour. A page with no pack keeps the screen's own. The
    // clock is hidden while the surface is open, but keeps its colour.
    function theme(node: HTMLElement): void {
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
    function shown(): void {
        const covered = COVERED.has(state);
        host.classList.toggle("surface-open", !!open && !covered);
        if (open) open.node.hidden = covered;
        if (!open || covered)
            host.classList.remove("surface-side", "surface-over-clock");
        relayout();
    }
    function fail(surfaceId: string, error: unknown): void {
        if (open?.id !== surfaceId) return;
        post({
            version: VERSION,
            error: {
                code: RENDER_FAILED,
                message: error instanceof Error ? error.message : "render",
                surfaceId,
            },
        });
        drop(surfaceId);
    }
    async function check(): Promise<void> {
        const current = open;
        if (!current) return;
        try {
            await settle(current.node);
        } catch (error) {
            fail(current.id, error);
            return;
        }
        if (open === current) arrange();
    }
    // What our catalog's elements tell the page: a gallery move, a video
    // playing or ended, an embed its owner refused, a Map with no key.
    function listen(node: HTMLElement, id: string): void {
        const detail = (event: Event) => (event as CustomEvent<Body>).detail;
        node.addEventListener(GALLERY_EVENT, (event) =>
            report("echo.gallery", id, { index: detail(event).index }),
        );
        node.addEventListener(MEDIA_EVENT, (event) =>
            report("echo.media", id, { state: detail(event).state }),
        );
        watch(node, (state) => report("echo.media", id, { state }));
        node.addEventListener(REFUSED_EVENT, () =>
            post({
                version: VERSION,
                error: {
                    code: EMBED_REFUSED,
                    message: "This video can't play here",
                    surfaceId: id,
                },
            }),
        );
        node.addEventListener(FAILED_EVENT, (event) =>
            fail(id, new Error(String(detail(event).message))),
        );
        // A scroll counts as a touch for the idle close: the bridge hears the
        // first scroll at once, then one report per SCROLL_REPORT_MS.
        let scrolled = -Infinity;
        node.addEventListener(
            "scroll",
            () => {
                const now = performance.now();
                if (now - scrolled < SCROLL_REPORT_MS) return;
                scrolled = now;
                report("echo.scroll", id);
            },
            true,
        );
    }
    function show(surface: SurfaceModel): void {
        // The catalog's styles go in with the first surface, not at mount.
        if (!styled) injectBasicCatalogStyles();
        styled = true;
        if (open) drop(open.id);
        const id = surface.id;
        const node = document.createElement("section");
        // Hidden until it is placed: a side card that does not fit never
        // shows cut off before it moves.
        node.className = "pack-surface surface-measuring";
        node.dataset.packPersistent = "";
        node.dataset.surfaceId = id;
        node.setAttribute("aria-label", "Agent content");
        const view = document.createElement("a2ui-surface") as A2uiSurface;
        // The Lit element types its surface by its own component API.
        view.surface = surface as A2uiSurface["surface"];
        const close = document.createElement("button");
        close.type = "button";
        close.className = "surface-close";
        close.setAttribute("aria-label", "Close");
        close.textContent = "×";
        close.addEventListener("click", () => {
            report("echo.close", id);
            drop(id);
        });
        // Nothing on a surface leaves the page: links and forms do nothing.
        node.addEventListener(
            "click",
            (event) => {
                if ((event.target as Element).closest?.("a[href]"))
                    event.preventDefault();
            },
            true,
        );
        node.addEventListener(
            "submit",
            (event) => event.preventDefault(),
            true,
        );
        listen(node, id);
        node.append(view, close);
        theme(node);
        const wants = asked(surface.metadata);
        open = {
            id,
            node,
            view,
            asked: wants,
            placed: wants === "full" ? "full" : "side",
            seen: new WeakSet(),
        };
        host.append(node);
        shown();
        void settle(node).then(
            () => {
                if (open?.id !== id) return;
                arrange();
                report("echo.rendered", id);
            },
            (error: unknown) => fail(id, error),
        );
    }
    function hide(surfaceId: string): void {
        if (open?.id !== surfaceId) return;
        open.node.remove();
        open = undefined;
        held.clear();
        shown();
    }
    const created = processor.onSurfaceCreated(show);
    const deleted = processor.onSurfaceDeleted(hide);
    function received(event: MessageEvent<string>): void {
        if (disposed) return;
        let message: Body;
        try {
            message = JSON.parse(event.data) as Body;
        } catch {
            return;
        }
        const call = message.callRendererFunction as Body | undefined;
        if (call && ownFunction(call)) return;
        const removal = message.deleteSurface as Body | undefined;
        // A surface the page already let go (closed, or failed to draw) is
        // gone here; the bridge's delete for it is not an error.
        if (removal && !processor.getSurface(String(removal.surfaceId))) return;
        processor.processMessages(message as never);
        void check();
    }
    // A reopened stream replays the open surface; start from none.
    function reopened(): void {
        for (const id of [...processor.getSurfaces().keys()]) drop(id);
    }
    // Media pauses while the user speaks and resumes when the turn is over:
    // at rest, or once the Echo has answered. A call that connects while the
    // user still speaks keeps it paused, so its sound never joins their words.
    function media(next: string, previous: string): void {
        if (!open) return;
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
    }
    // The bridge's own renderer functions (design 4.4): a voice "next" or
    // "previous" for the gallery, "pause" or "play" for the surface's media,
    // "scroll down" or "scroll up" for a long page. Answered here, never by
    // web_core.
    function ownFunction(call: Body): boolean {
        const name = (call.callFunction as Body | undefined)?.["@call"];
        const step = { "gallery.next": 1, "gallery.previous": -1 }[
            String(name)
        ];
        const scroll = SCROLLS[String(name)];
        if (!step && !scroll && name !== "media.pause" && name !== "media.play")
            return false;
        const surfaceId = String(call.surfaceId);
        const node = open?.id === surfaceId ? open.node : undefined;
        let value = !!node;
        if (node && scroll) value = scrollPanel(node, scroll);
        else if (node && step)
            value =
                node.querySelector<EchoGallery>(GALLERY_TAG)?.step(step) ??
                false;
        else if (node && name === "media.pause") {
            held.clear();
            if (pauseAll(node).length)
                report("echo.media", surfaceId, {
                    state: "paused",
                    reason: "voice",
                });
        } else if (node) {
            const resumed = held.size > 0;
            held.clear();
            if (playAll(node))
                report("echo.media", surfaceId, {
                    state: resumed ? "resumed" : "playing",
                    reason: "voice",
                });
        }
        post({
            version: VERSION,
            rendererFunctionResponse: {
                functionCallId: String(call.functionCallId),
                value,
            },
        });
        return true;
    }
    stream.addEventListener(EVENT, received as EventListener);
    stream.addEventListener("open", reopened);
    window.addEventListener("resize", arrange);
    return {
        update(next: UiState): void {
            if (next.state !== state) media(next.state, state);
            const covered = COVERED.has(state);
            state = next.state;
            shown();
            if (covered && !COVERED.has(state)) arrange();
        },
        relayout,
        dispose(): void {
            disposed = true;
            stream.removeEventListener(EVENT, received as EventListener);
            stream.removeEventListener("open", reopened);
            window.removeEventListener("resize", arrange);
            created.unsubscribe();
            deleted.unsubscribe();
            processor.dispose();
        },
    };
}
