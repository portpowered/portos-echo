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
import android.view.Surface;
import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.List;
import java.util.function.BiConsumer;
import java.util.function.Consumer;

/**
 * Adapts Camera2 to the repeating stream: a 640x480 YUV preview (the sensor's full 4:3 view)
 * whose newest image is held, converted and encoded on the stream's tick. Pixels stay in memory.
 * The self-view's display surface joins the same session; its pixels go only to the screen.
 */
final class AndroidStreamCapture implements StreamCapture, StreamCapture.Backend {
    /** The stream's image size, and the self-view surface's buffer size. */
    static final int WIDTH = 640;
    static final int HEIGHT = 480;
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

    @Override public StillCapture.Cancel start(String id, Request request, Sink sink) {
        return stream.start(id, request, sink);
    }

    /** {@code surface} is an {@link Surface}, or null to remove the self-view. */
    @Override public void setPreview(Object surface) {
        stream.setPreview((Surface) surface);
    }

    @Override public void hold(boolean held) {
        stream.hold(held);
    }

    /** Runs after every camera change asked for before it, on the camera thread. */
    void afterCamera(Runnable task) {
        handler.post(task);
    }

    @Override public boolean permitted() {
        return context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED;
    }

    /** The front camera, which faces the room; else the first. */
    @Override public String camera() {
        if (cameras == null) return null;
        try {
            String[] ids = cameras.getCameraIdList();
            for (String id : ids) {
                Integer facing = cameras.getCameraCharacteristics(id).get(CameraCharacteristics.LENS_FACING);
                if (facing != null && facing == CameraCharacteristics.LENS_FACING_FRONT) return id;
            }
            return ids.length > 0 ? ids[0] : null;
        } catch (CameraAccessException | RuntimeException error) {
            return null;
        }
    }

    @Override public Preview preview() {
        // Three buffers: one held for the next tick, two for the camera and the newest arrival.
        PreviewOutput output = new PreviewOutput(ImageReader.newInstance(WIDTH, HEIGHT, ImageFormat.YUV_420_888, 3));
        try {
            output.images.setOnImageAvailableListener(received -> output.arrived(), handler);
            return output;
        } catch (RuntimeException error) {
            output.close();
            throw error;
        }
    }

    @Override public void open(String id, Consumer<Device> opened, BiConsumer<Device, StillCapture.Failure> failed)
            throws StillCapture.Fault {
        if (cameras == null) throw new StillCapture.Fault(StillCapture.Failure.CAMERA);
        try {
            cameras.openCamera(id, new CameraDevice.StateCallback() {
                private DeviceHandle device;

                private DeviceHandle handle(CameraDevice received) {
                    if (device == null) device = new DeviceHandle(received);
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
            try {
                if (image.getWidth() != WIDTH || image.getHeight() != HEIGHT) return null;
                nv21 = nv21(image);
            } finally {
                image.close();
            }
            JpegEncoder encoder = new JpegEncoder(nv21);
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
        private Bitmap full;

        JpegEncoder(byte[] nv21) {
            this.nv21 = nv21;
        }

        @Override public byte[] encode(int width, int height, int quality) {
            ByteArrayOutputStream output = new ByteArrayOutputStream(64 * 1024);
            if (width == WIDTH && height == HEIGHT) {
                YuvImage image = new YuvImage(nv21, ImageFormat.NV21, WIDTH, HEIGHT, null);
                return image.compressToJpeg(new Rect(0, 0, WIDTH, HEIGHT), quality, output) ? output.toByteArray() : null;
            }
            if (full == null) {
                byte[] jpeg = encode(WIDTH, HEIGHT, 95);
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
    private static byte[] nv21(Image image) {
        int size = WIDTH * HEIGHT;
        byte[] out = new byte[size + size / 2];
        Image.Plane[] planes = image.getPlanes();
        copy(planes[0], WIDTH, HEIGHT, out, 0, 1);
        copy(planes[2], WIDTH / 2, HEIGHT / 2, out, size, 2);
        copy(planes[1], WIDTH / 2, HEIGHT / 2, out, size + 1, 2);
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

        DeviceHandle(CameraDevice device) {
            this.device = device;
        }

        @Override public void configure(Preview images, Object surface, Consumer<Session> ready,
                Consumer<Session> failed) throws StillCapture.Fault {
            List<Surface> outputs = new ArrayList<>(2);
            if (images != null) outputs.add(((PreviewOutput) images).images.getSurface());
            if (surface != null) outputs.add((Surface) surface);
            try {
                device.createCaptureSession(outputs, new CameraCaptureSession.StateCallback() {
                    private SessionHandle session;

                    private SessionHandle handle(CameraCaptureSession received) {
                        if (session == null) session = new SessionHandle(device, received, outputs);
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
        private final CameraDevice device;
        private final CameraCaptureSession session;
        private final List<Surface> outputs;

        SessionHandle(CameraDevice device, CameraCaptureSession session, List<Surface> outputs) {
            this.device = device;
            this.session = session;
            this.outputs = outputs;
        }

        @Override public void repeat() throws StillCapture.Fault {
            try {
                CaptureRequest.Builder request = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW);
                for (Surface output : outputs) request.addTarget(output);
                request.set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO);
                request.set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON);
                session.setRepeatingRequest(request.build(), null, handler);
            } catch (CameraAccessException error) {
                throw AndroidStillCapture.access(error.getReason());
            }
        }

        @Override public void close() {
            session.close();
        }
    }
}
