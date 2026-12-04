// Date supports up to 8.64e15 milliseconds on either side of the epoch.
const maxDateSeconds = 8_640_000_000_000n;
const secondMs = 1000n;
const minuteMs = 60_000n;

// "countdown" counts whole minutes, "clock" counts m:ss and "local-time"
// names the deadline.
export function formatExpiry(
    expiresAtUnix: bigint | number,
    style: "countdown" | "clock" | "local-time",
): { label: string; refreshInMs?: number } {
    const seconds = BigInt(expiresAtUnix);
    if (seconds < -maxDateSeconds || seconds > maxDateSeconds)
        return { label: "Expiry unavailable" };

    const deadline = seconds * 1000n;
    if (style === "local-time")
        return {
            label:
                "Expires at " + new Date(Number(deadline)).toLocaleTimeString(),
        };

    const remaining = deadline - BigInt(Date.now());
    if (remaining <= 0n) return { label: "Expired" };
    if (style === "clock") {
        const left = (remaining + secondMs - 1n) / secondMs;
        const padded = (left % 60n).toString().padStart(2, "0");
        return {
            label: `Expires in ${left / 60n}:${padded}`,
            refreshInMs: Number(remaining - (left - 1n) * secondMs),
        };
    }
    const minutes = (remaining + minuteMs - 1n) / minuteMs;
    return {
        label: `Expires in ${minutes} min`,
        refreshInMs: Number(remaining - (minutes - 1n) * minuteMs),
    };
}
