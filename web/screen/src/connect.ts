// A connection's sign-in: the face and the words on the left, a QR code of
// the authorization URL on the right. The URL is drawn only as the code: it
// carries the sign-in's state, so it is never shown, spoken or logged.
import qrcode from "qrcode-generator";
import type { UiState } from "./model";
import { formatExpiry } from "./expiry";

type Connect = Extract<UiState, { state: "connect" }>;
type LinkCode = Extract<UiState, { state: "link_code" }>;
type ConnectDone = Extract<UiState, { state: "connect_done" }>;

const SVG = "http://www.w3.org/2000/svg";
/** Light modules around the code on every side, as the QR standard asks. */
export const QUIET_ZONE = 4;
/** Space kept between the code and a clock below it, in CSS px. */
const CLOCK_GAP = 16;
const CLOCKS = ".pack-clock, .pack-date, .home-clock";

// Serialized URLs are ASCII; anything else is encoded as UTF-8, never cut to
// its low byte (the library's default).
qrcode.stringToBytes = (text) => Array.from(new TextEncoder().encode(text));

function text(tag: string, value: string, className?: string): HTMLElement {
    const node = document.createElement(tag);
    node.textContent = value;
    if (className) node.className = className;
    return node;
}

/** The URL as an SVG QR code (automatic version, error correction L). */
export function qrSvg(url: string): SVGSVGElement | undefined {
    const code = qrcode(0, "L");
    try {
        code.addData(url);
        code.make();
    } catch {
        return undefined; // Longer than the largest code holds.
    }
    const count = code.getModuleCount();
    const size = count + 2 * QUIET_ZONE;
    const svg = document.createElementNS(SVG, "svg");
    svg.setAttribute(
        "viewBox",
        `${-QUIET_ZONE} ${-QUIET_ZONE} ${size} ${size}`,
    );
    svg.setAttribute("shape-rendering", "crispEdges");
    svg.setAttribute("role", "img");
    svg.setAttribute("aria-label", "Sign-in code");
    svg.dataset.modules = String(count);
    const light = document.createElementNS(SVG, "rect");
    for (const [name, value] of [
        ["x", -QUIET_ZONE],
        ["y", -QUIET_ZONE],
        ["width", size],
        ["height", size],
    ] as const)
        light.setAttribute(name, String(value));
    light.setAttribute("fill", "#fff");
    let path = "";
    for (let row = 0; row < count; row++)
        for (let col = 0; col < count; col++)
            if (code.isDark(row, col)) path += `M${col} ${row}h1v1h-1z`;
    const dark = document.createElementNS(SVG, "path");
    dark.setAttribute("d", path);
    dark.setAttribute("fill", "#000");
    svg.append(light, dark);
    return svg;
}

/**
 * A device code's QR, for its card: the issuer's address with the code in it
 * when it sent one, else the address the user types the code at. Port OS's
 * link code and ChatGPT's sign-in share it; ChatGPT's address carries no code
 * and no state, so the code stays in the words beside it.
 */
export function linkQr(
    state: Pick<LinkCode, "verification_uri" | "verification_uri_complete">,
    label = "Link code",
): HTMLElement | undefined {
    const svg = qrSvg(
        state.verification_uri_complete ?? state.verification_uri,
    );
    if (!svg) return undefined;
    svg.setAttribute("aria-label", label);
    const figure = document.createElement("div");
    figure.className = "link-qr";
    figure.append(svg);
    return figure;
}

// The code keeps clear of any clock below it, whatever the pack's layout.
// The limit goes on the presentation, which sizes both columns from it.
function fit(root: HTMLElement, figure: HTMLElement): void {
    root.style.removeProperty("--connect-qr-limit");
    const box = figure.getBoundingClientRect();
    let limit = Infinity;
    for (const clock of document.querySelectorAll<HTMLElement>(CLOCKS)) {
        const area = clock.getBoundingClientRect();
        const beside = area.right <= box.left || area.left >= box.right;
        if (!area.width || !area.height || beside || area.top <= box.top)
            continue;
        limit = Math.min(limit, area.top - box.top - CLOCK_GAP);
    }
    if (limit < box.height)
        root.style.setProperty(
            "--connect-qr-limit",
            `${Math.max(0, Math.floor(limit))}px`,
        );
}

/**
 * Draws the waiting sign-in into the presentation `root` (its `.details` and
 * `.controls`) with `cancel` as its one control. Returns the stop function
 * for its countdown.
 */
export function renderConnect(
    root: HTMLElement,
    state: Connect,
    cancel: HTMLButtonElement,
): () => void {
    const details = root.querySelector<HTMLElement>(":scope > .details");
    const controls = root.querySelector<HTMLElement>(":scope > .controls");
    const hint = text("p", "Scan with your phone");
    const countdown = text("p", "", "connect-countdown");
    details?.append(
        text("h2", `Connect ${state.service}`, "connect-title"),
        hint,
        countdown,
    );
    if (state.muted) details?.append(text("p", "Microphone muted"));
    controls?.append(cancel);
    const figure = document.createElement("div");
    figure.className = "connect-qr";
    const svg = qrSvg(state.authorization_url);
    if (svg) figure.append(svg);
    else hint.textContent = "This sign-in link is too long to show";
    root.append(figure);
    const refit = () => fit(root, figure);
    refit();
    window.addEventListener("resize", refit);
    let timer: ReturnType<typeof setTimeout> | undefined;
    function tick(): void {
        const { label, refreshInMs } = formatExpiry(
            state.expires_at_unix,
            "clock",
        );
        countdown.textContent = label;
        // A stale code is never left to scan.
        if (label === "Expired") {
            figure.remove();
            hint.remove();
            cancel.remove();
        }
        timer =
            refreshInMs === undefined
                ? undefined
                : setTimeout(tick, refreshInMs);
    }
    tick();
    return () => {
        clearTimeout(timer);
        window.removeEventListener("resize", refit);
        root.style.removeProperty("--connect-qr-limit");
    };
}

/** How the sign-in ended, under the face. */
export function renderConnectDone(root: HTMLElement, state: ConnectDone): void {
    const details = root.querySelector<HTMLElement>(":scope > .details");
    const result = text(
        "p",
        state.connected
            ? `${state.service} connected`
            : `${state.service} did not connect`,
        "connect-result",
    );
    result.setAttribute("aria-live", "polite");
    details?.append(result);
    if (state.muted) details?.append(text("p", "Microphone muted"));
}
