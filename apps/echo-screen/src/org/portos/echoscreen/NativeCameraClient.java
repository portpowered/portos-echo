package org.portos.echoscreen;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.Proxy;
import java.net.URL;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.SecureRandom;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.function.Consumer;

/**
 * Authenticated HTTP is owned by the Activity, separately from the WebView.
 *
 * <p>One still and one stream at a time. A still that arrives while the stream runs pauses it: the
 * stream's capture is closed so the still can open the camera, and the stream resumes with its
 * remaining duration and its next sequence number once the still's result is sent or cancelled. A stream's
 * H.264 units have their own numbers and their own sender ({@link VideoUplink}).
 */
final class NativeCameraClient implements AutoCloseable {
    private final CameraPairing pairing;
    private final StillCapture camera;
    private final StreamCapture streams;
    private final ExecutorService results = Executors.newSingleThreadExecutor();
    private final Thread listener = new Thread(this::listen, "echo-camera-stream");
    private HttpURLConnection stream;
    private HttpURLConnection upload;
    private HttpURLConnection frameUpload;
    private HttpURLConnection videoUpload;
    private Active active;
    private Active reporting;
    private Streaming streaming;
    private boolean closed;

    NativeCameraClient(CameraPairing pairing, StillCapture camera, StreamCapture streams) {
        this.pairing = pairing;
        this.camera = camera;
        this.streams = streams;
    }

    void start() {
        listener.start();
    }

    private void listen() {
        SecureRandom random = new SecureRandom();
        long delay = 250;
        while (!Thread.currentThread().isInterrupted()) {
            try {
                byte[] bytes = new byte[16];
                random.nextBytes(bytes);
                CameraWire wire = new CameraWire(pairing.token, CameraWire.hex(bytes));
                HttpURLConnection connection = open("/camera/v1/events");
                connection.setRequestProperty(CameraWire.NONCE, wire.nonce);
                connection.setRequestProperty(CameraWire.PROOF, wire.attach());
                connection.setRequestProperty(CameraWire.STILL_MAX, Integer.toString(CameraWire.MAX_STILL_MS));
                connection.setRequestProperty(CameraWire.VIDEO, CameraWire.VIDEO_MODE);
                synchronized (this) {
                    if (closed) return;
                    stream = connection;
                }
                try {
                    run(connection, wire);
                } finally {
                    clear(connection);
                }
                Thread.sleep(delay);
                delay = Math.min(delay * 2, 4000);
            } catch (IOException | GeneralSecurityException ignored) {
                // Only fixed status crosses this boundary. Never log remote text.
                try {
                    Thread.sleep(delay);
                    delay = Math.min(delay * 2, 4000);
                } catch (InterruptedException stopped) {
                    return;
                }
            } catch (InterruptedException stopped) {
                return;
            }
        }
    }

