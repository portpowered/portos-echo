// `CameraStream` (our catalog): a camera's live view in a 16:9 tile across
// its card, muted, with its label and a state line. The page signals through
// the screen server (session.ts) and posts the newest frame every FRAME_MS
// while it plays, so the agent can say what the camera sees.
//
// The peer is the bridge on the Echo, over loopback: the bridge holds the
// camera's one live view and absorbs its renewals and preemptions upstream,
// so a local drop is rare. A session that fails, before or after video, is
// retried after each RETRY_MS; past the last, the view stops. Nothing goes on
// past BUDGET_MS after the component first showed.
import { A2uiLitElement } from "@a2ui/lit";
import { html, nothing, type PropertyValues } from "lit";
import {
    Gone,
    Stale,
    end,
    grab,
    open,
    post,
    type EndReason,
    type Target,
} from "./session";

interface CameraStreamProps {
    endpoint?: string;
    label?: string;
}

type Phase = "connecting" | "live" | "reconnecting" | "ended" | "error";
export const LINES: Record<Phase, string> = {
    connecting: "Connecting...",
    live: "Live",
    reconnecting: "Reconnecting...",
    ended: "Camera stream ended",
    error: "Couldn't connect to the camera",
};
/** The retries after a failed session; a session with video resets them. */
export const RETRY_MS = [1000, 2000, 4000];
/** Nothing streams longer than this after the component first showed. */
export const BUDGET_MS = 30 * 60_000;
export const FRAME_MS = 2000;
/** An answered session that never connects has failed. */
const CONNECT_MS = 20_000;
/** A live view that stays disconnected this long has ended. */
const DISCONNECT_MS = 5000;

export class EchoCameraStream extends A2uiLitElement {
    static tagName = "echo-camera-stream";
    private phase: Phase = "connecting";
    private target: (Target & { endpoint: string }) | undefined;
    /** Bumped whenever what is running stops: stale callbacks see it. */
    private run = 0;
    private peer: RTCPeerConnection | undefined;
    private session: string | undefined;
    private started = 0;
    private retries = 0;
    private everLive = false;
    /** Whether the current session has video. */
    private playing = false;
    private timer: number | undefined;
    private framer: number | undefined;
    private posting = false;

    private get props(): CameraStreamProps | undefined {
        return this.controller?.props as CameraStreamProps | undefined;
    }

    connectedCallback(): void {
        super.connectedCallback();
        window.addEventListener("pagehide", this.unload);
        if (this.hasUpdated && !this.target) this.requestUpdate();
    }

    disconnectedCallback(): void {
        super.disconnectedCallback();
        window.removeEventListener("pagehide", this.unload);
        // A move within the page reconnects at once; only a removal stops.
        queueMicrotask(() => {
            if (!this.isConnected) this.halt();
        });
    }

    /** The page is going: nothing starts again. */
    private unloaded = false;
    private unload = () => {
        this.unloaded = true;
        this.halt();
        this.show("ended");
    };

    /** Stop for good: the surface closed or the component went away. */
    private halt(): void {
        this.teardown("closed");
        this.run++;
        this.target = undefined;
    }

    private where(): (Target & { endpoint: string }) | undefined {
        const endpoint = this.props?.endpoint;
        const context = this.context as
            | {
                  componentModel?: { id?: string };
                  dataContext?: { surface?: { id?: string } };
              }
            | undefined;
        const surface =
            context?.dataContext?.surface?.id ??
            this.closest<HTMLElement>("[data-surface-id]")?.dataset.surfaceId;
        const component = context?.componentModel?.id;
        return endpoint && surface && component
            ? { surface, component, endpoint }
            : undefined;
    }

    protected updated(changed: PropertyValues): void {
        super.updated(changed);
        const next = this.where();
        if (!this.isConnected || !next || this.unloaded) return;
        const now = this.target;
        if (
            now?.surface === next.surface &&
            now.component === next.component &&
            now.endpoint === next.endpoint
        )
            return;
        if (now) this.halt();
        this.target = next;
        this.started = performance.now();
        this.retries = 0;
        this.everLive = false;
        void this.attempt();
    }

    private show(phase: Phase): void {
        if (this.phase === phase) return;
        this.phase = phase;
        this.requestUpdate();
    }

    private video(): HTMLVideoElement | null {
        return this.querySelector("video");
    }

    private spent(): boolean {
        return performance.now() - this.started >= BUDGET_MS;
    }

    private later(run: number, ms: number, then: () => void): void {
        clearTimeout(this.timer);
        this.timer = window.setTimeout(() => {
            if (run === this.run) then();
        }, ms);
    }

