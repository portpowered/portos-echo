package org.portos.echoscreen;

import java.io.IOException;
import java.io.Reader;
import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.MessageDigest;
import java.util.HashMap;
import java.util.Arrays;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;

final class CameraWire {
    static final String NONCE = "X-Echo-Camera-Nonce";
    static final String PROOF = "X-Echo-Camera-Proof";
    static final String CAPTURE = "X-Echo-Camera-Capture";
    static final int MAX_JPEG = 4 * 1024 * 1024;
    /** Sent on attach so the bridge gives a still more than the 3 s apps before 2026-12-23 accepted. */
    static final String STILL_MAX = "X-Echo-Camera-Still-Max-Ms";
    /**
     * The most of the bridge's capture deadline a still takes ({@code remainingMs}); it covers the slow boards'
     * 6 s window. The bridge's bound is {@code STILL_BUDGET_MAX} in
     * crates/echo-screen-server/src/camera/mod.rs; keep them equal. A larger value is clamped to this.
     */
    static final int MAX_STILL_MS = 10000;
    /**
     * On the attach reply: the camera the app may read ahead of its first still, sent only while the bridge's mute
     * leaves the camera on. Absent from older bridges, which the app then never warms for.
     */
    static final String WARM = "X-Echo-Camera-Warm";
    /** Sent on attach by an app that knows the H.264 stream mode; without it the bridge never asks for video. */
    static final String VIDEO = "X-Echo-Camera-Video";
    /** The mode's name, on attach and in a stream event. */
    static final String VIDEO_MODE = "h264";
    private static final Pattern ID = Pattern.compile("[0-9a-f]{32}");
    private static final Pattern PROOF_TEXT = Pattern.compile("[0-9a-f]{64}");
    private static final Pattern FIELD = Pattern.compile(
            "\\s*\"([A-Za-z]+)\"\\s*:\\s*(?:\"((?:[^\"\\\\\\x00-\\x1f]|\\\\[\"\\\\/bfnrt]|\\\\u[0-9a-fA-F]{4})*)\"|([0-9]+)|(true|false))\\s*([,}])");
    private static final char[] HEX = "0123456789abcdef".toCharArray();
    private static final List<String> NUMBERS = Arrays.asList("remainingMs", "intervalMs", "maxBytes", "maxMs", "lookHz",
            "fps", "kbps");
    private static final List<String> BOOLEANS = Arrays.asList("look", "frames", "keyframe");
    private static final List<String> STREAM_FIELDS = Arrays.asList("streamId", "cameraId", "intervalMs", "maxBytes",
            "maxMs", "look", "lookHz", "frames", "video", "fps", "kbps");
    private static final List<String> VIDEO_FIELDS = Arrays.asList("streamId", "fps", "keyframe");

    final String nonce;
    private final SecretKeySpec key;

    CameraWire(Secret token, String nonce) throws GeneralSecurityException {
        this.nonce = nonce;
        key = new SecretKeySpec(digest(token.expose().getBytes(StandardCharsets.UTF_8)), "HmacSHA256");
    }

    private byte[] sign(String direction, String... fields) throws GeneralSecurityException {
        Mac mac = Mac.getInstance("HmacSHA256");
        mac.init(key);
        mac.update(("echo-screen-camera/v1\n" + direction + "\n" + nonce).getBytes(StandardCharsets.UTF_8));
        for (String field : fields) {
            mac.update((byte) '\n');
            mac.update(field.getBytes(StandardCharsets.UTF_8));
        }
        return mac.doFinal();
    }

    String attach() throws GeneralSecurityException {
        return hex(sign("app", "attach"));
    }

    /** The capture report, when present, is signed after the body digest. */
    String result(String id, String contentType, String width, String height, String sampledAt, byte[] body,
            String capture) throws GeneralSecurityException {
        String digest = hex(digest(body));
        return hex(capture == null ? sign("app", "result", id, contentType, width, height, sampledAt, digest)
                : sign("app", "result", id, contentType, width, height, sampledAt, digest, capture));
    }

    /** One stream frame or, with "application/json" and empty fields, the stream's end report. */
    String frame(String id, long seq, String contentType, String width, String height, String sampledAt, byte[] body)
            throws GeneralSecurityException {
        return hex(sign("app", "frame", id, Long.toString(seq), contentType, width, height, sampledAt,
                hex(digest(body))));
    }

