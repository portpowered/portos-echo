export interface Slot {
    x: number;
    y: number;
    color?: string;
    font_scale?: number;
}
export interface Layout {
    safe_area: { x: number; y: number; width: number; height: number };
    slots: Partial<
        Record<
            "clock" | "date" | "status" | "link_code" | "approval" | "error",
            Slot
        >
    >;
    stage: {
        anchor: { x: number; y: number };
        scale: number;
        background: string;
    };
    css?: string;
}

/** Where a character's rest still is drawn, as fractions of the image. */
export interface Drawn {
    left: number;
    top: number;
    right: number;
    bottom: number;
    aspect: number;
}

/** The opaque part of `image` (alpha at least half), measured small. */
export function drawnBox(image: HTMLImageElement): Drawn | undefined {
    const scale = Math.min(1, 160 / image.naturalWidth);
    const w = Math.max(1, Math.round(image.naturalWidth * scale));
    const h = Math.max(1, Math.round(image.naturalHeight * scale));
    const canvas = document.createElement("canvas");
    canvas.width = w;
    canvas.height = h;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) return undefined;
    let pixels: Uint8ClampedArray;
    try {
        context.drawImage(image, 0, 0, w, h);
        pixels = context.getImageData(0, 0, w, h).data;
    } catch {
        return undefined; // A still the page may not read stays unmeasured.
    }
    let [left, top, right, bottom] = [w, h, 0, 0];
    for (let y = 0; y < h; y++)
        for (let x = 0; x < w; x++)
            if ((pixels[(y * w + x) * 4 + 3] ?? 0) >= 128) {
                left = Math.min(left, x);
                top = Math.min(top, y);
                right = Math.max(right, x + 1);
                bottom = Math.max(bottom, y + 1);
            }
    if (right <= left) return undefined;
    return {
        left: left / w,
        top: top / h,
        right: right / w,
        bottom: bottom / h,
        aspect: image.naturalWidth / image.naturalHeight,
    };
}

type Box = Pick<DOMRect, "left" | "top" | "right" | "bottom">;
const meets = (a: Box, b: Box) =>
    a.left < b.right &&
    b.left < a.right &&
    a.top < b.bottom &&
    b.top < a.bottom;

const nativeCardStates = ["link_code", "approval", "error"] as const;
type NativeCardState = (typeof nativeCardStates)[number];

function fitSideSlot(node: HTMLElement, slot: Slot) {
    node.style.right = "12px";
    node.style.maxHeight = `calc(${100 - slot.y}% - 12px)`;
}

function fitSideCard(card: HTMLElement, controls: HTMLElement | null) {
    const messages = card.querySelectorAll<HTMLElement>(":scope > p");
    for (const message of messages) {
        message.style.fontSize = "inherit";
        message.style.margin = "0 0 8px";
    }
    if (!controls?.childElementCount) return;
    card.style.display = "flex";
    card.style.flexDirection = "column";
    card.style.overflow = "hidden";
    for (const message of messages) {
        message.style.minHeight = "0";
        message.style.overflowY = "auto";
    }
    controls.style.gap = "12px";
    controls.style.flexWrap = "nowrap";
    for (const button of controls.querySelectorAll("button")) {
        button.style.flex = "1 1 0";
        button.style.minWidth = "0";
        button.style.maxWidth = "none";
        button.style.marginBlock = "8px";
        button.style.paddingInline = "8px";
        button.style.fontSize = "20px";
    }
}

