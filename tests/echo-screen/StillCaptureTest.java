package org.portos.echoscreen;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.function.BiConsumer;
import java.util.function.Consumer;

/** The single still: admission, warm-up, report, failures, cancellation and release order. */
public final class StillCaptureTest {
    private static final List<String> RELEASED = Arrays.asList("session", "device", "warmup", "reader");
    private static final int CONVERGED = 2;
    private static final int SEARCHING = 1;

    private static void check(boolean condition) {
        if (!condition) throw new AssertionError("native still capture policy differs");
    }

    public static void main(String[] args) {
        modes();
        admission();
        warmupEnds();
        reportOrder();
        failures();
        cancellation();
        legacyAlone();
        described();
        warmedAtAttach();
        System.out.println("still capture JVM: full-view mode, zero opens on refusal, warm-up ends on converged/"
                + "frames=" + StillCapture.SingleShot.FRAME_CAP + "/reserve=" + StillCapture.SingleShot.STILL_RESERVE
                + "ms (" + StillCapture.SingleShot.reserve(5500) + "ms of a 5500ms budget), signed report fields,"
                + " typed failures, deadline, release session>device>warmup>reader, LEGACY JPEG alone when the warm-up"
                + " is refused, camera id/facing/level/advertised sizes in the report, characteristics read at attach"
                + " only when the bridge names the camera");
    }

    private static void modes() {
        List<StillCapture.Mode> echo = new ArrayList<>();
        for (int[] size : new int[][] {{320, 240}, {640, 480}, {1280, 720}, {1920, 1088}, {2560, 1920},
                {3264, 2448}, {3840, 2160}, {4096, 2304}, {4096, 3072}, {4224, 3136}}) {
            echo.add(new StillCapture.Mode(size[0], size[1]));
        }
        StillCapture.Mode full = StillCapture.Mode.choose(echo);
        check(full.width == 2560 && full.height == 1920 && full.outputWidth == 1440 && full.outputHeight == 1080
                && full.scaled());
        echo.remove(4);
        StillCapture.Mode fallback = StillCapture.Mode.choose(echo);
        check(fallback.width == 1280 && fallback.height == 720 && !fallback.scaled());
        StillCapture.Mode best = new StillCapture.Mode(1920, 1080);
        check(StillCapture.Mode.largest(Arrays.asList(new StillCapture.Mode(2000, 1080),
                new StillCapture.Mode(1440, 1080), new StillCapture.Mode(1920, 1081), best)) == best);
        check(StillCapture.Mode.choose(Arrays.asList(new StillCapture.Mode(0, 100),
                new StillCapture.Mode(10, 1200))) == null);
        // An Echo Show 5's LEGACY JPEG sizes (its Camera1 picture sizes): the full 4:3 view scales from 1600x1200.
        List<StillCapture.Mode> legacy = new ArrayList<>();
        for (int[] size : new int[][] {{320, 240}, {640, 480}, {1024, 768}, {1280, 720}, {1280, 768}, {1280, 960},
                {1600, 1200}}) {
            legacy.add(new StillCapture.Mode(size[0], size[1]));
        }
        StillCapture.Mode view = StillCapture.Mode.choose(legacy);
        check(view.width == 1600 && view.height == 1200 && view.outputWidth == 1440 && view.outputHeight == 1080
                && view.scaled());
        legacy.remove(6);
        StillCapture.Mode under = StillCapture.Mode.choose(legacy);
        check(under.width == 1280 && under.height == 960 && !under.scaled());
        // The nearest 4:3 source wins; a source of exactly 1440x1080 is sent as it is.
        StillCapture.Mode nearest = StillCapture.Mode.choose(Arrays.asList(new StillCapture.Mode(2048, 1536),
                new StillCapture.Mode(1920, 1440), new StillCapture.Mode(4096, 3072)));
        check(nearest.width == 1920 && nearest.height == 1440 && nearest.outputWidth == 1440);
        check(!StillCapture.Mode.choose(Arrays.asList(new StillCapture.Mode(1440, 1080),
                new StillCapture.Mode(1600, 1200))).scaled());
        byte[] jpeg = {(byte) 255, (byte) 216, (byte) 255, (byte) 217};
        check(StillCapture.Result.jpeg(jpeg, 1920, 1080, 125).jpeg == jpeg);
        check(StillCapture.Result.jpeg(jpeg, 1921, 1080, 125).failure == StillCapture.Failure.CAMERA);
    }

