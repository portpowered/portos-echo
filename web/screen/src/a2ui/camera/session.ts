// A camera's live view for `CameraStream` (our catalog). The bridge on the
// Echo holds the camera's one stream and forwards its video to the page: the
// page makes a video-only, receive-only WebRTC offer with every ICE candidate
// gathered (host candidates on loopback; the ICE servers are the config's,
// as given) and the screen server answers it through
// `/camera-stream/...` beside the paired actions URL, with the same pairing
// token.

/** The longest wait for ICE gathering; the offer then goes as it is. */
export const ICE_WAIT_MS = 2000;
/** A posted frame is at most this wide. */
export const FRAME_WIDTH = 640;
const FRAME_QUALITY = 0.7;
const CONFIG = "/camera-stream/config";
const SESSION = "/camera-stream/session";

let actions = "";

/** Where the page's paired actions URL is; the camera routes sit beside it. */
export function setCameraBase(url: string): void {
    actions = url;
}

/** `path` beside the paired actions URL, with its pairing and `query`. */
export function cameraUrl(path: string, query: Record<string, string> = {}) {
    const url = new URL(actions);
    url.pathname = path;
    for (const [name, value] of Object.entries(query))
        url.searchParams.set(name, value);
    return url.href;
}

/** The component is not a shown CameraStream (404): never worth a retry. */
export class Gone extends Error {}
/** The component let go of this attempt while it ran. */
export class Stale extends Error {}

export interface Target {
    surface: string;
    component: string;
}

export interface Opened {
    peer: RTCPeerConnection;
    session: string;
}

export interface Hooks {
    /** False once the attempt no longer matters. */
    alive(): boolean;
    /** The new peer, before any signalling, so its events are heard. */
    peer(peer: RTCPeerConnection): void;
}

function checked(response: Response): Response {
    if (response.status === 404) throw new Gone("camera stream not shown");
    if (!response.ok) throw new Error(`camera stream: ${response.status}`);
    return response;
}

async function iceServers(target: Target): Promise<RTCIceServer[]> {
    const response = checked(
        await fetch(
            cameraUrl(CONFIG, {
                surface: target.surface,
                component: target.component,
            }),
            { cache: "no-store" },
        ),
    );
    const body = (await response.json()) as { iceServers?: unknown };
    return Array.isArray(body.iceServers)
        ? (body.iceServers as RTCIceServer[])
        : [];
}

/** Resolves once gathering is complete, or after `cap` ms all the same. */
export function gathered(
    peer: RTCPeerConnection,
    cap = ICE_WAIT_MS,
): Promise<void> {
    if (peer.iceGatheringState === "complete") return Promise.resolve();
    return new Promise((resolve) => {
        const done = () => {
            clearTimeout(timer);
            peer.removeEventListener("icegatheringstatechange", changed);
            resolve();
        };
        const changed = () => {
            if (peer.iceGatheringState === "complete") done();
        };
        const timer = setTimeout(done, cap);
        peer.addEventListener("icegatheringstatechange", changed);
    });
}

async function answer(
    target: Target,
    sdp: string,
): Promise<{ session: string; sdp: string }> {
    const response = checked(
        await fetch(cameraUrl(SESSION), {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({
                surface: target.surface,
                component: target.component,
                sdp,
            }),
        }),
    );
    const body = (await response.json()) as {
        session?: unknown;
        sdp?: unknown;
    };
    if (typeof body.session !== "string" || typeof body.sdp !== "string")
        throw new Error("camera stream: unreadable answer");
    return { session: body.session, sdp: body.sdp };
}

/**
 * Open one session: the route's ICE servers, the offer with its candidates,
 * the camera's answer. A failure closes the peer and ends a session the
 * camera already opened.
 */
export async function open(target: Target, hooks: Hooks): Promise<Opened> {
    const servers = await iceServers(target);
    if (!hooks.alive()) throw new Stale();
    const peer = new RTCPeerConnection({ iceServers: servers });
    let session: string | undefined;
    try {
        hooks.peer(peer);
        peer.addTransceiver("video", { direction: "recvonly" });
        await peer.setLocalDescription(await peer.createOffer());
        await gathered(peer);
        const offer = peer.localDescription?.sdp;
        if (!offer) throw new Error("camera stream: no offer");
        if (!hooks.alive()) throw new Stale();
        const reply = await answer(target, offer);
        session = reply.session;
        if (!hooks.alive()) throw new Stale();
        await peer.setRemoteDescription({ type: "answer", sdp: reply.sdp });
        return { peer, session };
    } catch (error) {
        peer.close();
        if (session !== undefined)
            end(session, error instanceof Stale ? "closed" : "error");
        throw error;
    }
}

const sessionUrl = (session: string, action: string) =>
    cameraUrl(`${SESSION}/${encodeURIComponent(session)}/${action}`);

/**
 * Why the page ends a session: the view's half hour is over (`expired`), the
 * component went away (`closed`), or the session failed (`error`).
 */
export type EndReason = "expired" | "closed" | "error";

/** End a session; it outlives the page when the page unloads. */
export function end(session: string, reason: EndReason): void {
    void fetch(sessionUrl(session, "end"), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ reason }),
        keepalive: true,
    }).catch(() => {});
}

/** The video's current picture as a JPEG at most FRAME_WIDTH wide. */
export function grab(video: HTMLVideoElement): Promise<Blob | null> {
    const { videoWidth, videoHeight } = video;
    if (!videoWidth || !videoHeight) return Promise.resolve(null);
    const scale = Math.min(1, FRAME_WIDTH / videoWidth);
    const canvas = document.createElement("canvas");
    canvas.width = Math.round(videoWidth * scale);
    canvas.height = Math.round(videoHeight * scale);
    canvas
        .getContext("2d")
        ?.drawImage(video, 0, 0, canvas.width, canvas.height);
    return new Promise((resolve) =>
        canvas.toBlob(resolve, "image/jpeg", FRAME_QUALITY),
    );
}

/** Post the newest frame; the status, or 0 when it never arrived. */
export async function post(session: string, jpeg: Blob): Promise<number> {
    try {
        const response = await fetch(sessionUrl(session, "frame"), {
            method: "POST",
            headers: { "Content-Type": "image/jpeg" },
            body: jpeg,
        });
        return response.status;
    } catch {
        return 0;
    }
}
