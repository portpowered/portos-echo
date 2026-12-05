import { peakTime, source, type Playback } from "./player";
import { fit, media, under, type Layer } from "./layers";

// A clip change eases the eyes from where the old clip left them to where the
// new one starts, while the old clip fades out above the new one.
export const GLIDE_MS = 240;
const GLIDE_MIN_PX = 6;
// A held face loops this far either side of its peak, in seconds.
export const HOLD_WINDOW_S = 0.15;

// How an element on the stage is drawn, for the trace: fixed words and a
// percentage. `clip` names what a video last loaded.
export interface Look {
    clip?: string;
    hidden: boolean;
    display: string;
    visibility: string;
    opacity: number;
}

// What the stage did, for the bridge's trace: a pack file name, a fixed
// word and a number at most. `requested` is a face asked for; `revealed`
// puts a clip (or, with no clip, the still) in view; `held` stops a face on
// its peak and says what is drawn; `failed` gives up on a clip, and the pack
// goes with it.
export type StageEvent =
    | { event: "requested" | "revealed"; clip: string | null; part?: string }
    | {
          event: "held";
          clip: string;
          at_ms: number;
          // The face's clip when it reached its peak.
          time_ms: number;
          ready_state: number;
          paused: boolean;
          // `loop`: the clip plays on between `from_ms` and `to_ms`.
          mode: "loop";
          from_ms: number;
          to_ms: number;
          pose: Look;
          face: Look;
          other: Look;
      }
    | {
          event: "failed";
          clip: string | null;
          reason: string;
          detail?: string;
      }
    // What paints at the face's centre (`point`, topmost first, at
    // `point_x`, `point_y`), or every video, image, canvas and background
    // image in the document (`media`), after a clip is revealed or held.
    // `page_id` tells two pages apart.
    | {
          event: "layers";
          clip: string;
          probe: "point" | "media";
          page_id: number;
          visibility_state: string;
          point_x?: number;
          point_y?: number;
          layers: Layer[];
          dropped?: number;
      };

// Tells this page's reports from another page's.
const PAGE_ID = Math.floor(Math.random() * 1_000_000);

// A rejection's name is a word, else it is not reported.
function named(error: unknown): string | undefined {
    const name = error instanceof Error ? error.name : undefined;
    return name && /^[A-Za-z0-9_]{1,40}$/.test(name) ? name : undefined;
}

// Bright-pixel centroid in the source's own pixels; undefined when unreadable.
function centroid(
    canvas: HTMLCanvasElement,
    image: CanvasImageSource,
    width: number,
    height: number,
): { x: number; y: number } | undefined {
    try {
        const context = canvas.getContext("2d", { willReadFrequently: true });
        if (!context || !width || !height) return;
        context.clearRect(0, 0, canvas.width, canvas.height);
        context.drawImage(image, 0, 0, canvas.width, canvas.height);
        const { data } = context.getImageData(
            0,
            0,
            canvas.width,
            canvas.height,
        );
        let x = 0;
        let y = 0;
        let count = 0;
        for (let i = 0; i < data.length; i += 4) {
            if (data[i + 3]! < 128) continue;
            if (Math.max(data[i]!, data[i + 1]!, data[i + 2]!) < 128) continue;
            const pixel = i / 4;
            x += pixel % canvas.width;
            y += Math.floor(pixel / canvas.width);
            count++;
        }
        if (!count) return;
        return {
            x: ((x / count + 0.5) * width) / canvas.width,
            y: ((y / count + 0.5) * height) / canvas.height,
        };
    } catch {
        return undefined;
    }
}

