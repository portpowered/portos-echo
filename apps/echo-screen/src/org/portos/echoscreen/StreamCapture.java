package org.portos.echoscreen;

import java.util.function.BiConsumer;
import java.util.function.Consumer;

/**
 * A repeating capture for the bridge's camera stream: a 4:3 preview runs for the whole field of
 * view and its newest image is encoded at the stream's interval, fit to the stream's byte budget.
 * Frames stay in memory; only the sink sees them. With {@link Request#video} the camera also feeds an
 * H.264 encoder, whose units go to the sink as they come.
 */
interface StreamCapture {
    Running start(String id, Request request, Sink sink);

    /** A started stream. Both requests are ignored without video. */
    interface Running extends StillCapture.Cancel {
        /** Ask for a keyframe; one follows a recent one no sooner than {@link Repeating#KEYFRAME_SPACING}. */
        void keyframe();

        /** Lower the video's rate, or raise it again up to the request's. */
        void rate(int fps);
    }

    /** Called on the camera callback thread. A cancelled stream never reports. */
    interface Sink {
        void frame(Frame frame);

        void ended(StillCapture.Failure failure);

        /** The next H.264 unit, on the encoder's thread. One may still arrive as a cancel returns. */
        void unit(AvcStream.Unit unit);

        /** There is no video, or no more; the frames go on. */
        void videoRefused(AvcStream.Refusal refusal);
    }

    final class Request {
        final int interval;
        final int maxBytes;
        final long maxMs;
        /** H.264 beside the frames, or null. */
        final AvcStream.Settings video;

        Request(int interval, int maxBytes, long maxMs, AvcStream.Settings video) {
            this.interval = interval;
            this.maxBytes = maxBytes;
            this.maxMs = maxMs;
            this.video = video;
        }
    }

    final class Frame {
        final byte[] jpeg;
        final int width;
        final int height;
        final long sampledAt;

        Frame(byte[] jpeg, int width, int height, long sampledAt) {
            this.jpeg = jpeg;
            this.width = width;
            this.height = height;
            this.sampledAt = sampledAt;
        }
    }

    interface Backend {
        boolean permitted();

        /** The preview output at a size the camera advertises; it keeps only the newest image. */
        Preview preview(String id) throws StillCapture.Fault;

        /** A hardware encoder for the preview's size; null when there is none or it refuses the settings. */
        AvcStream.Encoder encoder(Preview preview, AvcStream.Settings settings, AvcStream.Output output);

        /** The clocks a buffer's timestamp may use, the monotonic one first, and the wall clock: microseconds. */
        AvcStream.Units units();

        void open(String id, Consumer<Device> opened, BiConsumer<Device, StillCapture.Failure> failed)
                throws StillCapture.Fault;
    }

    interface Preview extends StillCapture.Resource {
        /** The newest image since the last grab, fit to the budget; null when none arrived or none fits. */
        Frame grab(Fit fit) throws StillCapture.Fault;
    }

    interface Device extends StillCapture.Resource {
        /** A null encoder configures the preview output alone. */
        void configure(Preview preview, AvcStream.Encoder encoder, Consumer<Session> ready, Consumer<Session> failed)
                throws StillCapture.Fault;
    }

    interface Session extends StillCapture.Resource {
        /**
         * Repeat preview requests on the preview output until closed; the encoder gets at most {@code fps} of
         * them a second. A later call replaces the requests.
         */
        void repeat(int fps) throws StillCapture.Fault;
    }

    /** Encodes one image; null when it cannot. */
    interface Encoder {
        byte[] encode(int width, int height, int quality);

        /** The image's own size, which the fit's steps scale from. */
        default int width() {
            return CameraChoice.PREVIEW_WIDTH;
        }

        default int height() {
            return CameraChoice.PREVIEW_HEIGHT;
        }
    }

    /**
     * Steps JPEG quality down, then size, until a frame fits the budget. Each size keeps the image's
     * shape (3/4, then 1/2 of it), so the view never crops; a 640x480 image steps to 480x360 and
     * 320x240. Each frame starts one step above the last fit, so the quality can recover.
     */
    final class Fit {
        /** Scale numerator, denominator and JPEG quality. */
        static final int[][] STEPS = {
            {1, 1, 80}, {1, 1, 65}, {1, 1, 50}, {1, 1, 35}, {3, 4, 50}, {1, 2, 50}, {1, 2, 30},
        };
        final int maxBytes;
        private int last;

