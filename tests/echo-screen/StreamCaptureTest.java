package org.portos.echoscreen;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.function.BiConsumer;
import java.util.function.Consumer;

/** The camera stream: fit to budget, ticks, max duration, stall, failures, cancellation and release order. */
public final class StreamCaptureTest {
    private static final List<String> RELEASED = Arrays.asList("session", "device", "preview");
    private static final List<String> ALL = Arrays.asList("session", "device", "encoder", "preview");
    private static final AvcStream.Settings VIDEO = new AvcStream.Settings(30, 1000);
    private static final byte[] KEY = {0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x65, 2};
    private static final byte[] DELTA = {0, 0, 0, 1, 0x41, 3};

    private static void check(boolean condition) {
        if (!condition) throw new AssertionError("native camera stream policy differs");
    }

    public static void main(String[] args) {
        fit();
        fitShape();
        ticks();
        fixedRate();
        expiry();
        failures();
        cancellation();
        video();
        videoRefusals();
        System.out.println("stream capture JVM: 4:3 fit steps quality then size from the advertised preview size,"
                + " newest frame per tick at a fixed rate, max duration,"
                + " stall=" + StreamCapture.Repeating.STALL + "ms, typed failures, release session>device>encoder>preview,"
                + " H.264 beside the frames, refused video goes on as JPEG alone");
    }

    /** Quality steps down before size; the next frame starts one step above the last fit. */
    private static void fit() {
        List<String> tried = new ArrayList<>();
        StreamCapture.Encoder encoder = (width, height, quality) -> {
            tried.add(width + "x" + height + "@" + quality);
            return new byte[width * height * quality / 400];
        };
        StreamCapture.Fit fit = new StreamCapture.Fit(49152);
        StreamCapture.Frame first = fit.frame(encoder, 125);
        check(first.width == 640 && first.height == 480 && first.jpeg.length == 38400 && first.sampledAt == 125);
        check(tried.equals(Arrays.asList("640x480@80", "640x480@65", "640x480@50")));
        tried.clear();
        check(fit.frame(encoder, 126).jpeg.length == 38400);
        check(tried.equals(Arrays.asList("640x480@65", "640x480@50")));

        tried.clear();
        StreamCapture.Fit small = new StreamCapture.Fit(10000);
        StreamCapture.Frame reduced = small.frame(encoder, 125);
        check(reduced.width == 320 && reduced.height == 240 && reduced.jpeg.length == 9600);
        check(tried.equals(Arrays.asList("640x480@80", "640x480@65", "640x480@50", "640x480@35", "480x360@50",
                "320x240@50")));
        tried.clear();
        check(new StreamCapture.Fit(4096).frame(encoder, 125) == null && tried.size() == 7);
        check(new StreamCapture.Fit(49152).frame((width, height, quality) -> null, 125) == null);
    }

    /** The steps scale the preview size the camera advertised, keeping its shape and even sizes. */
    private static void fitShape() {
        List<String> tried = new ArrayList<>();
        StreamCapture.Encoder small = encoder(320, 240, tried);
        check(new StreamCapture.Fit(2000).frame(small, 125).width == 160);
        check(tried.equals(Arrays.asList("320x240@80", "320x240@65", "320x240@50", "320x240@35", "240x180@50",
                "160x120@50", "160x120@30")));
        tried.clear();
        StreamCapture.Frame wide = new StreamCapture.Fit(5000).frame(encoder(480, 270, tried), 125);
        check(wide.width == 240 && wide.height == 134 && tried.get(4).equals("360x202@50"));
    }

    private static StreamCapture.Encoder encoder(int sourceWidth, int sourceHeight, List<String> tried) {
        return new StreamCapture.Encoder() {
            @Override public byte[] encode(int width, int height, int quality) {
                tried.add(width + "x" + height + "@" + quality);
                return new byte[width * height * quality / 400];
            }
            @Override public int width() { return sourceWidth; }
            @Override public int height() { return sourceHeight; }
        };
    }

