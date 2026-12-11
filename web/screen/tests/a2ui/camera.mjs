// CameraStream (our catalog): a camera's live view through the screen
// server's /camera-stream routes, on the pack page with a paused clock;
// RTCPeerConnection and the routes are fakes, so every wait is page time.
import { test } from "node:test";
import assert from "node:assert/strict";
import { a2ui, create, open, picture, until } from "./fixture.mjs";

const ENDPOINT = "me/ep/AAAAAAAAAAAAAAAAAAAAAA";
const TOKEN = "synthetic-screen-pair";
// The bridge's config lists none; whatever it lists goes to the peer as is.
const STUN = { urls: ["stun:stun.example.org:3478"] };

/** The pack page with fake camera routes and a fake RTCPeerConnection.
 *  `auto` gathers every offer at once and connects every answered peer. */
async function camera(t, auto = false) {
    const page = await open(t);
    await page.evaluate(
        ({ auto, STUN }) => {
            const camera = {
                requests: [],
                frames: [],
                answers: [],
                frameStatus: 204,
                auto,
            };
            window.camera = camera;
            let sessions = 0;
            const reply = ({ status, body }) => ({
                status,
                ok: status >= 200 && status < 300,
                json: async () => body,
            });
            const base = window.fetch;
            window.fetch = async (url, options = {}) => {
                const at = new URL(url);
                if (!at.pathname.startsWith("/camera-stream/"))
                    return base(url, options);
                const blob = options.body instanceof Blob;
                camera.requests.push({
                    path: at.pathname,
                    query: Object.fromEntries(at.searchParams),
                    method: options.method ?? "GET",
                    type: options.headers?.["Content-Type"],
                    body: blob ? undefined : options.body,
                    keepalive: options.keepalive,
                });
                const path = at.pathname;
                if (path === "/camera-stream/config")
                    return reply({ status: 200, body: { iceServers: [STUN] } });
                if (path === "/camera-stream/session")
                    return reply(
                        camera.answers.shift() ?? {
                            status: 200,
                            body: {
                                session: `s${++sessions}`,
                                sdp: "v=0 answer",
                            },
                        },
                    );
                if (path.endsWith("/frame")) {
                    camera.frames.push(options.body);
                    return reply({ status: camera.frameStatus });
                }
                return reply({ status: 204 });
            };
            window.peers = [];
            window.RTCPeerConnection = class extends EventTarget {
                constructor(config) {
                    super();
                    this.config = config;
                    this.transceivers = [];
                    this.iceGatheringState = "new";
                    this.connectionState = "new";
                    this.localDescription = null;
                    window.peers.push(this);
                }
                addTransceiver(kind, init) {
                    this.transceivers.push([kind, init.direction]);
                }
                async createOffer() {
                    return { type: "offer", sdp: "v=0 offer" };
                }
                async setLocalDescription(offer) {
                    this.localDescription = { ...offer };
                    this.iceGatheringState = "gathering";
                    if (camera.auto) this.gather();
                }
                gather() {
                    this.localDescription.sdp += "\r\na=candidate:1";
                    this.iceGatheringState = "complete";
                    this.dispatchEvent(new Event("icegatheringstatechange"));
                }
                async setRemoteDescription(answer) {
                    this.remoteDescription = { ...answer };
                    if (camera.auto) queueMicrotask(() => this.connect());
                }
                state(next) {
                    this.connectionState = next;
                    this.dispatchEvent(new Event("connectionstatechange"));
                }
                connect() {
                    const canvas = document.createElement("canvas");
                    const track = canvas.captureStream().getVideoTracks()[0];
                    const event = new Event("track");
                    event.track = track;
                    event.streams = [new MediaStream([track])];
                    window.lastStream = event.streams[0];
                    this.dispatchEvent(event);
                    this.state("connected");
                }
                fail() {
                    this.state("failed");
                }
                close() {
                    this.closed = true;
                }
            };
        },
        { auto, STUN },
    );
    return page;
}

