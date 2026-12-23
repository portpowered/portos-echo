package org.portos.echoscreen;

import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Deque;
import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.BiConsumer;
import java.util.function.Consumer;

interface StillCapture {
    interface Cancel {
        void close();
    }

    interface Complete {
        void result(Result result);
    }

    Cancel start(String id, int timeout, Complete complete);

    /**
     * Read the camera's static characteristics ahead of the first still, off the camera thread, and keep them for
     * it. On a LEGACY HAL the first read after cameraserver starts makes it open the HAL once to cache the Camera1
     * parameters (about 1.7 s on cronos); no device, session or frame is opened here. A failure is logged once and
     * changes nothing, and a still that starts meanwhile proceeds.
     */
    default void warm(String id) {
    }

    interface Scheduler {
        long now();
        void post(Runnable task);
        void postDelayed(Runnable task, long delay);
        void remove(Runnable task);
    }

    interface Backend {
        boolean permitted();
        Iterable<Mode> modes(String id) throws Fault;
        Reader reader(Mode mode, Runnable ready);
        /** A small preview output whose frames are discarded; it only runs auto-exposure. */
        Resource warmup(String id) throws Fault;
        void open(String id, Consumer<Device> opened, BiConsumer<Device, Failure> failed) throws Fault;

        /**
         * Whether the camera runs at the LEGACY hardware level (a Camera1 HAL behind the shim). Only
         * there may a session with the JPEG and the warm-up output be refused, and is the JPEG then
         * configured alone.
         */
        default boolean legacy(String id) {
            return false;
        }

        /** The camera the id opens, as the system describes it; null when it cannot say. */
        default CameraDescription describe(String id) {
            return null;
        }
    }

    interface Resource extends AutoCloseable {
        @Override void close();
    }

    interface Reader extends Resource {
        Result read();
    }

    interface Device extends Resource {
        /** A null warm-up configures the JPEG output alone. */
        void configure(Reader reader, Resource warmup, Consumer<Session> ready, Consumer<Session> failed)
                throws Fault;
    }

    /** The AE state of a warm-up frame; null when the HAL omits it. */
    interface Frame {
        void completed(Integer ae);
    }

    /** The still's capture result fields; null when the HAL omits one. */
    interface Exposed {
        void completed(Integer ae, Long exposureNs, Integer iso);
    }

    interface Session extends Resource {
        /** Repeat preview requests on the warm-up output until the still is exposed. */
        void warm(Frame frame) throws Fault;

        /** Stop the warm-up, if one runs, and take the one still. */
        void expose(Exposed exposed, Runnable failed) throws Fault;
    }

    final class Fault extends Exception {
        private static final long serialVersionUID = 1L;
        final Failure failure;

        Fault(Failure failure) {
            this.failure = failure;
        }
    }

    /** Runs the single capture and owns its resources on the callback thread. */
    final class SingleShot implements StillCapture {
        /** Warm-up frames before the still is taken anyway: about 1 to 1.5 s at the Echo's 10 to 15 fps. */
        static final int FRAME_CAP = 15;
        /**
         * The least time kept for the still, its scaling and encoding when exposure has not settled. A longer
         * budget keeps a third of it (reserve): the bridge gives slow boards the longer window, and their still
         * takes longer too (cronos, 2026-12-23: the LEGACY shim applies the still up to 0.5 s after the request).
         */
        static final long STILL_RESERVE = 1000;
        private static final int RESERVE_SHARE = 3;
        private static final int CONVERGED = 2;
        private static final int FLASH_REQUIRED = 4;
        private final Backend backend;
        private final Scheduler scheduler;

        SingleShot(Backend backend, Scheduler scheduler) {
            this.backend = backend;
            this.scheduler = scheduler;
        }

        /** The time before the still's deadline at which the warm-up ends regardless (STILL_RESERVE). */
        static long reserve(int timeout) {
            return Math.max(STILL_RESERVE, timeout / RESERVE_SHARE);
        }

        @Override public Cancel start(String id, int timeout, Complete complete) {
            Operation operation = new Operation(scheduler.now(), timeout, complete);
            scheduler.post(() -> operation.open(id));
            return operation::cancel;
        }

