package org.portos.echoscreen;

import com.sun.net.httpserver.HttpExchange;
import com.sun.net.httpserver.HttpServer;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import javax.crypto.Mac;
import javax.crypto.spec.SecretKeySpec;

/** The camera client's video over a loopback bridge: attach, batches, requests, a still's pause, refusal and stop. */
public final class NativeCameraVideoTest {
    private static final String TOKEN = "SYNTHETIC_VALUE";
    private static final String ID = "0123456789abcdef0123456789abcdef";
    private static final String STILL = "fedcba9876543210fedcba9876543210";
    private static final byte[] KEY = {0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x65, 2};

    private static void check(boolean condition) {
        if (!condition) throw new AssertionError("native camera video differs");
    }

    private static <T> T take(BlockingQueue<T> queue) throws InterruptedException {
        T next = queue.poll(20, TimeUnit.SECONDS);
        check(next != null);
        return next;
    }

    public static void main(String[] args) throws Exception {
        Bridge bridge = new Bridge();
        Cameras cameras = new Cameras();
        String page = "http://127.0.0.1:" + bridge.server.getAddress().getPort()
                + "/?events=%2Fevents%3Ftoken%3D" + TOKEN + "&actions=%2Factions%3Ftoken%3D" + TOKEN;
        NativeCameraClient client = new NativeCameraClient(CameraPairing.parse(new Secret(page)), cameras.still,
                cameras.streams);
        client.start();
        try {
            check("h264".equals(take(bridge.attached)));
            bridge.event("ready", "{}");
            bridge.event("stream", "{\"cameraId\":\"0\",\"fps\":30,\"intervalMs\":1000,\"kbps\":1000,"
                    + "\"maxBytes\":49152,\"maxMs\":60000,\"streamId\":\"" + ID + "\",\"video\":\"h264\"}");
            StreamCapture.Sink first = take(cameras.sinks);
            check("rate 30".equals(take(cameras.asked)));
            first.unit(new AvcStream.Unit(KEY, true, 1000));
            check(take(bridge.posted).equals("video 1 " + (VideoUplink.UNIT_HEADER + KEY.length)));

            bridge.event("stream_video", "{\"fps\":15,\"streamId\":\"" + ID + "\"}");
            check("rate 15".equals(take(cameras.asked)));
            bridge.event("stream_video", "{\"keyframe\":true,\"streamId\":\"" + ID + "\"}");
            check("keyframe".equals(take(cameras.asked)));

            // A still pauses the camera; the paused capture's last unit goes nowhere.
            bridge.event("capture", "{\"cameraId\":\"0\",\"captureId\":\"" + STILL + "\",\"remainingMs\":2999}");
            StillCapture.Complete still = take(cameras.stills);
            check("close".equals(take(cameras.asked)));
            first.unit(new AvcStream.Unit(KEY, true, 2000));
            still.result(StillCapture.Result.failure(StillCapture.Failure.CAMERA));
            StreamCapture.Sink resumed = take(cameras.sinks);
            check("rate 15".equals(take(cameras.asked)));
            resumed.unit(new AvcStream.Unit(KEY, true, 3000));
            check(take(bridge.posted).startsWith("video 2 "));

            resumed.videoRefused(AvcStream.Refusal.ENCODER);
            resumed.unit(new AvcStream.Unit(KEY, true, 4000));
            check(take(bridge.posted).equals("frame 1 {\"video\":\"encoder\"}"));
            resumed.frame(new StreamCapture.Frame(new byte[] {(byte) 255, (byte) 216}, 640, 480, 5));
            check(take(bridge.posted).equals("frame 2 image/jpeg"));

            bridge.event("stream_stop", "{\"streamId\":\"" + ID + "\"}");
            check("close".equals(take(cameras.asked)));
            check(bridge.posted.isEmpty() && cameras.asked.isEmpty());
        } finally {
            client.close();
            bridge.close();
        }
        System.out.println("native camera video JVM: mode offered, signed batches numbered across a still,"
                + " rate kept, refusal leaves the JPEG frames, stop closes the capture");
    }