    /** Encoding a frame takes time; ticks keep the interval's rate, and a tick that overran the next skips it. */
    private static void fixedRate() {
        Fake fake = new Fake();
        fake.grabCost = 70;
        fake.start(1000, 60000);
        fake.configure();
        for (int frame = 0; frame < 5; frame++) fake.images.add(fake.frame(frame));
        List<Long> at = new ArrayList<>();
        fake.grabbed = at;
        fake.clock.advance(3000);
        check(at.equals(Arrays.asList(1000L, 2000L, 3000L)));
        fake.grabCost = 1500;
        fake.clock.advance(1000);
        fake.grabCost = 0;
        fake.clock.advance(2500);
        check(at.equals(Arrays.asList(1000L, 2000L, 3000L, 4000L, 6500L)) && fake.frames.size() == 5
                && fake.ended.isEmpty());
    }

    /** One newest frame per interval goes to the sink; a missing image skips that tick. */
    private static void ticks() {
        Fake fake = new Fake();
        StillCapture.Cancel cancel = fake.start(1000, 60000);
        check(fake.opens == 1 && fake.closed.isEmpty() && fake.repeats == 0);
        fake.configure();
        check(fake.repeats == 1);
        fake.clock.advance(999);
        check(fake.grabs == 0);
        fake.images.add(fake.frame(1));
        fake.clock.advance(1);
        fake.clock.advance(1000);
        fake.images.add(fake.frame(3));
        fake.clock.advance(1000);
        check(fake.grabs == 3 && fake.frames.size() == 2 && fake.frames.get(0).sampledAt == 1
                && fake.frames.get(1).sampledAt == 3 && fake.ended.isEmpty());
        cancel.close();
        fake.clock.run();
        fake.clock.advance(5000);
        check(fake.closed.equals(RELEASED) && fake.ended.isEmpty() && fake.grabs == 3
                && fake.clock.delayed.isEmpty());
    }

    /** The stream ends by itself at its maximum duration, or when no frame arrives for the stall time. */
    private static void expiry() {
        Fake fake = new Fake();
        fake.start(1000, 2500);
        fake.configure();
        fake.images.add(fake.frame(1));
        fake.clock.advance(2499);
        check(fake.ended.isEmpty() && fake.frames.size() == 1);
        fake.clock.advance(1);
        check(fake.ended.equals(Arrays.asList(StillCapture.Failure.TIMEOUT)) && fake.closed.equals(RELEASED)
                && fake.clock.delayed.isEmpty());

        fake = new Fake();
        fake.start(1000, 60000);
        fake.configure();
        fake.clock.advance(StreamCapture.Repeating.STALL - 1);
        check(fake.ended.isEmpty() && fake.grabs == 4);
        fake.clock.advance(1);
        check(fake.ended.equals(Arrays.asList(StillCapture.Failure.CAMERA)) && fake.grabs == 5
                && fake.closed.equals(RELEASED) && fake.clock.delayed.isEmpty());

        fake = new Fake();
        fake.start(4000, 60000);
        fake.configure();
        fake.clock.advance(4000);
        check(fake.ended.isEmpty());
        fake.clock.advance(4000);
        check(fake.ended.equals(Arrays.asList(StillCapture.Failure.CAMERA)) && fake.grabs == 2);
    }

