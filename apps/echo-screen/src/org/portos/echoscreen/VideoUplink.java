package org.portos.echoscreen;

import java.io.IOException;
import java.nio.ByteBuffer;
import java.util.ArrayDeque;

/**
 * Sends one stream's H.264 units to the bridge in batches: a batch leaves as soon as the one before was
 * answered, with every unit encoded meanwhile, so an idle link adds one loopback request to a unit's age.
 * Units are numbered; what is dropped here or lost on the way leaves a gap, and the next unit sent is a keyframe.
 */
final class VideoUplink implements AutoCloseable {
    static final String CONTENT_TYPE = "application/x-echo-h264";
    /** The bridge refuses more (crates/echo-screen-server/src/camera/video.rs); keep them equal. */
    static final int MAX_UNIT_BYTES = 256 * 1024;
    static final int MAX_BATCH_BYTES = 512 * 1024;
    static final int MAX_BATCH_UNITS = 32;
    /** Length, flags and capture time in front of each unit. */
    static final int UNIT_HEADER = 13;

    /** Posts one batch on the uplink's thread and returns the bridge's HTTP status. */
    interface Link {
        int post(long first, byte[] batch) throws IOException;
    }

    private final Link link;
    private final Runnable keyframe;
    private final Runnable gone;
    private final ArrayDeque<AvcStream.Unit> pending = new ArrayDeque<>();
    private int bytes;
    /** The number of the next unit offered, sent or not. */
    private long next = 1;
    private long lastMicros;
    private boolean broken;
    private boolean closed;

    /** {@code keyframe} asks the encoder for one; {@code gone} reports that the bridge ended the stream. */
    VideoUplink(Link link, Runnable keyframe, Runnable gone) {
        this.link = link;
        this.keyframe = keyframe;
        this.gone = gone;
    }

    void start() {
        Thread thread = new Thread(() -> {
            try {
                while (send()) { }
            } catch (InterruptedException stopped) {
                close();
            }
        }, "echo-camera-video");
        thread.start();
    }

    /** Offer the next unit. It never waits: with a full batch unsent, everything up to a keyframe is dropped. */
    void add(AvcStream.Unit unit) {
        if (accept(unit)) keyframe.run();
    }

    private synchronized boolean accept(AvcStream.Unit unit) {
        if (closed) return false;
        next++;
        if (broken && !unit.keyframe) return false;
        int size = UNIT_HEADER + unit.data.length;
        if (unit.data.length > MAX_UNIT_BYTES || bytes + size > MAX_BATCH_BYTES || pending.size() == MAX_BATCH_UNITS) {
            return lose();
        }
        broken = false;
        // A still pauses the capture and restarts its clock; times still rise.
        lastMicros = Math.max(lastMicros + 1, unit.micros);
        pending.add(new AvcStream.Unit(unit.data, unit.keyframe, lastMicros));
        bytes += size;
        notifyAll();
        return false;
    }

    /** Drop what waits; true when this break is new and needs a keyframe. */
    private synchronized boolean lose() {
        pending.clear();
        bytes = 0;
        boolean first = !broken;
        broken = true;
        return first && !closed;
    }

    /** Wait for units and send them; false once closed or refused by the bridge. */
    boolean send() throws InterruptedException {
        long first;
        ByteBuffer batch;
        synchronized (this) {
            while (pending.isEmpty() && !closed) wait();
            if (closed) return false;
            first = next - pending.size();
            batch = ByteBuffer.allocate(bytes);
            for (AvcStream.Unit unit : pending) {
                batch.putInt(unit.data.length).put((byte) (unit.keyframe ? 1 : 0)).putLong(unit.micros).put(unit.data);
            }
            pending.clear();
            bytes = 0;
        }
        int status;
        try {
            status = link.post(first, batch.array());
        } catch (IOException lost) {
            status = 0;
        }
        if (status == 409) {
            close();
            gone.run();
            return false;
        }
        if (status != 204 && lose()) keyframe.run();
        return true;
    }

    /** Nothing leaves after this; the owner ends a request in flight. */
    @Override public synchronized void close() {
        closed = true;
        pending.clear();
        bytes = 0;
        notifyAll();
    }
}
