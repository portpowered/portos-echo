// `WebVideo` (our catalog): a YouTube video in its nocookie embed player. The
// page keeps `no-referrer`, so the iframe alone sends its origin, which the
// embed needs. The IFrame API's postMessage protocol says when the player is
// ready, playing or paused and lets the page pause it while the user talks.
// An embed its owner refused (error 101 or 150), or one that never gets
// ready, becomes a readable card and the page posts `EMBED_REFUSED`.
import { A2uiLitElement } from "@a2ui/lit";
import { html, nothing, type PropertyValues } from "lit";

interface WebVideoProps {
    provider?: string;
    videoId?: string;
    start?: number;
    autoplay?: boolean;
}

export const EMBED = "https://www.youtube-nocookie.com";
/** The page's events for the media state and a refused embed. */
export const MEDIA_EVENT = "echo-media";
export const REFUSED_EVENT = "echo-embed-refused";
/** An embed that is not ready this long after it is drawn is refused. */
export const READY_MS = 10000;
const LISTEN_MS = 250;
const REFUSALS = new Set([101, 150, 153]);
const PLAYING = 1;
const PAUSED = 2;
const ENDED = 0;
let next = 0;

/**
 * The embed URL for a video id, with the page's origin for the IFrame API.
 * `rel=0` keeps the end screen to the same channel; the embed never plays
 * another video by itself, and nothing loops it.
 */
export function embedUrl(
    videoId: string,
    origin: string,
    autoplay: boolean,
    start?: number,
): string {
    let url = `${EMBED}/embed/${encodeURIComponent(videoId)}?autoplay=${autoplay ? 1 : 0}&enablejsapi=1&rel=0&origin=${origin}`;
    if (start && start > 0) url += `&start=${Math.floor(start)}`;
    return url;
}

export class EchoWebVideo extends A2uiLitElement {
    static tagName = "echo-web-video";
    private readonly player = `echo-video-${next++}`;
    private src = "";
    private started = "";
    private ready = false;
    private refused = false;
    private state = -1;
    private reported = false;
    private timers: number[] = [];

    private get props(): WebVideoProps | undefined {
        return this.controller?.props as WebVideoProps | undefined;
    }

    /** False only while the player says it is playing. */
    get paused(): boolean {
        return this.state !== PLAYING;
    }

    pause(): void {
        this.command("pauseVideo");
        this.state = PAUSED;
    }

    play(): void {
        this.command("playVideo");
    }

    private frame(): HTMLIFrameElement | null {
        return this.querySelector("iframe");
    }

    private command(func: string): void {
        this.frame()?.contentWindow?.postMessage(
            JSON.stringify({
                event: "command",
                func,
                args: [],
                id: this.player,
                channel: "widget",
            }),
            EMBED,
        );
    }

    connectedCallback(): void {
        super.connectedCallback();
        window.addEventListener("message", this.message);
    }

    disconnectedCallback(): void {
        super.disconnectedCallback();
        window.removeEventListener("message", this.message);
        this.stop();
    }

    private stop(): void {
        for (const timer of this.timers) clearTimeout(timer);
        this.timers = [];
    }

    /** Ask the embed to talk until it is ready; past READY_MS it is refused. */
    private begin(): void {
        this.stop();
        const listen = () => {
            if (this.ready || this.refused) return;
            this.frame()?.contentWindow?.postMessage(
                JSON.stringify({
                    event: "listening",
                    id: this.player,
                    channel: "widget",
                }),
                EMBED,
            );
            this.timers.push(window.setTimeout(listen, LISTEN_MS));
        };
        listen();
        this.timers.push(
            window.setTimeout(() => {
                if (!this.ready) this.refuse();
            }, READY_MS),
        );
    }

    protected updated(changed: PropertyValues): void {
        super.updated(changed);
        if (this.frame() && this.started !== this.src) {
            this.started = this.src;
            this.dispatchEvent(
                new Event("echo-video-open", { bubbles: true, composed: true }),
            );
            this.begin();
        }
    }

    private message = (event: MessageEvent) => {
        const frame = this.frame();
        if (
            !frame ||
            event.origin !== EMBED ||
            event.source !== frame.contentWindow
        )
            return;
        let data: { event?: string; info?: unknown };
        try {
            data =
                typeof event.data === "string"
                    ? JSON.parse(event.data)
                    : event.data;
        } catch {
            return;
        }
        if (data?.event === "onReady") this.ready = true;
        else if (data?.event === "onError") {
            if (REFUSALS.has(Number(data.info))) this.refuse();
        } else if (data?.event === "onStateChange")
            this.played(Number(data.info));
        else if (data?.event === "infoDelivery") {
            const info = data.info as { playerState?: number } | undefined;
            if (typeof info?.playerState === "number")
                this.played(info.playerState);
        }
    };

    // Once per play-through: the embed repeats its state in every
    // infoDelivery, so "playing" and "ended" each go out once until the
    // other comes.
    private played(state: number): void {
        this.ready = true;
        this.state = state;
        if (state === PLAYING && !this.reported) {
            this.reported = true;
            this.media("playing");
        } else if (state === ENDED && this.reported) {
            this.reported = false;
            this.media("ended");
        }
    }

    private media(state: string): void {
        this.dispatchEvent(
            new CustomEvent(MEDIA_EVENT, {
                bubbles: true,
                composed: true,
                detail: { state },
            }),
        );
    }

    private refuse(): void {
        if (this.refused) return;
        this.refused = true;
        this.state = -1;
        this.stop();
        this.requestUpdate();
        this.dispatchEvent(
            new CustomEvent(REFUSED_EVENT, { bubbles: true, composed: true }),
        );
    }

    render() {
        const props = this.props;
        if (!props?.videoId || props.provider !== "youtube") return nothing;
        if (this.refused)
            return html`<div class="echo-video-refused" role="status">
                <p class="echo-video-refused-title">
                    This video can't play here
                </p>
                <p class="echo-video-refused-detail">
                    Its owner does not allow it on other sites.
                </p>
            </div>`;
        const src = embedUrl(
            props.videoId,
            location.origin,
            props.autoplay !== false,
            props.start,
        );
        if (src !== this.src) {
            this.src = src;
            this.ready = false;
            this.reported = false;
        }
        return html`<iframe
            class="echo-video-frame"
            src=${src}
            title="YouTube video"
            referrerpolicy="origin"
            allow="autoplay; encrypted-media; picture-in-picture"
        ></iframe>`;
    }
}
