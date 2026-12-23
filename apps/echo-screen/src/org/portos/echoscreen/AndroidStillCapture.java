package org.portos.echoscreen;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.ImageFormat;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCaptureSession;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CaptureFailure;
import android.hardware.camera2.CaptureRequest;
import android.hardware.camera2.CaptureResult;
import android.hardware.camera2.TotalCaptureResult;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.media.Image;
import android.media.ImageReader;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.SystemClock;
import android.util.Log;
import android.util.Size;
import android.view.Surface;
import java.io.ByteArrayOutputStream;
import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.ConcurrentHashMap;
import java.util.function.BiConsumer;
import java.util.function.Consumer;

/** Adapts Camera2 and the process-wide callback looper to a single JPEG capture. */
final class AndroidStillCapture implements StillCapture, StillCapture.Backend {
    private static final byte STILL_QUALITY = 90;
    private static final int SCALED_QUALITY = 85;
    /** A full-view source is scaled down before the wire's 4 MiB limit applies. */
    private static final int MAX_SOURCE = 4 * CameraWire.MAX_JPEG;
    private static final String TAG = "EchoCamera";
    /**
     * Each camera's static characteristics, read once per process: a still read them about six times, and on a
     * LEGACY HAL each read rebuilds them from the Camera1 parameters. They never change while the app runs.
     */
    private static final ConcurrentHashMap<String, CameraCharacteristics> FACTS = new ConcurrentHashMap<>();
    private final Context context;
    private final CameraManager cameras;
    private final Handler handler = CallbackThread.HANDLER;
    private final SingleShot capture = new SingleShot(this, new Scheduler() {
        @Override public long now() { return SystemClock.elapsedRealtime(); }
        @Override public void post(Runnable task) { handler.post(task); }
        @Override public void postDelayed(Runnable task, long delay) { handler.postDelayed(task, delay); }
        @Override public void remove(Runnable task) { handler.removeCallbacks(task); }
    });

    AndroidStillCapture(Context context) {
        this.context = context.getApplicationContext();
        cameras = this.context.getSystemService(CameraManager.class);
    }

    @Override public Cancel start(String id, int timeout, Complete complete) {
        return capture.start(id, timeout, complete);
    }

    /**
     * The first characteristics read after cameraserver starts runs {@code CameraService::initializeShimMetadata}
     * on a LEGACY HAL: cameraserver opens the HAL as itself, caches the Camera1 parameters and closes it before
     * the read returns. A still that starts meanwhile waits for that read inside CameraManager, then proceeds.
     */
    @Override public void warm(String id) {
        if (cameras == null) return;
        new Thread(() -> {
            try {
                characteristics(cameras, lens(cameras, id));
            } catch (Fault fault) {
                Log.w(TAG, "camera warm-up failed: " + fault.failure.wire);
            } catch (CameraAccessException | RuntimeException error) {
                Log.w(TAG, "camera warm-up failed: " + error.getClass().getSimpleName());
            }
        }, "echo-camera-warm").start();
    }

    /** The camera's characteristics, read from the system once and then kept (FACTS). */
    static CameraCharacteristics characteristics(CameraManager cameras, String lens) throws CameraAccessException {
        CameraCharacteristics known = FACTS.get(lens);
        if (known != null) return known;
        CameraCharacteristics read = cameras.getCameraCharacteristics(lens);
        CameraCharacteristics kept = FACTS.putIfAbsent(lens, read);
        return kept == null ? read : kept;
    }

    // An open callback can arrive after Activity destruction. The callback
    // looper stays available so the cancelled operation can close the device.
    static final class CallbackThread {
        static final Handler HANDLER = start();

        private static Handler start() {
            HandlerThread thread = new HandlerThread("echo-camera-device");
            thread.start();
            return new Handler(thread.getLooper());
        }
    }

    @Override public boolean permitted() {
        return context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED;
    }

