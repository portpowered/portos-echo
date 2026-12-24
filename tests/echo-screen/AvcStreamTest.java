package org.portos.echoscreen;

import java.io.IOException;
import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/** H.264 units, the camera's rate for the encoder, and the batches the uplink sends. */
public final class AvcStreamTest {
    private static final byte[] PARAMETERS = {0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2};
    private static final byte[] SLICE = {0, 0, 0, 1, 0x65, 3};
    private static final byte[] DELTA = {0, 0, 1, 0x41, 4};

    private static void check(boolean condition) {
        if (!condition) throw new AssertionError("H.264 stream policy differs");
    }

    public static void main(String[] args) throws Exception {
        units();
        times();
        rates();
        batches();
        losses();
        endings();
        System.out.println("H.264 JVM: SPS and PPS before each keyframe, capture times, rate ranges, one batch in"
                + " flight, gaps healed by a keyframe");
    }

    private static void units() {
        long[] now = {0};
        AvcStream.Units units = new AvcStream.Units(0, () -> now[0]);
        check(units.unit(SLICE, false, true, 0) == null && units.unit(PARAMETERS, true, false, 0) == null);
        check(units.unit(DELTA, false, false, 0) == null);
        byte[] whole = AvcStream.Units.join(PARAMETERS, SLICE);
        check(Arrays.equals(units.unit(SLICE, false, true, 0).data, whole));
        check(units.unit(SLICE, false, false, 0).keyframe);
        AvcStream.Unit own = units.unit(whole, false, true, 0);
        check(own.keyframe && own.data == whole);
        AvcStream.Unit delta = units.unit(DELTA, false, false, 0);
        check(!delta.keyframe && delta.data == DELTA);
        now[0] = AvcStream.Units.SPACING - 1;
        check(!units.due());
        now[0]++;
        check(units.due() && !units.due());
    }

    /** A buffer's time is read on whichever clock it fits, and a corrected wall clock does not move it. */
    private static void times() {
        long[] uptime = {5000000};
        long[] boot = {90000000};
        AvcStream.Units units = new AvcStream.Units(1000000000L, () -> uptime[0], () -> boot[0]);
        units.unit(PARAMETERS, true, false, 0);
        check(units.unit(SLICE, false, true, 4960000).micros == 999960000L);
        uptime[0] += 33000;
        boot[0] += 33000;
        check(units.unit(DELTA, false, false, 89993000).micros == 999993000L);
        check(units.unit(DELTA, false, false, 1).micros == 1000033000L);
        check(units.unit(DELTA, false, false, 100000000).micros == 1000033000L);
    }

    private static void rates() {
        int[][] ranges = {{30, 30}, {15, 15}, {7, 30}, {7, 15}, {10, 24}};
        rate(ranges, 30, 2, 1);
        rate(ranges, 24, 4, 1);
        rate(ranges, 15, 3, 1);
        rate(ranges, 5, 3, 3);
        rate(new int[][] {{30, 30}}, 20, 0, 2);
        rate(new int[0][], 15, -1, 2);
        rate(new int[0][], 30, -1, 1);
    }

    private static void rate(int[][] ranges, int fps, int range, int step) {
        AvcStream.Rate rate = AvcStream.Rate.of(ranges, fps);
        check(rate.range == range && rate.step == step);
    }

    private static final class Bridge implements VideoUplink.Link {
        final List<String> sent = new ArrayList<>();
        Runnable during = () -> { };
        int status = 204;
        int keyframes;
        int gone;
        final VideoUplink uplink = new VideoUplink(this, () -> keyframes++, () -> gone++);

        /** Each unit as its number, a K for a keyframe, and its time. */
        @Override public int post(long first, byte[] batch) throws IOException {
            StringBuilder units = new StringBuilder();
            ByteBuffer body = ByteBuffer.wrap(batch);
            for (long seq = first; body.hasRemaining(); seq++) {
                int size = body.getInt();
                units.append(seq).append(body.get() == 1 ? "K" : "").append('@').append(body.getLong()).append(' ');
                body.position(body.position() + size);
            }
            sent.add(units.toString().trim());
            Runnable now = during;
            during = () -> { };
            now.run();
            if (status == 0) throw new IOException();
            return status;
        }

        void add(boolean keyframe, long micros) {
            uplink.add(new AvcStream.Unit(DELTA, keyframe, micros));
        }
    }

    /** Units encoded while one batch is in flight go together in the next; times always rise. */
    private static void batches() throws InterruptedException {
        Bridge bridge = new Bridge();
        bridge.add(true, 100);
        bridge.during = () -> {
            bridge.add(false, 133);
            bridge.add(false, 120);
        };
        check(bridge.uplink.send() && bridge.uplink.send());
        check(bridge.sent.equals(Arrays.asList("1K@100", "2@133 3@134")) && bridge.keyframes == 0);
    }

    private static void losses() throws InterruptedException {
        Bridge bridge = new Bridge();
        bridge.add(true, 1);
        bridge.status = 0;
        bridge.during = () -> bridge.add(false, 2);
        check(bridge.uplink.send() && bridge.keyframes == 1);
        bridge.status = 204;
        bridge.add(false, 3);
        bridge.add(true, 4);
        check(bridge.uplink.send() && bridge.sent.get(1).equals("4K@4") && bridge.keyframes == 1);

        // A stalled bridge costs memory for one batch, then everything up to the next keyframe.
        for (int unit = 0; unit < VideoUplink.MAX_BATCH_UNITS + 5; unit++) bridge.add(false, 100 + unit);
        check(bridge.keyframes == 2);
        bridge.add(true, 200);
        check(bridge.uplink.send() && bridge.sent.get(2).equals("42K@200"));

        bridge.uplink.add(new AvcStream.Unit(new byte[VideoUplink.MAX_UNIT_BYTES + 1], true, 300));
        check(bridge.keyframes == 3);
        for (int unit = 0; unit < 2; unit++) {
            bridge.uplink.add(new AvcStream.Unit(new byte[VideoUplink.MAX_UNIT_BYTES], true, 400));
        }
        check(bridge.keyframes == 4);
    }

    private static void endings() throws InterruptedException {
        Bridge bridge = new Bridge();
        bridge.add(true, 1);
        bridge.status = 409;
        check(!bridge.uplink.send() && bridge.gone == 1 && bridge.keyframes == 0);
        bridge.add(true, 2);
        check(!bridge.uplink.send() && bridge.sent.size() == 1);

        Bridge closed = new Bridge();
        closed.add(true, 1);
        closed.uplink.close();
        check(!closed.uplink.send() && closed.sent.isEmpty() && closed.gone == 0);
    }
}
