// The pack page the pack and A2UI tests open, and its stub pack.
import { pageFor, emit } from "../browser.mjs";
import { frame } from "../fixtures.mjs";

export const clip = (name) => ({
    webm: `${name}.webm`,
    mp4: `${name}.mp4`,
    mode: "loop",
});
export const character = {
    rest: "rest.png",
    states: Object.fromEntries(
        ["idle", "listening", "thinking", "speaking", "error", "approval"].map(
            (name) => [name, { clip: clip(name) }],
        ),
    ),
    emotes: { wave: clip("wave") },
};
const layout = {
    safe_area: { x: 10, y: 10, width: 80, height: 80 },
    slots: {
        clock: { x: 5, y: 5 },
        date: { x: 5, y: 12 },
        link_code: { x: 20, y: 25 },
        status: { x: 0, y: 0 },
        approval: { x: 95, y: 95 },
        error: { x: 0, y: 10 },
    },
    stage: { anchor: { x: 50, y: 50 }, scale: 1, background: "#101827" },
};
export const manifest = {
    format: 1,
    name: "sample",
    version: "1.0.0",
    character,
    layout,
};

// `before` runs once the harness is in place, before the page script.
export async function packPage(t, pack = manifest, vp9 = true, before) {
    return pageFor(
        t,
        "?events=%2Fevents%3Ftoken%3Dsynthetic-screen-pair&actions=%2Factions%3Ftoken%3Dsynthetic-screen-pair",
        false,
        async (page) => {
            await page.evaluate(
                ({ pack, vp9 }) => {
                    const marker = document.createElement("meta");
                    marker.name = "echo-packs";
                    marker.content = "v1";
                    document.head.append(marker);
                    window.EventSource = class extends EventTarget {
                        constructor(url) {
                            super();
                            this.url = url;
                            window.streams.push(this);
                        }
                        close() {}
                    };
                    window.packData = pack;
                    window.packRevision = 0;
                    window.packActive = "sample@1.0.0";
                    window.packStatus = 200;
                    window.packRequests = [];
                    // Clip bytes are fetched ahead. Unless a test serves
                    // them, each clip keeps loading from its own URL.
                    window.clipRequests = [];
                    // What the stage reports for the bridge's trace.
                    window.stageReports = [];
                    // A VRM pack: its model, and the emotes it fetches.
                    window.emoteRequests = [];
                    // The model's own images decode from blob URLs, which
                    // this opaque-origin page cannot fetch: answer them here.
                    const blobs = new Map();
                    const objectUrl = URL.createObjectURL.bind(URL);
                    URL.createObjectURL = (blob) => {
                        const url = objectUrl(blob);
                        blobs.set(url, blob);
                        return url;
                    };
                    window.fetch = async (url, options) => {
                        if (blobs.has(url)) return new Response(blobs.get(url));
                        if (/.vrm?/.test(url))
                            return window.modelBytes
                                ? {
                                      status: 200,
                                      arrayBuffer: async () =>
                                          new Uint8Array(window.modelBytes)
                                              .buffer,
                                  }
                                : { status: 404 };
                        if (url.includes("/emotes/v1/")) {
                            window.emoteRequests.push(url);
                            const name = new URL(url).pathname
                                .split("/")
                                .at(-1);
                            const body = window.emoteDefinitions?.[name];
                            return body
                                ? { status: 200, json: async () => body }
                                : { status: 404 };
                        }
                        if (url.includes("/_screen/stage")) {
                            window.stageReports.push({
                                url,
                                body: JSON.parse(options.body),
                            });
                            return { status: 204 };
                        }
                        if (/\.(webm|mp4)\?/.test(url)) {
                            window.clipRequests.push(
                                new URL(url).pathname.split("/").at(-1),
                            );
                            return window.serveClips
                                ? { status: 200, blob: async () => new Blob() }
                                : { status: 404 };
                        }
                        // A script character's definition.
                        if (url.includes("character.json?"))
                            return window.characterDefinition
                                ? {
                                      status: 200,
                                      json: async () =>
                                          window.characterDefinition,
                                  }
                                : { status: 404 };
                        window.packRequests.push({
                            url,
                            cache: options.cache,
                            signal: options.signal,
                        });
                        if (url.includes("pack.json"))
                            return {
                                status: window.packStatus,
                                json: async () => window.packData,
                            };
                        return {
                            status: 200,
                            json: async () => ({
                                version: 1,
                                revision: window.packRevision,
                                active: window.packActive,
                                warning: null,
                                installed: [
                                    {
                                        id: "sample@1.0.0",
                                        name: "sample",
                                        version: "1.0.0",
                                        rest_url:
                                            "/screen-packs/v1/sample@1.0.0/rest.png",
                                    },
                                ],
                                jobs: [],
                            }),
                        };
                    };
                    // Media readiness/first-frame events are controlled here. Actual
                    // generated codec decode belongs to the generated-template witness.
                    Object.defineProperty(HTMLImageElement.prototype, "src", {
                        set(value) {
                            this.dataset.src = value;
                        },
                        get() {
                            return this.dataset.src;
                        },
                    });
                    HTMLImageElement.prototype.decode = () =>
                        window.pauseDecode
                            ? new Promise((resolve) => {
                                  window.finishDecode = resolve;
                              })
                            : Promise.resolve();
                    Object.defineProperty(HTMLMediaElement.prototype, "src", {
                        set(value) {
                            this.dataset.src = value;
                        },
                        get() {
                            return this.dataset.src;
                        },
                    });
                    // A clip has no length unless a test gives it one, and
                    // stands where it was last put.
                    Object.defineProperty(
                        HTMLMediaElement.prototype,
                        "duration",
                        { get: () => window.clipDuration ?? NaN },
                    );
                    Object.defineProperty(
                        HTMLMediaElement.prototype,
                        "currentTime",
                        {
                            get() {
                                return this.position ?? 0;
                            },
                            set(value) {
                                this.position = value;
                            },
                        },
                    );
                    HTMLMediaElement.prototype.canPlayType = () =>
                        vp9 ? "probably" : "";
                    HTMLMediaElement.prototype.load = function () {};
                    HTMLMediaElement.prototype.pause = function () {};
                    HTMLMediaElement.prototype.play = function () {
                        return window.rejectPlay
                            ? Promise.reject(new Error("controlled"))
                            : Promise.resolve();
                    };
                    // `firstFrame` presents the next frame to every callback
                    // waiting for it, as a browser does.
                    HTMLVideoElement.prototype.requestVideoFrameCallback =
                        function (callback) {
                            this.frameCallbacks = [
                                ...(this.frameCallbacks ?? []),
                                callback,
                            ];
                            this.firstFrame = () => {
                                const due = this.frameCallbacks;
                                this.frameCallbacks = [];
                                for (const run of due) run();
                            };
                            return this.frameCallbacks.length;
                        };
                    HTMLVideoElement.prototype.cancelVideoFrameCallback =
                        function () {
                            this.frameCallbacks = [];
                            this.firstFrame = undefined;
                        };
                },
                { pack, vp9 },
            );
            await before?.(page);
        },
    );
}
export const send = (page, seq, state) =>
    emit(page, frame(seq, JSON.stringify(state)));
export const loaded = (page) =>
    page.evaluate(() => {
        const video = [...document.querySelectorAll("video")].find(
            (v) => v.hidden && v.dataset.src,
        );
        video.dispatchEvent(new Event("loadeddata"));
        video.firstFrame?.();
        video.dispatchEvent(new Event("seeked"));
    });
export const end = (page) =>
    page.evaluate(() =>
        document
            .querySelector("video:not([hidden]):not([data-leaving])")
            .dispatchEvent(new Event("ended")),
    );
export const hiddenSource = (page) =>
    page.evaluate(() =>
        new URL(
            [...document.querySelectorAll("video")].find(
                (v) => v.hidden && v.dataset.src,
            ).dataset.src,
        ).pathname
            .split("/")
            .at(-1),
    );
export const visible = (page) =>
    page
        .locator("video:not([hidden]):not([data-leaving])")
        .evaluate((node) => new URL(node.src).pathname.split("/").at(-1));