    @Override public Iterable<Mode> modes(String id) throws Fault {
        if (cameras == null) return Collections.emptyList();
        List<Mode> modes = new ArrayList<>();
        for (Size size : sizes(cameras, id, ImageFormat.JPEG)) modes.add(new Mode(size.getWidth(), size.getHeight()));
        return modes;
    }

    @Override public boolean legacy(String id) {
        try {
            Integer level = characteristics(cameras, lens(cameras, id))
                    .get(CameraCharacteristics.INFO_SUPPORTED_HARDWARE_LEVEL);
            return level != null && level == CameraCharacteristics.INFO_SUPPORTED_HARDWARE_LEVEL_LEGACY;
        } catch (CameraAccessException | Fault | RuntimeException error) {
            return false;
        }
    }

    @Override public CameraDescription describe(String id) {
        try {
            String chosen = lens(cameras, id);
            CameraCharacteristics characteristics = characteristics(cameras, chosen);
            return CameraDescription.of(chosen, characteristics.get(CameraCharacteristics.LENS_FACING),
                    characteristics.get(CameraCharacteristics.INFO_SUPPORTED_HARDWARE_LEVEL));
        } catch (CameraAccessException | Fault | RuntimeException error) {
            return null;
        }
    }

    /** The camera to open for the requested id: the id itself when listed, else the front lens. */
    static String lens(CameraManager cameras, String id) throws Fault {
        if (cameras == null) throw new Fault(Failure.CAMERA);
        try {
            List<CameraChoice.Lens> lenses = new ArrayList<>();
            for (String listed : cameras.getCameraIdList()) {
                lenses.add(new CameraChoice.Lens(listed,
                        characteristics(cameras, listed).get(CameraCharacteristics.LENS_FACING)));
            }
            String chosen = CameraChoice.lens(id, lenses);
            if (chosen == null) throw new Fault(Failure.CAMERA);
            return chosen;
        } catch (CameraAccessException error) {
            throw access(error.getReason());
        }
    }

    /** The output sizes the camera advertises for a format; empty when it advertises none. */
    static List<Size> sizes(CameraManager cameras, String id, int format) throws Fault {
        try {
            StreamConfigurationMap streams = characteristics(cameras, lens(cameras, id))
                    .get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
            Size[] sizes = streams == null ? null : streams.getOutputSizes(format);
            return sizes == null ? Collections.<Size>emptyList() : Arrays.asList(sizes);
        } catch (CameraAccessException error) {
            throw access(error.getReason());
        }
    }

    /** The preview size within 640x480 that the camera advertises for YUV (CameraChoice.preview). */
    static Size preview(CameraManager cameras, String id) throws Fault {
        List<int[]> offered = new ArrayList<>();
        for (Size size : sizes(cameras, id, ImageFormat.YUV_420_888)) {
            offered.add(new int[] {size.getWidth(), size.getHeight()});
        }
        int[] chosen = CameraChoice.preview(offered, CameraChoice.PREVIEW_WIDTH, CameraChoice.PREVIEW_HEIGHT);
        if (chosen == null) throw new Fault(Failure.CAMERA);
        return new Size(chosen[0], chosen[1]);
    }

    @Override public Reader reader(Mode mode, Runnable ready) {
        JpegReader reader = new JpegReader(ImageReader.newInstance(mode.width, mode.height, ImageFormat.JPEG, 1), mode);
        try {
            reader.images.setOnImageAvailableListener(received -> ready.run(), handler);
            return reader;
        } catch (RuntimeException error) {
            reader.close();
            throw error;
        }
    }

    /** The warm-up preview: small, two buffers, every frame discarded. */
    @Override public Resource warmup(String id) throws Fault {
        Size size = preview(cameras, id);
        ImageReader images = ImageReader.newInstance(size.getWidth(), size.getHeight(), ImageFormat.YUV_420_888, 2);
        WarmupOutput output = new WarmupOutput(images);
        try {
            images.setOnImageAvailableListener(received -> {
                try (Image image = received.acquireLatestImage()) {
                    // Discarded: the warm-up exists only to run auto-exposure.
                } catch (RuntimeException ignored) {
                    // A closed reader or a full queue drops the frame.
                }
            }, handler);
            return output;
        } catch (RuntimeException error) {
            output.close();
            throw error;
        }
    }

