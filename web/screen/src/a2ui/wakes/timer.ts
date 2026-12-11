import { A2uiLitElement } from "@a2ui/lit";
import { html, LitElement, nothing } from "lit";

interface TimerProps {
    label: string;
    endsAtMs: number;
    action?: () => void;
}

class EchoCountdown extends LitElement {
    static override properties = {
        label: {},
        endsAtMs: { type: Number },
        stop: { attribute: false },
    };
    declare label: string;
    declare endsAtMs: number;
    declare stop: (() => void) | undefined;
    private next: number | undefined;

    override createRenderRoot() {
        return this;
    }

    override connectedCallback() {
        super.connectedCallback();
        this.requestUpdate();
    }

    override disconnectedCallback() {
        super.disconnectedCallback();
        window.clearTimeout(this.next);
    }

    override updated() {
        window.clearTimeout(this.next);
        const remaining = this.endsAtMs - Date.now();
        if (this.isConnected && remaining > 0)
            this.next = window.setTimeout(
                () => this.requestUpdate(),
                ((remaining - 1) % 1000) + 1,
            );
    }

    override render() {
        const seconds = Math.max(
            0,
            Math.ceil((this.endsAtMs - Date.now()) / 1000),
        );
        const clock = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
        return html`<span class="echo-countdown-label">${this.label}</span>
            <span class="echo-countdown-clock" role="timer">${clock}</span>
            ${
                this.stop
                    ? html`<button type="button" @click=${this.stop}>
                          Stop
                      </button>`
                    : nothing
            }`;
    }
}

customElements.define("echo-countdown", EchoCountdown);

export function countdown({ label, endsAtMs, action }: TimerProps) {
    return html`<echo-countdown
        .label=${label}
        .endsAtMs=${endsAtMs}
        .stop=${action}
    ></echo-countdown>`;
}

export class EchoTimer extends A2uiLitElement {
    static tagName = "echo-timer";

    override render() {
        const props = this.controller?.props as TimerProps | undefined;
        return props && Number.isFinite(props.endsAtMs)
            ? countdown(props)
            : nothing;
    }
}
