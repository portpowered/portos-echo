package org.portos.echoscreen;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStreamReader;
import java.net.HttpURLConnection;
import java.net.Proxy;
import java.net.URL;
import java.net.URLEncoder;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.util.function.Consumer;

/**
 * Follows the paired page's frame stream, read-only, for the self-view: the page draws the tile's
 * frame and this places the camera in it. Nothing is posted back. A lost stream hides the tile
 * until a frame arrives again. The URL and token are never logged.
 */
final class ScreenFrames implements AutoCloseable {
    /** A frame larger than this ends the stream; the next connection starts clean. */
    static final int MAX_DATA = 4 * 1024 * 1024;
    private final CameraPairing pairing;
    private final Consumer<SelfView> changed;
    private final Thread listener = new Thread(this::listen, "echo-screen-frames");
    private HttpURLConnection connection;
    private boolean closed;

    /** {@code changed} runs on the listener thread with each frame's self-view, and null on loss. */
    ScreenFrames(CameraPairing pairing, Consumer<SelfView> changed) {
        this.pairing = pairing;
        this.changed = changed;
    }

    void start() {
        listener.start();
    }

    private void listen() {
        long delay = 250;
        while (!Thread.currentThread().isInterrupted()) {
            try {
                String token = URLEncoder.encode(pairing.token.expose(), "UTF-8");
                HttpURLConnection opened = (HttpURLConnection) new URL(pairing.origin + "/events?token=" + token)
                        .openConnection(Proxy.NO_PROXY);
                opened.setInstanceFollowRedirects(false);
                opened.setConnectTimeout(1500);
                // Frames arrive only on change; the stream may stay quiet for hours.
                opened.setReadTimeout(0);
                opened.setUseCaches(false);
                synchronized (this) {
                    if (closed) return;
                    connection = opened;
                }
                try {
                    if (opened.getResponseCode() == 200 && "text/event-stream".equals(opened.getContentType())) {
                        delay = 250;
                        try (BufferedReader input = new BufferedReader(new InputStreamReader(opened.getInputStream(),
                                StandardCharsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)))) {
                            read(input, changed);
                        }
                    }
                } finally {
                    synchronized (this) {
                        if (connection == opened) connection = null;
                    }
                    opened.disconnect();
                    changed.accept(null);
                }
            } catch (IOException | RuntimeException ignored) {
                // Only the loss crosses this boundary. Never log remote text.
            }
            try {
                Thread.sleep(delay);
            } catch (InterruptedException stopped) {
                return;
            }
            delay = Math.min(delay * 2, 4000);
        }
    }

    /** Reads frame events (unnamed) until the stream ends; named events are skipped. */
    static void read(BufferedReader input, Consumer<SelfView> changed) throws IOException {
        String event = null;
        StringBuilder data = null;
        for (String line = input.readLine(); line != null; line = input.readLine()) {
            if (line.isEmpty()) {
                if (data != null && (event == null || "message".equals(event))) {
                    changed.accept(SelfView.of(data.toString()));
                }
                event = null;
                data = null;
                continue;
            }
            if (line.startsWith(":")) continue;
            int colon = line.indexOf(':');
            String field = colon < 0 ? line : line.substring(0, colon);
            String value = colon < 0 ? "" : line.substring(colon + (line.startsWith(": ", colon) ? 2 : 1));
            if ("event".equals(field)) {
                event = value;
            } else if ("data".equals(field)) {
                data = data == null ? new StringBuilder(value) : data.append('\n').append(value);
                if (data.length() > MAX_DATA) throw new IOException();
            }
        }
    }

    @Override public synchronized void close() {
        closed = true;
        if (connection != null) connection.disconnect();
        listener.interrupt();
    }
}
