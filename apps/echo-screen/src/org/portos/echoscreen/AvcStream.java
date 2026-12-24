package org.portos.echoscreen;

import java.util.function.LongSupplier;

/** The H.264 half of a camera stream, without the platform's encoder: units, their order and their rate. */
interface AvcStream {
    /** What the bridge asked for: the highest frame rate and the constant bitrate. */
    final class Settings {
        final int fps;
        final int kbps;

        Settings(int fps, int kbps) {
            this.fps = fps;
            this.kbps = kbps;
        }
    }

    /** One access unit in Annex-B form; a keyframe starts with its SPS and PPS. */
    final class Unit {
        final byte[] data;
        final boolean keyframe;
        /** Capture time in microseconds since 1970. */
        final long micros;

        Unit(byte[] data, boolean keyframe, long micros) {
            this.data = data;
            this.keyframe = keyframe;
            this.micros = micros;
        }
    }

    /** Why the stream goes on with JPEG frames alone. */
    enum Refusal {
        /** No hardware AVC encoder, or it refused its settings. */
        NO_ENCODER("no_encoder"),
        /** The camera gave nothing with the encoder as a second output. */
        SESSION("session"),
        /** The encoder failed or went quiet while the camera ran. */
        ENCODER("encoder");
        final String wire;

        Refusal(String wire) {
            this.wire = wire;
        }
    }

    /** A running encoder. Once closed it gives nothing more. */
    interface Encoder extends StillCapture.Resource {
        void keyframe();
    }

    /** Called on the encoder's own thread. */
    interface Output {
        /** One output buffer; {@code config} marks the SPS and PPS alone. {@code pts} is in microseconds. */
        void buffer(byte[] data, boolean config, boolean keyframe, long pts);

        void failed();
    }

    /**
     * Turns the encoder's buffers into units. The SPS and PPS go in front of every keyframe, nothing goes out
     * before the first one, and a keyframe is asked for when the last is {@link #SPACING} old: encoders count
     * their keyframe interval in frames, so a lowered rate would stretch it.
     */
    final class Units {
        /** Just over the encoder's own 2 s interval, so a full-rate stream never asks. */
        static final long SPACING = 2200000;
        /** An encoder timestamp older than this is on a clock not known here. */
        private static final long MAX_AGE = 1000000;
        private final LongSupplier[] clocks;
        private final long epoch;
        private byte[] parameters = new byte[0];
        private boolean started;
        private long asked;

        /** {@code wall} is microseconds since 1970; {@code clocks} are those camera timestamps may use. */
        Units(long wall, LongSupplier... clocks) {
            this.clocks = clocks;
            epoch = wall - clocks[0].getAsLong();
        }

        /** The buffer as a unit; null for the parameters alone and before the first whole keyframe. */
        Unit unit(byte[] data, boolean config, boolean keyframe, long pts) {
            if (config) {
                parameters = data;
                return null;
            }
            long captured = captured(pts);
            boolean own = contains(data, 7);
            boolean key = keyframe || contains(data, 5);
            if (key) {
                if (!own && parameters.length == 0) return null;
                started = true;
                asked = captured;
                if (!own) data = join(parameters, data);
            }
            return started ? new Unit(data, key, epoch + captured) : null;
        }

        /** Whether the last keyframe, or the last request for one, is too old. */
        boolean due() {
            long now = clocks[0].getAsLong();
            if (!started || now - asked < SPACING) return false;
            asked = now;
            return true;
        }

        /** The capture time on the first clock. The wall clock is read once, so its corrections cannot bend it. */
        private long captured(long pts) {
            long age = MAX_AGE + 1;
            for (LongSupplier clock : clocks) {
                long candidate = clock.getAsLong() - pts;
                if (candidate >= 0) age = Math.min(age, candidate);
            }
            return clocks[0].getAsLong() - (age > MAX_AGE ? 0 : age);
        }

        /** Whether a NAL unit of this type comes no later than the first slice. */
        private static boolean contains(byte[] data, int type) {
            for (int at = 0; at + 3 < data.length; at++) {
                if (data[at] != 0 || data[at + 1] != 0 || data[at + 2] != 1) continue;
                int found = data[at + 3] & 31;
                if (found == type) return true;
                if (found >= 1 && found <= 5) return false;
            }
            return false;
        }

        static byte[] join(byte[] first, byte[] second) {
            byte[] joined = new byte[first.length + second.length];
            System.arraycopy(first, 0, joined, 0, first.length);
            System.arraycopy(second, 0, joined, first.length, second.length);
            return joined;
        }
    }

    /**
     * How the camera feeds the encoder at no more than a rate: one of its advertised exposure ranges, and the
     * encoder in one request of every {@link #step}. The JPEG reader is in all of them.
     */
    final class Rate {
        /** Assumed when the camera advertises no range. */
        private static final int CAMERA = 30;
        /** The index of the chosen range, or -1 for the camera's own. */
        final int range;
        final int step;

        private Rate(int range, int step) {
            this.range = range;
            this.step = step;
        }

        /** The most frames, then the fewest skipped, then the longest exposure in dim light. */
        static Rate of(int[][] ranges, int fps) {
            Rate best = new Rate(-1, steps(CAMERA, fps));
            for (int index = 0; index < ranges.length; index++) {
                int upper = ranges[index][1];
                if (upper < 1) continue;
                Rate next = new Rate(index, steps(upper, fps));
                if (best.range < 0) {
                    best = next;
                    continue;
                }
                int[] chosen = ranges[best.range];
                int more = Integer.compare(upper * best.step, chosen[1] * next.step);
                if (more == 0) more = Integer.compare(best.step, next.step);
                if (more == 0) more = Integer.compare(chosen[0], ranges[index][0]);
                if (more > 0) best = next;
            }
            return best;
        }

        private static int steps(int camera, int fps) {
            return (camera + fps - 1) / fps;
        }
    }
}
