// What plays on the open surface: `<video>`, `<audio>` and our `WebVideo`,
// which answers the same `paused`, `pause()` and `play()` through the YouTube
// IFrame API. The page pauses it while the user speaks and resumes what it
// paused when the turn is over (design 4.4).
export interface Playable {
    readonly paused: boolean;
    readonly isConnected: boolean;
    pause(): void;
    play(): Promise<void> | void;
}

// A camera's live view is muted and live: nothing to hold while anyone talks.
const PLAYABLE = "video:not(.echo-camera-video), audio, echo-web-video";

export function playables(node: ParentNode): Playable[] {
    return [...node.querySelectorAll(PLAYABLE)] as unknown as Playable[];
}

/** Every playing element under `node`, paused. */
export function pauseAll(node: ParentNode): Playable[] {
    const paused: Playable[] = [];
    for (const element of playables(node))
        if (!element.paused) {
            element.pause();
            paused.push(element);
        }
    return paused;
}

/** Play one element; a refused play (autoplay policy) is not an error. */
export function resume(element: Playable): void {
    void Promise.resolve()
        .then(() => element.play())
        .catch(() => {});
}

/** Every paused element under `node`, played; true when there was one. */
export function playAll(node: ParentNode): boolean {
    let played = false;
    for (const element of playables(node))
        if (element.paused) {
            resume(element);
            played = true;
        }
    return played;
}

/**
 * A basic `<video>` or `<audio>` under `node` reports as WebVideo does:
 * "playing" once per play-through and "ended" when it ends, so the bridge
 * can close the surface shortly after (design 4.4). Media events do not
 * bubble; the capture phase sees them.
 */
export function watch(
    node: HTMLElement,
    report: (state: string) => void,
): void {
    const reported = new WeakSet<EventTarget>();
    node.addEventListener(
        "playing",
        (event) => {
            if (!event.target || reported.has(event.target)) return;
            reported.add(event.target);
            report("playing");
        },
        true,
    );
    node.addEventListener(
        "ended",
        (event) => {
            if (!event.target || !reported.delete(event.target)) return;
            report("ended");
        },
        true,
    );
}