    private static void admission() {
        Fake fake = new Fake();
        fake.start("invalid", 3000);
        fake.assertFailure(StillCapture.Failure.CAMERA);
        fake.permitted = false;
        fake.start("0", 3000);
        fake.assertFailure(StillCapture.Failure.PERMISSION);
        fake.permitted = true;
        fake.start("0", 0);
        fake.assertFailure(StillCapture.Failure.TIMEOUT);
        check(fake.opens == 0 && fake.exposures == 0 && fake.closed.isEmpty());
        fake.full = true;
        fake.start("0", 3000);
        fake.clock.advance(100);
        fake.deviceReady.accept(fake.device);
        fake.clock.advance(200);
        fake.sessionReady.accept(fake.session);
        fake.clock.advance(400);
        fake.frame.completed(SEARCHING);
        fake.frame.completed(CONVERGED);
        fake.frame.completed(CONVERGED);
        check(fake.exposures == 1 && fake.warms == 1);
        fake.clock.advance(300);
        fake.exposed.completed(CONVERGED, 33333333L, 400);
        fake.imageReady.run();
        fake.imageReady.run();
        StillCapture.Result result = fake.assertJpeg(1440, 1080);
        check(result.capture.header().equals("ae=converged;warmup=converged;frames=2;exposure_ns=33333333;iso=400;"
                + "open_ms=100;configured_ms=300;settled_ms=700;captured_ms=1000;encoded_ms=1000;source=2560x1920"));
        check(fake.opens == 1 && fake.reads == 1 && fake.closed.equals(RELEASED) && fake.clock.delayed.isEmpty());
    }

    /** Converged, the frame cap and the time reserve each still take the picture and say why. */
    private static void warmupEnds() {
        Fake fake = new Fake();
        fake.start("0", 3000);
        fake.configure();
        for (int frame = 1; frame < StillCapture.SingleShot.FRAME_CAP; frame++) fake.frame.completed(SEARCHING);
        check(fake.exposures == 0);
        fake.frame.completed(null);
        check(fake.exposures == 1);
        fake.take(SEARCHING);
        StillCapture.Result capped = fake.assertJpeg(1920, 1080);
        check(capped.capture.warmup.equals("frames") && capped.capture.ae.equals("searching")
                && capped.capture.frames == StillCapture.SingleShot.FRAME_CAP);

        fake.start("0", 3000);
        fake.configure();
        fake.frame.completed(SEARCHING);
        fake.clock.advance(3000 - StillCapture.SingleShot.STILL_RESERVE - 1);
        check(fake.exposures == 1);
        fake.clock.advance(1);
        check(fake.exposures == 2);
        fake.frame.completed(CONVERGED);
        fake.take(null);
        StillCapture.Result reserved = fake.assertJpeg(1920, 1080);
        check(reserved.capture.warmup.equals("reserve") && reserved.capture.ae.equals("unknown")
                && reserved.capture.frames == 1 && reserved.capture.settled == 2000);
        check(fake.closed.equals(concat(RELEASED, RELEASED)));

        // A slow board's longer budget keeps a third of it for the still, not 1 s (cronos, 2026-12-23).
        check(StillCapture.SingleShot.reserve(3000) == 1000 && StillCapture.SingleShot.reserve(2500) == 1000
                && StillCapture.SingleShot.reserve(5500) == 1833 && StillCapture.SingleShot.reserve(6000) == 2000);
        fake.start("0", 5500);
        fake.clock.advance(300);
        fake.configure();
        for (int frame = 1; frame < 10; frame++) fake.frame.completed(SEARCHING);
        fake.clock.advance(5500 - 1833 - 300 - 1);
        check(fake.exposures == 2);
        fake.clock.advance(1);
        check(fake.exposures == 3);
        fake.take(SEARCHING);
        StillCapture.Result slow = fake.assertJpeg(1920, 1080);
        check(slow.capture.warmup.equals("reserve") && slow.capture.frames == 9 && slow.capture.settled == 3667);
    }

    /** Once per attach the client reads the camera the bridge names; a muted or older bridge names none. */
    private static void warmedAtAttach() {
        List<String> warmed = new ArrayList<>();
        StillCapture camera = new StillCapture() {
            @Override public StillCapture.Cancel start(String id, int timeout, StillCapture.Complete complete) {
                throw new AssertionError("a warm-up never starts a still");
            }
            @Override public void warm(String id) {
                warmed.add(id);
            }
        };
        check("X-Echo-Camera-Warm".equals(CameraWire.WARM));
        NativeCameraClient.warm(camera, "0");
        check(warmed.equals(Collections.singletonList("0")));
        for (String refused : new String[] {null, "", "0;x=1", "a b", "12345678901234567"}) {
            NativeCameraClient.warm(camera, refused);
        }
        check(warmed.size() == 1);
    }

