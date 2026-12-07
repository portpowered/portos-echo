package org.portos.echoscreen;

import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.BiConsumer;
import java.util.function.Consumer;

/**
 * A repeating capture for the bridge's camera stream: a 4:3 preview runs for the whole field of
 * view and its newest image is encoded at the stream's interval, fit to the stream's byte budget.
 * Frames stay in memory; only the sink sees them.
 */
interface StreamCapture {
    StillCapture.Cancel start(String id, Request request, Sink sink);

    /** Called on the camera callback thread. A cancelled stream never reports. */
    interface Sink {
        void frame(Frame frame);

        void ended(StillCapture.Failure failure);
    }

    final class Request {
        final int interval;
        final int maxBytes;
        final long maxMs;

        Request(int interval, int maxBytes, long maxMs) {
            this.interval = interval;
            this.maxBytes = maxBytes;
            this.maxMs = maxMs;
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

        /** The preview output; it keeps only the newest image. */
        Preview preview();

        void open(String id, Consumer<Device> opened, BiConsumer<Device, StillCapture.Failure> failed)
                throws StillCapture.Fault;
    }

    interface Preview extends StillCapture.Resource {
        /** The newest image since the last grab, fit to the budget; null when none arrived or none fits. */
        Frame grab(Fit fit) throws StillCapture.Fault;
    }

    interface Device extends StillCapture.Resource {
        void configure(Preview preview, Consumer<Session> ready, Consumer<Session> failed) throws StillCapture.Fault;
    }

    interface Session extends StillCapture.Resource {
        /** Repeat preview requests on the preview output until closed. */
        void repeat() throws StillCapture.Fault;
    }

    /** Encodes one image; null when it cannot. */
    interface Encoder {
        byte[] encode(int width, int height, int quality);
    }

    /**
     * Steps JPEG quality down, then size, until a frame fits the budget. Every size is 4:3, so the
     * view never crops. Each frame starts one step above the last fit, so the quality can recover.
     */
    final class Fit {
        static final int[][] STEPS = {
            {640, 480, 80}, {640, 480, 65}, {640, 480, 50}, {640, 480, 35}, {480, 360, 50}, {320, 240, 50},
            {320, 240, 30},
        };
        final int maxBytes;
        private int last;

        Fit(int maxBytes) {
            this.maxBytes = maxBytes;
        }

        Frame frame(Encoder encoder, long sampledAt) {
            for (int step = Math.max(0, last - 1); step < STEPS.length; step++) {
                int[] size = STEPS[step];
                byte[] jpeg = encoder.encode(size[0], size[1], size[2]);
                if (jpeg == null || jpeg.length < 1) return null;
                if (jpeg.length <= maxBytes) {
                    last = step;
                    return new Frame(jpeg, size[0], size[1], sampledAt);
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
        private final Backend backend;
        private final StillCapture.Scheduler scheduler;

        Repeating(Backend backend, StillCapture.Scheduler scheduler) {
            this.backend = backend;
            this.scheduler = scheduler;
        }

        @Override public StillCapture.Cancel start(String id, Request request, Sink sink) {
            Operation operation = new Operation(request, sink);
            scheduler.post(() -> operation.open(id));
            return operation::cancel;
        }

        private final class Operation {
            private final Request request;
            private final Sink sink;
            private final Fit fit;
            private final StillCapture.Lifetime lifetime = new StillCapture.Lifetime();
            private final AtomicBoolean cancelled = new AtomicBoolean();
            private final Runnable expired = () -> finish(StillCapture.Failure.TIMEOUT);
            private final Runnable tick = this::tick;
            private Preview preview;
            private Device device;
            private Session session;
            private long lastFrame;

            Operation(Request request, Sink sink) {
                this.request = request;
                this.sink = sink;
                fit = new Fit(request.maxBytes);
            }

            private boolean live() {
                return !lifetime.closed() && !cancelled.get();
            }

            void open(String id) {
                step(() -> {
                    if (!backend.permitted()) {
                        finish(StillCapture.Failure.PERMISSION);
                        return;
                    }
                    // Released last-in first-out: session, device, then the preview output.
                    preview = backend.preview();
                    lifetime.keep(preview);
                    scheduler.postDelayed(expired, request.maxMs);
                    backend.open(id, this::opened, this::deviceFailed);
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
                step(() -> acquired.configure(preview, this::configured, this::sessionFailed));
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
                    acquired.repeat();
                    lastFrame = scheduler.now();
                    scheduler.postDelayed(tick, request.interval);
                });
            }

            private void tick() {
                step(() -> {
                    Frame frame = preview.grab(fit);
                    long now = scheduler.now();
                    if (frame != null) {
                        lastFrame = now;
                        sink.frame(frame);
                    } else if (now - lastFrame >= Math.max(STALL, 2L * request.interval)) {
                        finish(StillCapture.Failure.CAMERA);
                        return;
                    }
                    if (live()) scheduler.postDelayed(tick, request.interval);
                });
            }

            private void deviceFailed(Device failed, StillCapture.Failure failure) {
                if (device != failed) StillCapture.Lifetime.release(failed);
                finish(failure);
            }

            private void sessionFailed(Session failed) {
                if (session != failed) StillCapture.Lifetime.release(failed);
                finish(StillCapture.Failure.CAMERA);
            }

            private void step(Action action) {
                if (!live()) return;
                try {
                    action.run();
                } catch (StillCapture.Fault fault) {
                    finish(fault.failure);
                } catch (SecurityException denied) {
                    finish(StillCapture.Failure.PERMISSION);
                } catch (RuntimeException error) {
                    finish(StillCapture.Failure.CAMERA);
                }
            }

            void cancel() {
                cancelled.set(true);
                scheduler.post(() -> finish(null));
            }

            private void finish(StillCapture.Failure failure) {
                if (!lifetime.close()) return;
                scheduler.remove(expired);
                scheduler.remove(tick);
                if (!cancelled.get() && failure != null) sink.ended(failure);
            }
        }

        private interface Action {
            void run() throws StillCapture.Fault;
        }
    }
}
