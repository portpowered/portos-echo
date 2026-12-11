package org.portos.echoscreen;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.StringReader;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.function.BiConsumer;
import java.util.function.Consumer;

/**
 * The camera stream: fit to budget, ticks, max duration, stall, failures, cancellation and release order;
 * and the self-view surface sharing the stream's camera and session.
 */
public final class StreamCaptureTest {
    private static final List<String> RELEASED = Arrays.asList("session", "device", "preview");
    private static final String SHOWN = "{\"seq\":2,\"state\":{\"state\":\"listening\"},"
            + "\"self_view\":{\"visible\":true,\"corner\":\"bottom_right\",\"size\":\"small\"}}";

    private static void check(boolean condition) {
        if (!condition) throw new AssertionError("native camera stream policy differs");
    }

    public static void main(String[] args) {
        fit();
        ticks();
        expiry();
        failures();
        cancellation();
        previewAddedToSameSession();
        previewOnlyOpensAndClosesCamera();
        shutterHidesPreview();
        System.out.println("stream capture JVM: 4:3 fit steps quality then size, newest frame per tick, max duration,"
                + " stall=" + StreamCapture.Repeating.STALL + "ms, typed failures, release session>device>preview");
        System.out.println("self-view JVM: preview_added_to_same_session, preview_only_opens_and_closes_camera,"
                + " shutter_hides_preview");
    }

    /** The self-view joins the stream's session: one camera, one session with both outputs. */
    private static void previewAddedToSameSession() {
        Object surface = new Object();
        Fake fake = new Fake();
        fake.start(1000, 60000);
        fake.configure();
        fake.camera.setPreview(surface);
        fake.clock.run();
        check(fake.opens == 1 && fake.closed.equals(Arrays.asList("session"))
                && fake.sessions.equals(Arrays.asList("images", "images+surface")) && fake.surface == surface);
        fake.sessionReady.accept(fake.session);
        fake.images.add(fake.frame(1));
        fake.clock.advance(1000);
        check(fake.repeats == 2 && fake.frames.size() == 1 && fake.ended.isEmpty());

        fake = new Fake();
        fake.camera.setPreview(surface);
        fake.start(1000, 60000);
        fake.configure();
        check(fake.opens == 1 && fake.sessions.equals(Arrays.asList("images+surface")) && fake.repeats == 1);
    }

    /** The self-view alone opens the camera and closes it on removal; a still holds it closed meanwhile. */
    private static void previewOnlyOpensAndClosesCamera() {
        Object surface = new Object();
        Fake fake = new Fake();
        fake.camera.setPreview(surface);
        fake.clock.run();
        check(fake.opens == 1);
        fake.configure();
        check(fake.sessions.equals(Arrays.asList("surface")) && fake.repeats == 1 && fake.closed.isEmpty());
        fake.camera.hold(true);
        fake.clock.run();
        check(fake.closed.equals(Arrays.asList("session", "device")));
        fake.camera.hold(false);
        fake.clock.run();
        fake.configure();
        check(fake.opens == 2 && fake.repeats == 2);

        fake.closed.clear();
        StillCapture.Cancel stream = fake.start(1000, 60000);
        fake.sessionReady.accept(fake.session);
        stream.close();
        fake.clock.run();
        fake.sessionReady.accept(fake.session);
        check(fake.opens == 2 && fake.closed.equals(Arrays.asList("session", "session", "preview"))
                && fake.sessions.equals(Arrays.asList("surface", "surface", "images+surface", "surface")));
        fake.closed.clear();
        fake.camera.setPreview(null);
        fake.clock.run();
        check(fake.closed.equals(Arrays.asList("session", "device")) && fake.clock.delayed.isEmpty());

        Fake denied = new Fake();
        denied.permitted = false;
        denied.camera.setPreview(surface);
        denied.clock.run();
        check(denied.opens == 0);
    }

