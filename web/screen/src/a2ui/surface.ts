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
    type SurfaceModel,
} from "@a2ui/web_core";
import { injectBasicCatalogStyles } from "@a2ui/web_core/catalogs/basic/v1";
import type { A2uiSurface } from "@a2ui/lit";
import type { UiState } from "../model";
import type { StreamEvents } from "../transport";
import { setCameraBase } from "./camera/session";
import { echoCatalog } from "./catalog";
import { GALLERY_EVENT, type EchoGallery } from "./gallery";
import { FAILED_EVENT, setSettingsUrl } from "./map";
import { pauseAll, playAll, resume, watch, type Playable } from "./media";
import { facer } from "./layout/face";
import { capture, glide, reveal, type Before } from "./layout/motion";
import {
    asked,
    measure,
    placer,
    rearrange,
    theme,
    unlay,
    type Placed,
    type Placing,
} from "./layout/place";
import { screenCatalog } from "./text";
import { ingest } from "./basic/ingest";
import { setImagePairing } from "./basic/image";
import { shape } from "./basic/pictures";
import { MEDIA_EVENT, REFUSED_EVENT } from "./webvideo";
import { showTimers, takeTimers, timerOnly } from "./wakes/projection";
import {
    VERSION,
    a2uiActions,
    a2uiSettings,
    captionsOn,
    wire,
    type Body,
} from "./wire";

export const EVENT = "a2ui";
/** Error codes the page sends besides A2UI's own (contract `a2ui::page`). */
export const RENDER_FAILED = "RENDER_FAILED";
export const EMBED_REFUSED = "EMBED_REFUSED";
/** States that show a native card: the surface steps aside. A face (an
 *  emote) does not cover it (owner 2026-12-05): under a side surface the face
 *  shows as it is, above a whole-screen one in its badge. */
const COVERED = new Set([
    "setup",
    "link_code",
    "approval",
    "error",
    "open_ai_relink",
    "open_ai_signin",
    "connect",
    "connect_done",
]);
/** Setup and the sign-ins, ChatGPT's and Port OS's link code: a side card of
 *  the page's own (page.ts), laid in the same slot as a side surface, with
 *  the face beside it. */
export const SIGNIN = new Set([
    "setup",
    "open_ai_relink",
    "open_ai_signin",
    "link_code",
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
    /** The card's height following its content, while it runs. */
    resize?: Animation | undefined;
}

export function mountA2ui(
    host: HTMLElement,
    actions: string,
    stream: StreamEvents,
) {
    const target = a2uiActions(actions);
    setImagePairing(actions);
    setSettingsUrl(a2uiSettings(actions));
    setCameraBase(target);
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
    // Whether the captions strip is on, read once a surface first opens and
    // again after the stream reopens (a bridge restart applies the setting).
    let captions = true;
    let heard: Promise<void> | undefined;
    function hear(): Promise<void> {
        heard ??= captionsOn(actions).then((on) => {
            captions = on;
        });
        return heard;
    }
    const layout = placer(host, () => captions);
    // Every placement change glides the face from where it is drawn (face.ts).
    const glides = facer(host);
    const face = (change: () => void) =>
        glides(change, matchMedia(REDUCED).matches);
    function relayout(): void {
        face(() => {
            if (open) layout.apply(open, COVERED.has(state));
        });
    }
    // Place the open surface, tell the bridge where it went when that
    // changed, and bring in its new parts; after an update, change smoothly
    // from how it looked `before`. A covered surface waits. The card's own
    // height animation stops first, so the placement measures its content.
    function arrange(before?: Before): void {
        face(() => arranged(before));
    }
    function arranged(before?: Before): void {
        const current = open;
        if (!current || COVERED.has(state)) return;
        current.resize?.cancel();
        current.resize = undefined;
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
        const still = matchMedia(REDUCED).matches;
        reveal(current.view, current.seen, still);
        if (before)
            current.resize = glide(current.node, current.view, before, still);
    }
    function shown(): void {
        face(() => {
            const covered = COVERED.has(state);
            host.classList.toggle("surface-open", !!open && !covered);
            if (open) open.node.hidden = covered;
            // The page's own side card holds the side (page.ts).
            if (SIGNIN.has(state)) return;
            if (!open || covered) unlay(host);
            relayout();
        });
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
    async function check(before?: Before): Promise<void> {
        const current = open;
        if (!current) return;
        try {
            await settle(current.node);
        } catch (error) {
            fail(current.id, error);
            return;
        }
        if (open === current) arrange(before);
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
        // A picture that fails keeps its box, empty: no broken-image glyph
        // and no alt text in it (surface.css). One that loads is shown.
        for (const [type, broken] of [
            ["error", true],
            ["load", false],
        ] as const)
            node.addEventListener(
                type,
                ({ target }) => {
                    if (target instanceof HTMLImageElement)
                        target.toggleAttribute("data-broken", broken);
                },
                true,
            );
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
        node.setAttribute(
            "aria-label",
            timerOnly(id) ? "Timers" : "Agent content",
        );
        node.classList.toggle("timer-surface", timerOnly(id));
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
        // The surface wears the pack's colours (place.ts).
        theme(host, node);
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
        void Promise.all([settle(node), hear()]).then(
            () => {
                if (open?.id !== id) return;
                arrange();
                report("echo.rendered", id, shape(open.node, open.view));
            },
            (error: unknown) => fail(id, error),
        );
    }
    function hide(surfaceId: string): void {
        if (open?.id !== surfaceId) return;
        if (timerOnly(surfaceId) && open.node.contains(document.activeElement))
            document.querySelector<HTMLElement>(".corner-control")?.focus();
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
        let dropped = 0;
        try {
            ({ message, dropped } = ingest(JSON.parse(event.data) as Body));
        } catch {
            return;
        }
        const call = message.callRendererFunction as Body | undefined;
        if (call && ownFunction(call)) return;
        const removal = message.deleteSurface as Body | undefined;
        if (removal && !processor.getSurface(String(removal.surfaceId))) return;
        const timers = takeTimers(message);
        const before =
            open &&
            !COVERED.has(state) &&
            (message.updateDataModel || message.updateComponents)
                ? capture(open.node, open.view)
                : undefined;
        if (!timers || message.createSurface)
            processor.processMessages(message as never);
        if (timers && open?.id === timers.surface)
            showTimers(open.node, timers, post);
        // Icon names the catalog lacks, drawn as nothing: a count only.
        if (dropped && open)
            open.node.dataset.droppedIcons = String(
                Number(open.node.dataset.droppedIcons ?? 0) + dropped,
            );
        void check(before);
    }
    // A reopened stream replays the open surface; start from none, and ask
    // again whether captions are on.
    function reopened(): void {
        heard = undefined;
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
    const unwatch = rearrange(host, () => arrange());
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
            unwatch();
            created.unsubscribe();
            deleted.unsubscribe();
            processor.dispose();
        },
    };
}