    /** The image may arrive before its capture result; the result is sent once both are in. */
    private static void reportOrder() {
        Fake fake = new Fake();
        fake.start("0", 3000);
        fake.configure();
        fake.frame.completed(CONVERGED);
        fake.imageReady.run();
        check(fake.results.isEmpty() && fake.closed.isEmpty());
        fake.exposed.completed(CONVERGED, null, null);
        fake.exposed.completed(CONVERGED, 1L, 1);
        StillCapture.Result result = fake.assertJpeg(1920, 1080);
        check(result.capture.exposureNs == 0 && result.capture.iso == 0 && fake.closed.equals(RELEASED));
    }

    private static void failures() {
        Fake fake = new Fake();
        fake.start("0", 3000);
        fake.deviceFailed.accept(fake.device, StillCapture.Failure.BUSY);
        fake.assertFailure(StillCapture.Failure.BUSY);
        check(fake.exposures == 0 && fake.closed.equals(Arrays.asList("device", "warmup", "reader")));

        fake.closed.clear();
        fake.failDeviceClose = true;
        fake.start("0", 3000);
        fake.deviceReady.accept(fake.device);
        fake.sessionFailed.accept(fake.session);
        fake.assertFailure(StillCapture.Failure.CAMERA);
        check(fake.exposures == 0 && fake.closed.equals(RELEASED));
        fake.failDeviceClose = false;

        fake.closed.clear();
        fake.failWarm = true;
        fake.start("0", 3000);
        fake.configure();
        fake.assertFailure(StillCapture.Failure.CAMERA);
        check(fake.exposures == 0 && fake.closed.equals(RELEASED));
        fake.failWarm = false;

        fake.closed.clear();
        fake.start("0", 3000);
        fake.configure();
        fake.frame.completed(CONVERGED);
        fake.exposureFailed.run();
        fake.assertFailure(StillCapture.Failure.CAMERA);
        check(fake.exposures == 1 && fake.closed.equals(RELEASED));

        fake.closed.clear();
        fake.start("0", 3000);
        fake.configure();
        fake.frame.completed(CONVERGED);
        fake.clock.advance(2999);
        check(fake.results.isEmpty() && fake.closed.isEmpty());
        fake.clock.advance(1);
        fake.imageReady.run();
        fake.assertFailure(StillCapture.Failure.TIMEOUT);
        check(fake.opens == 5 && fake.exposures == 2 && fake.reads == 0 && fake.closed.equals(RELEASED));
    }

    private static void cancellation() {
        Fake fake = new Fake();
        fake.start("0", 3000).close();
        fake.clock.run();
        check(fake.closed.equals(Arrays.asList("warmup", "reader")));
        fake.deviceReady.accept(fake.device);
        check(fake.closed.equals(Arrays.asList("warmup", "reader", "device")) && fake.sessionReady == null);

        fake.closed.clear();
        StillCapture.Cancel configuring = fake.start("0", 3000);
        fake.deviceReady.accept(fake.device);
        configuring.close();
        fake.clock.run();
        fake.sessionReady.accept(fake.session);
        check(fake.closed.equals(Arrays.asList("device", "warmup", "reader", "session")) && fake.warms == 0);

        fake.closed.clear();
        StillCapture.Cancel warming = fake.start("0", 3000);
        fake.configure();
        fake.frame.completed(SEARCHING);
        StillCapture.Frame staleFrame = fake.frame;
        warming.close();
        fake.clock.run();
        staleFrame.completed(CONVERGED);
        fake.clock.advance(3000);
        check(fake.closed.equals(RELEASED) && fake.exposures == 0 && fake.results.isEmpty());

        fake.closed.clear();
        StillCapture.Cancel exposing = fake.start("0", 3000);
        fake.configure();
        fake.frame.completed(CONVERGED);
        Runnable staleImage = fake.imageReady;
        exposing.close();
        fake.clock.run();
        check(fake.closed.equals(RELEASED) && fake.results.isEmpty());

        fake.closed.clear();
        fake.start("0", 3000);
        fake.configure();
        staleImage.run();
        check(fake.closed.isEmpty() && fake.results.isEmpty() && fake.reads == 0);
        fake.frame.completed(CONVERGED);
        fake.take(CONVERGED);
        fake.assertJpeg(1920, 1080);
        check(fake.opens == 5 && fake.exposures == 2 && fake.reads == 1 && fake.closed.equals(RELEASED));
    }