    /** The bridge clears self_view on shutter (and mute): the tile hides and the camera closes. */
    private static void shutterHidesPreview() {
        Fake fake = new Fake();
        List<String> overlay = new ArrayList<>();
        SelfView.Tile tile = new SelfView.Tile(new SelfView.Tile.Overlay() {
            @Override public void show(SelfView view) {
                overlay.add((view.top ? "top_" : "bottom_") + (view.left ? "left " : "right ") + view.widthDp + "x"
                        + view.heightDp);
            }
            @Override public void hide() { overlay.add("hide"); }
        }, fake.camera);
        Object surface = new Object();
        tile.surface(surface);
        fake.clock.run();
        check(fake.opens == 0);
        tile.frame(SelfView.of(SHOWN));
        fake.clock.run();
        fake.configure();
        check(overlay.equals(Arrays.asList("bottom_right 240x180")) && fake.sessions.equals(Arrays.asList("surface")));
        tile.frame(SelfView.of("{\"seq\":3,\"state\":{\"state\":\"listening\"}}"));
        fake.clock.run();
        check(overlay.equals(Arrays.asList("bottom_right 240x180", "hide"))
                && fake.closed.equals(Arrays.asList("session", "device")));

        String hidden = SHOWN.replace("true", "false").replace("bottom_right", "top_left").replace("small", "medium");
        String medium = hidden.replace("false", "true");
        check(SelfView.of(hidden) == null && SelfView.of(medium).top && SelfView.of(medium).left
                && SelfView.of(medium).widthDp == 320 && SelfView.of(medium).heightDp == 240);
        for (String refused : Arrays.asList(SHOWN.replace("small", "large"), SHOWN.replace("bottom_right", "right"),
                SHOWN.substring(0, SHOWN.length() - 1), SHOWN.replace("\"size\"", "\"corner\""),
                "{\"seq\":1,\"state\":{\"text\":\"\\\"self_view\\\":{\\\"visible\\\":true}\"}}")) {
            check(SelfView.of(refused) == null);
        }
        List<SelfView> seen = new ArrayList<>();
        try {
            ScreenFrames.read(new BufferedReader(new StringReader("data: " + SHOWN + "\n\nevent: mouth\ndata: "
                    + SHOWN + "\n\n: keep\ndata: {\"seq\":4,\"state\":{}}\n\n")), seen::add);
        } catch (IOException unexpected) {
            throw new AssertionError(unexpected);
        }
        check(seen.size() == 2 && seen.get(0).equals(SelfView.of(SHOWN)) && seen.get(1) == null);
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
        /** The outputs of each configured session. */
        final List<String> sessions = new ArrayList<>();
        Object surface;
        boolean permitted = true;
        boolean failRepeat;
        boolean failGrab;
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
                grabs++;
                if (failGrab) throw new StillCapture.Fault(StillCapture.Failure.CAMERA);
                return images.isEmpty() ? null : images.remove(images.size() - 1);
            }
            @Override public void close() { closed.add("preview"); }
        };
        final StreamCapture.Device device = new StreamCapture.Device() {
            @Override public void configure(StreamCapture.Preview output, Object display,
                    Consumer<StreamCapture.Session> ready, Consumer<StreamCapture.Session> failed) {
                check(output == null || output == preview);
                sessions.add(output == null ? "surface" : display == null ? "images" : "images+surface");
                if (display != null) surface = display;
                sessionReady = ready;
                sessionFailed = failed;
            }
            @Override public void close() { closed.add("device"); }
        };
        final StreamCapture.Session session = new StreamCapture.Session() {
            @Override public void repeat() throws StillCapture.Fault {
                if (failRepeat) throw new StillCapture.Fault(StillCapture.Failure.CAMERA);
                repeats++;
            }
            @Override public void close() { closed.add("session"); }
        };

        @Override public boolean permitted() { return permitted; }

        @Override public String camera() { return "0"; }

        @Override public StreamCapture.Preview preview() { return preview; }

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
            StillCapture.Cancel cancel = camera.start("0", new StreamCapture.Request(interval, 49152, maxMs), this);
            clock.run();
            return cancel;
        }

        void configure() {
            deviceReady.accept(device);
            sessionReady.accept(session);
        }
    }
}