    /** Open one session; its peer's events drive the rest. */
    private async attempt(): Promise<void> {
        const target = this.target;
        if (!target) return;
        const run = ++this.run;
        const alive = () => run === this.run && this.isConnected;
        this.show(this.everLive ? "reconnecting" : "connecting");
        try {
            const opened = await open(target, {
                alive,
                peer: (peer) => this.watch(peer, run),
            });
            this.session = opened.session;
            if (opened.peer.connectionState === "connected") this.live(run);
            else this.later(run, CONNECT_MS, () => this.failed(run));
        } catch (error) {
            if (!alive() || error instanceof Stale) return;
            if (error instanceof Gone)
                this.finish(this.everLive ? "ended" : "error", "error");
            else this.failed(run);
        }
    }

    private watch(peer: RTCPeerConnection, run: number): void {
        this.peer = peer;
        peer.addEventListener("track", (event) => {
            const video = this.video();
            if (run !== this.run || !video) return;
            const stream =
                event.streams[0] ??
                (video.srcObject instanceof MediaStream
                    ? video.srcObject
                    : new MediaStream());
            if (!stream.getTracks().includes(event.track))
                stream.addTrack(event.track);
            video.muted = true;
            if (video.srcObject !== stream) video.srcObject = stream;
        });
        peer.addEventListener("connectionstatechange", () => {
            if (run !== this.run) return;
            const state = peer.connectionState;
            if (state === "connected") this.live(run);
            else if (state === "failed" || state === "closed") this.failed(run);
            else if (state === "disconnected" && this.playing)
                this.later(run, DISCONNECT_MS, () => this.failed(run));
        });
    }

    /** The session has video: Live until it ends or the budget is spent. */
    private live(run: number): void {
        if (run !== this.run || this.session === undefined) return;
        this.playing = this.everLive = true;
        this.retries = 0;
        this.show("live");
        const left = this.started + BUDGET_MS - performance.now();
        this.later(run, Math.max(0, left), () =>
            this.finish("ended", "expired"),
        );
        if (this.framer === undefined) this.frames(run);
    }

    /** The session failed, before or after video: retry, a few times. */
    private failed(run: number): void {
        if (run !== this.run) return;
        const wait = RETRY_MS[this.retries];
        if (this.spent() || wait === undefined)
            return this.finish(this.everLive ? "ended" : "error", "error");
        this.teardown("error");
        this.retries++;
        this.show(this.everLive ? "reconnecting" : "connecting");
        this.later(run, wait, () => void this.attempt());
    }

    private finish(phase: Phase, reason: EndReason): void {
        this.teardown(reason);
        this.run++;
        this.show(phase);
    }

    /** Let the current session go: timers, frames, peer and video. */
    private teardown(reason: EndReason): void {
        clearTimeout(this.timer);
        clearTimeout(this.framer);
        this.timer = this.framer = undefined;
        document.removeEventListener("visibilitychange", this.seen);
        if (this.session !== undefined) end(this.session, reason);
        this.session = undefined;
        this.playing = false;
        this.peer?.close();
        this.peer = undefined;
        const video = this.video();
        if (video) video.srcObject = null;
    }

    /** Every FRAME_MS while Live and seen: the newest frame to the bridge.
     *  A hidden page waits, timer-free, until it is seen again. */
    private frames(run: number): void {
        this.framer = window.setTimeout(() => {
            this.framer = undefined;
            if (run !== this.run || this.phase !== "live") return;
            if (document.hidden) {
                document.addEventListener("visibilitychange", this.seen, {
                    once: true,
                });
                return;
            }
            this.frames(run);
            if (!this.posting) void this.frame(run);
        }, FRAME_MS);
    }

    private seen = () => {
        if (this.phase === "live" && this.framer === undefined)
            this.frames(this.run);
    };

    private async frame(run: number): Promise<void> {
        const video = this.video();
        const session = this.session;
        if (!video || session === undefined) return;
        this.posting = true;
        try {
            const jpeg = await grab(video);
            if (!jpeg || run !== this.run) return;
            // An unknown session: the bridge or the camera ended it.
            if ((await post(session, jpeg)) === 404) this.failed(run);
        } finally {
            this.posting = false;
        }
    }

    render() {
        const props = this.props;
        if (!props?.endpoint) return nothing;
        const label =
            typeof props.label === "string" && props.label.trim()
                ? props.label
                : "Camera";
        const state = LINES[this.phase];
        return html`<figure class="echo-camera" data-phase=${this.phase}>
            <div class="echo-camera-tile">
                <video
                    class="echo-camera-video"
                    muted
                    autoplay
                    playsinline
                    .muted=${true}
                    aria-hidden="true"
                ></video>
            </div>
            <figcaption class="echo-camera-text">
                <p class="echo-camera-label">${label}</p>
                <p class="echo-camera-state" role="status">${state}</p>
            </figcaption>
        </figure>`;
    }
}