const show = (page, surfaceId, label = "Front door") =>
    a2ui(
        page,
        create(surfaceId, [
            {
                id: "root",
                component: "CameraStream",
                endpoint: ENDPOINT,
                label,
            },
        ]),
    );
const requests = (page, suffix) =>
    page.evaluate(
        (suffix) =>
            window.camera.requests.filter((r) => r.path.endsWith(suffix)),
        suffix,
    );
const line = (page) =>
    page.evaluate(() =>
        document.querySelector(".echo-camera-state")?.textContent.trim(),
    );
const peer = (page, index, method) =>
    page.evaluate(
        ([index, method]) => window.peers.at(index)[method](),
        [index, method],
    );
const ends = async (page) =>
    (await requests(page, "/end")).map((r) => [
        r.path.split("/")[3],
        JSON.parse(r.body).reason,
    ]);
const lineIs = (page, text) =>
    until(
        page,
        (text) =>
            document.querySelector(".echo-camera-state")?.textContent.trim() ===
            text,
        text,
    );
/** The page hidden (true) or seen again (false). */
const hide = (page, hidden) =>
    page.evaluate((hidden) => {
        Object.defineProperty(document, "hidden", {
            get: () => hidden,
            configurable: true,
        });
        document.dispatchEvent(new Event("visibilitychange"));
    }, hidden);
/** A 1280x720 picture in every video, as a live camera gives. */
const sized = (page) =>
    page.evaluate(() => {
        const proto = HTMLVideoElement.prototype;
        Object.defineProperty(proto, "videoWidth", { get: () => 1280 });
        Object.defineProperty(proto, "videoHeight", { get: () => 720 });
    });

test("camera_stream_offer_waits_for_ice_then_posts", async (t) => {
    const page = await camera(t);
    await show(page, "cam");
    await until(page, () => window.peers[0]?.localDescription);
    assert.deepEqual(await requests(page, "/config"), [
        {
            path: "/camera-stream/config",
            query: { token: TOKEN, surface: "cam", component: "root" },
            method: "GET",
            type: undefined,
            body: undefined,
            keepalive: undefined,
        },
    ]);
    const made = await page.evaluate(() => ({
        config: window.peers[0].config,
        transceivers: window.peers[0].transceivers,
    }));
    assert.deepEqual(made, {
        config: { iceServers: [STUN] },
        transceivers: [["video", "recvonly"]],
    });
    assert.equal(await line(page), "Connecting...");
    // No offer leaves before its candidates are in.
    await page.clock.runFor(1900);
    assert.equal((await requests(page, "/session")).length, 0);
    await peer(page, 0, "gather");
    await until(page, () =>
        window.camera.requests.some((r) => r.path.endsWith("/session")),
    );
    const [posted] = await requests(page, "/session");
    assert.deepEqual(
        [posted.method, posted.type, posted.query],
        ["POST", "application/json", { token: TOKEN }],
    );
    assert.deepEqual(JSON.parse(posted.body), {
        surface: "cam",
        component: "root",
        sdp: "v=0 offer\r\na=candidate:1",
    });
    // Gathering that never completes: the offer goes after 2 s as it is.
    await show(page, "cam2");
    await until(page, () => window.peers[1]?.localDescription);
    await page.clock.runFor(1999);
    assert.equal((await requests(page, "/session")).length, 1);
    await page.clock.runFor(1);
    await until(
        page,
        () =>
            window.camera.requests.filter((r) => r.path.endsWith("/session"))
                .length === 2,
    );
    const late = (await requests(page, "/session"))[1];
    assert.deepEqual(JSON.parse(late.body), {
        surface: "cam2",
        component: "root",
        sdp: "v=0 offer",
    });
});

