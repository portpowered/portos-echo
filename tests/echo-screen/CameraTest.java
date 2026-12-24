package org.portos.echoscreen;

import java.io.IOException;
import java.io.StringReader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Paths;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

public final class CameraTest {
    private static void check(boolean condition) {
        if (!condition) throw new AssertionError("native camera policy differs");
    }

    private static void declined(CameraWire wire, String frame) throws Exception {
        try {
            wire.frame(new StringReader(frame));
        } catch (IOException refused) {
            return;
        }
        throw new AssertionError("invalid camera frame accepted");
    }

    public static void main(String[] args) throws Exception {
        String nonce = "0123456789abcdef0123456789abcdef";
        CameraWire wire = new CameraWire(new Secret("synthetic-screen-pair"), nonce);
        List<String> vectors = Files.readAllLines(Paths.get(args[0]), StandardCharsets.UTF_8);
        check(wire.attach().equals(vectors.get(0).split("\t")[0]));
        for (int index = 1; index < 4; index++) {
            String[] fields = vectors.get(index).split("\t");
            String frame = sse(vectors.get(index));
            CameraWire.Frame verified = wire.frame(new StringReader(frame));
            check(fields[3].equals(verified.event));
            if (index == 2) {
                check(nonce.equals(verified.id) && "0".equals(verified.camera) && verified.remaining == 2999);
                declined(wire, frame.replace("2999", "2998"));
            }
            declined(wire, frame.replace("id: " + fields[0] + "\n", ""));
            declined(new CameraWire(new Secret("synthetic-screen-pair"), "00000000000000000000000000000000"),
                    frame);
        }
        byte[] busy = "{\"error\":\"busy\"}".getBytes(StandardCharsets.UTF_8);
        check(wire.result(nonce, "application/json", "", "", "", busy, null)
                .equals(vectors.get(4).split("\t")[0]));
        capture(wire, nonce, vectors.get(5).split("\t"));
        health(wire, nonce, vectors.get(6).split("\t"));
        replay(wire, sse(vectors.get(1)), sse(vectors.get(2)));
        stillBudget(nonce);
        streams(wire, nonce, vectors);
        lookOnly(wire, sse(vectors.get(11)));
        video(wire, nonce, vectors);
        replay(wire, sse(vectors.get(1)), sse(vectors.get(7)));
        pairing();
        System.out.println("camera JVM: signed vectors, capture report and decoded luma, stream events and frame"
                + " proofs, still budget 6000 kept and >10000 clamped, lookHz=1..10, frames=false reports camera_error"
                + " with 0 JPEG starts, replay refusal, pairing");
    }

    /** The capture report is signed after the digest; dropping or changing it breaks the proof. */
    private static void capture(CameraWire wire, String nonce, String[] vector) throws Exception {
        byte[] jpeg = {(byte) 255, (byte) 216, (byte) 255, (byte) 217};
        StillCapture.Capture report = report();
        check(report.header().equals(vector[9]));
        check(wire.result(nonce, "image/jpeg", "1440", "1080", "125", jpeg, report.header()).equals(vector[0]));
        check(!wire.result(nonce, "image/jpeg", "1440", "1080", "125", jpeg, null).equals(vector[0]));
        check("unknown".equals(StillCapture.Capture.ae(null)) && "unknown".equals(StillCapture.Capture.ae(9)));
        StillCapture.Result taken = StillCapture.Result.jpeg(jpeg, 1440, 1080, 125).reported(report);
        check(taken.capture == report && taken.jpeg == jpeg && taken.health == null);
        StillCapture.Result failed = StillCapture.Result.failure(StillCapture.Failure.CAMERA);
        check(failed.reported(report).capture == null);
    }