    @Override public void open(String id, Consumer<Device> opened, BiConsumer<Device, Failure> failed) throws Fault {
        String lens = lens(cameras, id);
        try {
            cameras.openCamera(lens, new CameraDevice.StateCallback() {
                private DeviceHandle device;

                private DeviceHandle handle(CameraDevice received) {
                    if (device == null) device = new DeviceHandle(received);
                    return device;
                }

                @Override public void onOpened(CameraDevice received) {
                    opened.accept(handle(received));
                }

                @Override public void onDisconnected(CameraDevice received) {
                    failed.accept(handle(received), Failure.CAMERA);
                }

                @Override public void onError(CameraDevice received, int error) {
                    failed.accept(handle(received), error == ERROR_CAMERA_IN_USE || error == ERROR_MAX_CAMERAS_IN_USE
                            ? Failure.BUSY : Failure.CAMERA);
                }
            }, handler);
        } catch (CameraAccessException error) {
            throw access(error.getReason());
        }
    }

    private static final class WarmupOutput implements Resource {
        final ImageReader images;

        WarmupOutput(ImageReader images) {
            this.images = images;
        }

        @Override public void close() {
            images.close();
        }
    }

    private static final class JpegReader implements Reader {
        private final ImageReader images;
        private final Mode mode;

        JpegReader(ImageReader images, Mode mode) {
            this.images = images;
            this.mode = mode;
        }

        @Override public Result read() {
            try (Image image = images.acquireNextImage()) {
                if (image == null) return null;
                long sampledAt = System.currentTimeMillis();
                ByteBuffer buffer = image.getPlanes()[0].getBuffer();
                int limit = mode.scaled() ? MAX_SOURCE : CameraWire.MAX_JPEG;
                if (buffer.remaining() > limit) return Result.failure(Failure.CAMERA);
                byte[] bytes = new byte[buffer.remaining()];
                buffer.get(bytes);
                byte[] sent = mode.scaled() ? scale(bytes, mode) : bytes;
                Health health = sent == null ? null : measure(sent);
                if (health == null) return Result.failure(Failure.CAMERA);
                return Result.jpeg(sent, health.width, health.height, sampledAt, health);
            }
        }

        /** Decode the JPEG that will be sent and measure it; a frame that does not decode fails. */
        private static Health measure(byte[] jpeg) {
            BitmapFactory.Options options = new BitmapFactory.Options();
            options.inPreferredConfig = Bitmap.Config.RGB_565;
            Bitmap decoded = BitmapFactory.decodeByteArray(jpeg, 0, jpeg.length, options);
            if (decoded == null) return null;
            try {
                int width = decoded.getWidth();
                int height = decoded.getHeight();
                int[] row = new int[width];
                int[] samples = new int[((width + Health.STEP - 1) / Health.STEP) * ((height + Health.STEP - 1) / Health.STEP)];
                int count = 0;
                for (int y = 0; y < height; y += Health.STEP) {
                    decoded.getPixels(row, 0, width, 0, y, width, 1);
                    for (int x = 0; x < width; x += Health.STEP) samples[count++] = row[x];
                }
                return Health.measure(width, height, samples, count);
            } finally {
                decoded.recycle();
            }
        }

        /** Decode, scale with filtering and re-encode; the frame stays in memory only. */
        private static byte[] scale(byte[] source, Mode mode) {
            Bitmap decoded = BitmapFactory.decodeByteArray(source, 0, source.length);
            if (decoded == null) return null;
            Bitmap scaled = null;
            try {
                scaled = Bitmap.createScaledBitmap(decoded, mode.outputWidth, mode.outputHeight, true);
                ByteArrayOutputStream output = new ByteArrayOutputStream(source.length / 2);
                return scaled.compress(Bitmap.CompressFormat.JPEG, SCALED_QUALITY, output) ? output.toByteArray() : null;
            } finally {
                if (scaled != null && scaled != decoded) scaled.recycle();
                decoded.recycle();
            }
        }