test("camera_stream_sets_answer_and_goes_live", async (t) => {
    const page = await camera(t);
    await page.evaluate(() => (window.camera.auto = true));
    await page.evaluate(() => {
        // Gather at once, but connect only when the test says.
        window.RTCPeerConnection.prototype.setRemoteDescription =
            async function (answer) {
                this.remoteDescription = { ...answer };
            };
    });
    await show(page, "cam");
    await until(page, () => window.peers[0]?.remoteDescription);
    assert.deepEqual(
        await page.evaluate(() => window.peers[0].remoteDescription),
        { type: "answer", sdp: "v=0 answer" },
    );
    assert.equal(await line(page), "Connecting...");
    await peer(page, 0, "connect");
    await lineIs(page, "Live");
    const video = await page.evaluate(() => {
        const node = document.querySelector("echo-camera-stream video");
        return {
            attached: node.srcObject === window.lastStream,
            muted: node.muted,
            autoplay: node.autoplay,
            inline: node.playsInline,
            label: document.querySelector(".echo-camera-label").textContent,
            phase: document.querySelector(".echo-camera").dataset.phase,
        };
    });
    assert.deepEqual(video, {
        attached: true,
        muted: true,
        autoplay: true,
        inline: true,
        label: "Front door",
        phase: "live",
    });
    assert.deepEqual(await ends(page), []);
});

test("camera_stream_posts_frames_every_2s_while_live", async (t) => {
    const page = await camera(t);
    await sized(page);
    await page.evaluate(() => (window.camera.auto = true));
    await page.evaluate(() => {
        window.RTCPeerConnection.prototype.setRemoteDescription =
            async function (answer) {
                this.remoteDescription = { ...answer };
            };
    });
    await show(page, "cam");
    await until(page, () => window.peers[0]?.remoteDescription);
    // Nothing before Live.
    await page.clock.runFor(4000);
    assert.equal((await requests(page, "/frame")).length, 0);
    await peer(page, 0, "connect");
    await lineIs(page, "Live");
    const frames = () => page.evaluate(() => window.camera.frames.length);
    const count = (n) =>
        until(page, (n) => window.camera.frames.length === n, n);
    await page.clock.runFor(1999);
    assert.equal(await frames(), 0);
    await page.clock.runFor(1);
    await count(1);
    const [first] = await requests(page, "/frame");
    assert.deepEqual(
        [first.path, first.method, first.type, first.query],
        [
            "/camera-stream/session/s1/frame",
            "POST",
            "image/jpeg",
            { token: TOKEN },
        ],
    );
    const picture = await page.evaluate(async () => {
        const jpeg = window.camera.frames[0];
        const bitmap = await createImageBitmap(jpeg);
        return [jpeg.type, bitmap.width, bitmap.height];
    });
    assert.deepEqual(picture, ["image/jpeg", 640, 360]);
    await page.clock.runFor(2000);
    await count(2);
    // A hidden page posts nothing; shown again, it goes on.
    await hide(page, true);
    await page.clock.runFor(6000);
    assert.equal(await frames(), 2);
    await hide(page, false);
    await page.clock.runFor(1999);
    assert.equal(await frames(), 2);
    await page.clock.runFor(1);
    await count(3);
    // A view that is no longer live posts nothing.
    await peer(page, 0, "fail");
    await lineIs(page, "Reconnecting...");
    await page.clock.runFor(10000);
    assert.equal(await frames(), 3);
});