    /** LEGACY refused the JPEG beside the warm-up: the JPEG is configured alone and taken at once; a second refusal fails. */
    private static void legacyAlone() {
        Fake fake = new Fake();
        fake.legacy = true;
        fake.start("0", 3000);
        fake.clock.advance(100);
        fake.deviceReady.accept(fake.device);
        fake.sessionFailed.accept(fake.session);
        check(fake.results.isEmpty() && fake.closed.equals(Arrays.asList("session")) && fake.configured.size() == 2
                && fake.configured.get(0) != null && fake.configured.get(1) == null);
        fake.clock.advance(200);
        fake.sessionReady.accept(fake.session);
        check(fake.warms == 0 && fake.exposures == 1);
        fake.take(null);
        StillCapture.Result alone = fake.assertJpeg(1920, 1080);
        check(alone.capture.warmup.equals("none") && alone.capture.frames == 0 && alone.capture.configured == 300
                && alone.capture.settled == 300);
        check(fake.closed.equals(concat(Arrays.asList("session"), RELEASED)) && fake.clock.delayed.isEmpty());

        fake.closed.clear();
        fake.start("0", 3000);
        fake.deviceReady.accept(fake.device);
        fake.sessionFailed.accept(fake.session);
        fake.sessionFailed.accept(fake.session);
        fake.assertFailure(StillCapture.Failure.CAMERA);
        check(fake.closed.equals(concat(Arrays.asList("session", "session"), Arrays.asList("device", "warmup",
                "reader"))) && fake.exposures == 1);
    }

    /** The report names the opened camera and its advertised sizes, largest first; plain ids only. */
    private static void described() {
        Fake fake = new Fake();
        fake.description = CameraDescription.of("0", 0, 2);
        fake.start("0", 3000);
        fake.configure();
        fake.frame.completed(CONVERGED);
        fake.take(CONVERGED);
        StillCapture.Result result = fake.assertJpeg(1920, 1080);
        check(result.capture.header().endsWith(";source=1920x1080;camera=0;facing=front;level=legacy;"
                + "jpeg_sizes=4000x3000,1920x1080,640x480"));

        CameraDescription unknown = CameraDescription.of("cam_1.b-2", null, 9);
        check(unknown.facing.equals("unknown") && unknown.level.equals("unknown"));
        check(CameraDescription.of("1", 1, 1).level.equals("full") && CameraDescription.of("1", 2, 4).facing.equals("external"));
        for (String refused : new String[] {null, "", "0;x=1", "a b", "12345678901234567"}) {
            check(CameraDescription.of(refused, 0, 0) == null);
        }
        List<StillCapture.Mode> many = new ArrayList<>();
        for (int side = 1; side <= CameraDescription.MAX_SIZES + 4; side++) many.add(new StillCapture.Mode(side * 4, side * 3));
        String fields = CameraDescription.of("0", 0, 0).fields(many);
        check(fields.split(",").length == CameraDescription.MAX_SIZES && fields.contains("jpeg_sizes=80x60,76x57,")
                && !fields.contains(",16x12"));
    }

    private static List<String> concat(List<String> first, List<String> second) {
        List<String> joined = new ArrayList<>(first);
        joined.addAll(second);
        return joined;
    }

    private static final class Delayed {
        final Runnable task;
        final long at;

        Delayed(Runnable task, long at) {
            this.task = task;
            this.at = at;
        }
    }

    private static final class Clock implements StillCapture.Scheduler {
        final ArrayDeque<Runnable> tasks = new ArrayDeque<>();
        final List<Delayed> delayed = new ArrayList<>();
        long now;

        @Override public long now() { return now; }
        @Override public void post(Runnable task) { tasks.add(task); }
        @Override public void postDelayed(Runnable task, long delay) { delayed.add(new Delayed(task, now + delay)); }
        @Override public void remove(Runnable task) { delayed.removeIf(entry -> entry.task == task); }

        void run() {
            while (!tasks.isEmpty()) tasks.remove().run();
        }

        void advance(long elapsed) {
            now += elapsed;
            for (;;) {
                Delayed due = null;
                for (Delayed entry : delayed) if (entry.at <= now && (due == null || entry.at < due.at)) due = entry;
                if (due == null) break;
                delayed.remove(due);
                due.task.run();
            }
            run();
        }
    }