    /** One batch of H.264 units, numbered by its first; the whole body is under the one proof. */
    String video(String id, long first, byte[] body) throws GeneralSecurityException {
        return hex(sign("app", "video", id, Long.toString(first), VideoUplink.CONTENT_TYPE, hex(digest(body))));
    }

    final class Stream {
        private final Set<String> seen = new HashSet<>();
        private boolean ready;

        Frame next(Reader input) throws IOException, GeneralSecurityException {
            Frame checked = frame(input);
            if (!ready) {
                if (!"ready".equals(checked.event)) throw new IOException();
                ready = true;
            } else if ("ready".equals(checked.event)
                    || (("capture".equals(checked.event) || "stream".equals(checked.event))
                            && (seen.size() == 256 || !seen.add(checked.id)))) {
                throw new IOException();
            }
            return checked;
        }
    }

    Frame frame(Reader input) throws IOException, GeneralSecurityException {
        String event = null;
        String data = null;
        String proof = null;
        for (;;) {
            String line = line(input);
            if (line.isEmpty()) {
                if (event == null && data == null && proof == null) continue;
                break;
            }
            if (line.startsWith(":")) continue;
            if (line.startsWith("event: ") && event == null) event = line.substring(7);
            else if (line.startsWith("data: ") && data == null) data = line.substring(6);
            else if (line.startsWith("id: ") && proof == null) proof = line.substring(4);
            else throw new IOException();
        }
        if (event == null || data == null || proof == null || !PROOF_TEXT.matcher(proof).matches()
                || !MessageDigest.isEqual(hex(sign("bridge", "event", event, data))
                        .getBytes(StandardCharsets.US_ASCII), proof.getBytes(StandardCharsets.US_ASCII))) {
            throw new IOException();
        }
        return decode(event, data);
    }

    private static String line(Reader input) throws IOException {
        StringBuilder line = new StringBuilder();
        while (line.length() < 32768) {
            int next = input.read();
            if (next == '\n') return line.toString();
            if (next < 0 || next == '\r') break;
            line.append((char) next);
        }
        throw new IOException();
    }

    /** Package-visible for the JVM bounds checks; only signed events reach it otherwise. */
    static Frame decode(String event, String data) throws IOException {
        Map<String, String> fields = object(data);
        if ("ready".equals(event) && fields.isEmpty()) return new Frame(event, null, null, 0);
        String id = fields.get(event.startsWith("stream") ? "streamId" : "captureId");
        if (id == null || !ID.matcher(id).matches()) throw new IOException();
        if (("cancel".equals(event) || "stream_stop".equals(event)) && fields.size() == 1) {
            return new Frame(event, id, null, 0);
        }
        if ("stream_video".equals(event)) {
            boolean keyframe = "true".equals(fields.get("keyframe"));
            boolean rate = fields.containsKey("fps");
            if (!VIDEO_FIELDS.containsAll(fields.keySet()) || !(keyframe || rate)) throw new IOException();
            return new Frame(event, id, rate ? bounded(fields.get("fps"), 1, 30) : 0, keyframe);
        }
        String camera = fields.get("cameraId");
        if (camera == null || camera.trim().isEmpty() || camera.codePoints().anyMatch(Character::isISOControl)) {
            throw new IOException();
        }
        if ("stream".equals(event) && STREAM_FIELDS.containsAll(fields.keySet())) {
            String rate = fields.get("lookHz");
            return new Frame(event, id, camera, 0, bounded(fields.get("intervalMs"), 100, 60000),
                    bounded(fields.get("maxBytes"), 4096, MAX_JPEG), bounded(fields.get("maxMs"), 1000, 3600000),
                    "true".equals(fields.get("look")), rate == null ? null : bounded(rate, 1, 10),
                    !"false".equals(fields.get("frames")), video(fields));
        }
        if (!"capture".equals(event) || fields.size() != 3) throw new IOException();
        return new Frame(event, id, camera, Math.min(bounded(fields.get("remainingMs"), 1, Integer.MAX_VALUE),
                MAX_STILL_MS));
    }

