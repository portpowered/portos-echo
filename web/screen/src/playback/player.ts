import type { StreamEvents } from "../transport";
import { controls } from "./controls";
import {
    decode,
    transport,
    type Failure,
    type Phase,
    type Track,
} from "./wire";

type Session = {
    audio: HTMLAudioElement;
    track: Track;
    id: string;
    sequence: number;
    phase: Phase;
    advancedFrom: number;
    reported: number;
    held: boolean;
    started: boolean;
};

function position(session: Session) {
    const ms = Math.floor(session.audio.currentTime * 1000);
    return Number.isSafeInteger(ms) && ms >= 0 ? ms : 0;
}

export function mountPlayback(
    root: HTMLElement,
    actions: string,
    stream: StreamEvents,
) {
    if (!document.querySelector('meta[name="echo-playback"][content="v1"]'))
        return;
    const wire = transport(actions);
    let current: Session | undefined;
    let deadline: ReturnType<typeof setTimeout> | undefined;
    let voice = "ready";
    const view = controls(
        root,
        () => {
            if (!current) return;
            if (current.phase === "PAUSED") play(current);
            else pause(current);
        },
        () => stop(),
    );

    function release() {
        clearTimeout(deadline);
        view.panel.hidden = true;
        if (!current) return;
        const { audio } = current;
        current = undefined;
        audio.pause();
        audio.removeAttribute("src");
        audio.load();
        audio.remove();
    }

    function report(session: Session, state: Phase, error?: Failure) {
        const { id } = session;
        const sequence = ++session.sequence;
        const ms = position(session);
        session.phase = state;
        session.reported = ms;
        if (state !== "STOPPED" && state !== "ERROR")
            view.render(session.track, state, ms);
        void wire.post(id, sequence, state, ms, error).then((accepted) => {
            if (
                !accepted &&
                current?.id === id &&
                current.sequence === sequence
            )
                release();
        });
    }

    function fail(session: Session, error: Failure) {
        if (current !== session) return;
        report(session, "ERROR", error);
        release();
        const message =
            error === "NOT_SUPPORTED"
                ? "Unsupported audio format"
                : error === "TIMEOUT"
                  ? "Audio took too long to start"
                  : "Audio unavailable";
        view.render(session.track, "ERROR", 0, message);
    }

    function stop() {
        if (current) report(current, "STOPPED");
        release();
    }

    function arm(session: Session, delay: number) {
        clearTimeout(deadline);
        deadline = setTimeout(() => fail(session, "TIMEOUT"), delay);
    }

    // A play() promise or a "playing" event alone says nothing about whether
    // the decoder is delivering audio. Observe forward motion after that event.
    function progress(session: Session) {
        const { audio } = session;
        if (
            current !== session ||
            !session.started ||
            audio.paused ||
            audio.seeking ||
            audio.ended ||
            session.phase === "PAUSED"
        )
            return;
        const ms = position(session);
        if (ms <= session.advancedFrom) return;
        session.advancedFrom = ms;
        if (session.phase === "PLAYING" && ms - session.reported < 1000) return;
        report(session, "PLAYING");
        arm(session, 15000);
    }

    function listen(session: Session) {
        const { audio } = session;
        audio.addEventListener("playing", () => {
            session.started = true;
            session.advancedFrom = position(session);
        });
        audio.addEventListener("timeupdate", () => progress(session));
        audio.addEventListener("ended", () => {
            if (current === session) stop();
        });
        audio.addEventListener("pause", () => {
            if (
                current === session &&
                audio.paused &&
                !audio.ended &&
                session.phase !== "PAUSED"
            )
                pause(session);
        });
        audio.addEventListener("waiting", () => {
            if (current !== session || session.phase !== "PLAYING") return;
            session.started = false;
            report(session, "LOADING");
        });
        audio.addEventListener("encrypted", () =>
            fail(session, "NOT_SUPPORTED"),
        );
        audio.addEventListener("error", () =>
            fail(
                session,
                audio.error?.code === 4 ? "NOT_SUPPORTED" : "NOT_READY",
            ),
        );
    }

    function pause(session: Session, held = false) {
        clearTimeout(deadline);
        session.held = held;
        session.started = false;
        session.audio.pause();
        report(session, "PAUSED");
    }

    function play(session: Session) {
        const { audio, id, track } = session;
        session.held = false;
        session.phase = "LOADING";
        session.advancedFrom = position(session);
        audio.volume = quiet() ? 0.15 : 1;
        view.render(track, session.phase, session.advancedFrom);
        // On the Show, the native HLS decoder buffers multiple segments.
        // Report any startup timeout before the bridge releases its request.
        arm(session, 8000);
        // Some native WebViews delegate HLS even when canPlayType says
        // nothing. A native failure is definitive, a hint is not.
        void audio.play().catch((error: unknown) => {
            if (session.id === id && session.phase !== "PAUSED")
                fail(
                    session,
                    error instanceof DOMException &&
                        error.name === "NotSupportedError"
                        ? "NOT_SUPPORTED"
                        : "NOT_READY",
                );
        });
    }

    function start(id: string, track: Track) {
        release();
        const audio = new Audio();
        const session: Session = {
            audio,
            id,
            track,
            phase: "LOADING",
            sequence: 0,
            advancedFrom: 0,
            reported: 0,
            held: false,
            started: false,
        };
        current = session;
        audio.hidden = true;
        view.panel.append(audio);
        listen(session);
        audio.src = wire.source(track.uri);
        if (track.offsetInMilliseconds)
            audio.currentTime = track.offsetInMilliseconds / 1000;
        play(session);
    }

    function command(event: Event) {
        const request = decode((event as MessageEvent).data);
        if (!request) return;
        const { id, command } = request;
        if (command.action === "play-uri") return start(id, command);
        if (command.action === "cancel") {
            if (current?.id === id) release();
            return;
        }
        if (!current) {
            if (command.action === "stop") release();
            void wire.post(id, 1, "STOPPED", 0);
            return;
        }
        current.id = id;
        current.sequence = 0;
        if (command.action === "pause") pause(current);
        else if (command.action === "play") play(current);
        else stop();
    }

    function quiet() {
        return (
            voice === "listening" ||
            voice === "thinking" ||
            voice === "speaking"
        );
    }

    function offline() {
        release();
        wire.close();
    }

    stream.addEventListener("playback", command);
    stream.addEventListener("error", offline);
    root.addEventListener("echo-video-open", stop);
    return {
        turn(next: string) {
            const previous = voice;
            voice = next;
            if (!current) return;
            current.audio.volume = quiet() ? 0.15 : 1;
            if (
                next === "listening" &&
                previous !== next &&
                current.phase === "PLAYING"
            )
                pause(current, true);
            else if (
                current.held &&
                (next === "ready" ||
                    (next === "connected" && previous === "speaking"))
            )
                play(current);
        },
        offline,
        dispose() {
            stream.removeEventListener("playback", command);
            stream.removeEventListener("error", offline);
            root.removeEventListener("echo-video-open", stop);
            offline();
            view.panel.remove();
        },
    };
}
