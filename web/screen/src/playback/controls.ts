import { element } from "../settings/forms";
import type { Phase, Track } from "./wire";

function button(label: string, click: () => void) {
    const control = element("button");
    control.type = "button";
    control.setAttribute("aria-label", label);
    control.addEventListener("click", click);
    return control;
}

function elapsed(ms: number) {
    const seconds = Math.floor(ms / 1000);
    const hours = Math.floor(seconds / 3600);
    const minutes = Math.floor(seconds / 60) % 60;
    const two = (n: number) => String(n).padStart(2, "0");
    return (
        (hours ? hours + ":" + two(minutes) : minutes) + ":" + two(seconds % 60)
    );
}

export function controls(
    root: HTMLElement,
    toggle: () => void,
    stop: () => void,
) {
    const panel = element("aside");
    panel.className = "echo-player";
    panel.setAttribute("aria-label", "Audio player");
    panel.hidden = true;
    const info = element("div");
    const title = element("strong");
    const detail = element("span");
    info.append(title, detail);
    const play = button("Pause audio", toggle);
    const end = button("Stop audio", stop);
    panel.append(info, play, end);
    root.append(panel);
    return {
        panel,
        render(track: Track, phase: Phase, position: number, failure?: string) {
            const live = track.sourceType === "LIVE_STREAM";
            const paused = phase === "PAUSED";
            title.textContent =
                track.title?.trim() || (live ? "Live audio" : "Audio");
            const status = paused
                ? "Paused"
                : phase === "LOADING"
                  ? "Buffering"
                  : live
                    ? "Live"
                    : "Playing";
            detail.textContent = failure ?? status + " · " + elapsed(position);
            panel.hidden = false;
            panel.dataset.state = phase;
            play.hidden = phase === "ERROR";
            play.setAttribute(
                "aria-label",
                paused ? "Play audio" : "Pause audio",
            );
            end.setAttribute(
                "aria-label",
                phase === "ERROR" ? "Dismiss audio error" : "Stop audio",
            );
        },
    };
}