        @Override public void close() {
            images.close();
        }
    }

    private final class DeviceHandle implements Device {
        private final CameraDevice device;

        DeviceHandle(CameraDevice device) {
            this.device = device;
        }

        @Override public void configure(Reader reader, Resource warmup, Consumer<Session> ready,
                Consumer<Session> failed) throws Fault {
            JpegReader jpeg = (JpegReader) reader;
            WarmupOutput preview = (WarmupOutput) warmup;
            List<Surface> outputs = preview == null ? Collections.singletonList(jpeg.images.getSurface())
                    : Arrays.asList(jpeg.images.getSurface(), preview.images.getSurface());
            try {
                device.createCaptureSession(outputs, new CameraCaptureSession.StateCallback() {
                    private SessionHandle session;

                    private SessionHandle handle(CameraCaptureSession received) {
                        if (session == null) session = new SessionHandle(device, received, jpeg, preview);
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
                throw access(error.getReason());
            }
        }

        @Override public void close() {
            device.close();
        }
    }

    private final class SessionHandle implements Session {
        private final CameraDevice device;
        private final CameraCaptureSession session;
        private final JpegReader jpeg;
        /** Null when the JPEG runs alone. */
        private final WarmupOutput preview;

        SessionHandle(CameraDevice device, CameraCaptureSession session, JpegReader jpeg, WarmupOutput preview) {
            this.device = device;
            this.session = session;
            this.jpeg = jpeg;
            this.preview = preview;
        }

        @Override public void warm(Frame frame) throws Fault {
            try {
                CaptureRequest.Builder request = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW);
                request.addTarget(preview.images.getSurface());
                request.set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO);
                request.set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON);
                session.setRepeatingRequest(request.build(), new CameraCaptureSession.CaptureCallback() {
                    @Override public void onCaptureCompleted(CameraCaptureSession owner, CaptureRequest request,
                            TotalCaptureResult result) {
                        frame.completed(result.get(CaptureResult.CONTROL_AE_STATE));
                    }
                }, handler);
            } catch (CameraAccessException error) {
                throw access(error.getReason());
            }
        }

        @Override public void expose(Exposed exposed, Runnable failed) throws Fault {
            try {
                session.stopRepeating();
                CaptureRequest.Builder request = device.createCaptureRequest(CameraDevice.TEMPLATE_STILL_CAPTURE);
                request.addTarget(jpeg.images.getSurface());
                request.set(CaptureRequest.CONTROL_MODE, CaptureRequest.CONTROL_MODE_AUTO);
                request.set(CaptureRequest.CONTROL_AE_MODE, CaptureRequest.CONTROL_AE_MODE_ON);
                request.set(CaptureRequest.JPEG_QUALITY, STILL_QUALITY);
                session.capture(request.build(), new CameraCaptureSession.CaptureCallback() {
                    @Override public void onCaptureCompleted(CameraCaptureSession owner, CaptureRequest request,
                            TotalCaptureResult result) {
                        exposed.completed(result.get(CaptureResult.CONTROL_AE_STATE),
                                result.get(CaptureResult.SENSOR_EXPOSURE_TIME),
                                result.get(CaptureResult.SENSOR_SENSITIVITY));
                    }

                    @Override public void onCaptureFailed(CameraCaptureSession owner,
                            CaptureRequest request, CaptureFailure failure) {
                        failed.run();
                    }
                }, handler);
            } catch (CameraAccessException error) {
                throw access(error.getReason());
            }
        }

        @Override public void close() {
            session.close();
        }
    }

    static Fault access(int reason) {
        return new Fault(reason == CameraAccessException.CAMERA_IN_USE || reason == CameraAccessException.MAX_CAMERAS_IN_USE
                ? Failure.BUSY : Failure.CAMERA);
    }
}