        Fit(int maxBytes) {
            this.maxBytes = maxBytes;
        }

        Frame frame(Encoder encoder, long sampledAt) {
            for (int step = Math.max(0, last - 1); step < STEPS.length; step++) {
                int[] scale = STEPS[step];
                // Even sizes: the encoder's YUV source subsamples chroma 2x2.
                int width = encoder.width() * scale[0] / scale[1] & ~1;
                int height = encoder.height() * scale[0] / scale[1] & ~1;
                if (width < 2 || height < 2) return null;
                byte[] jpeg = encoder.encode(width, height, scale[2]);
                if (jpeg == null || jpeg.length < 1) return null;
                if (jpeg.length <= maxBytes) {
                    last = step;
                    return new Frame(jpeg, width, height, sampledAt);
                }
            }
            last = STEPS.length - 1;
            return null;
        }
    }

    /** Runs one stream and owns its resources on the callback thread. */
    final class Repeating implements StreamCapture {
        /** A stream that yields no frame for this long, or two intervals if longer, ends as a camera error. */
        static final long STALL = 5000;
        /** A keyframe costs many times another unit, so requests closer than this are one. */
        static final long KEYFRAME_SPACING = 500;
        private final Backend backend;
        private final StillCapture.Scheduler scheduler;

        Repeating(Backend backend, StillCapture.Scheduler scheduler) {
            this.backend = backend;
            this.scheduler = scheduler;
        }

        @Override public Running start(String id, Request request, Sink sink) {
            Run run = new Run(id, request, sink);
            scheduler.post(() -> run.open(request.video));
            return run;
        }

        /** One stream: a capture with video and, once that is refused, another without. */
        private final class Run implements Running {
            private final String id;
            private final Request request;
            private final Sink sink;
            private final long started = scheduler.now();
            private volatile boolean cancelled;
            private Operation operation;
            private int fps;

            Run(String id, Request request, Sink sink) {
                this.id = id;
                this.request = request;
                this.sink = sink;
                fps = request.video == null ? 0 : request.video.fps;
            }

            void open(AvcStream.Settings video) {
                if (cancelled) return;
                operation = new Operation(this, video);
                operation.open(Math.max(1, request.maxMs - (scheduler.now() - started)));
            }

            void refused(AvcStream.Refusal refusal) {
                if (cancelled) return;
                sink.videoRefused(refusal);
                open(null);
            }

            @Override public void close() {
                cancelled = true;
                scheduler.post(() -> {
                    if (operation != null) operation.finish(null);
                });
            }

            @Override public void keyframe() {
                scheduler.post(() -> {
                    if (operation != null) operation.keyframe();
                });
            }

            @Override public void rate(int asked) {
                if (request.video == null || asked < 1) return;
                scheduler.post(() -> {
                    int next = Math.min(asked, request.video.fps);
                    if (next == fps) return;
                    fps = next;
                    if (operation != null) operation.repeat();
                });
            }
        }

        private final class Operation implements AvcStream.Output {
            private final Run run;
            private final Request request;
            private final Sink sink;
            private final AvcStream.Settings video;
            private final AvcStream.Units units;
            private final Fit fit;
            private final StillCapture.Lifetime lifetime = new StillCapture.Lifetime();
            private final Runnable expired = () -> finish(StillCapture.Failure.TIMEOUT);
            private final Runnable tick = this::tick;
            private Preview preview;
            private AvcStream.Encoder encoder;
            private Device device;
            private Session session;
            private long lastFrame;
            private long configuredAt;
            /** When the next tick is due: ticks keep the interval's rate whatever a frame costs to encode. */
            private long due;
            private long lastKeyframe = -KEYFRAME_SPACING;
            /** Written on the encoder's thread: when its last unit came, or -1 before the first. */
            private volatile long lastUnit = -1;
            private volatile boolean stopped;

            Operation(Run run, AvcStream.Settings video) {
                this.run = run;
                this.video = video;
                request = run.request;
                sink = run.sink;
                units = video == null ? null : backend.units();
                fit = new Fit(request.maxBytes);
            }

            private boolean live() {
                return !lifetime.closed() && !run.cancelled;
            }