        private final class Operation {
            private final long started;
            private final long expires;
            private final long reserved;
            private final Complete complete;
            private final Lifetime lifetime = new Lifetime();
            private final AtomicBoolean cancelled = new AtomicBoolean();
            private final Runnable deadline = () -> fail(Failure.TIMEOUT);
            private final Runnable reserve = () -> step(() -> still("reserve"));
            private final Capture capture = new Capture();
            private Reader reader;
            private Device device;
            private Session session;
            private Resource warmup;
            /** LEGACY refused the JPEG beside the warm-up: the JPEG runs alone and the still is taken at once. */
            private boolean alone;
            private boolean legacy;
            private boolean exposing;
            private boolean exposed;
            private Result taken;

            Operation(long started, int timeout, Complete complete) {
                this.started = started;
                this.expires = started + timeout;
                this.reserved = reserve(timeout);
                this.complete = complete;
            }

            private boolean live() {
                if (!lifetime.closed() && !cancelled.get() && scheduler.now() < expires) return true;
                fail(Failure.TIMEOUT);
                return false;
            }

            private long elapsed() {
                return Math.max(0, scheduler.now() - started);
            }

            void open(String id) {
                step(() -> {
                    if (!backend.permitted()) {
                        fail(Failure.PERMISSION);
                        return;
                    }
                    List<Mode> offered = new ArrayList<>();
                    for (Mode advertised : backend.modes(id)) offered.add(advertised);
                    Mode mode = Mode.choose(offered);
                    if (mode == null) {
                        fail(Failure.CAMERA);
                        return;
                    }
                    capture.sourceWidth = mode.width;
                    capture.sourceHeight = mode.height;
                    capture.camera = backend.describe(id);
                    capture.advertised = offered;
                    legacy = backend.legacy(id);
                    if (!live()) return;
                    // Released last-in first-out: session, device, warm-up output, then the JPEG reader.
                    reader = backend.reader(mode, this::image);
                    lifetime.keep(reader);
                    warmup = backend.warmup(id);
                    lifetime.keep(warmup);
                    if (!live()) return;
                    scheduler.postDelayed(deadline, Math.max(0, expires - scheduler.now()));
                    backend.open(id, this::opened, this::deviceFailed);
                });
            }

            private void opened(Device acquired) {
                if (device == acquired) return;
                if (!live() || device != null) {
                    Lifetime.release(acquired);
                    return;
                }
                device = acquired;
                lifetime.keep(acquired);
                capture.open = elapsed();
                step(() -> acquired.configure(reader, warmup, this::configured, this::sessionFailed));
            }

            private void configured(Session acquired) {
                if (session == acquired) return;
                if (!live() || session != null) {
                    Lifetime.release(acquired);
                    return;
                }
                session = acquired;
                lifetime.keep(acquired);
                capture.configured = elapsed();
                if (alone) {
                    step(() -> still("none"));
                    return;
                }
                scheduler.postDelayed(reserve, Math.max(0, expires - reserved - scheduler.now()));
                step(() -> acquired.warm(this::warmed));
            }

            private void warmed(Integer ae) {
                step(() -> {
                    if (exposing) return;
                    capture.frames++;
                    if (ae != null && (ae == CONVERGED || ae == FLASH_REQUIRED)) still("converged");
                    else if (capture.frames >= FRAME_CAP) still("frames");
                });
            }

            private void still(String reason) throws Fault {
                if (exposing || session == null) return;
                exposing = true;
                scheduler.remove(reserve);
                capture.warmup = reason;
                capture.settled = elapsed();
                session.expose(this::exposed, () -> fail(Failure.CAMERA));
            }

            private void exposed(Integer ae, Long exposureNs, Integer iso) {
                step(() -> {
                    if (!exposing || exposed) return;
                    exposed = true;
                    capture.ae = Capture.ae(ae);
                    capture.exposureNs = exposureNs == null || exposureNs < 0 ? 0 : exposureNs;
                    capture.iso = iso == null || iso < 0 ? 0 : iso;
                    report();
                });
            }

            private void deviceFailed(Device failed, Failure failure) {
                if (device != failed) Lifetime.release(failed);
                fail(failure);
            }

            private void sessionFailed(Session failed) {
                if (session != failed) Lifetime.release(failed);
                if (legacy && !alone && session == null && device != null && live()) {
                    // The warm-up output stays held until the end, unused, so release order is unchanged.
                    alone = true;
                    step(() -> device.configure(reader, null, this::configured, this::sessionFailed));
                    return;
                }
                fail(Failure.CAMERA);
            }