    /** A stream's video settings: all of them, or none for JPEG frames alone. */
    private static AvcStream.Settings video(Map<String, String> fields) throws IOException {
        if (!fields.containsKey("video") && !fields.containsKey("fps") && !fields.containsKey("kbps")) return null;
        if (!VIDEO_MODE.equals(fields.get("video"))) throw new IOException();
        return new AvcStream.Settings(bounded(fields.get("fps"), 1, 30), bounded(fields.get("kbps"), 100, 4000));
    }

    private static int bounded(String text, int min, int max) throws IOException {
        if (text == null || !text.matches("[1-9][0-9]{0,8}")) throw new IOException();
        int value = Integer.parseInt(text);
        if (value < min || value > max) throw new IOException();
        return value;
    }

    private static Map<String, String> object(String data) throws IOException {
        Map<String, String> fields = new HashMap<>();
        if ("{}".equals(data)) return fields;
        if (!data.startsWith("{")) throw new IOException();
        Matcher field = FIELD.matcher(data);
        int offset = 1;
        while (field.region(offset, data.length()).lookingAt()) {
            String key = field.group(1);
            String value;
            if (NUMBERS.contains(key)) value = field.group(3);
            else if (BOOLEANS.contains(key)) value = field.group(4);
            else value = field.group(2) == null ? null : unescape(field.group(2));
            if (value == null || fields.put(key, value) != null) throw new IOException();
            offset = field.end();
            if ("}".equals(field.group(5)) && offset == data.length()) return fields;
            if (!",".equals(field.group(5))) break;
        }
        throw new IOException();
    }

    private static String unescape(String value) throws IOException {
        StringBuilder out = new StringBuilder();
        for (int index = 0; index < value.length(); index++) {
            char ch = value.charAt(index);
            if (ch != '\\') {
                out.append(ch);
                continue;
            }
            char next = value.charAt(++index);
            if (next == 'u') {
                out.append((char) Integer.parseInt(value.substring(index + 1, index + 5), 16));
                index += 4;
            } else if (next == '\\' || next == '\"' || next == '/') {
                out.append(next);
            } else {
                // Camera IDs and capture IDs never contain escaped controls.
                throw new IOException();
            }
        }
        return out.toString();
    }

    private static byte[] digest(byte[] bytes) throws GeneralSecurityException {
        return MessageDigest.getInstance("SHA-256").digest(bytes);
    }

    static String hex(byte[] bytes) {
        char[] encoded = new char[bytes.length * 2];
        for (int index = 0; index < bytes.length; index++) {
            encoded[index * 2] = HEX[(bytes[index] >>> 4) & 15];
            encoded[index * 2 + 1] = HEX[bytes[index] & 15];
        }
        return new String(encoded);
    }

    static final class Frame {
        final String event;
        final String id;
        final String camera;
        final int remaining;
        /** A stream's capture interval, JPEG byte budget and maximum duration, in ms and bytes. */
        final int interval;
        final int maxBytes;
        final int maxMs;
        final boolean look;
        final Integer lookHz;
        final boolean frames;
        /** A stream's H.264 beside its frames, or null. */
        final AvcStream.Settings video;
        /** What a running stream's video is asked for: a rate, unless 0, and a keyframe now. */
        final int fps;
        final boolean keyframe;

        Frame(String event, String id, String camera, int remaining) {
            this(event, id, camera, remaining, 0, 0, 0, false, null, true, null);
        }

        Frame(String event, String id, String camera, int remaining, int interval, int maxBytes, int maxMs,
                boolean look, Integer lookHz, boolean frames, AvcStream.Settings video) {
            this(event, id, camera, remaining, interval, maxBytes, maxMs, look, lookHz, frames, video, 0, false);
        }

        Frame(String event, String id, int fps, boolean keyframe) {
            this(event, id, null, 0, 0, 0, 0, false, null, true, null, fps, keyframe);
        }

        private Frame(String event, String id, String camera, int remaining, int interval, int maxBytes, int maxMs,
                boolean look, Integer lookHz, boolean frames, AvcStream.Settings video, int fps, boolean keyframe) {
            this.event = event;
            this.id = id;
            this.camera = camera;
            this.remaining = remaining;
            this.interval = interval;
            this.maxBytes = maxBytes;
            this.maxMs = maxMs;
            this.look = look;
            this.lookHz = lookHz;
            this.frames = frames;
            this.video = video;
            this.fps = fps;
            this.keyframe = keyframe;
        }
    }
}