    private static final class Fake implements StillCapture.Backend {
        final byte[] jpeg = {(byte) 255, (byte) 216, (byte) 255, (byte) 217};
        final Clock clock = new Clock();
        final StillCapture camera = new StillCapture.SingleShot(this, clock);
        final List<String> closed = new ArrayList<>();
        final List<StillCapture.Result> results = new ArrayList<>();
        boolean permitted = true;
        boolean full;
        boolean failDeviceClose;
        boolean failWarm;
        boolean legacy;
        CameraDescription description;
        final List<StillCapture.Resource> configured = new ArrayList<>();
        int opens;
        int warms;
        int exposures;
        int reads;
        Consumer<StillCapture.Device> deviceReady;
        BiConsumer<StillCapture.Device, StillCapture.Failure> deviceFailed;
        Consumer<StillCapture.Session> sessionReady;
        Consumer<StillCapture.Session> sessionFailed;
        StillCapture.Frame frame;
        StillCapture.Exposed exposed;
        Runnable exposureFailed;
        Runnable imageReady;

        final StillCapture.Device device = new StillCapture.Device() {
            @Override public void configure(StillCapture.Reader reader, StillCapture.Resource warmup,
                    Consumer<StillCapture.Session> ready, Consumer<StillCapture.Session> failed) {
                check(reader != null && (warmup != null || legacy));
                configured.add(warmup);
                sessionReady = ready;
                sessionFailed = failed;
            }
            @Override public void close() {
                closed.add("device");
                if (failDeviceClose) throw new IllegalStateException();
            }
        };
        final StillCapture.Session session = new StillCapture.Session() {
            @Override public void warm(StillCapture.Frame received) throws StillCapture.Fault {
                if (failWarm) throw new StillCapture.Fault(StillCapture.Failure.CAMERA);
                warms++;
                frame = received;
            }
            @Override public void expose(StillCapture.Exposed received, Runnable failed) {
                exposures++;
                exposed = received;
                exposureFailed = failed;
            }
            @Override public void close() { closed.add("session"); }
        };

        @Override public boolean permitted() { return permitted; }

        @Override public Iterable<StillCapture.Mode> modes(String id) {
            if (!"0".equals(id)) return Collections.emptyList();
            List<StillCapture.Mode> modes = new ArrayList<>(Arrays.asList(new StillCapture.Mode(4000, 3000),
                    new StillCapture.Mode(640, 480), new StillCapture.Mode(1920, 1080)));
            if (full) modes.add(new StillCapture.Mode(2560, 1920));
            return modes;
        }

        @Override public StillCapture.Reader reader(StillCapture.Mode mode, Runnable ready) {
            check(full ? mode.width == 2560 && mode.outputWidth == 1440 : mode.width == 1920 && !mode.scaled());
            imageReady = ready;
            return new StillCapture.Reader() {
                @Override public StillCapture.Result read() {
                    reads++;
                    return StillCapture.Result.jpeg(jpeg, mode.outputWidth, mode.outputHeight, 125);
                }
                @Override public void close() { closed.add("reader"); }
            };
        }

        @Override public StillCapture.Resource warmup(String id) {
            check("0".equals(id));
            return () -> closed.add("warmup");
        }

        @Override public boolean legacy(String id) {
            return legacy;
        }

        @Override public CameraDescription describe(String id) {
            return description;
        }

        @Override public void open(String id, Consumer<StillCapture.Device> opened,
                BiConsumer<StillCapture.Device, StillCapture.Failure> failed) {
            check("0".equals(id));
            opens++;
            deviceReady = opened;
            deviceFailed = failed;
        }

        StillCapture.Cancel start(String id, int timeout) {
            StillCapture.Cancel cancel = camera.start(id, timeout, results::add);
            clock.run();
            return cancel;
        }

        void configure() {
            deviceReady.accept(device);
            sessionReady.accept(session);
        }

        void take(Integer ae) {
            exposed.completed(ae, 33333333L, 400);
            imageReady.run();
        }

        void assertFailure(StillCapture.Failure expected) {
            check(results.size() == 1);
            StillCapture.Result result = results.remove(0);
            check(result.failure == expected && result.jpeg == null && result.capture == null);
        }

        StillCapture.Result assertJpeg(int width, int height) {
            check(results.size() == 1);
            StillCapture.Result result = results.remove(0);
            check(result.failure == null && result.jpeg == jpeg && result.width == width
                    && result.height == height && result.sampledAt == 125 && result.capture != null);
            return result;
        }
    }
}