    /** The decoded size and luma of the sent JPEG follow the report and are signed with it. */
    private static void health(CameraWire wire, String nonce, String[] vector) throws Exception {
        byte[] jpeg = {(byte) 255, (byte) 216, (byte) 255, (byte) 217};
        int dark = 0xff424242;
        int light = 0xffaaaaaa;
        StillCapture.Capture report = report();
        report.health = StillCapture.Health.measure(1440, 1080, new int[] {dark, light, dark, light, 7}, 4);
        check(report.health.lumaMean == 118 && report.health.lumaSd == 52);
        check(report.header().equals(vector[9]));
        check(wire.result(nonce, "image/jpeg", "1440", "1080", "125", jpeg, report.header()).equals(vector[0]));
        StillCapture.Health black = StillCapture.Health.measure(4, 4, new int[] {0xff000000}, 1);
        check(black.lumaMean == 0 && black.lumaSd == 0);
        StillCapture.Health white = StillCapture.Health.measure(4, 4, new int[] {0xffffffff, 0xffffffff}, 2);
        check(white.lumaMean == 255 && white.lumaSd == 0);
        StillCapture.Health red = StillCapture.Health.measure(4, 4, new int[] {0xffff0000}, 1);
        check(red.lumaMean == 76);
        check(StillCapture.Health.measure(4, 4, new int[] {0}, 0) == null);
        check(StillCapture.Health.measure(4, 4, new int[] {0}, 2) == null);
        check(StillCapture.Health.measure(0, 4, new int[] {0}, 1) == null);
        StillCapture.Health measured = StillCapture.Health.measure(1440, 1080, new int[] {dark}, 1);
        StillCapture.Result taken = StillCapture.Result.jpeg(jpeg, 1440, 1080, 125, measured);
        check(taken.health == measured && taken.reported(report).health == measured);
    }

    /** A still takes the bridge's deadline up to MAX_STILL_MS, a slow board's 6 s whole; more is clamped. */
    private static void stillBudget(String nonce) throws Exception {
        String capture = "{\"cameraId\":\"0\",\"captureId\":\"" + nonce + "\",\"remainingMs\":";
        check(CameraWire.MAX_STILL_MS == 10000 && "X-Echo-Camera-Still-Max-Ms".equals(CameraWire.STILL_MAX));
        check(CameraWire.decode("capture", capture + "6000}").remaining == 6000);
        check(CameraWire.decode("capture", capture + "10000}").remaining == 10000);
        check(CameraWire.decode("capture", capture + "10001}").remaining == 10000);
        check(CameraWire.decode("capture", capture + "999999999}").remaining == 10000);
        for (String refused : Arrays.asList("0}", "06000}", "\"6000\"}", "1000000000}")) {
            try {
                CameraWire.decode("capture", capture + refused);
                throw new AssertionError("malformed still budget accepted");
            } catch (IOException expected) {
                // Only a canonical positive count is a budget.
            }
        }
    }

    /** Stream events decode within the wire's bounds; each frame and the end report carry their own proof. */
    private static void streams(CameraWire wire, String nonce, List<String> vectors) throws Exception {
        String opened = sse(vectors.get(7));
        CameraWire.Frame stream = wire.frame(new StringReader(opened));
        check("stream".equals(stream.event) && nonce.equals(stream.id) && "0".equals(stream.camera)
                && stream.interval == 1000 && stream.maxBytes == 49152 && stream.maxMs == 1800000);
        check(!stream.look && stream.lookHz == null && stream.frames);
        declined(wire, opened.replace("1000", "1001"));
        CameraWire.Frame stop = wire.frame(new StringReader(sse(vectors.get(8))));
        check("stream_stop".equals(stop.event) && nonce.equals(stop.id) && stop.camera == null);
        String id = "\"streamId\":\"" + nonce + "\"";
        String valid = "{\"cameraId\":\"0\",\"intervalMs\":1000,\"maxBytes\":49152,\"maxMs\":1800000," + id + "}";
        check(CameraWire.decode("stream", valid).maxMs == 1800000);
        for (String refused : Arrays.asList(valid.replace("1000,", "99,"), valid.replace("1000,", "60001,"),
                valid.replace("49152", "4095"), valid.replace("1800000", "3600001"), valid.replace("1000,", "\"1000\","),
                valid.replace(",\"maxMs\":1800000", ""), valid.replace("streamId", "captureId"),
                "{\"captureId\":\"" + nonce + "\"}")) {
            try {
                CameraWire.decode(refused.startsWith("{\"captureId") ? "stream_stop" : "stream", refused);
                throw new AssertionError("stream event outside the wire accepted");
            } catch (java.io.IOException expected) {
                // Bounds, types and the stream's own ID key are part of the wire.
            }
        }
        byte[] jpeg = {(byte) 255, (byte) 216, (byte) 255, (byte) 217};
        String[] frame = vectors.get(9).split("\t");
        check(wire.frame(nonce, 7, "image/jpeg", "640", "480", "125", jpeg).equals(frame[0]));
        check(!wire.frame(nonce, 8, "image/jpeg", "640", "480", "125", jpeg).equals(frame[0]));
        byte[] ended = "{\"error\":\"camera_error\"}".getBytes(StandardCharsets.UTF_8);
        check(wire.frame(nonce, 8, "application/json", "", "", "", ended).equals(vectors.get(10).split("\t")[0]));
    }