            private void image() {
                step(() -> {
                    if (!exposing || taken != null) return;
                    long arrived = elapsed();
                    Result result = reader.read();
                    if (result == null) return;
                    capture.captured = arrived;
                    capture.encoded = Math.max(arrived, elapsed());
                    capture.health = result.health;
                    taken = result;
                    report();
                });
            }

            /** The image and its capture result arrive in either order; finish on the second. */
            private void report() {
                if (taken != null && taken.failure != null) finish(taken);
                else if (taken != null && exposed) finish(taken.reported(capture));
            }

            private void step(Action action) {
                if (!live()) return;
                try {
                    action.run();
                } catch (Fault fault) {
                    fail(fault.failure);
                } catch (SecurityException denied) {
                    fail(Failure.PERMISSION);
                } catch (RuntimeException error) {
                    fail(Failure.CAMERA);
                }
            }

            private void fail(Failure failure) {
                finish(Result.failure(failure));
            }

            void cancel() {
                cancelled.set(true);
                scheduler.post(() -> finish(null));
            }

            private void finish(Result result) {
                if (!lifetime.close()) return;
                scheduler.remove(deadline);
                scheduler.remove(reserve);
                if (!cancelled.get() && result != null) {
                    complete.result(scheduler.now() < expires ? result : Result.failure(Failure.TIMEOUT));
                }
            }
        }

        private interface Action {
            void run() throws Fault;
        }
    }

    enum Failure {
        BUSY("busy"), PERMISSION("permission_denied"), CAMERA("camera_error"), TIMEOUT("timeout");
        final String wire;

        Failure(String wire) {
            this.wire = wire;
        }
    }

    /** Owned by the camera callback thread. Late acquisitions are closed on arrival. */
    final class Lifetime {
        private final Deque<AutoCloseable> resources = new ArrayDeque<>();
        private boolean closed;

        void keep(Resource resource) {
            resources.push(resource);
        }

        boolean closed() {
            return closed;
        }

        boolean close() {
            if (closed) return false;
            closed = true;
            while (!resources.isEmpty()) release(resources.pop());
            return true;
        }

        static void release(AutoCloseable resource) {
            try {
                resource.close();
            } catch (Exception ignored) {
                // Every other resource must still be released.
            }
        }
    }

    final class Result {
        final byte[] jpeg;
        final int width;
        final int height;
        final long sampledAt;
        final Failure failure;
        /** The still's exposure and timing report, or null when none was taken. */
        final Capture capture;
        /** The sent JPEG decoded back on the device, or null when the reader did not check it. */
        final Health health;

        private Result(byte[] jpeg, int width, int height, long sampledAt, Failure failure, Capture capture,
                Health health) {
            this.jpeg = jpeg;
            this.width = width;
            this.height = height;
            this.sampledAt = sampledAt;
            this.failure = failure;
            this.capture = capture;
            this.health = health;
        }

        Result reported(Capture report) {
            return failure != null ? this : new Result(jpeg, width, height, sampledAt, null, report, health);
        }

        static Result jpeg(byte[] data, int width, int height, long sampledAt) {
            return jpeg(data, width, height, sampledAt, null);
        }

        static Result jpeg(byte[] data, int width, int height, long sampledAt, Health health) {
            if (width < 1 || width > 1920 || height < 1 || height > 1080
                    || data.length < 1 || data.length > CameraWire.MAX_JPEG || sampledAt < 0) {
                return failure(Failure.CAMERA);
            }
            return new Result(data, width, height, sampledAt, null, null, health);
        }

        static Result failure(Failure failure) {
            return new Result(null, 0, 0, 0, failure, null, null);
        }
    }

    /**
     * Fixed words and numbers about the still, never pixels. Times are milliseconds since the
     * capture started. The header text is signed into the result proof (camera-vectors.tsv).
     */
    final class Capture {
        static final String[] AE = {"inactive", "searching", "converged", "locked", "flash_required", "precapture"};
        String ae = "unknown";
        String warmup = "frames";
        int frames;
        long exposureNs;
        int iso;
        long open;
        long configured;
        long settled;
        long captured;
        long encoded;
        int sourceWidth;
        int sourceHeight;
        Health health;
        /** The opened camera and the JPEG sizes it advertised; null for a backend that cannot say. */
        CameraDescription camera;
        List<Mode> advertised = new ArrayList<>();

