import type { UiState } from "../model";
import { decodePacks, packRequest, packUrl } from "../settings/packs-api";
import { decodeMouth } from "../decoder";
import { Player, stateName, type Character } from "./player";
import { Lips, lipsFollow, mouthStills, type MouthSet } from "./mouth";
import { mediaStage, type StageEvent } from "./media";
import { applyLayout, drawnBox, type Layout } from "./layout";
import { vrmStage } from "./vrm-stage";
import { scriptStage, type Definition } from "./script-stage";
import type { StreamEvents } from "../transport";

// `/_screen/stage` beside the paired actions URL, with the same pairing.
export function stageUrl(actions: string): string {
    const url = new URL(actions);
    url.pathname = "/_screen/stage";
    return url.href;
}

interface Manifest {
    format: 1;
    // `vrm`: the character is a live VRM model (ADR 0054), not clips.
    // `script`: its `character.json`, whose trusted script draws it.
    character?: Character & { mouth?: MouthSet; vrm?: string; script?: string };
    layout?: Layout;
}

// A script character's `character.json`; the server checked it and its files.
async function readDefinition(
    url: string,
    signal: AbortSignal,
): Promise<Definition> {
    const response = await fetch(url, {
        signal,
        cache: "no-store",
        credentials: "omit",
        referrerPolicy: "no-referrer",
    });
    if (response.status !== 200) throw new Error("Pack unavailable");
    const definition = (await response.json()) as Definition;
    if (
        definition.format !== 1 ||
        definition.kind !== "script" ||
        typeof definition.entry !== "string" ||
        typeof definition.states?.idle !== "string"
    )
        throw new Error("Invalid character");
    return definition;
}