    private static void failures() {
        Fake fake = new Fake();
        fake.permitted = false;
        fake.start(1000, 60000);
        check(fake.ended.equals(Arrays.asList(StillCapture.Failure.PERMISSION)) && fake.opens == 0
                && fake.closed.isEmpty() && fake.clock.delayed.isEmpty());

        fake = new Fake();
        fake.start(1000, 60000);
        fake.deviceFailed.accept(fake.device, StillCapture.Failure.BUSY);
        check(fake.ended.equals(Arrays.asList(StillCapture.Failure.BUSY))
                && fake.closed.equals(Arrays.asList("device", "preview")));

        fake = new Fake();
        fake.start(1000, 60000);
        fake.deviceReady.accept(fake.device);
        fake.sessionFailed.accept(fake.session);
        check(fake.ended.equals(Arrays.asList(StillCapture.Failure.CAMERA)) && fake.closed.equals(RELEASED));

        fake = new Fake();
        fake.failRepeat = true;
        fake.start(1000, 60000);
        fake.configure();
        check(fake.ended.equals(Arrays.asList(StillCapture.Failure.CAMERA)) && fake.closed.equals(RELEASED)
                && fake.clock.delayed.isEmpty());

        fake = new Fake();
        fake.start(1000, 60000);
        fake.configure();
        fake.failGrab = true;
        fake.clock.advance(1000);
        fake.clock.advance(1000);
        check(fake.ended.equals(Arrays.asList(StillCapture.Failure.CAMERA)) && fake.grabs == 1
                && fake.closed.equals(RELEASED));
    }

    /** A cancelled stream never reports; late acquisitions close on arrival. */
    private static void cancellation() {
        Fake fake = new Fake();
        fake.start(1000, 60000).close();
        fake.clock.run();
        check(fake.closed.equals(Arrays.asList("preview")));
        fake.deviceReady.accept(fake.device);
        check(fake.closed.equals(Arrays.asList("preview", "device")) && fake.sessionReady == null);

        fake = new Fake();
        StillCapture.Cancel configuring = fake.start(1000, 60000);
        fake.deviceReady.accept(fake.device);
        configuring.close();
        fake.clock.run();
        fake.sessionReady.accept(fake.session);
        check(fake.closed.equals(Arrays.asList("device", "preview", "session")) && fake.repeats == 0
                && fake.ended.isEmpty() && fake.clock.delayed.isEmpty());
    }

    /** Units go straight to the sink, rates and keyframes to the camera and encoder, and a stop ends both. */
    private static void video() {
        Fake fake = new Fake();
        StreamCapture.Running running = fake.start(1000, 60000, VIDEO);
        fake.configure();
        check(fake.repeats == 1 && fake.rate == 30);
        fake.output.buffer(DELTA, false, false, 0);
        fake.output.buffer(KEY, false, true, 0);
        fake.output.buffer(DELTA, false, false, 0);
        check(fake.units.size() == 2 && fake.units.get(0).keyframe && !fake.units.get(1).keyframe);
        fake.images.add(fake.frame(1));
        fake.clock.advance(1000);
        check(fake.frames.size() == 1);
        running.rate(5);
        running.rate(5);
        fake.clock.run();
        check(fake.repeats == 2 && fake.rate == 5);
        running.rate(60);
        fake.clock.run();
        check(fake.repeats == 3 && fake.rate == 30);
        running.keyframe();
        running.keyframe();
        fake.clock.run();
        fake.clock.advance(StreamCapture.Repeating.KEYFRAME_SPACING);
        check(fake.keyframes == 1);
        running.keyframe();
        fake.clock.run();
        // A cancel stops units before the camera thread has released anything.
        running.close();
        fake.output.buffer(KEY, false, true, 0);
        check(fake.units.size() == 2 && fake.closed.isEmpty());
        fake.clock.run();
        check(fake.closed.equals(ALL) && fake.ended.isEmpty() && fake.refused.isEmpty() && fake.keyframes == 2
                && fake.clock.delayed.isEmpty());

        fake = new Fake();
        fake.start(1000, 60000, null);
        fake.configure();
        check(fake.output == null && fake.rate == 0);
    }