            void open(long maxMs) {
                step(() -> {
                    if (!backend.permitted()) {
                        finish(StillCapture.Failure.PERMISSION);
                        return;
                    }
                    // Released last-in first-out: session, device, encoder, then the preview output.
                    preview = backend.preview(run.id);
                    lifetime.keep(preview);
                    if (video != null) {
                        encoder = backend.encoder(preview, video, this);
                        if (encoder == null) {
                            refuse(AvcStream.Refusal.NO_ENCODER);
                            return;
                        }
                        lifetime.keep(encoder);
                    }
                    scheduler.postDelayed(expired, maxMs);
                    backend.open(run.id, this::opened, this::deviceFailed);
                });
            }

            private void opened(Device acquired) {
                if (device == acquired) return;
                if (!live() || device != null) {
                    StillCapture.Lifetime.release(acquired);
                    return;
                }
                device = acquired;
                lifetime.keep(acquired);
                step(() -> acquired.configure(preview, encoder, this::configured, this::sessionFailed));
            }

            private void configured(Session acquired) {
                if (session == acquired) return;
                if (!live() || session != null) {
                    StillCapture.Lifetime.release(acquired);
                    return;
                }
                session = acquired;
                lifetime.keep(acquired);
                step(() -> {
                    acquired.repeat(run.fps);
                    lastFrame = scheduler.now();
                    configuredAt = lastFrame;
                    due = lastFrame + request.interval;
                    scheduler.postDelayed(tick, request.interval);
                });
            }

            void repeat() {
                if (encoder != null && session != null) step(() -> session.repeat(run.fps));
            }

            void keyframe() {
                long now = scheduler.now();
                if (encoder == null || now - lastKeyframe < KEYFRAME_SPACING) return;
                lastKeyframe = now;
                try {
                    if (live()) encoder.keyframe();
                } catch (RuntimeException broken) {
                    refuse(AvcStream.Refusal.ENCODER);
                }
            }

            @Override public void buffer(byte[] data, boolean config, boolean keyframe, long pts) {
                AvcStream.Unit unit = units.unit(data, config, keyframe, pts);
                if (unit == null || stopped || run.cancelled) return;
                lastUnit = scheduler.now();
                sink.unit(unit);
                if (units.due()) scheduler.post(this::keyframe);
            }

            @Override public void failed() {
                scheduler.post(() -> refuse(AvcStream.Refusal.ENCODER));
            }

            private void tick() {
                step(() -> {
                    Frame frame = preview.grab(fit);
                    long now = scheduler.now();
                    if (frame != null) {
                        lastFrame = now;
                        sink.frame(frame);
                    } else if (now - lastFrame >= Math.max(STALL, 2L * request.interval)) {
                        fail(StillCapture.Failure.CAMERA);
                        return;
                    }
                    if (encoder != null && now - Math.max(lastUnit, configuredAt) >= STALL) {
                        refuse(AvcStream.Refusal.ENCODER);
                        return;
                    }
                    // A tick that ran past the next one skips it rather than bunching frames.
                    due += request.interval;
                    if (due <= now) due = now + request.interval;
                    if (live()) scheduler.postDelayed(tick, due - now);
                });
            }

            private void deviceFailed(Device failed, StillCapture.Failure failure) {
                if (device != failed) StillCapture.Lifetime.release(failed);
                fail(failure);
            }

            private void sessionFailed(Session failed) {
                if (session != failed) StillCapture.Lifetime.release(failed);
                fail(StillCapture.Failure.CAMERA);
            }

            private void step(Action action) {
                if (!live()) return;
                try {
                    action.run();
                } catch (StillCapture.Fault fault) {
                    fail(fault.failure);
                } catch (SecurityException denied) {
                    finish(StillCapture.Failure.PERMISSION);
                } catch (RuntimeException error) {
                    fail(StillCapture.Failure.CAMERA);
                }
            }

            /** An open camera that fails before the encoder's first unit may only refuse the second output. */
            private void fail(StillCapture.Failure failure) {
                if (encoder != null && device != null && lastUnit < 0 && failure == StillCapture.Failure.CAMERA) {
                    refuse(AvcStream.Refusal.SESSION);
                } else {
                    finish(failure);
                }
            }

            private void refuse(AvcStream.Refusal refusal) {
                if (release()) run.refused(refusal);
            }

            void finish(StillCapture.Failure failure) {
                if (release() && !run.cancelled && failure != null) sink.ended(failure);
            }

            private boolean release() {
                stopped = true;
                if (!lifetime.close()) return false;
                scheduler.remove(expired);
                scheduler.remove(tick);
                return true;
            }
        }

        private interface Action {
            void run() throws StillCapture.Fault;
        }
    }
}
