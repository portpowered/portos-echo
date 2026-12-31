package org.portos.echoscreen;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.ImageFormat;
import android.graphics.Rect;
import android.graphics.YuvImage;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCaptureSession;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CaptureRequest;
import android.media.Image;
import android.media.ImageReader;
import android.os.Handler;
import android.os.SystemClock;
import android.util.Range;
import android.util.Size;
import android.view.Surface;
import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.function.BiConsumer;
import java.util.function.Consumer;

/**
 * Adapts Camera2 to the repeating stream: a YUV preview of at most 640x480, the largest 4:3 size the
 * camera advertises (its full view), whose newest image is held, converted and encoded on the
 * stream's tick. With video the hardware encoder's surface is the session's second output. Pixels stay in memory.
 */
final class AndroidStreamCapture implements StreamCapture, StreamCapture.Backend {
    private final Context context;
    private final CameraManager cameras;
    private final Handler handler = AndroidStillCapture.CallbackThread.HANDLER;
    private final Repeating stream = new Repeating(this, new StillCapture.Scheduler() {
        @Override public long now() { return SystemClock.elapsedRealtime(); }
        @Override public void post(Runnable task) { handler.post(task); }
        @Override public void postDelayed(Runnable task, long delay) { handler.postDelayed(task, delay); }
        @Override public void remove(Runnable task) { handler.removeCallbacks(task); }
    });

    AndroidStreamCapture(Context context) {
        this.context = context.getApplicationContext();
        cameras = this.context.getSystemService(CameraManager.class);
    }

    @Override public Running start(String id, Request request, Sink sink) {
        return stream.start(id, request, sink);
    }

    @Override public boolean permitted() {
        return context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED;
    }

    @Override public Preview preview(String id) throws StillCapture.Fault {
        if (cameras == null) throw new StillCapture.Fault(StillCapture.Failure.CAMERA);
        Size size = AndroidStillCapture.preview(cameras, id);
        // Three buffers: one held for the next tick, two for the camera and the newest arrival.
        PreviewOutput output = new PreviewOutput(ImageReader.newInstance(size.getWidth(), size.getHeight(),
                ImageFormat.YUV_420_888, 3));
        try {
            output.images.setOnImageAvailableListener(received -> output.arrived(), handler);
            return output;
        } catch (RuntimeException error) {
            output.close();
            throw error;
        }
    }

    @Override public AvcStream.Encoder encoder(Preview preview, AvcStream.Settings settings,
            AvcStream.Output output) {
        ImageReader images = ((PreviewOutput) preview).images;
        return AndroidAvcEncoder.open(images.getWidth(), images.getHeight(), settings, output);
    }

    /** Camera timestamps are on the uptime clock or, with a REALTIME source, on the boot clock. */
    @Override public AvcStream.Units units() {
        return new AvcStream.Units(System.currentTimeMillis() * 1000, () -> System.nanoTime() / 1000,
                () -> SystemClock.elapsedRealtimeNanos() / 1000);
    }

    @Override public void open(String id, Consumer<Device> opened, BiConsumer<Device, StillCapture.Failure> failed)
            throws StillCapture.Fault {
        String lens = AndroidStillCapture.lens(cameras, id);
        try {
            cameras.openCamera(lens, new CameraDevice.StateCallback() {
                private DeviceHandle device;

                private DeviceHandle handle(CameraDevice received) {
                    if (device == null) device = new DeviceHandle(received, lens);
                    return device;
                }

                @Override public void onOpened(CameraDevice received) {
                    opened.accept(handle(received));
                }

                @Override public void onDisconnected(CameraDevice received) {
                    failed.accept(handle(received), StillCapture.Failure.CAMERA);
                }

                @Override public void onError(CameraDevice received, int error) {
                    failed.accept(handle(received), error == ERROR_CAMERA_IN_USE || error == ERROR_MAX_CAMERAS_IN_USE
                            ? StillCapture.Failure.BUSY : StillCapture.Failure.CAMERA);
                }
            }, handler);
        } catch (CameraAccessException error) {
            throw AndroidStillCapture.access(error.getReason());
        }
    }

    /** Holds only the newest image; every older one is closed on arrival. Callback thread only. */
    private static final class PreviewOutput implements Preview {
        final ImageReader images;
        private Image held;
        private long heldAt;
        private boolean closed;

        PreviewOutput(ImageReader images) {
            this.images = images;
        }

        void arrived() {
            if (closed) return;
            try {
                Image next = images.acquireLatestImage();
                if (next == null) return;
                if (held != null) held.close();
                held = next;
                heldAt = System.currentTimeMillis();
            } catch (RuntimeException ignored) {
                // A closed reader or a full queue drops the frame.
            }
        }

        @Override public Frame grab(Fit fit) {
            Image image = held;
            if (image == null) return null;
            held = null;
            byte[] nv21;
            int width = images.getWidth();
            int height = images.getHeight();
            try {
                if (image.getWidth() != width || image.getHeight() != height) return null;
                nv21 = nv21(image, width, height);
            } finally {
                image.close();
            }
            JpegEncoder encoder = new JpegEncoder(nv21, width, height);
            try {
                return fit.frame(encoder, heldAt);
            } finally {
                encoder.recycle();
            }
        }

        @Override public void close() {
            closed = true;
            if (held != null) held.close();
            held = null;
            images.close();
        }
    }

    /** Encodes the full-size image directly and the smaller sizes from one filtered scale each. */
    private static final class JpegEncoder implements StreamCapture.Encoder {
        private final byte[] nv21;
        private final int sourceWidth;
        private final int sourceHeight;
        private Bitmap full;

