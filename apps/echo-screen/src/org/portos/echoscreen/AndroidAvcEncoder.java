package org.portos.echoscreen;

import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCodecInfo.CodecCapabilities;
import android.media.MediaCodecInfo.CodecProfileLevel;
import android.media.MediaCodecInfo.EncoderCapabilities;
import android.media.MediaCodecList;
import android.media.MediaFormat;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.view.Surface;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.util.Locale;

/**
 * The board's hardware AVC encoder, fed by the camera through its input surface: Constrained Baseline, constant
 * bitrate, a keyframe every two seconds. Its buffers arrive on its own thread, so converting a JPEG on the camera
 * thread never holds a unit back.
 */
final class AndroidAvcEncoder extends MediaCodec.Callback implements AvcStream.Encoder {
    private static final String MIME = MediaFormat.MIMETYPE_VIDEO_AVC;
    private static final int KEYFRAME_SECONDS = 2;
    private final MediaCodec codec;
    private final AvcStream.Output output;
    private final HandlerThread thread = new HandlerThread("echo-camera-encoder");
    /** The camera session's second output. */
    Surface input;
    private boolean closed;

    private AndroidAvcEncoder(MediaCodec codec, AvcStream.Output output) {
        this.codec = codec;
        this.output = output;
    }

    /** A started encoder, or null when the board lists none for this size or it refuses the settings. */
    static AndroidAvcEncoder open(int width, int height, AvcStream.Settings settings, AvcStream.Output output) {
        for (MediaCodecInfo info : new MediaCodecList(MediaCodecList.REGULAR_CODECS).getCodecInfos()) {
            AndroidAvcEncoder encoder = null;
            try {
                CodecCapabilities able = able(info, width, height);
                if (able == null) continue;
                encoder = new AndroidAvcEncoder(MediaCodec.createByCodecName(info.getName()), output);
                encoder.start(format(able, width, height, settings));
                return encoder;
            } catch (IOException | RuntimeException refused) {
                if (encoder != null) encoder.close();
            }
        }
        return null;
    }

    private static CodecCapabilities able(MediaCodecInfo info, int width, int height) {
        if (!info.isEncoder() || !hardware(info)) return null;
        for (String type : info.getSupportedTypes()) {
            if (!MIME.equalsIgnoreCase(type)) continue;
            CodecCapabilities able = info.getCapabilitiesForType(type);
            for (int color : able.colorFormats) {
                if (color == CodecCapabilities.COLOR_FormatSurface
                        && able.getVideoCapabilities().isSizeSupported(width, height)) return able;
            }
        }
        return null;
    }

    /** Before Android 10 only the names of the platform's software codecs tell them apart. */
    private static boolean hardware(MediaCodecInfo info) {
        if (Build.VERSION.SDK_INT >= 29) return info.isHardwareAccelerated();
        String name = info.getName().toLowerCase(Locale.ROOT);
        return !name.startsWith("omx.google.") && !name.startsWith("c2.android.") && !name.startsWith("c2.google.")
                && !name.contains(".sw.");
    }

    private static MediaFormat format(CodecCapabilities able, int width, int height, AvcStream.Settings settings) {
        MediaFormat format = MediaFormat.createVideoFormat(MIME, width, height);
        format.setInteger(MediaFormat.KEY_COLOR_FORMAT, CodecCapabilities.COLOR_FormatSurface);
        format.setInteger(MediaFormat.KEY_FRAME_RATE, settings.fps);
        format.setInteger(MediaFormat.KEY_BIT_RATE, settings.kbps * 1000);
        format.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, KEYFRAME_SECONDS);
        if (able.getEncoderCapabilities().isBitrateModeSupported(EncoderCapabilities.BITRATE_MODE_CBR)) {
            format.setInteger(MediaFormat.KEY_BITRATE_MODE, EncoderCapabilities.BITRATE_MODE_CBR);
        }
        // An encoder that lists only Baseline gives the constrained tools: none adds the FMO, ASO or
        // redundant slices that Constrained Baseline leaves out.
        int profile = CodecProfileLevel.AVCProfileBaseline;
        for (CodecProfileLevel listed : able.profileLevels) {
            if (listed.profile == CodecProfileLevel.AVCProfileConstrainedBaseline) profile = listed.profile;
        }
        format.setInteger(MediaFormat.KEY_PROFILE, profile);
        // Level 3 holds 640x480 at 30 frames a second. The profile is ignored without a level.
        format.setInteger(MediaFormat.KEY_LEVEL, CodecProfileLevel.AVCLevel3);
        return format;
    }

    private void start(MediaFormat format) {
        thread.start();
        codec.setCallback(this, new Handler(thread.getLooper()));
        codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
        input = codec.createInputSurface();
        codec.start();
    }

    @Override public synchronized void keyframe() {
        if (closed) return;
        Bundle request = new Bundle();
        request.putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0);
        codec.setParameters(request);
    }

    @Override public void onInputBufferAvailable(MediaCodec source, int index) {
        // The input is a surface.
    }

    @Override public void onOutputBufferAvailable(MediaCodec source, int index, MediaCodec.BufferInfo info) {
        byte[] data;
        synchronized (this) {
            if (closed) return;
            try {
                data = bytes(codec.getOutputBuffer(index), info.offset, info.size);
                codec.releaseOutputBuffer(index, false);
            } catch (IllegalStateException broken) {
                // The codec reports the failure itself (onError).
                return;
            }
        }
        if (data.length == 0) return;
        output.buffer(data, (info.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) != 0,
                (info.flags & MediaCodec.BUFFER_FLAG_KEY_FRAME) != 0, info.presentationTimeUs);
    }

    private static byte[] bytes(ByteBuffer buffer, int offset, int size) {
        if (buffer == null) return new byte[0];
        byte[] data = new byte[size];
        buffer.position(offset);
        buffer.get(data);
        return data;
    }

    /** Some encoders give the SPS and PPS only here, others only as a buffer; the later one stands. */
    @Override public void onOutputFormatChanged(MediaCodec source, MediaFormat format) {
        ByteBuffer sps = format.getByteBuffer("csd-0");
        ByteBuffer pps = format.getByteBuffer("csd-1");
        if (sps == null) return;
        byte[] parameters = bytes(sps, 0, sps.limit());
        if (pps != null) parameters = AvcStream.Units.join(parameters, bytes(pps, 0, pps.limit()));
        output.buffer(parameters, true, false, 0);
    }

    @Override public void onError(MediaCodec source, MediaCodec.CodecException error) {
        output.failed();
    }

    @Override public synchronized void close() {
        if (closed) return;
        closed = true;
        try {
            codec.stop();
        } catch (IllegalStateException broken) {
            // A failed codec still has to be released.
        }
        codec.release();
        if (input != null) input.release();
        thread.quitSafely();
    }
}