export function mediaStage(
    host: HTMLElement,
    still: HTMLImageElement,
    asset: (file: string) => string,
    ended: (ticket: number) => void,
    failed: () => void,
    // The stage has just put the requested clip, or the still, in view.
    revealed: () => void = () => {},
    report: (event: StageEvent) => void = () => {},
) {
    const stage = document.createElement("div");
    stage.className = "pack-stage";
    stage.dataset.packPersistent = "";
    stage.setAttribute("aria-hidden", "true");
    still.alt = "";
    still.onerror = () => {
        report({ event: "failed", clip: null, reason: "still" });
        failed();
    };
    function clipElement(): HTMLVideoElement {
        const video = document.createElement("video");
        video.muted = true;
        video.playsInline = true;
        video.preload = "auto";
        video.hidden = true;
        video.setAttribute("referrerpolicy", "no-referrer");
        return video;
    }
    const videos = [clipElement(), clipElement()];
    // Under reduced motion a face stands still here as a drawn frame.
    const pose = document.createElement("canvas");
    pose.className = "pack-pose";
    pose.hidden = true;
    stage.append(still, ...videos, pose);
    host.prepend(stage);
    const canvas = document.createElement("canvas");
    canvas.width = 160;
    canvas.height = 100;
    const loaded = new Map<HTMLVideoElement, string>();
    // Stops the loop that holds a face on a clip.
    const loops = new Map<HTMLVideoElement, () => void>();
    let front = -1;
    let shownPath: string | undefined;
    let generation = 0;
    let stopped = false;
    let cancel = () => {};
    let settle: (() => void) | undefined;
    const motion = matchMedia("(prefers-reduced-motion: reduce)");
    let current: Playback | undefined;
    // Clip bytes are fetched once, one at a time, and replayed from memory:
    // a state change then never waits for the network or the pack's reader.
    const fetched = new Map<string, string>();
    let fetching = Promise.resolve();

    function warm(path: string): void {
        if (fetched.has(path)) return;
        fetched.set(path, "");
        fetching = fetching.then(async () => {
            try {
                if (stopped) return;
                const response = await fetch(asset(path), {
                    cache: "no-store",
                    credentials: "omit",
                    referrerPolicy: "no-referrer",
                });
                if (response.status !== 200) throw new Error("Unavailable");
                const url = URL.createObjectURL(await response.blob());
                if (stopped) URL.revokeObjectURL(url);
                else fetched.set(path, url);
            } catch {
                fetched.delete(path);
            }
        });
    }

    // The still is visible only while no clip is: it never sits under a clip.
    function rest(): void {
        settle?.();
        pose.hidden = true;
        for (const stop of loops.values()) stop();
        for (const video of videos) {
            video.pause();
            video.hidden = true;
        }
        still.hidden = false;
        front = -1;
        shownPath = undefined;
    }

    // The clip's presented frame goes onto the pose, which takes the clip's
    // place; false when the clip has no frame to give.
    function freeze(video: HTMLVideoElement): boolean {
        const { videoWidth: width, videoHeight: height } = video;
        if (video.readyState < 2 || !width || !height) return false;
        try {
            pose.width = width;
            pose.height = height;
            const context = pose.getContext("2d");
            if (!context) return false;
            context.drawImage(video, 0, 0, width, height);
        } catch {
            return false;
        }
        pose.hidden = false;
        video.hidden = true;
        return true;
    }

    // A hidden clip lets go of its media, so no frame of it can stay up.
    function unload(video: HTMLVideoElement): void {
        video.pause();
        video.removeAttribute("src");
        delete video.dataset.clip;
        video.load();
        loaded.delete(video);
    }

    // Each clip plays in a new element. On the device a face clip reported
    // as shown and playing while the screen kept the idle clip's frame
    // (2026-12-05): an element never carries one clip's picture into the next.
    function renew(index: number): HTMLVideoElement {
        const old = videos[index]!;
        loops.get(old)?.();
        unload(old);
        const video = clipElement();
        old.replaceWith(video);
        videos[index] = video;
        return video;
    }

    // What paints at the face's centre, and every picture in the document.
    function probe(video: HTMLVideoElement, clip: string): void {
        const box = video.getBoundingClientRect();
        const area = box.width ? box : stage.getBoundingClientRect();
        let x = area.x + area.width / 2;
        let y = area.y + area.height / 2;
        const { videoWidth, videoHeight } = video;
        const centre = centroid(canvas, video, videoWidth, videoHeight);
        if (centre && box.width && box.height) {
            const scale = Math.min(
                box.width / videoWidth,
                box.height / videoHeight,
            );
            x = box.x + (box.width - videoWidth * scale) / 2 + centre.x * scale;
            y =
                box.y +
                (box.height - videoHeight * scale) / 2 +
                centre.y * scale;
        }
        const base = {
            event: "layers" as const,
            clip,
            page_id: PAGE_ID,
            visibility_state: document.visibilityState,
        };
        const point_x = Math.max(0, Math.round(x));
        const point_y = Math.max(0, Math.round(y));
        report({
            ...base,
            probe: "point",
            point_x,
            point_y,
            ...fit(under(stage, point_x, point_y)),
        });
        report({ ...base, probe: "media", ...fit(media()) });
    }

    function look(element: HTMLElement): Look {
        const style = getComputedStyle(element);
        const clip = element instanceof HTMLVideoElement && loaded.get(element);
        return {
            ...(clip ? { clip } : {}),
            hidden: element.hidden !== false,
            display: style.display,
            visibility: style.visibility,
            opacity: Math.round(Number(style.opacity) * 100),
        };
    }

    function offset(from: HTMLVideoElement, to: HTMLVideoElement) {
        const a = centroid(canvas, from, from.videoWidth, from.videoHeight);
        const b = centroid(canvas, to, to.videoWidth, to.videoHeight);
        if (!a || !b) return { x: 0, y: 0 };
        const scale = Math.min(
            to.clientWidth / to.videoWidth,
            to.clientHeight / to.videoHeight,
        );
        const x = (a.x - b.x) * scale;
        const y = (a.y - b.y) * scale;
        return Math.hypot(x, y) < GLIDE_MIN_PX ? { x: 0, y: 0 } : { x, y };
    }

    function ease(from: HTMLVideoElement, to: HTMLVideoElement): void {
        from.pause();
        if (typeof to.animate !== "function") {
            from.hidden = true;
            return;
        }
        const { x, y } = offset(from, to);
        const timing = { duration: GLIDE_MS, easing: "ease-out" };
        from.style.zIndex = "1";
        from.dataset.leaving = "";
        const incoming = to.animate(
            [{ transform: `translate(${x}px, ${y}px)` }, { transform: "none" }],
            timing,
        );
        const outgoing = from.animate(
            [
                { transform: "none", opacity: 1 },
                { transform: `translate(${-x}px, ${-y}px)`, opacity: 0 },
            ],
            { ...timing, fill: "forwards" },
        );
        const done = () => {
            if (settle !== done) return;
            settle = undefined;
            incoming.cancel();
            outgoing.cancel();
            from.hidden = true;
            from.style.zIndex = "";
            delete from.dataset.leaving;
        };
        settle = done;
        outgoing.onfinish = done;
    }

    function show(playback: Playback): void {
        current = playback;
        cancel();
        settle?.();
        const own = ++generation;
        if (stopped) return;
        const emote = playback.emote;
        // Reduced motion shows a face as its peak frame, standing still.
        const reduced = motion.matches;
        if (!playback.clip || (reduced && emote?.part !== "rise")) {
            rest();
            revealed();
            report({ event: "revealed", clip: null });
            return;
        }
        const index = front === 0 ? 1 : 0;
        const video = renew(index);
        const vp9 = !!video.canPlayType('video/webm; codecs="vp9"');
        const path = source(playback.clip, vp9);
        for (const clip of playback.warm ?? []) {
            const ahead = source(clip, vp9);
            if (ahead) warm(ahead);
        }
        if (!path) {
            report({ event: "failed", clip: null, reason: "source" });
            failed();
            return;
        }
        const part = emote ? { part: emote.part } : {};
        if (emote) report({ event: "requested", clip: path, ...part });
        video.pause();
        video.hidden = true;
        let frame: number | undefined;
        let held: number | undefined;
        const valid = () => !stopped && generation === own;
        const reveal = () => {
            video.onseeked = null;
            if (!valid()) return;
            const previous = front !== -1 && front !== index;
            // A held face cuts: a fall starts on the very frame it held.
            const posed = !pose.hidden;
            video.hidden = false;
            still.hidden = true;
            pose.hidden = true;
            if (previous) {
                const old = videos[front]!;
                loops.get(old)?.();
                // A replayed loop joins on its own seam; a new clip eases in.
                if (shownPath !== path && !posed) ease(old, video);
                else {
                    old.hidden = true;
                    old.pause();
                }
            }
            front = index;
            shownPath = path;
            revealed();
            report({ event: "revealed", clip: path, ...part });
            probe(video, path);
        };
        // A busy page can let the hidden clip run on before its first frame
        // is delivered: start it over and show it once its start is ready.
        let start = 0;
        const rewind = () => {
            frame = undefined;
            if (!valid()) return;
            video.onseeked = reveal;
            video.currentTime = start;
        };
        // A rising face holds by playing on: from its peak it loops a short
        // window around it, shown as any playing state is. On the device a
        // paused clip, and a canvas over one, showed an older clip's frame
        // (2026-12-05). The loop runs until the next clip is revealed.
        const hold = (at: number) => {
            const from = Math.max(0, at - HOLD_WINDOW_S);
            const to = Math.min(video.duration, at + HOLD_WINDOW_S);
            let reached = false;
            let looping = true;
            const check = () => {
                held = undefined;
                if (stopped || !looping || (!reached && !valid())) return;
                if (!reached && video.currentTime >= at - 1 / 60) {
                    reached = true;
                    const taken = {
                        time_ms: Math.round(video.currentTime * 1000),
                        ready_state: video.readyState,
                        paused: video.paused,
                    };
                    settle?.();
                    const other = videos[1 - index]!;
                    if (other.hidden) unload(other);
                    report({
                        event: "held",
                        clip: path,
                        at_ms: Math.round(at * 1000),
                        ...taken,
                        mode: "loop",
                        from_ms: Math.round(from * 1000),
                        to_ms: Math.round(to * 1000),
                        pose: look(pose),
                        face: look(video),
                        other: look(other),
                    });
                    probe(video, path);
                }
                if (reached && video.currentTime >= to)
                    video.currentTime = from;
                watch();
            };
            const watch = () => {
                if (video.requestVideoFrameCallback)
                    held = video.requestVideoFrameCallback(check);
                else video.ontimeupdate = check;
            };
            loops.get(video)?.();
            loops.set(video, () => {
                looping = false;
                loops.delete(video);
                if (held !== undefined) video.cancelVideoFrameCallback(held);
                held = undefined;
                video.ontimeupdate = null;
            });
            watch();
        };
        video.onloadeddata = () => {
            if (!valid()) return;
            const peak = emote && peakTime(emote.peak, video.duration);
            if (reduced) {
                video.onseeked = () => {
                    reveal();
                    if (valid()) freeze(video);
                };
                video.currentTime = peak ?? 0;
                return;
            }
            if (emote?.part === "fall") start = peak ?? 0;
            if (video.requestVideoFrameCallback)
                frame = video.requestVideoFrameCallback(rewind);
            else {
                if (start) video.currentTime = start;
                reveal();
            }
            if (emote?.part === "rise" && peak !== undefined) hold(peak);
            void video.play().catch((error: unknown) => {
                if (!valid()) return;
                const detail = named(error);
                report({
                    event: "failed",
                    clip: path,
                    reason: "play",
                    ...(detail ? { detail } : {}),
                });
                failed();
            });
        };
        video.onended = () => {
            if (valid()) ended(playback.ticket);
        };
        video.onerror = () => {
            if (!valid()) return;
            const code = video.error?.code;
            report({
                event: "failed",
                clip: path,
                reason: "error",
                ...(code ? { detail: `${code}` } : {}),
            });
            failed();
        };
        // The clip's own URL names it, whichever copy of its bytes plays.
        video.dataset.clip = asset(path);
        loaded.set(video, path);
        video.src = fetched.get(path) || video.dataset.clip;
        warm(path);
        video.load();
        cancel = () => {
            video.onloadeddata = video.onended = video.onerror = null;
            video.onseeked = null;
            if (frame !== undefined) video.cancelVideoFrameCallback(frame);
        };
    }
    const changed = () => {
        if (current) show(current);
    };
    motion.addEventListener("change", changed);
    return {
        show,
        dispose() {
            stopped = true;
            ++generation;
            cancel();
            for (const stop of loops.values()) stop();
            settle?.();
            motion.removeEventListener("change", changed);
            for (const video of videos) {
                video.pause();
                video.removeAttribute("src");
                video.load();
            }
            for (const url of fetched.values())
                if (url) URL.revokeObjectURL(url);
            fetched.clear();
            still.onerror = null;
            stage.remove();
        },
    };
}