        JpegEncoder(byte[] nv21, int width, int height) {
            this.nv21 = nv21;
            sourceWidth = width;
            sourceHeight = height;
        }

        @Override public int width() {
            return sourceWidth;
        }

        @Override public int height() {
            return sourceHeight;
        }

        @Override public byte[] encode(int width, int height, int quality) {
            ByteArrayOutputStream output = new ByteArrayOutputStream(64 * 1024);
            if (width == sourceWidth && height == sourceHeight) {
                YuvImage image = new YuvImage(nv21, ImageFormat.NV21, width, height, null);
                return image.compressToJpeg(new Rect(0, 0, width, height), quality, output) ? output.toByteArray() : null;
            }
            if (full == null) {
                byte[] jpeg = encode(sourceWidth, sourceHeight, 95);
                full = jpeg == null ? null : BitmapFactory.decodeByteArray(jpeg, 0, jpeg.length);
                if (full == null) return null;
            }
            Bitmap scaled = Bitmap.createScaledBitmap(full, width, height, true);
            try {
                return scaled.compress(Bitmap.CompressFormat.JPEG, quality, output) ? output.toByteArray() : null;
            } finally {
                if (scaled != full) scaled.recycle();
            }
        }

        void recycle() {
            if (full != null) full.recycle();
            full = null;
        }
    }

    /** NV21: the Y plane, then V and U interleaved, whatever the planes' strides. */
    private static byte[] nv21(Image image, int width, int height) {
        int size = width * height;
        byte[] out = new byte[size + size / 2];
        Image.Plane[] planes = image.getPlanes();
        copy(planes[0], width, height, out, 0, 1);
        copy(planes[2], width / 2, height / 2, out, size, 2);
        copy(planes[1], width / 2, height / 2, out, size + 1, 2);
        return out;
    }

    private static void copy(Image.Plane plane, int width, int height, byte[] out, int offset, int step) {
        ByteBuffer buffer = plane.getBuffer();
        int rowStride = plane.getRowStride();
        int pixelStride = plane.getPixelStride();
        int at = offset;
        for (int y = 0; y < height; y++) {
            int row = y * rowStride;
            for (int x = 0; x < width; x++) {
                out[at] = buffer.get(row + x * pixelStride);
                at += step;
            }
        }
    }

    private final class DeviceHandle implements Device {
        private final CameraDevice device;
        private final String lens;

        DeviceHandle(CameraDevice device, String lens) {
            this.device = device;
            this.lens = lens;
        }

        @Override public void configure(Preview preview, AvcStream.Encoder encoder, Consumer<Session> ready,
                Consumer<Session> failed) throws StillCapture.Fault {
            Surface frames = ((PreviewOutput) preview).images.getSurface();
            Surface video = encoder == null ? null : ((AndroidAvcEncoder) encoder).input;
            try {
                device.createCaptureSession(video == null ? Collections.singletonList(frames)
                                : Arrays.asList(frames, video),
                        new CameraCaptureSession.StateCallback() {
                    private SessionHandle session;

                    private SessionHandle handle(CameraCaptureSession received) {
                        if (session == null) session = new SessionHandle(DeviceHandle.this, received, frames, video);
                        return session;
                    }

                    @Override public void onConfigured(CameraCaptureSession received) {
                        ready.accept(handle(received));
                    }

                    @Override public void onConfigureFailed(CameraCaptureSession received) {
                        failed.accept(handle(received));
                    }
                }, handler);
            } catch (CameraAccessException error) {
                throw AndroidStillCapture.access(error.getReason());
            }
        }

        @Override public void close() {
            device.close();
        }
    }

    private final class SessionHandle implements Session {
        private final DeviceHandle owner;
        private final CameraCaptureSession session;
        private final Surface frames;
        private final Surface video;

        SessionHandle(DeviceHandle owner, CameraCaptureSession session, Surface frames, Surface video) {
            this.owner = owner;
            this.session = session;
            this.frames = frames;
            this.video = video;
        }

        @Override public void repeat(int fps) throws StillCapture.Fault {
            try {
                CaptureRequest.Builder request = owner.device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW);
                request.addTarget(frames);
                request.set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO);
                request.set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON);
                if (video == null) {
                    session.setRepeatingRequest(request.build(), null, handler);
                    return;
                }
                Range<Integer>[] ranges = AndroidStillCapture.characteristics(cameras, owner.lens)
                        .get(CameraCharacteristics.CONTROL_AE_AVAILABLE_TARGET_FPS_RANGES);
                AvcStream.Rate rate = rate(ranges, fps);
                if (rate.range >= 0) request.set(CaptureRequest.CONTROL_AE_TARGET_FPS_RANGE, ranges[rate.range]);
                CaptureRequest skipped = request.build();
                request.addTarget(video);
                List<CaptureRequest> burst = new ArrayList<>(Collections.nCopies(rate.step, skipped));
                burst.set(0, request.build());
                session.setRepeatingBurst(burst, null, handler);
            } catch (CameraAccessException error) {
                throw AndroidStillCapture.access(error.getReason());
            }
        }

        private AvcStream.Rate rate(Range<Integer>[] ranges, int fps) {
            int[][] bounds = new int[ranges == null ? 0 : ranges.length][];
            for (int index = 0; index < bounds.length; index++) {
                bounds[index] = new int[] {ranges[index].getLower(), ranges[index].getUpper()};
            }
            return AvcStream.Rate.of(bounds, fps);
        }

        @Override public void close() {
            session.close();
        }
    }
}