// Content remains the canonical native controls. Position its overlays inside
// the safe area; scroll oversized text instead of clipping approval actions.
export function applyLayout(
    host: HTMLElement,
    layout: Layout | undefined,
    drawn?: Drawn,
) {
    let current = "";
    const feedback = host.nextElementSibling;
    const clock = document.createElement("p");
    clock.className = "pack-clock";
    clock.dataset.packPersistent = "";
    const date = document.createElement("p");
    date.className = "pack-date";
    date.dataset.packPersistent = "";
    host.append(clock, date);
    const area = layout?.safe_area ?? { x: 0, y: 0, width: 100, height: 100 };
    host.style.setProperty("--pack-x", `${area.x}vw`);
    host.style.setProperty("--pack-y", `${area.y}dvh`);
    host.style.setProperty("--pack-width", `${area.width}vw`);
    host.style.setProperty("--pack-height", `${area.height}dvh`);
    function slot(node: HTMLElement, name: keyof Layout["slots"]) {
        node.classList.add(`pack-${name.replace(/_/g, "-")}`);
        const value = layout?.slots[name];
        if (!value) return;
        node.style.position = "absolute";
        node.style.left = `${value.x}%`;
        node.style.top = `${value.y}%`;
        if (value.color) node.style.color = value.color;
        // A card's words stay body text: 20 px at least (connections
        // design 4.9), whatever scale the pack gives them, or none.
        const least = (nativeCardStates as readonly string[]).includes(name)
            ? 20
            : 0;
        if (value.font_scale || least)
            node.style.fontSize = `${Math.max(
                28 * (value.font_scale ?? 0),
                least,
            )}px`;
        return value;
    }
    // A slot right of the stage is beside it. Over a full-page stage, a card
    // slot in the right half is fitted to the right edge as well.
    function besideStage(value: Slot | undefined, card = false): value is Slot {
        if (!value || value.x >= 100 || value.y >= 100 || !layout) return false;
        if (!host.querySelector(".pack-stage")) return false;
        const right = host.querySelector(".pack-figure")
            ? layout.stage.anchor.x * 2
            : layout.stage.anchor.x + 25 * layout.stage.scale;
        return value.x >= (card ? Math.min(50, right) : right);
    }
    function placeFeedback(status?: Slot) {
        // The page keeps its live region immediately after the presentation.
        if (
            !(feedback instanceof HTMLElement) ||
            !feedback.matches('[role="status"]')
        )
            return;
        const { style } = feedback;
        if (!status) {
            style.position = style.inset = style.width = style.margin = "";
            style.transform = "";
            return;
        }
        const left = area.x + (status.x / 100) * area.width;
        const top = area.y + (status.y / 100) * area.height;
        const right = 100 - area.x - area.width;
        style.position = "fixed";
        style.inset = `${top}dvh calc(${right}vw + 12px) auto ${left}vw`;
        style.width = "auto";
        style.margin = "0";
        style.transform = "none";
    }
    // A clock or date the pack gives no slot sits in the bottom right corner
    // (owner 2026-11-21), clear of a face drawn left of centre (screen.css).
    for (const [node, name] of [
        [clock, "clock"],
        [date, "date"],
    ] as const)
        node.classList.toggle("pack-corner", !slot(node, name));
    clock.style.width = date.style.width = "max-content";
    // Time and date anchor at their slot x by their own text-align: centred
    // text centres its box on x, so both lines share one centre line.
    function anchor(node: HTMLElement, width: number) {
        if (node !== clock && node !== date) return 0;
        if (node.classList.contains("pack-corner")) return 0;
        const align = getComputedStyle(node).textAlign;
        if (align === "center") return width / 2;
        return align === "right" || align === "end" ? width : 0;
    }
    function clamp() {
        // In the corner the time stands on the date's line.
        if (clock.classList.contains("pack-corner"))
            clock.style.bottom = date.classList.contains("pack-corner")
                ? `calc(var(--corner-edge) + ${date.offsetHeight}px)`
                : "";
        for (const node of host.querySelectorAll<HTMLElement>(
            "[data-pack-slot]",
        )) {
            node.style.transform = "";
            const box = node.getBoundingClientRect();
            const bounds = host.getBoundingClientRect();
            const left = box.left - anchor(node, box.width);
            const x =
                left -
                box.left +
                Math.max(
                    Math.min(0, bounds.right - (left + box.width)),
                    bounds.left - left,
                );
            const y = Math.min(0, bounds.bottom - box.bottom);
            node.style.transform = `translate(${x}px, ${y}px)`;
        }
        // A card the clock or date would run into hides them both, as an
        // open surface does: the card is what the screen is for. They keep
        // their boxes (visibility), so this measures the same either way.
        const card = host.querySelector<HTMLElement>(
            ":scope > .details[data-pack-slot]",
        );
        const area = card?.getBoundingClientRect();
        host.classList.toggle(
            "pack-card-over-clock",
            !!area &&
                [clock, date].some((node) =>
                    meets(node.getBoundingClientRect(), area),
                ),
        );
        if (current === "connect_done") placeResult();
    }
    // How a sign-in ended is one line under the face. When that line would
    // cross the character (a figure that fills the page), it goes beside
    // her instead, on her status side, at the status slot's height.
    function placeResult() {
        const details = host.querySelector<HTMLElement>(":scope > .details");
        const node = host.querySelector<HTMLElement>(":scope > .pack-stage");
        const stage = (
            node?.querySelector(".pack-figure") ?? node
        )?.getBoundingClientRect();
        if (!details) return;
        details.classList.remove("pack-result-beside");
        details.style.left = details.style.right = "";
        details.style.top = details.style.textAlign = "";
        if (!drawn || !stage?.width || !stage.height) return;
        // The stage draws its frames contained and centred.
        const w = Math.min(stage.width, stage.height * drawn.aspect);
        const h = w / drawn.aspect;
        const x = stage.left + (stage.width - w) / 2;
        const y = stage.top + (stage.height - h) / 2;
        const figure = {
            left: x + drawn.left * w,
            top: y + drawn.top * h,
            right: x + drawn.right * w,
            bottom: y + drawn.bottom * h,
        };
        const words = document.createRange();
        words.selectNodeContents(details);
        if (![...words.getClientRects()].some((r) => meets(r, figure))) return;
        const bounds = host.getBoundingClientRect();
        const gap = 12;
        const rightSide = bounds.right - figure.right - 2 * gap;
        const leftSide = figure.left - bounds.left - 2 * gap;
        const status = layout?.slots.status;
        const right = status ? status.x >= 50 : rightSide >= leftSide;
        details.classList.add("pack-result-beside");
        // Without a status slot: under the gear's row.
        details.style.top = `${status?.y ?? 14}%`;
        if (right) {
            details.style.left = `${figure.right - bounds.left + gap}px`;
            details.style.right = `${gap}px`;
            details.style.textAlign = "left";
        } else {
            details.style.left = `${gap}px`;
            details.style.right = `${bounds.right - figure.left + gap}px`;
            details.style.textAlign = "right";
        }
    }
    clock.dataset.packSlot = date.dataset.packSlot = "";
    const observer = new ResizeObserver(clamp);
    observer.observe(host);
    function tick() {
        const now = new Date();
        clock.textContent = now.toLocaleTimeString([], {
            hour: "2-digit",
            minute: "2-digit",
        });
        date.textContent = now.toLocaleDateString();
        clamp();
    }
    tick();
    const timer = window.setInterval(tick, 1000);
    return {
        render(state: string) {
            current = state;
            const idle = ["ready", "connected"].includes(state);
            // Time and date stay put through every state.
            clock.hidden = date.hidden = false;
            const feedbackSlot = layout?.slots.status;
            placeFeedback(
                idle && besideStage(feedbackSlot) ? feedbackSlot : undefined,
            );
            // The page's own heading and card: never a heading or a box
            // inside an open A2UI surface.
            const heading = host.querySelector<HTMLElement>(":scope > h1");
            const details =
                host.querySelector<HTMLElement>(":scope > .details");
            if (heading) {
                const status = slot(heading, "status");
                heading.dataset.packSlot = "";
                if (besideStage(status, true)) {
                    fitSideSlot(heading, status);
                    heading.style.lineHeight = "1.4";
                }
            }
            if (
                details &&
                nativeCardStates.includes(state as NativeCardState)
            ) {
                const anchor = slot(details, state as NativeCardState);
                details.dataset.packSlot = "";
                // Native buttons stay with their prompt inside one scrollable card.
                const controls = host.querySelector<HTMLElement>(
                    ":scope > .controls, :scope > .details > .controls",
                );
                if (controls) details.append(controls);
                if (besideStage(anchor, true)) {
                    fitSideSlot(details, anchor);
                    fitSideCard(details, controls);
                }
            }
            observer.disconnect();
            observer.observe(host);
            for (const node of host.querySelectorAll<HTMLElement>(
                "[data-pack-slot]",
            ))
                observer.observe(node);
            clamp();
        },
        stage() {
            const node = host.querySelector<HTMLElement>(".pack-stage");
            if (!node || !layout) return;
            node.style.left = node.hasAttribute("data-scenic")
                ? "50%"
                : `${layout.stage.anchor.x}%`;
            node.style.top = `${layout.stage.anchor.y}%`;
            node.style.width = `${50 * layout.stage.scale}%`;
            node.style.height = `${50 * layout.stage.scale}%`;
            node.style.backgroundColor = layout.stage.background;
        },
        refresh: clamp,
        dispose() {
            observer.disconnect();
            clearInterval(timer);
            clock.remove();
            date.remove();
            placeFeedback();
            host.classList.remove("pack-card-over-clock");
            for (const key of ["x", "y", "width", "height"])
                host.style.removeProperty(`--pack-${key}`);
        },
    };
}