export function mountPacks(
    host: HTMLElement,
    actions: string,
    stream: StreamEvents,
    redraw: () => void,
) {
    let stopped = false;
    let pending: AbortController | undefined;
    let cleanup: (() => void) | undefined;
    let player: Player | undefined;
    // A character the page animates: it takes every frame and the voice.
    let character:
        | ReturnType<typeof vrmStage>
        | ReturnType<typeof scriptStage>
        | undefined;
    let lips: Lips | undefined;
    let layout: ReturnType<typeof applyLayout> | undefined;
    let state: UiState = { state: "ready", message: "" };
    let revision = -1;
    let refreshNeeded = false;
    let openedOnce = false;
    // What the stage shows reaches the bridge's trace as `screen.stage`;
    // a report the same as the last one is not sent again.
    const stage = stageUrl(actions);
    let reported = "";
    function report(event: StageEvent): void {
        const body = JSON.stringify({
            ...event,
            frame: state.state,
            showing: player?.showing ?? "",
        });
        if (body === reported) return;
        reported = body;
        void fetch(stage, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body,
            credentials: "omit",
            referrerPolicy: "no-referrer",
        }).catch(() => {});
    }
    function clear() {
        const changed = host.classList.contains("screen-pack");
        cleanup?.();
        cleanup = undefined;
        player = undefined;
        character = undefined;
        lips?.stop();
        lips = undefined;
        layout = undefined;
        host.classList.remove("screen-pack");
        return changed;
    }
    async function reload() {
        pending?.abort();
        // Settings owns the visible surface and its foreground reads. Coalesce
        // named changes until Back exposes the presentation, rather than race
        // its selection receipt/catalog or preload media behind the panel.
        if (host.hidden) {
            refreshNeeded = true;
            return;
        }
        refreshNeeded = false;
        const controller = new AbortController();
        pending = controller;
        try {
            const catalog = decodePacks(
                await packRequest(actions, "", controller.signal),
                actions,
            );
            if (controller.signal.aborted || stopped) return;
            revision = catalog.revision;
            if (!catalog.active) {
                if (clear()) redraw();
                return;
            }
            const base = packUrl(actions, `/${catalog.active}/`);
            const asset = (file: string) => {
                if (
                    !/^[a-zA-Z0-9_./-]+$/.test(file) ||
                    file.startsWith("/") ||
                    file.split("/").some((p) => !p || p === "." || p === "..")
                )
                    throw new Error("Invalid pack file");
                const url = new URL(base);
                url.pathname += file;
                // Bypass cached bytes on hot edits; the server still revalidates.
                url.searchParams.set("revision", `${catalog.revision}`);
                return url.href;
            };
            const response = await fetch(asset("pack.json"), {
                signal: controller.signal,
                cache: "no-store",
                credentials: "omit",
                referrerPolicy: "no-referrer",
            });
            if (response.status !== 200) throw new Error("Pack unavailable");
            // The authenticated server validates the entire manifest and its files
            // on every read. Never fetch destinations supplied by catalog data.
            const manifest = (await response.json()) as Manifest;
            if (
                manifest.format !== 1 ||
                (!manifest.layout && !manifest.character)
            )
                throw new Error("Invalid pack");
            // Keep the prior presentation until the replacement neutral image
            // has decoded. Its loaded pixels remain underneath both videos.
            let still: HTMLImageElement | undefined;
            if (manifest.character) {
                still = document.createElement("img");
                still.referrerPolicy = "no-referrer";
                still.src = asset(manifest.character.rest);
                await still.decode();
            }
            const script = manifest.character?.script;
            const definition = script
                ? await readDefinition(asset(script), controller.signal)
                : undefined;
            // A mouth set that cannot be drawn leaves the speaking clip.
            const mouth =
                manifest.character?.mouth && !manifest.character.vrm
                    ? await mouthStills(manifest.character.mouth, asset).catch(
                          () => undefined,
                      )
                    : undefined;
            if (controller.signal.aborted || stopped) return;
            clear();
            host.classList.add("screen-pack");
            layout = applyLayout(
                host,
                manifest.layout,
                still && drawnBox(still),
            );
            const ownedLayout = layout;
            const css = document.createElement("link");
            css.rel = "stylesheet";
            css.referrerPolicy = "no-referrer";
            if (manifest.layout?.css) {
                css.onload = () => ownedLayout.refresh();
                css.href = asset(manifest.layout.css);
                // Not in the host: every frame re-inserts the host's children,
                // and a re-inserted link drops its sheet until fetched again.
                document.head.append(css);
            }
            let media: ReturnType<typeof mediaStage> | undefined;
            let vrm: ReturnType<typeof vrmStage> | undefined;
            let drawn: ReturnType<typeof scriptStage> | undefined;
            cleanup = () => {
                media?.dispose();
                vrm?.dispose();
                drawn?.dispose();
                ownedLayout.dispose();
                css.remove();
            };
            if (definition && still) {
                drawn = character = scriptStage(
                    host,
                    still,
                    definition,
                    asset,
                    report,
                );
                const owned = drawn;
                // The voice opens the mouth as far as each shape does.
                lips = new Lips(
                    () => true,
                    (shape) => owned.mouth(shape),
                );
                layout.stage();
            } else if (manifest.character?.vrm && still) {
                vrm = character = vrmStage(
                    host,
                    still,
                    asset(manifest.character.vrm),
                    actions,
                    report,
                    manifest.layout,
                );
                const owned = vrm;
                // Lip sync drives the model's visemes; every shape is drawn.
                lips = new Lips(
                    () => true,
                    (shape) => owned.mouth(shape),
                );
                layout.stage();
            } else if (manifest.character && still) {
                media = mediaStage(
                    host,
                    still,
                    asset,
                    (ticket) => player?.ended(ticket),
                    () => {
                        clear();
                        redraw();
                    },
                    () => {
                        lips?.revealed(player?.showing ?? "");
                        // The page lays a side card beside the face it shows.
                        host.dispatchEvent(new Event("pack-revealed"));
                    },
                    report,
                );
                const ownedMedia = media;
                player = new Player(manifest.character, (value) =>
                    ownedMedia.show(value),
                );
                const stage = host.querySelector<HTMLElement>(".pack-stage");
                if (mouth && stage) {
                    mouth.attach(stage);
                    lips = new Lips(mouth.has, mouth.show);
                }
                layout.stage();
            }
            redraw();
        } catch {
            if (!controller.signal.aborted && !stopped) {
                if (clear()) redraw();
            }
        } finally {
            if (pending === controller) pending = undefined;
        }
    }
    const changed = (event: MessageEvent) => {
        try {
            const data = JSON.parse(event.data);
            if (
                data.version === 1 &&
                Number.isSafeInteger(data.revision) &&
                data.revision > revision
            )
                void reload();
        } catch {
            /* A malformed named event never mutates the ordinary frame. */
        }
    };
    const mouthed = (event: MessageEvent) => {
        try {
            lips?.receive(decodeMouth(event.data));
        } catch {
            /* A malformed batch moves nothing. */
        }
    };
    const opened = () => {
        if (!openedOnce) {
            openedOnce = true;
            // Mount already starts this read. Cancelling and replacing it on
            // the first SSE open races its still-running bounded disk scan.
            if (pending && !pending.signal.aborted) return;
        }
        void reload();
    };
    const visibility = new MutationObserver(() => {
        if (!host.hidden && refreshNeeded) void reload();
    });
    visibility.observe(host, { attributes: true, attributeFilter: ["hidden"] });
    stream.addEventListener("screen-pack-reload", changed as EventListener);
    stream.addEventListener("mouth", mouthed as EventListener);
    stream.addEventListener("open", opened);
    void reload();
    return {
        update(next: UiState): boolean {
            state = next;
            layout?.render(state.state);
            const reduced = matchMedia(
                "(prefers-reduced-motion: reduce)",
            ).matches;
            // An emote the pack lacks leaves its face on the stage as it was.
            const handled =
                character?.update(state) ??
                player?.update(state, reduced) ??
                false;
            lips?.state(
                reduced ? "" : lipsFollow(stateName(state), !!character),
            );
            return handled;
        },
        dispose() {
            stopped = true;
            pending?.abort();
            clear();
            visibility.disconnect();
            stream.removeEventListener(
                "screen-pack-reload",
                changed as EventListener,
            );
            stream.removeEventListener("mouth", mouthed as EventListener);
            stream.removeEventListener("open", opened);
        },
    };
}
