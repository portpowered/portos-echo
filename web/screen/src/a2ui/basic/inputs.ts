// Two basic catalog controls drawn for the Echo's touch screen (owner review,
// 2026-12-05). web_core's elements stay underneath, with their binding,
// labels and checks; only what the user sees and touches changes
// (surface.css hides the native parts).
//
// DateTimeInput: a field like a TextField's, holding the chosen date or time
// in words, or "Pick a date" / "Pick a time", never the browser's
// "mm/dd/yyyy" or "--:-- --"; a touch opens the native picker of the hidden
// input, whose change web_core handles as before.
//
// AudioPlayer: a 44 px play and pause button, a bar to seek and the time, at
// the card's type size, instead of the browser's small native controls. The
// `<audio>` stays, so the page pauses and resumes it around a turn as before
// (media.ts).
import {
    A2uiAudioPlayer,
    A2uiDateTimeInput,
} from "@a2ui/web_core/catalogs/basic/v1";
import { html, nothing } from "lit";

type Base<Props> = CustomElementConstructor & {
    new (): HTMLElement & {
        readonly controller: { readonly props?: Props };
        render(): unknown;
        requestUpdate(): void;
        connectedCallback(): void;
        disconnectedCallback(): void;
    };
};

type Kind = "date" | "time";

/** The date ("2026-12-05") or time ("14:30") in an ISO value, or "". */
function part(value: string, kind: Kind): string {
    const [date = "", time = ""] = value.includes("T")
        ? value.split("T")
        : value.includes(":")
          ? ["", value]
          : [value, ""];
    const found = kind === "date" ? date.slice(0, 10) : time.slice(0, 5);
    const shape = kind === "date" ? /^\d{4}-\d{2}-\d{2}$/ : /^\d{2}:\d{2}$/;
    return shape.test(found) ? found : "";
}

/** A date or time part in words; what to pick while there is none. */
function words(at: string, kind: Kind): string {
    if (!at) return kind === "date" ? "Pick a date" : "Pick a time";
    const [a = 0, b = 0, c = 1] = at.split(/[-:]/).map(Number);
    return kind === "date"
        ? new Date(a, b - 1, c).toLocaleDateString(undefined, {
              weekday: "short",
              day: "numeric",
              month: "long",
              year: "numeric",
          })
        : new Date(2000, 0, 1, a, b).toLocaleTimeString(undefined, {
              hour: "numeric",
              minute: "2-digit",
          });
}

interface DateTimeProps {
    value?: unknown;
    enableDate?: boolean;
    enableTime?: boolean;
}

export class EchoDateTimeInput extends (A2uiDateTimeInput.element as Base<DateTimeProps>) {
    static tagName = "echo-datetimeinput";

    private pick(kind: Kind): void {
        const input = this.querySelector<HTMLInputElement>(
            `input[type="${kind}"]`,
        );
        try {
            input?.showPicker();
        } catch {
            input?.focus();
        }
    }

    override render(): unknown {
        const props = this.controller.props;
        if (!props) return nothing;
        const time = props.enableTime ?? false;
        const date = props.enableDate ?? !time;
        const value =
            typeof props.value === "string"
                ? props.value
                : props.value
                  ? String(props.value)
                  : "";
        const kinds = [date && "date", time && "time"].filter(
            (kind): kind is Kind => !!kind,
        );
        return html`${super.render()}
            <div class="echo-picks">
                ${kinds.map((kind) => {
                    const at = part(value, kind);
                    return html`<button
                        type="button"
                        class="echo-pick"
                        ?data-empty=${!at}
                        @click=${() => this.pick(kind)}
                    >
                        ${words(at, kind)}
                    </button>`;
                })}
            </div>`;
    }
}

const clock = (seconds: number) => {
    const whole = Number.isFinite(seconds) ? Math.floor(seconds) : 0;
    return `${Math.floor(whole / 60)}:${String(whole % 60).padStart(2, "0")}`;
};

const PLAY = "M8 5v14l11-7z";
const PAUSE = "M6 19h4V5H6v14zm8-14v14h4V5h-4z";
const EVENTS = ["play", "pause", "ended", "timeupdate", "durationchange"];

export class EchoAudioPlayer extends (A2uiAudioPlayer.element as Base<object>) {
    static tagName = "echo-audioplayer";
    private readonly changed = () => this.requestUpdate();

    override connectedCallback(): void {
        super.connectedCallback();
        // Media events do not bubble; the capture phase sees them.
        for (const name of EVENTS)
            this.addEventListener(name, this.changed, true);
    }

    override disconnectedCallback(): void {
        super.disconnectedCallback();
        for (const name of EVENTS)
            this.removeEventListener(name, this.changed, true);
    }

    private get audio(): HTMLAudioElement | null {
        return this.querySelector("audio");
    }

    private toggle(): void {
        const audio = this.audio;
        if (!audio) return;
        if (audio.paused) void audio.play().catch(() => {});
        else audio.pause();
    }

    private seek(event: Event): void {
        const audio = this.audio;
        if (audio)
            audio.currentTime = Number(
                (event.target as HTMLInputElement).value,
            );
    }

    override render(): unknown {
        if (!this.controller.props) return nothing;
        const audio = this.audio;
        const playing = !!audio && !audio.paused;
        const length =
            audio && Number.isFinite(audio.duration) ? audio.duration : 0;
        const at = audio?.currentTime ?? 0;
        return html`${super.render()}
            <div class="echo-audio">
                <button
                    type="button"
                    class="echo-audio-play"
                    aria-label=${playing ? "Pause" : "Play"}
                    @click=${() => this.toggle()}
                >
                    <svg viewBox="0 0 24 24" aria-hidden="true">
                        <path d=${playing ? PAUSE : PLAY}></path>
                    </svg>
                </button>
                <input
                    type="range"
                    class="echo-audio-seek"
                    aria-label="Position"
                    min="0"
                    max=${length || 1}
                    step="any"
                    .value=${String(at)}
                    ?disabled=${!length}
                    @input=${(event: Event) => this.seek(event)}
                />
                <span class="echo-audio-time"
                    >${clock(at)}${length ? ` / ${clock(length)}` : ""}</span
                >
            </div>`;
    }
}