    /** The video mode's settings, requests, batch and refusal; an event without the mode is the older one. */
    private static void video(CameraWire wire, String nonce, List<String> vectors) throws Exception {
        CameraWire.Frame stream = wire.frame(new StringReader(sse(vectors.get(12))));
        check(stream.interval == 1000 && stream.frames && stream.video.fps == 30 && stream.video.kbps == 1000);
        check(wire.frame(new StringReader(sse(vectors.get(7)))).video == null);
        CameraWire.Frame rate = wire.frame(new StringReader(sse(vectors.get(13))));
        check("stream_video".equals(rate.event) && nonce.equals(rate.id) && rate.fps == 15 && !rate.keyframe);
        CameraWire.Frame key = wire.frame(new StringReader(sse(vectors.get(14))));
        check(key.fps == 0 && key.keyframe);
        String valid = vectors.get(12).split("\t")[4];
        String asked = vectors.get(13).split("\t")[4];
        for (String refused : Arrays.asList(valid.replace("h264", "vp8"), valid.replace(",\"video\":\"h264\"", ""),
                valid.replace("\"fps\":30,", ""), valid.replace("\"fps\":30", "\"fps\":31"),
                valid.replace("\"kbps\":1000", "\"kbps\":99"), valid.replace("\"kbps\":1000", "\"kbps\":4001"),
                asked.replace("\"fps\":15,", ""), asked.replace("15", "31"),
                asked.replace("\"fps\":15", "\"keyframe\":false"), asked.replace("\"fps\":15", "\"kbps\":500"))) {
            try {
                CameraWire.decode(refused.contains("cameraId") ? "stream" : "stream_video", refused);
                throw new AssertionError("video event outside the wire accepted: " + refused);
            } catch (IOException expected) {
                // The mode comes whole and within its bounds, or not at all.
            }
        }
        byte[] batch = java.nio.ByteBuffer.allocate(38)
                .putInt(6).put((byte) 1).putLong(1000000).put(new byte[] {0, 0, 0, 1, 0x67, 0x42})
                .putInt(6).put((byte) 0).putLong(1033333).put(new byte[] {0, 0, 0, 1, 0x41, (byte) 0x9a}).array();
        check(wire.video(nonce, 9, batch).equals(vectors.get(15).split("\t")[0]));
        byte[] refusal = "{\"video\":\"no_encoder\"}".getBytes(StandardCharsets.UTF_8);
        check(wire.frame(nonce, 10, "application/json", "", "", "", refusal).equals(vectors.get(16).split("\t")[0]));
    }