    private void run(HttpURLConnection connection, CameraWire wire)
            throws IOException, GeneralSecurityException {
        if (connection.getResponseCode() != 200 || !"text/event-stream".equals(connection.getContentType())) return;
        try (BufferedReader input = new BufferedReader(new InputStreamReader(connection.getInputStream(),
                StandardCharsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)))) {
            CameraWire.Stream stream = wire.new Stream();
            stream.next(input);
            warm(camera, connection.getHeaderField(CameraWire.WARM));
            for (;;) {
                CameraWire.Frame frame = stream.next(input);
                if ("cancel".equals(frame.event)) {
                    cancel(frame.id);
                } else if ("stream".equals(frame.event)) {
                    stream(wire, frame);
                } else if ("stream_stop".equals(frame.event)) {
                    stopStream(frame.id);
                } else if ("stream_video".equals(frame.event)) {
                    video(frame);
                } else {
                    capture(wire, frame);
                }
            }
        }
    }

    /**
     * Once per attach, after the signed ready event: read the named camera's characteristics ahead of the first
     * still. The bridge names it only while its mute leaves the camera on; an older bridge names none.
     */
    static void warm(StillCapture camera, String named) {
        if (CameraDescription.plain(named)) camera.warm(named);
    }

    private synchronized void capture(CameraWire wire, CameraWire.Frame frame) throws IOException {
        if (closed || stream == null || active != null) throw new IOException();
        Active request = new Active(frame.id, stream);
        active = request;
        pauseStream();
        request.capture = camera.start(frame.camera, frame.remaining, result -> completed(wire, request, result));
    }

    private synchronized void completed(CameraWire wire, Active request, StillCapture.Result result) {
        if (closed || active != request || request.finished) return;
        request.finished = true;
        active = null;
        reporting = request;
        results.execute(() -> send(wire, request, result));
    }

    private void send(CameraWire wire, Active request, StillCapture.Result result) {
        HttpURLConnection connection = null;
        try {
            boolean jpeg = result.failure == null;
            byte[] bytes = jpeg ? result.jpeg
                    : ("{\"error\":\"" + result.failure.wire + "\"}").getBytes(StandardCharsets.UTF_8);
            String content = jpeg ? "image/jpeg" : "application/json";
            String width = jpeg ? Integer.toString(result.width) : "";
            String height = jpeg ? Integer.toString(result.height) : "";
            String sampled = jpeg ? Long.toString(result.sampledAt) : "";
            String capture = jpeg && result.capture != null ? result.capture.header() : null;
            connection = open("/camera/v1/results/" + request.id);
            connection.setRequestMethod("POST");
            connection.setDoOutput(true);
            connection.setFixedLengthStreamingMode(bytes.length);
            connection.setRequestProperty("Content-Type", content);
            connection.setRequestProperty(CameraWire.NONCE, wire.nonce);
            connection.setRequestProperty(CameraWire.PROOF, wire.result(request.id, content, width, height, sampled, bytes, capture));
            if (jpeg) {
                connection.setRequestProperty("X-Echo-Camera-Width", width);
                connection.setRequestProperty("X-Echo-Camera-Height", height);
                connection.setRequestProperty("X-Echo-Camera-Sampled-At-Ms", sampled);
                if (capture != null) connection.setRequestProperty(CameraWire.CAPTURE, capture);
            }
            synchronized (this) {
                if (closed || stream != request.owner || request.cancelled) return;
                upload = connection;
            }
            try (OutputStream output = connection.getOutputStream()) {
                output.write(bytes);
            }
            connection.getResponseCode();
        } catch (IOException | GeneralSecurityException ignored) {
            // A result is sent once. The owner handles disconnect and expiry.
        } finally {
            finishUpload(request, connection);
        }
    }

    private HttpURLConnection open(String path) throws IOException {
        HttpURLConnection connection = (HttpURLConnection) new URL(pairing.origin + path).openConnection(Proxy.NO_PROXY);
        connection.setInstanceFollowRedirects(false);
        connection.setConnectTimeout(1500);
        connection.setReadTimeout(12000);
        connection.setUseCaches(false);
        return connection;
    }

    private synchronized void finishUpload(Active request, HttpURLConnection connection) {
        if (reporting == request) reporting = null;
        if (upload == connection) upload = null;
        if (connection != null) connection.disconnect();
        resumeStream();
    }

    private synchronized void stream(CameraWire wire, CameraWire.Frame frame) throws IOException {
        if (closed || stream == null || streaming != null) throw new IOException();
        Streaming current = new Streaming(wire, frame, stream, millis());
        streaming = current;
        if (frame.frames && frame.video != null) {
            current.video = frame.video;
            current.fps = frame.video.fps;
            current.uplink = new VideoUplink((first, batch) -> sendVideo(current, first, batch),
                    () -> keyframe(current), () -> stopStream(current.id));
            current.uplink.start();
        }
        selectStreamCapture(frame.frames, this::resumeStream, failure -> streamEnded(current, failure));
    }

    static void selectStreamCapture(boolean frames, Runnable startJpeg, Consumer<StillCapture.Failure> end) {
        if (frames) {
            startJpeg.run();
        } else {
            // The app has no look sampler yet. Report the failure without opening JPEG capture.
            end.accept(StillCapture.Failure.CAMERA);
        }
    }

    private void pauseStream() {
        Streaming current = streaming;
        if (current != null && current.capture != null) {
            current.capture.close();
            current.capture = null;
        }
    }

    /** Start or resume the stream unless a still owns the camera. */
    private void resumeStream() {
        Streaming current = streaming;
        if (closed || current == null || current.capture != null || current.owner != stream || active != null
                || reporting != null) return;
        long remaining = current.deadline - millis();
        if (remaining <= 0) {
            streamEnded(current, StillCapture.Failure.TIMEOUT);
            return;
        }
        StreamCapture.Request request = new StreamCapture.Request(current.interval, current.maxBytes, remaining,
                current.video);
        current.capture = streams.start(current.camera, request, new StreamCapture.Sink() {
            @Override public void frame(StreamCapture.Frame frame) {
                frameReady(current, frame);
            }

            @Override public void ended(StillCapture.Failure failure) {
                streamEnded(current, failure);
            }

            @Override public void unit(AvcStream.Unit unit) {
                unitReady(current, unit);
            }

            @Override public void videoRefused(AvcStream.Refusal refusal) {
                refused(current, refusal);
            }
        });
        if (current.video != null) current.capture.rate(current.fps);
    }

    /** The bridge asks a running stream for a rate or a keyframe; one for another stream is late. */
    private synchronized void video(CameraWire.Frame asked) {
        Streaming current = streaming;
        if (current == null || current.video == null || !asked.id.equals(current.id)) return;
        // A still may have paused the capture: the rate holds for the resumed one, which starts with a keyframe.
        if (asked.fps > 0) current.fps = asked.fps;
        if (current.capture == null) return;
        if (asked.fps > 0) current.capture.rate(asked.fps);
        if (asked.keyframe) current.capture.keyframe();
    }

    private synchronized void keyframe(Streaming current) {
        if (streaming == current && current.capture != null) current.capture.keyframe();
    }

    /** Nothing reaches the uplink once the stream stopped or paused. */
    private void unitReady(Streaming current, AvcStream.Unit unit) {
        synchronized (this) {
            if (closed || streaming != current || current.capture == null || current.video == null) return;
        }
        current.uplink.add(unit);
    }

    /** The frames go on alone, also after a still. */
    private synchronized void refused(Streaming current, AvcStream.Refusal refusal) {
        if (closed || streaming != current) return;
        current.video = null;
        current.uplink.close();
        long seq = ++current.seq;
        results.execute(() -> sendFrame(current, seq, null, "{\"video\":\"" + refusal.wire + "\"}"));
    }

    /** One batch, on the uplink's thread. The connection stays open for the next. */
    private int sendVideo(Streaming current, long first, byte[] batch) throws IOException {
        HttpURLConnection connection = open("/camera/v1/frames/" + current.id);
        try {
            connection.setRequestMethod("POST");
            connection.setDoOutput(true);
            connection.setFixedLengthStreamingMode(batch.length);
            connection.setRequestProperty("Content-Type", VideoUplink.CONTENT_TYPE);
            connection.setRequestProperty(CameraWire.NONCE, current.wire.nonce);
            connection.setRequestProperty(CameraWire.PROOF, current.wire.video(current.id, first, batch));
            connection.setRequestProperty("X-Echo-Camera-Seq", Long.toString(first));
            synchronized (this) {
                if (closed || stream != current.owner || streaming != current) throw new IOException();
                videoUpload = connection;
            }
            try (OutputStream output = connection.getOutputStream()) {
                output.write(batch);
            }
            int status = connection.getResponseCode();
            if (status == 204) connection.getInputStream().close();
            else connection.disconnect();
            return status;
        } catch (IOException | GeneralSecurityException lost) {
            connection.disconnect();
            throw new IOException(lost);
        } finally {
            synchronized (this) {
                if (videoUpload == connection) videoUpload = null;
            }
        }
    }

    /** The newest frame goes out when no upload is in flight; otherwise it is dropped. */
    private synchronized void frameReady(Streaming current, StreamCapture.Frame frame) {
        if (closed || streaming != current || current.capture == null || current.uploading) return;
        current.uploading = true;
        long seq = ++current.seq;
        results.execute(() -> sendFrame(current, seq, frame, null));
    }

    private synchronized void streamEnded(Streaming current, StillCapture.Failure failure) {
        if (closed || streaming != current) return;
        streaming = null;
        current.capture = null;
        endVideo(current);
        long seq = ++current.seq;
        results.execute(() -> sendFrame(current, seq, null, "{\"error\":\"" + failure.wire + "\"}"));
    }

    /** One frame or, without it, a report: the stream's end, or that it has no video. */
    private void sendFrame(Streaming current, long seq, StreamCapture.Frame frame, String report) {
        HttpURLConnection connection = null;
        try {
            boolean jpeg = frame != null;
            byte[] bytes = jpeg ? frame.jpeg : report.getBytes(StandardCharsets.UTF_8);
            String content = jpeg ? "image/jpeg" : "application/json";
            String width = jpeg ? Integer.toString(frame.width) : "";
            String height = jpeg ? Integer.toString(frame.height) : "";
            String sampled = jpeg ? Long.toString(frame.sampledAt) : "";
            connection = open("/camera/v1/frames/" + current.id);
            connection.setRequestMethod("POST");
            connection.setDoOutput(true);
            connection.setFixedLengthStreamingMode(bytes.length);
            connection.setRequestProperty("Content-Type", content);
            connection.setRequestProperty(CameraWire.NONCE, current.wire.nonce);
            connection.setRequestProperty(CameraWire.PROOF,
                    current.wire.frame(current.id, seq, content, width, height, sampled, bytes));
            connection.setRequestProperty("X-Echo-Camera-Seq", Long.toString(seq));
            if (jpeg) {
                connection.setRequestProperty("X-Echo-Camera-Width", width);
                connection.setRequestProperty("X-Echo-Camera-Height", height);
                connection.setRequestProperty("X-Echo-Camera-Sampled-At-Ms", sampled);
            }
            synchronized (this) {
                if (closed || stream != current.owner || (jpeg && streaming != current)) return;
                frameUpload = connection;
            }
            try (OutputStream output = connection.getOutputStream()) {
                output.write(bytes);
            }
            // 409: the bridge no longer wants this stream.
            if (connection.getResponseCode() == 409) stopStream(current.id);
        } catch (IOException | GeneralSecurityException ignored) {
            // A lost frame is replaced by the next; the owner handles disconnect.
        } finally {
            finishFrame(current, connection);
        }
    }

    private synchronized void finishFrame(Streaming current, HttpURLConnection connection) {
        current.uploading = false;
        if (frameUpload == connection) frameUpload = null;
        if (connection != null) connection.disconnect();
    }

    private synchronized void stopStream(String id) {
        Streaming current = streaming;
        if (current == null || (id != null && !id.equals(current.id))) return;
        streaming = null;
        if (current.capture != null) current.capture.close();
        current.capture = null;
        if (frameUpload != null) frameUpload.disconnect();
        endVideo(current);
    }

    private void endVideo(Streaming current) {
        if (current.uplink != null) current.uplink.close();
        if (videoUpload != null) videoUpload.disconnect();
    }

    private static long millis() {
        return System.nanoTime() / 1000000L;
    }

    private synchronized void cancel(String id) {
        if (reporting != null && (id == null || id.equals(reporting.id))) {
            reporting.cancelled = true;
            reporting = null;
            if (upload != null) upload.disconnect();
        }
        if (active != null && (id == null || id.equals(active.id))) {
            Active request = active;
            active = null;
            request.cancelled = true;
            if (request.capture != null) request.capture.close();
        }
        resumeStream();
    }

    private synchronized void clear(HttpURLConnection connection) {
        if (stream == connection) {
            stream = null;
            stopStream(null);
            cancel(null);
        }
        connection.disconnect();
    }

    @Override public synchronized void close() {
        closed = true;
        stopStream(null);
        cancel(null);
        if (stream != null) clear(stream);
        results.shutdownNow();
        listener.interrupt();
    }

    private static final class Streaming {
        final String id;
        final String camera;
        final CameraWire wire;
        final HttpURLConnection owner;
        final int interval;
        final int maxBytes;
        final long deadline;
        /** The running capture; null while a still has paused the stream. */
        StreamCapture.Running capture;
        long seq;
        boolean uploading;
        /** The video asked for, or null once refused; its uplink and the rate asked last. */
        AvcStream.Settings video;
        VideoUplink uplink;
        int fps;

        Streaming(CameraWire wire, CameraWire.Frame frame, HttpURLConnection owner, long now) {
            this.id = frame.id;
            this.camera = frame.camera;
            this.wire = wire;
            this.owner = owner;
            this.interval = frame.interval;
            this.maxBytes = frame.maxBytes;
            this.deadline = now + frame.maxMs;
        }
    }

    private static final class Active {
        final String id;
        final HttpURLConnection owner;
        StillCapture.Cancel capture;
        boolean finished;
        boolean cancelled;

        Active(String id, HttpURLConnection owner) {
            this.id = id;
            this.owner = owner;
        }
    }
}
