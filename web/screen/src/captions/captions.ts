import type { CaptionEvent, CaptionLang, CaptionSegment } from "../model";
import { SenderClock } from "./sender-clock";

export type Schedule = (run: () => void, ms: number) => () => void;

export interface ShownLine {
    line: number;
    lang: CaptionLang;
    segments: CaptionSegment[];
}

// The strip shows the current sentence and the one before it.
export const SHOWN_LINES = 2;
// Events waiting for their sound; past this many the oldest go.
const QUEUE_MAX = 32;

const timer: Schedule = (run, ms) => {
    const id = setTimeout(run, ms);
    return () => clearTimeout(id);
};

// Ask the screen server for the agent's captions on this stream.
export function captionEvents(events: string): string {
    const url = new URL(events);
    url.searchParams.set("captions", "1");
    return url.href;
}

// Each caption shows when its sound is heard, not when it arrives: events
// wait for their `at_ms` on the sender's clock, in the order they were sent.
export class Captions {
    private clock = new SenderClock();
    private queue: { due: number; event: CaptionEvent }[] = [];
    private lines: ShownLine[] = [];
    private pending: (() => void) | undefined;

    constructor(
        private show: (lines: readonly ShownLine[]) => void,
        private now: () => number = () => performance.now(),
        private schedule: Schedule = timer,
    ) {}

    receive(event: CaptionEvent): void {
        if (this.clock.learn(event.sent_ms, this.now())) this.queue = [];
        // A clear supersedes everything sent before it: those words were
        // cut, muted or are over, and must never show.
        if (event.body.kind === "clear") this.queue = [];
        const last = this.queue[this.queue.length - 1]?.due ?? -Infinity;
        this.queue.push({
            due: Math.max(this.clock.due(event.at_ms), last),
            event,
        });
        this.queue.splice(0, this.queue.length - QUEUE_MAX);
        this.arm();
    }

    // Remove every line now, and what still waits: the stream was replaced.
    reset(): void {
        this.pending?.();
        this.pending = undefined;
        this.queue = [];
        if (!this.lines.length) return;
        this.lines = [];
        this.show(this.lines);
    }

    private tick(): void {
        this.pending = undefined;
        const now = this.now();
        let changed = false;
        while (this.queue.length && this.queue[0]!.due <= now)
            changed = this.apply(this.queue.shift()!.event) || changed;
        if (changed) this.show(this.lines);
        this.arm();
    }

    private apply(event: CaptionEvent): boolean {
        const body = event.body;
        if (body.kind === "clear") {
            const had = this.lines.length > 0;
            this.lines = [];
            return had;
        }
        const line = Number(body.line);
        const shown = { line, lang: body.lang, segments: body.segments };
        const index = this.lines.findIndex((item) => item.line === line);
        if (index >= 0) {
            this.lines[index] = shown;
            return true;
        }
        // Numbering that went back started again: what shows is over.
        if (this.lines.some((item) => item.line > line)) this.lines = [];
        this.lines.push(shown);
        this.lines.sort((a, b) => a.line - b.line);
        this.lines.splice(0, this.lines.length - SHOWN_LINES);
        return true;
    }

    private arm(): void {
        this.pending?.();
        this.pending = undefined;
        const next = this.queue[0];
        if (!next) return;
        this.pending = this.schedule(
            () => this.tick(),
            Math.max(0, next.due - this.now()),
        );
    }
}