    private static void lookOnly(CameraWire wire, String signed) throws Exception {
        CameraWire.Frame frame = wire.frame(new StringReader(signed));
        check("stream".equals(frame.event) && wire.nonce.equals(frame.id) && "0".equals(frame.camera)
                && frame.look && frame.lookHz == 2 && !frame.frames);
        declined(wire, signed.replace("\"lookHz\":2", "\"lookHz\":3"));
        declined(wire, signed.replace("\"frames\":false", "\"frames\":true"));
        String data = signed.split("\n")[2].substring("data: ".length());
        for (int rate : new int[] {1, 10}) {
            check(CameraWire.decode("stream", data.replace("\"lookHz\":2", "\"lookHz\":" + rate)).lookHz == rate);
        }
        for (String refused : Arrays.asList(data.replace("\"lookHz\":2", "\"lookHz\":0"),
                data.replace("\"lookHz\":2", "\"lookHz\":11"), data.replace("\"lookHz\":2", "\"lookHz\":\"2\""),
                data.replace("\"look\":true", "\"look\":1"), data.replace("\"frames\":false", "\"frames\":\"false\""),
                data.replace("\"look\":true", "\"unrelated\":\"x\""))) {
            try {
                CameraWire.decode("stream", refused);
                throw new AssertionError("invalid stream options accepted");
            } catch (IOException expected) {
                // Malformed options never select a capture path.
            }
        }
        captureSelection(frame, CameraWire.decode("stream", data.replace("\"frames\":false", "\"frames\":true")));
    }

    private static void captureSelection(CameraWire.Frame lookOnly, CameraWire.Frame withFrames) {
        int[] starts = {0};
        Runnable startJpeg = () -> starts[0]++;
        List<StillCapture.Failure> failures = new ArrayList<>();
        NativeCameraClient.selectStreamCapture(lookOnly.frames, startJpeg, failures::add);
        check(starts[0] == 0 && failures.equals(Arrays.asList(StillCapture.Failure.CAMERA)));
        NativeCameraClient.selectStreamCapture(withFrames.frames, startJpeg, failures::add);
        check(starts[0] == 1 && failures.equals(Arrays.asList(StillCapture.Failure.CAMERA)));
    }

    private static StillCapture.Capture report() {
        StillCapture.Capture report = new StillCapture.Capture();
        report.ae = StillCapture.Capture.ae(2);
        report.warmup = "converged";
        report.frames = 7;
        report.exposureNs = 33333333;
        report.iso = 400;
        report.open = 120;
        report.configured = 310;
        report.settled = 820;
        report.captured = 1150;
        report.encoded = 1400;
        report.sourceWidth = 2560;
        report.sourceHeight = 1920;
        return report;
    }

    private static String sse(String vector) {
        String[] fields = vector.split("\t");
        return "event: " + fields[3] + "\nid: " + fields[0] + "\ndata: " + fields[4] + "\n\n";
    }

    private static void replay(CameraWire wire, String ready, String capture) throws Exception {
        try {
            wire.new Stream().next(new StringReader(capture));
            throw new AssertionError("capture preceded signed ready");
        } catch (IOException refused) {
            // The first authenticated event must establish the stream.
        }
        CameraWire.Stream stream = wire.new Stream();
        StringReader frames = new StringReader(ready + capture + capture);
        check("ready".equals(stream.next(frames).event));
        check(!"ready".equals(stream.next(frames).event));
        try {
            stream.next(frames);
            throw new AssertionError("replayed capture accepted");
        } catch (IOException refused) {
            // The authenticated capture ID is single-use within its session.
        }
    }

    private static void pairing() {
        String query = "/?events=%2Fevents%3Ftoken%3Dsample%252Bsynthetic"
                + "&actions=%2Factions%3Ftoken%3Dsample%252Bsynthetic";
        CameraPairing paired = CameraPairing.parse(new Secret("http://127.0.0.1:16900" + query));
        check(paired != null && paired.origin.equals("http://127.0.0.1:16900")
                && paired.token.expose().equals("sample+synthetic"));
        for (String rejected : Arrays.asList("localhost:16900", "127.0.0.1:0", "user@127.0.0.1:16900")) {
            check(CameraPairing.parse(new Secret("http://" + rejected + query)) == null);
        }
        check(CameraPairing.parse(new Secret("http://127.0.0.1:16900" + query + "&events=other")) == null);
        check(CameraPairing.parse(new Secret("http://127.0.0.1:16900" + query.replace("%2Factions", "%2Fevents"))) == null);
    }
}