    /** Without video the same stream goes on as JPEG alone, within its first duration, and says why once. */
    private static void videoRefusals() {
        Fake fake = new Fake();
        fake.encoderListed = false;
        fake.start(1000, 60000, VIDEO);
        check(fake.closed.equals(Arrays.asList("preview")) && fake.opens == 1);
        alone(fake, AvcStream.Refusal.NO_ENCODER);

        fake = new Fake();
        fake.start(1000, 60000, VIDEO);
        fake.deviceReady.accept(fake.device);
        fake.sessionFailed.accept(fake.session);
        check(fake.closed.equals(ALL) && fake.opens == 2);
        alone(fake, AvcStream.Refusal.SESSION);

        // A session that configures but gives neither frames nor units.
        fake = new Fake();
        fake.start(1000, 60000, VIDEO);
        fake.configure();
        fake.clock.advance(StreamCapture.Repeating.STALL);
        alone(fake, AvcStream.Refusal.SESSION);

        fake = new Fake();
        fake.start(1000, 60000, VIDEO);
        fake.configure();
        fake.output.buffer(KEY, false, true, 0);
        fake.output.failed();
        fake.output.buffer(DELTA, false, false, 0);
        fake.clock.run();
        fake.output.failed();
        check(fake.units.size() == 2 && fake.closed.equals(ALL));
        alone(fake, AvcStream.Refusal.ENCODER);

        // Frames arrive but the encoder went quiet.
        fake = new Fake();
        fake.start(1000, 60000, VIDEO);
        fake.configure();
        fake.output.buffer(KEY, false, true, 0);
        for (int second = 0; second < 5; second++) {
            check(fake.refused.isEmpty());
            fake.images.add(fake.frame(second));
            fake.clock.advance(1000);
        }
        fake.frames.clear();
        alone(fake, AvcStream.Refusal.ENCODER);

        // Once units came, a failed camera is the stream's end; so is one that never opened.
        fake = new Fake();
        fake.start(1000, 60000, VIDEO);
        fake.configure();
        fake.output.buffer(KEY, false, true, 0);
        fake.deviceFailed.accept(fake.device, StillCapture.Failure.CAMERA);
        check(fake.ended.equals(Arrays.asList(StillCapture.Failure.CAMERA)) && fake.refused.isEmpty());
        fake = new Fake();
        fake.start(1000, 60000, VIDEO);
        fake.deviceFailed.accept(fake.device, StillCapture.Failure.CAMERA);
        check(fake.ended.equals(Arrays.asList(StillCapture.Failure.CAMERA)) && fake.refused.isEmpty());
    }

    private static void alone(Fake fake, AvcStream.Refusal why) {
        check(fake.refused.equals(Arrays.asList(why)) && fake.ended.isEmpty());
        fake.closed.clear();
        fake.configure();
        check(fake.configured == null && fake.rate == 30);
        fake.images.add(fake.frame(1));
        fake.clock.advance(1000);
        check(fake.frames.size() == 1);
        fake.clock.advance(60000);
        check(fake.closed.equals(RELEASED) && fake.ended.size() == 1 && fake.clock.delayed.isEmpty());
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

        /** Each due task runs at its own time, so a repeating task re-arms from when it ran. */
        void advance(long elapsed) {
            long target = now + elapsed;
            for (;;) {
                Delayed due = null;
                for (Delayed entry : delayed) if (entry.at <= target && (due == null || entry.at < due.at)) due = entry;
                if (due == null) break;
                delayed.remove(due);
                now = Math.max(now, due.at);
                due.task.run();
                run();
            }
            now = target;
            run();
        }
    }

    private static final class Fake implements StreamCapture.Backend, StreamCapture.Sink {
        final Clock clock = new Clock();
        final StreamCapture camera = new StreamCapture.Repeating(this, clock);
        final List<String> closed = new ArrayList<>();
        final List<StreamCapture.Frame> images = new ArrayList<>();
        final List<StreamCapture.Frame> frames = new ArrayList<>();
        final List<StillCapture.Failure> ended = new ArrayList<>();
        final List<AvcStream.Unit> units = new ArrayList<>();
        final List<AvcStream.Refusal> refused = new ArrayList<>();
        boolean encoderListed = true;
        AvcStream.Output output;
        AvcStream.Encoder configured;
        int keyframes;
        int rate;
        boolean permitted = true;
        boolean failRepeat;
        boolean failGrab;
        long grabCost;
        List<Long> grabbed;
        int opens;
        int repeats;
        int grabs;
        Consumer<StreamCapture.Device> deviceReady;
        BiConsumer<StreamCapture.Device, StillCapture.Failure> deviceFailed;
        Consumer<StreamCapture.Session> sessionReady;
        Consumer<StreamCapture.Session> sessionFailed;

