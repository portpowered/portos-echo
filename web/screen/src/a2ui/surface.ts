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
import {
    basicCatalog,
    injectBasicCatalogStyles,
} from "@a2ui/web_core/catalogs/basic/v1";
// Defines the `a2ui-surface` element.
import "@a2ui/lit";
import type { A2uiSurface } from "@a2ui/lit";
import type { UiState } from "../model";
import type { StreamEvents } from "../transport";
import { measure, place } from "./place";

export const EVENT = "a2ui";
const VERSION = "1.0";
/** Error codes the page sends besides A2UI's own (contract `a2ui::page`). */
export const RENDER_FAILED = "RENDER_FAILED";
/** States that show a native card or the emote: the surface steps aside. */
const COVERED = new Set([
    "link_code",
    "approval",
    "error",
    "emotion",
    "open_ai_relink",
    "open_ai_signin",
]);
const IDLE = new Set(["ready", "connected"]);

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

/** The basic catalog without `openUrl`: the screen has no browser. */
export function screenCatalog() {
    const functions = [...basicCatalog.functions]
        .filter(([name]) => name !== "openUrl")
        .map(([, implementation]) => implementation);
    return basicCatalog.copyWith({ functions });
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

/** Wait until every Lit element under `node` has drawn; rejects on a fault. */
async function settle(node: Node): Promise<void> {
    const update = (node as { updateComplete?: Promise<unknown> })
        .updateComplete;
    if (update) await update;
    for (const child of [...node.childNodes]) await settle(child);
}

interface Open {
    id: string;
    node: HTMLElement;
}

export function mountA2ui(
    host: HTMLElement,
    actions: string,
    stream: StreamEvents,
) {
    const target = a2uiActions(actions);
    let disposed = false;
    let state = "ready";
    let open: Open | undefined;
    const held = new Set<HTMLMediaElement>();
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
    const processor = new MessageProcessor([screenCatalog()], undefined, {
        validationConfig: STRICT_VALIDATION,
        outboundListener: (message) => post(wire(message)),
        unifiedOutbound: true,
        reportErrorsOnly: true,
    });
    /** Forget a surface here; the bridge's own delete for it is then a no-op. */
    function drop(surfaceId: string): void {
        if (processor.getSurface(surfaceId))
            processor.processMessages({
                version: VERSION,
                deleteSurface: { surfaceId },
            });
    }
    function relayout(): void {
        if (!open) return;
        const rect = place(
            window.innerWidth,
            window.innerHeight,
            measure(document.querySelector(".corner-control")),
            [".pack-clock", ".pack-date", ".home-clock"].map((selector) =>
                measure(host.querySelector(selector)),
            ),
        );
        const style = open.node.style;
        style.left = `${rect.x}px`;
        style.top = `${rect.y}px`;
        style.width = `${rect.width}px`;
        style.height = `${rect.height}px`;
    }
    // The surface wears the pack's colours: its stage background and its
    // clock's text colour. A page with no pack keeps the screen's own.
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
        }
    }
    function show(surface: SurfaceModel): void {
        // The catalog's styles go in with the first surface, not at mount.
        if (!styled) injectBasicCatalogStyles();
        styled = true;
        if (open) drop(open.id);
        const id = surface.id;
        const node = document.createElement("section");
        node.className = "pack-surface";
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
        node.append(view, close);
        theme(node);
        open = { id, node };
        host.append(node);
        shown();
        void settle(node).then(
            () => {
                if (open?.id === id) report("echo.rendered", id);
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
        if (call && voiceMedia(call)) return;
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
    // Media pauses while the user speaks and resumes when the turn is over.
    function media(next: string): void {
        if (!open) return;
        if (next === "listening") {
            for (const element of pauseAll()) held.add(element);
            if (held.size)
                report("echo.media", open.id, {
                    state: "paused",
                    reason: "listening",
                });
        } else if (IDLE.has(next) && held.size) {
            for (const element of held)
                if (element.isConnected && element.paused)
                    void element.play().catch(() => {});
            held.clear();
            report("echo.media", open.id, { state: "resumed" });
        }
    }
    /** Every playing video or audio on the open surface, paused. */
    function pauseAll(): HTMLMediaElement[] {
        const paused: HTMLMediaElement[] = [];
        if (!open) return paused;
        for (const element of open.node.querySelectorAll<HTMLMediaElement>(
            "video, audio",
        ))
            if (!element.paused) {
                element.pause();
                paused.push(element);
            }
        return paused;
    }
    // The bridge's own renderer functions: a voice "pause" or "play" for the
    // surface's video and audio (design 4.4). Answered here, never by web_core.
    function voiceMedia(call: Body): boolean {
        const name = (call.callFunction as Body | undefined)?.["@call"];
        if (name !== "media.pause" && name !== "media.play") return false;
        const surfaceId = String(call.surfaceId);
        if (open?.id === surfaceId && name === "media.pause") {
            held.clear();
            if (pauseAll().length)
                report("echo.media", surfaceId, {
                    state: "paused",
                    reason: "voice",
                });
        } else if (open?.id === surfaceId) {
            const resumed = held.size > 0;
            held.clear();
            let played = false;
            for (const element of open.node.querySelectorAll<HTMLMediaElement>(
                "video, audio",
            ))
                if (element.paused) {
                    void element.play().catch(() => {});
                    played = true;
                }
            if (played)
                report("echo.media", surfaceId, {
                    state: resumed ? "resumed" : "playing",
                    reason: "voice",
                });
        }
        post({
            version: VERSION,
            rendererFunctionResponse: {
                functionCallId: String(call.functionCallId),
                value: open?.id === surfaceId,
            },
        });
        return true;
    }
    stream.addEventListener(EVENT, received as EventListener);
    stream.addEventListener("open", reopened);
    window.addEventListener("resize", relayout);
    return {
        update(next: UiState): void {
            if (next.state !== state) media(next.state);
            state = next.state;
            shown();
        },
        relayout,
        dispose(): void {
            disposed = true;
            stream.removeEventListener(EVENT, received as EventListener);
            stream.removeEventListener("open", reopened);
            window.removeEventListener("resize", relayout);
            created.unsubscribe();
            deleted.unsubscribe();
            processor.dispose();
        },
    };
}
