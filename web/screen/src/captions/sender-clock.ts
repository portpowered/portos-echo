// A sender clock this far from the last one has restarted.
export const CLOCK_JUMP_MS = 2000;

// The bridge stamps lip samples and captions on its own clock, with the time
// it sent them and the time their sound is heard. The quickest message seen
// gives the offset to this page's clock: its transit is the closest to none.
export class SenderClock {
    private offset: number | undefined;

    // Learn from a message sent at `sentMs` that arrived at `now`. True when
    // the sender's clock restarted: what was due on the old one is void.
    learn(sentMs: bigint | number, now: number): boolean {
        const transit = now - Number(sentMs);
        const jumped =
            this.offset !== undefined &&
            Math.abs(transit - this.offset) > CLOCK_JUMP_MS;
        if (this.offset === undefined || jumped || transit < this.offset)
            this.offset = transit;
        return jumped;
    }

    // When `atMs` on the sender's clock comes on this page's clock.
    due(atMs: bigint | number): number {
        return Number(atMs) + (this.offset ?? 0);
    }
}