test("camera_stream_reconnects_then_gives_up", async (t) => {
    const page = await camera(t);
    await page.evaluate(() => (window.camera.auto = true));
    const sessions = async () => (await requests(page, "/session")).length;
    const sessionsAre = (n) =>
        until(
            page,
            (n) =>
                window.camera.requests.filter((r) =>
                    r.path.endsWith("/session"),
                ).length === n,
            n,
        );
    const refuse = (n) =>
        page.evaluate((n) => {
            for (let i = 0; i < n; i++)
                window.camera.answers.push({
                    status: 502,
                    body: { error: "refused" },
                });
        }, n);
    // Retries after 1, 2 and 4 s; past the last, it stops.
    async function retries(from) {
        let tries = from;
        for (const wait of [1000, 2000, 4000]) {
            await page.clock.runFor(wait - 1);
            assert.equal(await sessions(), tries);
            await page.clock.runFor(1);
            await sessionsAre(++tries);
        }
    }
    // No video ever: the camera could not be reached.
    await refuse(4);
    await show(page, "cam");
    await sessionsAre(1);
    await lineIs(page, "Connecting...");
    await retries(1);
    await lineIs(page, "Couldn't connect to the camera");
    await page.clock.fastForward(60000);
    assert.equal(await sessions(), 4);

    // A live view drops: reconnected after 1 s, and video resets the count.
    await show(page, "cam2");
    await lineIs(page, "Live");
    await sessionsAre(5);
    await peer(page, -1, "fail");
    await lineIs(page, "Reconnecting...");
    await page.clock.runFor(999);
    assert.equal(await sessions(), 5);
    await page.clock.runFor(1);
    await sessionsAre(6);
    await lineIs(page, "Live");
    // It drops again and every retry is refused: the stream has ended.
    await refuse(3);
    await peer(page, -1, "fail");
    await lineIs(page, "Reconnecting...");
    await retries(6);
    await lineIs(page, "Camera stream ended");
    await page.clock.fastForward(60000);
    assert.equal(await sessions(), 9);
    assert.deepEqual(await ends(page), [
        ["s1", "error"],
        ["s2", "error"],
    ]);

    // Live, it stops 30 min after the view first showed.
    await show(page, "cam3");
    await lineIs(page, "Live");
    await page.clock.fastForward(30 * 60000 - 1);
    assert.equal(await line(page), "Live");
    await page.clock.runFor(1);
    await lineIs(page, "Camera stream ended");
    await page.clock.fastForward(60000);
    assert.equal(await sessions(), 10);
    assert.deepEqual((await ends(page)).slice(2), [["s3", "expired"]]);
});

test("camera_stream_end_on_removal", async (t) => {
    const page = await camera(t);
    await sized(page);
    await page.evaluate(() => (window.camera.auto = true));
    // The surface closes.
    await show(page, "cam");
    await lineIs(page, "Live");
    await a2ui(page, { deleteSurface: { surfaceId: "cam" } });
    await until(page, () =>
        window.camera.requests.some((r) => r.path.endsWith("/end")),
    );
    const [ended] = await requests(page, "/end");
    assert.deepEqual(
        [ended.path, ended.method, ended.keepalive, ended.query],
        ["/camera-stream/session/s1/end", "POST", true, { token: TOKEN }],
    );
    assert.equal(await page.evaluate(() => window.peers[0].closed), true);
    // The component goes from a surface that stays: a picture replaces it.
    await a2ui(
        page,
        create("pair", [
            { id: "root", component: "CameraStream", endpoint: ENDPOINT },
        ]),
    );
    await lineIs(page, "Live");
    assert.equal(
        await page.evaluate(
            () => document.querySelector(".echo-camera-label").textContent,
        ),
        "Camera",
    );
    await a2ui(page, {
        updateComponents: {
            surfaceId: "pair",
            components: [
                {
                    id: "root",
                    component: "Gallery",
                    images: [{ url: picture("#3c3") }],
                },
            ],
        },
    });
    await until(
        page,
        () =>
            window.camera.requests.filter((r) => r.path.endsWith("/end"))
                .length === 2,
    );
    assert.equal(
        (await page.evaluate(() =>
            document.querySelector(
                ".pack-surface[data-surface-id=pair] echo-gallery",
            ),
        )) !== null,
        true,
    );
    assert.equal(await page.evaluate(() => window.peers[1].closed), true);
    // The page unloads.
    await show(page, "last");
    await lineIs(page, "Live");
    const posted = await page.evaluate(() => window.camera.frames.length);
    await page.evaluate(() => dispatchEvent(new Event("pagehide")));
    await until(
        page,
        () =>
            window.camera.requests.filter((r) => r.path.endsWith("/end"))
                .length === 3,
    );
    assert.equal(await page.evaluate(() => window.peers[2].closed), true);
    assert.deepEqual(await ends(page), [
        ["s1", "closed"],
        ["s2", "closed"],
        ["s3", "closed"],
    ]);
    // Nothing more: no frames, no sessions.
    await page.clock.runFor(10000);
    assert.equal(
        await page.evaluate(() => window.camera.frames.length),
        posted,
    );
    assert.equal((await requests(page, "/session")).length, 3);
});