        static String ae(Integer state) {
            return state == null || state < 0 || state >= AE.length ? "unknown" : AE[state];
        }

        String header() {
            return "ae=" + ae + ";warmup=" + warmup + ";frames=" + frames + ";exposure_ns=" + exposureNs
                    + ";iso=" + iso + ";open_ms=" + open + ";configured_ms=" + configured + ";settled_ms=" + settled
                    + ";captured_ms=" + captured + ";encoded_ms=" + encoded + ";source=" + sourceWidth + "x"
                    + sourceHeight + (health == null ? "" : health.fields())
                    + (camera == null ? "" : camera.fields(advertised));
        }
    }

    /**
     * The sent JPEG decoded back on the device: its pixel size and the mean and spread of luma
     * over a sample grid. Numbers only; the pixels are dropped after measuring.
     */
    final class Health {
        /** One sample per this many pixels, across and down. */
        static final int STEP = 4;
        final int width;
        final int height;
        final int lumaMean;
        final int lumaSd;

        private Health(int width, int height, int lumaMean, int lumaSd) {
            this.width = width;
            this.height = height;
            this.lumaMean = lumaMean;
            this.lumaSd = lumaSd;
        }

        /** BT.601 luma of each ARGB sample; the mean and standard deviation round down. */
        static Health measure(int width, int height, int[] argb, int count) {
            if (width < 1 || height < 1 || count < 1 || count > argb.length) return null;
            long sum = 0;
            long squares = 0;
            for (int i = 0; i < count; i++) {
                int pixel = argb[i];
                long luma = (77L * ((pixel >> 16) & 0xff) + 150L * ((pixel >> 8) & 0xff) + 29L * (pixel & 0xff)) >> 8;
                sum += luma;
                squares += luma * luma;
            }
            double mean = (double) sum / count;
            double variance = Math.max(0, (double) squares / count - mean * mean);
            return new Health(width, height, (int) mean, (int) Math.sqrt(variance));
        }

        String fields() {
            return ";decoded=" + width + "x" + height + ";luma_mean=" + lumaMean + ";luma_sd=" + lumaSd;
        }
    }

    /** A JPEG source size and the size sent, which is smaller only when the app scales. */
    final class Mode {
        /** The largest 4:3 frame the wire allows: a full 4:3 view is sent at this size. */
        static final int VIEW_WIDTH = 1440;
        static final int VIEW_HEIGHT = 1080;
        /** The largest source decoded to scale: 2560x1920 is proven within the 3 s window. */
        static final long SOURCE_BUDGET = 2560L * 1920;
        final int width;
        final int height;
        final int outputWidth;
        final int outputHeight;

        Mode(int width, int height) {
            this(width, height, width, height);
        }

        Mode(int width, int height, int outputWidth, int outputHeight) {
            this.width = width;
            this.height = height;
            this.outputWidth = outputWidth;
            this.outputHeight = outputHeight;
        }

        boolean scaled() {
            return width != outputWidth || height != outputHeight;
        }

        /**
         * The full 4:3 field of view when the camera offers it: the smallest 4:3 size of at least
         * 1440x1080 within the source budget, sent at 1440x1080. Otherwise the largest size sent unscaled.
         */
        static Mode choose(Iterable<Mode> modes) {
            Mode view = null;
            for (Mode mode : modes) {
                long area = (long) mode.width * mode.height;
                if (mode.width * 3 != mode.height * 4 || mode.width < VIEW_WIDTH || mode.height < VIEW_HEIGHT
                        || area > SOURCE_BUDGET) continue;
                if (view == null || area < (long) view.width * view.height) view = mode;
            }
            if (view != null) return new Mode(view.width, view.height, VIEW_WIDTH, VIEW_HEIGHT);
            return largest(modes);
        }

        static Mode largest(Iterable<Mode> modes) {
            Mode best = null;
            for (Mode mode : modes) {
                if (mode.width < 1 || mode.width > 1920 || mode.height < 1 || mode.height > 1080) continue;
                int area = mode.width * mode.height;
                if (best == null || area > best.width * best.height
                        || (area == best.width * best.height && mode.width > best.width)) best = mode;
            }
            return best;
        }
    }
}