    /** The still and stream cameras, which only record what the client asks. */
    private static final class Cameras {
        final BlockingQueue<StreamCapture.Sink> sinks = new LinkedBlockingQueue<>();
        final BlockingQueue<StillCapture.Complete> stills = new LinkedBlockingQueue<>();
        final BlockingQueue<String> asked = new LinkedBlockingQueue<>();
        final StillCapture still = new StillCapture() {
            @Override public Cancel start(String id, int timeout, Complete complete) {
                stills.add(complete);
                return () -> { };
            }
            @Override public void warm(String id) { }
        };
        final StreamCapture streams = (id, request, sink) -> {
            check(request.video.fps == 30 && request.video.kbps == 1000 && request.interval == 1000);
            sinks.add(sink);
            return new StreamCapture.Running() {
                @Override public void keyframe() { asked.add("keyframe"); }
                @Override public void rate(int fps) { asked.add("rate " + fps); }
                @Override public void close() { asked.add("close"); }
            };
        };
    }

    /** A bridge that checks each upload's proof and records what it held. */
    private static final class Bridge {
        final BlockingQueue<String> attached = new LinkedBlockingQueue<>();
        final BlockingQueue<String> posted = new LinkedBlockingQueue<>();
        final ExecutorService threads = Executors.newCachedThreadPool();
        final HttpServer server;
        private volatile OutputStream events;
        private volatile String nonce;

        Bridge() throws IOException {
            server = HttpServer.create(new InetSocketAddress(InetAddress.getByName("127.0.0.1"), 0), 0);
            server.setExecutor(threads);
            server.createContext("/camera/v1/events", exchange -> {
                nonce = exchange.getRequestHeaders().getFirst(CameraWire.NONCE);
                exchange.getResponseHeaders().set("Content-Type", "text/event-stream");
                exchange.sendResponseHeaders(200, 0);
                events = exchange.getResponseBody();
                attached.add(String.valueOf(exchange.getRequestHeaders().getFirst(CameraWire.VIDEO)));
            });
            server.createContext("/camera/v1/results/", exchange -> {
                body(exchange);
                exchange.sendResponseHeaders(204, -1);
                exchange.close();
            });
            server.createContext("/camera/v1/frames/" + ID, this::upload);
            server.start();
        }

        private void upload(HttpExchange exchange) throws IOException {
            byte[] body = body(exchange);
            String content = exchange.getRequestHeaders().getFirst("Content-Type");
            String proof = exchange.getRequestHeaders().getFirst(CameraWire.PROOF);
            long seq = Long.parseLong(exchange.getRequestHeaders().getFirst("X-Echo-Camera-Seq"));
            String seen;
            try {
                CameraWire wire = new CameraWire(new Secret(TOKEN), nonce);
                if (VideoUplink.CONTENT_TYPE.equals(content)) {
                    seen = proof.equals(wire.video(ID, seq, body)) ? "video " + seq + " " + body.length : "forged";
                } else if ("image/jpeg".equals(content)) {
                    seen = "frame " + seq + " " + content;
                } else {
                    seen = proof.equals(wire.frame(ID, seq, content, "", "", "", body))
                            ? "frame " + seq + " " + new String(body, StandardCharsets.UTF_8) : "forged";
                }
            } catch (java.security.GeneralSecurityException broken) {
                seen = "broken";
            }
            exchange.sendResponseHeaders(204, -1);
            exchange.close();
            posted.add(seen);
        }

        private static byte[] body(HttpExchange exchange) throws IOException {
            ByteArrayOutputStream all = new ByteArrayOutputStream();
            byte[] part = new byte[4096];
            try (InputStream input = exchange.getRequestBody()) {
                for (int read = input.read(part); read >= 0; read = input.read(part)) all.write(part, 0, read);
            }
            return all.toByteArray();
        }

        void event(String name, String data) throws Exception {
            byte[] key = MessageDigest.getInstance("SHA-256").digest(TOKEN.getBytes(StandardCharsets.UTF_8));
            Mac mac = Mac.getInstance("HmacSHA256");
            mac.init(new SecretKeySpec(key, "HmacSHA256"));
            byte[] proof = mac.doFinal(String.join("\n", Arrays.asList("echo-screen-camera/v1", "bridge", nonce,
                    "event", name, data)).getBytes(StandardCharsets.UTF_8));
            events.write(("event: " + name + "\nid: " + CameraWire.hex(proof) + "\ndata: " + data + "\n\n")
                    .getBytes(StandardCharsets.UTF_8));
            events.flush();
        }

        void close() {
            server.stop(0);
            threads.shutdownNow();
        }
    }
}
