// The look check of the connections design (section 4.9; rubric in
// docs/design/look-rubric.md), as numbers on a rendered page: what a person
// at arm's length would call broken. checkLook returns one Finding per
// problem, so a caller can fail on them or only report them.
//
//   overlap      text, a QR code or a card meets the face, the clock or the
//                captions strip's reserved rectangle (the bottom 120 px)
//   clipped      text cut by a box that neither scrolls nor ends in an
//                ellipsis
//   overflow     text running out of its own box
//   font-size    body text under 20 px, a label under 16 px
//   contrast     text under 4.5:1 against what is drawn behind it; a glyph
//                drawn as a control's icon (the gear) under 3:1
//   scroll-x     the page or a panel scrolls sideways
//   qr           a QR code without its 4-module quiet zone, with modules under
//                4 px, or with modules other than its URL's
import qrcode from "qrcode-generator";
import { faceBoxes } from "./harness.mjs";

/** The captions strip's reserved rectangle: the bottom 120 px of the page. */
export const CAPTION_BAND = 120;
const BODY_PX = 20;
const LABEL_PX = 16;
const CONTRAST = 4.5;
const ICON_CONTRAST = 3;
const QUIET = 4;
const MODULE_PX = 4;

/**
 * @typedef {{ check: string, target: string, detail: string }} Finding
 */

// The modules qrSvg draws for `url`: the page encodes text as UTF-8.
function modules(url) {
    const code = qrcode(0, "L");
    const bytes = qrcode.stringToBytes;
    qrcode.stringToBytes = (text) => Array.from(new TextEncoder().encode(text));
    try {
        code.addData(url);
        code.make();
    } finally {
        qrcode.stringToBytes = bytes;
    }
    const count = code.getModuleCount();
    const dark = [];
    for (let row = 0; row < count; row++)
        for (let col = 0; col < count; col++)
            if (code.isDark(row, col)) dark.push(`${col},${row}`);
    return { count, dark: dark.join(" ") };
}

/**
 * Check what the page shows now. `face`, `clock` and `captions` say which
 * fixed parts nothing may meet; `qr` is the URL a QR code on the page must
 * hold. Returns the findings, empty when the page looks right.
 *
 * @param {import("playwright").Page} page
 * @param {{ face?: boolean, clock?: boolean, captions?: boolean, qr?: string }} options
 * @returns {Promise<Finding[]>}
 */
