package org.portos.echoscreen;

import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.BiConsumer;
import java.util.function.Consumer;

/**
 * A repeating capture for the bridge's camera stream: a 4:3 preview runs for the whole field of
 * view and its newest image is encoded at the stream's interval, fit to the stream's byte budget.
 * Frames stay in memory; only the sink sees them.
 *
 * <p>The self-view adds a display surface to the same capture session. One camera stays open for
 * both; either alone opens it, and it closes when neither is left.
 */
interface StreamCapture {
    StillCapture.Cancel start(String id, Request request, Sink sink);

    /**
     * Shows the camera on a display surface (an {@code android.view.Surface} on the device), or
     * removes it with null. The capture session is rebuilt with every output still wanted.
     */
    void setPreview(Object surface);

    /** While held, the camera stays closed so a still can open it; the self-view resumes on release. */
    void hold(boolean held);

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

        /** The camera a self-view opens when no stream names one; null when there is none. */
        String camera();

        /** The stream's image output; it keeps only the newest image. */
        Preview preview();

        void open(String id, Consumer<Device> opened, BiConsumer<Device, StillCapture.Failure> failed)
                throws StillCapture.Fault;
    }

    interface Preview extends StillCapture.Resource {
        /** The newest image since the last grab, fit to the budget; null when none arrived or none fits. */
        Frame grab(Fit fit) throws StillCapture.Fault;
    }

    interface Device extends StillCapture.Resource {
        /** One session on the stream's output, the display surface, or both; one of them may be null. */
        void configure(Preview images, Object surface, Consumer<Session> ready, Consumer<Session> failed)
                throws StillCapture.Fault;
    }

    interface Session extends StillCapture.Resource {
        /** Repeat preview requests on every output of the session until closed. */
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

    /**
     * Owns the one camera on the callback thread, shared by at most one stream and one self-view.
     * Every change of outputs closes the session and configures a new one on the open device.
     */
    final class Repeating implements StreamCapture {
        /** A stream that yields no frame for this long, or two intervals if longer, ends as a camera error. */
        static final long STALL = 5000;
        private final Backend backend;
        private final StillCapture.Scheduler scheduler;
        private Operation stream;
        private Object surface;
        private boolean held;
        /** Set by a camera failure; the camera stays closed until the outputs change. */
        private boolean failed;
        private Camera camera;

        Repeating(Backend backend, StillCapture.Scheduler scheduler) {
            this.backend = backend;
            this.scheduler = scheduler;
        }

        @Override public StillCapture.Cancel start(String id, Request request, Sink sink) {
            Operation operation = new Operation(id, request, sink);
            scheduler.post(operation::attach);
            return operation::cancel;
        }

        @Override public void setPreview(Object next) {
            scheduler.post(() -> {
                if (surface == next) return;
                surface = next;
                failed = false;
                rebuild();
            });
        }

        @Override public void hold(boolean next) {
            scheduler.post(() -> {
                if (held == next) return;
                held = next;
                failed = false;
                rebuild();
            });
        }

        /** Closes the session; then reopens or reconfigures for the outputs still wanted. */
        private void rebuild() {
            boolean wanted = !held && !failed && (stream != null || surface != null);
            Camera current = camera;
            if (current != null) {
                current.closeSession();
                if (!wanted || (stream != null && !stream.id.equals(current.id))) {
                    camera = null;
                    current.close();
                    current = null;
                }
            }
            if (!wanted) return;
            if (current == null) {
                open(stream != null ? stream.id : backend.camera());
            } else if (current.device != null) {
                configure(current);
            }
        }

        private void open(String id) {
            if (id == null || !backend.permitted()) {
                failed = true;
                if (stream != null) stream.finish(StillCapture.Failure.PERMISSION);
                return;
            }
            Camera opening = new Camera(id);
            camera = opening;
            guard(opening, () -> backend.open(id, acquired -> opened(opening, acquired),
                    (device, failure) -> deviceFailed(opening, device, failure)));
        }

        private void opened(Camera owner, Device acquired) {
            if (owner.device == acquired) return;
            if (owner != camera || owner.device != null) {
                StillCapture.Lifetime.release(acquired);
                return;
            }
            owner.device = acquired;
            configure(owner);
        }

        private void configure(Camera owner) {
            Outputs outputs = new Outputs(stream == null ? null : stream.images, surface);
            owner.pending = outputs;
            guard(owner, () -> owner.device.configure(outputs.images, outputs.surface,
                    acquired -> configured(owner, outputs, acquired),
                    acquired -> sessionFailed(owner, outputs, acquired)));
        }

        private void configured(Camera owner, Outputs outputs, Session acquired) {
            if (owner.session == acquired) return;
            if (owner != camera || owner.pending != outputs) {
                StillCapture.Lifetime.release(acquired);
                return;
            }
            owner.pending = null;
            owner.session = acquired;
            guard(owner, () -> {
                acquired.repeat();
                if (stream != null && outputs.images == stream.images) stream.repeating();
            });
        }

        private void deviceFailed(Camera owner, Device device, StillCapture.Failure failure) {
            if (owner.device != device) StillCapture.Lifetime.release(device);
            cameraFailed(owner, failure);
        }

        private void sessionFailed(Camera owner, Outputs outputs, Session session) {
            if (owner.session != session) StillCapture.Lifetime.release(session);
            if (owner.pending == outputs) cameraFailed(owner, StillCapture.Failure.CAMERA);
        }

        /** Closes the camera for every consumer; the stream ends, the self-view waits for a change. */
        private void cameraFailed(Camera owner, StillCapture.Failure failure) {
            if (owner != camera) return;
            camera = null;
            failed = true;
            owner.close();
            if (stream != null) stream.finish(failure);
        }

        private void guard(Camera owner, Action action) {
            try {
                action.run();
            } catch (StillCapture.Fault fault) {
                cameraFailed(owner, fault.failure);
            } catch (SecurityException denied) {
                cameraFailed(owner, StillCapture.Failure.PERMISSION);
            } catch (RuntimeException error) {
                cameraFailed(owner, StillCapture.Failure.CAMERA);
            }
        }

        /** The outputs one session was configured with. */
        private static final class Outputs {
            final Preview images;
            final Object surface;

            Outputs(Preview images, Object surface) {
                this.images = images;
                this.surface = surface;
            }
        }

        /** One open camera. Released last-in first-out: session, then device. */
        private static final class Camera {
            final String id;
            Device device;
            Session session;
            /** The outputs being configured; a session that arrives for any other is released. */
            Outputs pending;

            Camera(String id) {
                this.id = id;
            }

            void closeSession() {
                pending = null;
                if (session != null) StillCapture.Lifetime.release(session);
                session = null;
            }

            void close() {
                closeSession();
                if (device != null) StillCapture.Lifetime.release(device);
                device = null;
            }
        }

        /** One stream: its image output, ticks and end. Callback thread only, except cancel. */
        private final class Operation {
            final String id;
            private final Request request;
            private final Sink sink;
            private final Fit fit;
            private final AtomicBoolean cancelled = new AtomicBoolean();
            private final Runnable expired = () -> finish(StillCapture.Failure.TIMEOUT);
            private final Runnable tick = this::tick;
            Preview images;
            private boolean done;
            private boolean ticking;
            private long lastFrame;

            Operation(String id, Request request, Sink sink) {
                this.id = id;
                this.request = request;
                this.sink = sink;
                fit = new Fit(request.maxBytes);
            }

            void attach() {
                step(() -> {
                    if (!backend.permitted()) {
                        finish(StillCapture.Failure.PERMISSION);
                        return;
                    }
                    if (stream != null) {
                        finish(StillCapture.Failure.BUSY);
                        return;
                    }
                    images = backend.preview();
                    stream = this;
                    failed = false;
                    scheduler.postDelayed(expired, request.maxMs);
                    rebuild();
                });
            }

            /** The first session with this stream's output starts the ticks; a rebuild keeps them. */
            void repeating() {
                if (ticking) return;
                ticking = true;
                lastFrame = scheduler.now();
                scheduler.postDelayed(tick, request.interval);
            }

            private void tick() {
                step(() -> {
                    Frame frame = images.grab(fit);
                    long now = scheduler.now();
                    if (frame != null) {
                        lastFrame = now;
                        sink.frame(frame);
                    } else if (now - lastFrame >= Math.max(STALL, 2L * request.interval)) {
                        finish(StillCapture.Failure.CAMERA);
                        return;
                    }
                    if (!done) scheduler.postDelayed(tick, request.interval);
                });
            }

            private void step(Action action) {
                if (done || cancelled.get()) {
                    finish(null);
                    return;
                }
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

            /** Releases session and device (or rebuilds for the self-view) before the image output. */
            void finish(StillCapture.Failure failure) {
                if (done) return;
                done = true;
                scheduler.remove(expired);
                scheduler.remove(tick);
                if (stream == this) {
                    stream = null;
                    rebuild();
                }
                if (images != null) StillCapture.Lifetime.release(images);
                if (!cancelled.get() && failure != null) sink.ended(failure);
            }
        }

        private interface Action {
            void run() throws StillCapture.Fault;
        }
    }
}