        final StreamCapture.Preview preview = new StreamCapture.Preview() {
            @Override public StreamCapture.Frame grab(StreamCapture.Fit fit) throws StillCapture.Fault {
                check(fit.maxBytes == 49152);
                if (grabbed != null) grabbed.add(clock.now);
                clock.now += grabCost;
                grabs++;
                if (failGrab) throw new StillCapture.Fault(StillCapture.Failure.CAMERA);
                return images.isEmpty() ? null : images.remove(images.size() - 1);
            }
            @Override public void close() { closed.add("preview"); }
        };
        final AvcStream.Encoder encoder = new AvcStream.Encoder() {
            @Override public void keyframe() { keyframes++; }
            @Override public void close() { closed.add("encoder"); }
        };
        final StreamCapture.Device device = new StreamCapture.Device() {
            @Override public void configure(StreamCapture.Preview shown, AvcStream.Encoder second,
                    Consumer<StreamCapture.Session> ready, Consumer<StreamCapture.Session> failed) {
                check(shown == preview);
                configured = second;
                sessionReady = ready;
                sessionFailed = failed;
            }
            @Override public void close() { closed.add("device"); }
        };
        final StreamCapture.Session session = new StreamCapture.Session() {
            @Override public void repeat(int fps) throws StillCapture.Fault {
                rate = fps;
                if (failRepeat) throw new StillCapture.Fault(StillCapture.Failure.CAMERA);
                repeats++;
            }
            @Override public void close() { closed.add("session"); }
        };

        @Override public boolean permitted() { return permitted; }

        @Override public StreamCapture.Preview preview(String id) {
            check("0".equals(id));
            return preview;
        }

        @Override public AvcStream.Encoder encoder(StreamCapture.Preview shown, AvcStream.Settings settings,
                AvcStream.Output units) {
            check(shown == preview && settings == VIDEO);
            output = units;
            return encoderListed ? encoder : null;
        }

        @Override public AvcStream.Units units() { return new AvcStream.Units(0, () -> clock.now * 1000); }

        @Override public void unit(AvcStream.Unit unit) { units.add(unit); }

        @Override public void videoRefused(AvcStream.Refusal refusal) { refused.add(refusal); }

        @Override public void open(String id, Consumer<StreamCapture.Device> opened,
                BiConsumer<StreamCapture.Device, StillCapture.Failure> failed) {
            check("0".equals(id));
            opens++;
            deviceReady = opened;
            deviceFailed = failed;
        }

        @Override public void frame(StreamCapture.Frame frame) { frames.add(frame); }

        @Override public void ended(StillCapture.Failure failure) { ended.add(failure); }

        StreamCapture.Frame frame(long sampledAt) {
            return new StreamCapture.Frame(new byte[] {(byte) 255, (byte) 216, (byte) 255, (byte) 217}, 640, 480,
                    sampledAt);
        }

        StillCapture.Cancel start(int interval, long maxMs) {
            return start(interval, maxMs, null);
        }

        StreamCapture.Running start(int interval, long maxMs, AvcStream.Settings video) {
            StreamCapture.Running running = camera.start("0",
                    new StreamCapture.Request(interval, 49152, maxMs, video), this);
            clock.run();
            return running;
        }

        void configure() {
            deviceReady.accept(device);
            sessionReady.accept(session);
        }
    }
}
