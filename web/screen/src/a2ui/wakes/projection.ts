import { render } from "lit";
import { repeat } from "lit/directives/repeat.js";
import { countdown } from "./timer";
import { VERSION, type Body } from "../wire";

interface Tile {
    id: string;
    label: string;
    endsAtMs: number;
}

interface Projection {
    surface: string;
    tiles: Tile[];
}

export const timerOnly = (id: string) => id.startsWith("echo-wake-surface-");

/** Consume the bridge's complete Timer list. Keep the original A2UI tree and
 * its input and media state on screen while entries change. */
export function takeTimers(message: Body): Projection | undefined {
    const body = (message.createSurface ?? message.updateComponents) as
        { surfaceId: string; components?: Body[] } | undefined;
    const list = body?.components;
    if (!body || !Array.isArray(list)) return;
    if (!list.some((part) => part?.id === "echo-wake-list")) return;
    const projected = (part: Body) => String(part?.id).startsWith("echo-wake-");
    const tiles = list.filter(
        (part): part is Body & Tile =>
            projected(part) &&
            part.component === "Timer" &&
            typeof part.id === "string" &&
            typeof part.label === "string" &&
            typeof part.endsAtMs === "number",
    );
    const agentComponents = list.filter((part) => !projected(part));
    if (agentComponents.length) body.components = agentComponents;
    else delete body.components;
    return { surface: body.surfaceId, tiles };
}

export function showTimers(
    node: HTMLElement,
    { surface, tiles }: Projection,
    post: (message: Body) => void,
): void {
    let list = node.querySelector<HTMLElement>(":scope > .echo-wake-tiles");
    if (!list && tiles.length) {
        list = document.createElement("div");
        list.className = "echo-wake-tiles";
        node.prepend(list);
    }
    if (!list) return;
    const focus = document.activeElement;
    render(
        repeat(
            tiles,
            (tile) => tile.id,
            (tile) =>
                countdown({
                    ...tile,
                    actionLabel: /^echo-wake-\d+-park-/.test(tile.id)
                        ? "Cancel"
                        : "Stop",
                    action: () =>
                        post({
                            version: VERSION,
                            action: {
                                name: "echo.stopWake",
                                surfaceId: surface,
                                sourceComponentId: tile.id,
                                timestamp: new Date().toISOString(),
                                context: {},
                            },
                        }),
                }),
        ),
        list,
    );
    if (!tiles.length) list.remove();
    if (focus && !focus.isConnected)
        (
            node.querySelector<HTMLElement>(".echo-wake-tiles button") ??
            node.querySelector<HTMLElement>(".surface-close")
        )?.focus();
}