export async function checkLook(
    page,
    { face = true, clock = true, captions = true, qr } = {},
) {
    // The face: the badge while a surface is open, else the bright pixels of
    // the shown frame (the stage itself covers the whole page).
    let faceBox = null;
    if (face) {
        const badge = await page.evaluate(() => {
            if (!document.querySelector(".surface-open")) return null;
            const stage = document.querySelector(".pack-stage");
            if (!stage || getComputedStyle(stage).visibility === "hidden")
                return null;
            const { x, y, width, height } = stage.getBoundingClientRect();
            return { x, y, width, height };
        });
        faceBox =
            badge ??
            ((await page.locator(".pack-stage video").count())
                ? (await faceBoxes(page)).face
                : null);
    }
    const expected = qr ? modules(qr) : null;
    return page.evaluate(
        ({ faceBox, clock, captions, expected, limits }) => {
            const findings = [];
            const report = (check, target, detail) =>
                findings.push({ check, target, detail });
            const W = innerWidth;
            const H = innerHeight;
            const band = captions
                ? { x: 0, y: H - limits.band, width: W, height: limits.band }
                : null;
            const meets = (a, b) =>
                a.x < b.x + b.width - 0.5 &&
                b.x < a.x + a.width - 0.5 &&
                a.y < b.y + b.height - 0.5 &&
                b.y < a.y + a.height - 0.5;
            const box = (rect) => ({
                x: rect.x ?? rect.left,
                y: rect.y ?? rect.top,
                width: rect.width,
                height: rect.height,
            });
            const shown = (node) => {
                if (!node.getClientRects().length) return false;
                for (let at = node; at; at = at.parentElement) {
                    const style = getComputedStyle(at);
                    if (
                        style.visibility === "hidden" ||
                        style.display === "none" ||
                        Number(style.opacity) === 0
                    )
                        return false;
                }
                return true;
            };
            // Any CSS colour as sRGB bytes, by painting it.
            const canvas = new OffscreenCanvas(1, 1);
            const paint = canvas.getContext("2d", {
                willReadFrequently: true,
            });
            const rgba = (colour) => {
                paint.clearRect(0, 0, 1, 1);
                paint.fillStyle = "#000";
                paint.fillStyle = colour;
                paint.fillRect(0, 0, 1, 1);
                const [r, g, b, a] = paint.getImageData(0, 0, 1, 1).data;
                // Painting premultiplies; undo it for the colour's own value.
                const alpha = a / 255;
                return alpha
                    ? [r / alpha, g / alpha, b / alpha, alpha]
                    : [0, 0, 0, 0];
            };
            const over = (top, under) => {
                const a = top[3];
                return [0, 1, 2]
                    .map((c) => top[c] * a + under[c] * (1 - a))
                    .concat(1);
            };
            const luminance = ([r, g, b]) => {
                const lin = (v) => {
                    const c = v / 255;
                    return c <= 0.04045
                        ? c / 12.92
                        : ((c + 0.055) / 1.055) ** 2.4;
                };
                return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
            };
            // What is drawn behind `node`: its ancestors' backgrounds, from
            // the stage's colour (or black) up.
            const stage = document.querySelector(".pack-stage");
            const floor = stage
                ? over(
                      rgba(getComputedStyle(stage).backgroundColor),
                      [0, 0, 0, 1],
                  )
                : [0, 0, 0, 1];
            const backdrop = (node) => {
                const layers = [];
                for (let at = node; at; at = at.parentElement) {
                    const colour = rgba(getComputedStyle(at).backgroundColor);
                    if (colour[3] > 0) layers.push(colour);
                    if (colour[3] >= 1) break;
                }
                let colour = layers.at(-1)?.[3] >= 1 ? layers.pop() : floor;
                while (layers.length) colour = over(layers.pop(), colour);
                return colour;
            };
            const opacity = (node) => {
                let value = 1;
                for (let at = node; at; at = at.parentElement)
                    value *= Number(getComputedStyle(at).opacity);
                return value;
            };
            const clips = (style) =>
                style.overflowX !== "visible" || style.overflowY !== "visible";
            const scrolls = (value) => value === "auto" || value === "scroll";
            // The padding box: where a clipping box shows its content.
            const inner = (node) => {
                const rect = node.getBoundingClientRect();
                return {
                    x: rect.left + node.clientLeft,
                    y: rect.top + node.clientTop,
                    width: node.clientWidth,
                    height: node.clientHeight,
                };
            };
            const chrome = (node) =>
                node.closest(
                    ".pack-clock, .pack-date, .home-clock, .corner-control, .caption-strip",
                );
            const label = (node) =>
                node.closest(".a2ui-text-caption, .pack-date, rt");
            const name = (text) =>
                text.length > 40 ? `${text.slice(0, 39)}…` : text;

            const fixed = [];
            if (faceBox) fixed.push(["face", faceBox]);
            if (clock)
                for (const node of document.querySelectorAll(
                    ".pack-clock, .pack-date, .home-clock",
                ))
                    if (shown(node))
                        fixed.push([
                            "clock",
                            box(node.getBoundingClientRect()),
                        ]);

            // Every text node on the page that is drawn.
            const walker = document.createTreeWalker(
                document.body,
                NodeFilter.SHOW_TEXT,
            );
            const seen = new Set();
            for (let text = walker.nextNode(); text; text = walker.nextNode()) {
                const words = text.textContent.trim();
                const node = text.parentElement;
                if (!words || !node || !shown(node)) continue;
                if (node.closest("script, style, .a2ui-icon, svg")) continue;
                const range = document.createRange();
                range.selectNodeContents(text);
                let rects = [...range.getClientRects()]
                    .map(box)
                    .filter((rect) => rect.width > 0 && rect.height > 0);
                if (!rects.length) continue;
                const target = name(words);
                // Clipping and overflow: walk the boxes around the text.
                let ellipsis = false;
                let lost = false;
                for (
                    let at = node;
                    at && at !== document.body;
                    at = at.parentElement
                ) {
                    const style = getComputedStyle(at);
                    if (style.display === "contents") continue;
                    const area = clips(style)
                        ? inner(at)
                        : box(at.getBoundingClientRect());
                    const right = rects.some(
                        (r) => r.x + r.width > area.x + area.width + 1,
                    );
                    const left = rects.some((r) => r.x < area.x - 1);
                    const down = rects.some(
                        (r) => r.y + r.height > area.y + area.height + 1,
                    );
                    const up = rects.some((r) => r.y < area.y - 1);
                    if (!clips(style)) {
                        // Only the text's own block holds it to its box.
                        if (
                            style.display !== "inline" &&
                            !ellipsis &&
                            (right || left) &&
                            !seen.has(at)
                        ) {
                            seen.add(at);
                            report(
                                "overflow",
                                target,
                                `runs out of its ${at.tagName.toLowerCase()}`,
                            );
                        }
                        continue;
                    }
                    const sideways = right || left;
                    if (
                        sideways &&
                        style.textOverflow === "ellipsis" &&
                        style.whiteSpace.startsWith("nowrap") === true
                    )
                        ellipsis = true;
                    else if (
                        sideways &&
                        (style.webkitLineClamp ?? "none") !== "none"
                    )
                        ellipsis = true;
                    else if (sideways && !scrolls(style.overflowX)) {
                        report("clipped", target, "cut at the side");
                        lost = true;
                    }
                    if ((up || down) && !scrolls(style.overflowY)) {
                        if ((style.webkitLineClamp ?? "none") === "none") {
                            report(
                                "clipped",
                                target,
                                "cut at the top or bottom",
                            );
                            lost = true;
                        }
                    }
                    // What a box clips (or scrolls away) is not drawn.
                    rects = rects
                        .map((r) => {
                            const x0 = Math.max(r.x, area.x);
                            const y0 = Math.max(r.y, area.y);
                            const x1 = Math.min(
                                r.x + r.width,
                                area.x + area.width,
                            );
                            const y1 = Math.min(
                                r.y + r.height,
                                area.y + area.height,
                            );
                            return {
                                x: x0,
                                y: y0,
                                width: x1 - x0,
                                height: y1 - y0,
                            };
                        })
                        .filter((r) => r.width > 0 && r.height > 0);
                    if (!rects.length) break;
                }
                if (!rects.length || lost) continue;
                // Size and contrast, once per element.
                if (!seen.has(node)) {
                    seen.add(node);
                    const style = getComputedStyle(node);
                    const size = parseFloat(style.fontSize);
                    const least = label(node) ? limits.label : limits.body;
                    if (size < least)
                        report(
                            "font-size",
                            target,
                            `${size} px, under ${least} px`,
                        );
                    const colour = rgba(style.color);
                    colour[3] *= opacity(node);
                    const behind = backdrop(node);
                    const [hi, lo] = [
                        luminance(over(colour, behind)),
                        luminance(behind),
                    ].sort((a, b) => b - a);
                    const ratio = (hi + 0.05) / (lo + 0.05);
                    const needed = node.closest(".corner-control")
                        ? limits.icon
                        : limits.contrast;
                    if (ratio < needed)
                        report("contrast", target, `${ratio.toFixed(2)}:1`);
                }
                // Overlaps with the fixed parts.
                if (!chrome(node))
                    for (const [part, area] of [
                        ...fixed,
                        ...(band ? [["captions", band]] : []),
                    ])
                        if (rects.some((r) => meets(r, area)))
                            report("overlap", target, `meets the ${part}`);
            }

            // Cards, the surface and QR codes keep clear of the face and clock.
            for (const selector of [
                ".pack-surface",
                ".screen-pack > .details",
                ".screen-pack > .controls",
                ".connect-qr svg",
                ".link-qr svg",
            ])
                for (const node of document.querySelectorAll(selector)) {
                    if (!shown(node)) continue;
                    const area = box(node.getBoundingClientRect());
                    const parts =
                        node.matches("svg") && band
                            ? [...fixed, ["captions", band]]
                            : fixed;
                    for (const [part, other] of parts)
                        if (meets(area, other))
                            report("overlap", selector, `meets the ${part}`);
                }

            // Nothing scrolls sideways.
            const root = document.scrollingElement;
            if (root.scrollWidth > root.clientWidth + 1)
                report("scroll-x", "page", `${root.scrollWidth} px wide`);
            for (const node of document.querySelectorAll("body *")) {
                const style = getComputedStyle(node);
                if (
                    scrolls(style.overflowX) &&
                    node.scrollWidth > node.clientWidth + 1 &&
                    shown(node)
                )
                    report(
                        "scroll-x",
                        node.className || node.tagName.toLowerCase(),
                        `${node.scrollWidth} px in ${node.clientWidth} px`,
                    );
            }

            // QR codes: quiet zone, module size and the modules themselves.
            for (const svg of document.querySelectorAll("svg[data-modules]")) {
                if (!shown(svg)) continue;
                const count = Number(svg.dataset.modules);
                const [x, y, w] = svg
                    .getAttribute("viewBox")
                    .split(/\s+/)
                    .map(Number);
                const quiet = Math.min(-x, -y, w - count + x);
                if (quiet < limits.quiet)
                    report("qr", "quiet zone", `${quiet} modules`);
                const px = svg.getBoundingClientRect().width / w;
                if (px < limits.module)
                    report("qr", "module", `${px.toFixed(2)} px`);
                const dark = [
                    ...(
                        svg.querySelector("path")?.getAttribute("d") ?? ""
                    ).matchAll(/M(\d+) (\d+)h1v1h-1z/g),
                ]
                    .map(([, col, row]) => `${col},${row}`)
                    .join(" ");
                if (!expected)
                    report("qr", "url", "a QR code shows with no URL to hold");
                else if (count !== expected.count || dark !== expected.dark)
                    report("qr", "url", "the modules are not the URL's");
            }
            return findings;
        },
        {
            faceBox,
            clock,
            captions,
            expected,
            limits: {
                band: CAPTION_BAND,
                body: BODY_PX,
                label: LABEL_PX,
                contrast: CONTRAST,
                icon: ICON_CONTRAST,
                quiet: QUIET,
                module: MODULE_PX,
            },
        },
    );
}

/** One line per finding, for a lane report or a failure message. */
export const describeFindings = (label, findings) =>
    findings.map(
        ({ check, target, detail }) =>
            `LOOK ${label} ${check}: "${target}" ${detail}`,
    );
