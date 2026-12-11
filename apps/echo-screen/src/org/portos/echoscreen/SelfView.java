package org.portos.echoscreen;

import java.io.IOException;
import java.util.Arrays;
import java.util.List;

/**
 * The frame's {@code self_view}: where the screen shows its own camera preview. The bridge clears it
 * on shutter, mute and full-screen cards, so an absent, hidden or unreadable one hides the tile.
 */
final class SelfView {
    /** The gap between the tile and the screen's edges, in dp. */
    static final int MARGIN_DP = 16;
    final boolean top;
    final boolean left;
    final int widthDp;
    final int heightDp;

    private SelfView(boolean top, boolean left, int widthDp, int heightDp) {
        this.top = top;
        this.left = left;
        this.widthDp = widthDp;
        this.heightDp = heightDp;
    }

    @Override public boolean equals(Object other) {
        if (!(other instanceof SelfView)) return false;
        SelfView view = (SelfView) other;
        return top == view.top && left == view.left && widthDp == view.widthDp && heightDp == view.heightDp;
    }

    @Override public int hashCode() {
        return ((top ? 1 : 0) * 2 + (left ? 1 : 0)) * 1000003 + widthDp * 1009 + heightDp;
    }

    /** The visible self-view of one {@code ScreenFrame} JSON; null when absent, hidden or malformed. */
    static SelfView of(String frame) {
        try {
            Json json = new Json(frame);
            json.expect('{');
            SelfView found = null;
            if (json.next('}')) return null;
            do {
                String key = json.string();
                json.expect(':');
                if ("self_view".equals(key)) found = json.peek('n') ? json.skipNull() : read(json);
                else json.skip();
            } while (json.next(','));
            json.expect('}');
            json.end();
            return found;
        } catch (IOException malformed) {
            return null;
        }
    }

    private static SelfView read(Json json) throws IOException {
        Boolean visible = null;
        String corner = null;
        String size = null;
        json.expect('{');
        if (!json.next('}')) {
            do {
                String key = json.string();
                json.expect(':');
                if ("visible".equals(key) && visible == null) visible = json.bool();
                else if ("corner".equals(key) && corner == null) corner = json.string();
                else if ("size".equals(key) && size == null) size = json.string();
                else if ("visible".equals(key) || "corner".equals(key) || "size".equals(key)) throw new IOException();
                else json.skip();
            } while (json.next(','));
            json.expect('}');
        }
        if (visible == null || corner == null || size == null) throw new IOException();
        boolean top = corner.startsWith("top_");
        boolean left = corner.endsWith("_left");
        if (!corner.equals((top ? "top_" : "bottom_") + (left ? "left" : "right"))) throw new IOException();
        int width;
        int height;
        if ("small".equals(size)) {
            width = 240;
            height = 180;
        } else if ("medium".equals(size)) {
            width = 320;
            height = 240;
        } else {
            throw new IOException();
        }
        return visible ? new SelfView(top, left, width, height) : null;
    }

    /**
     * Joins the frame's self-view with the overlay's surface: the camera preview runs only while the
     * frame shows the tile and its surface exists. Main thread only.
     */
    static final class Tile {
        interface Overlay {
            void show(SelfView view);

            void hide();
        }

        private final Overlay overlay;
        private final StreamCapture camera;
        private SelfView shown;
        private Object surface;
        private Object previewing;

        Tile(Overlay overlay, StreamCapture camera) {
            this.overlay = overlay;
            this.camera = camera;
        }

        /** The newest frame's self-view; null hides the tile and closes the preview first. */
        void frame(SelfView next) {
            if (next == null ? shown == null : next.equals(shown)) return;
            shown = next;
            if (next == null) {
                preview();
                overlay.hide();
            } else {
                overlay.show(next);
                preview();
            }
        }

        /** The overlay's display surface became available, or null when it is destroyed. */
        void surface(Object next) {
            surface = next;
            preview();
        }

        private void preview() {
            Object wanted = shown == null ? null : surface;
            if (wanted == previewing) return;
            previewing = wanted;
            camera.setPreview(wanted);
        }
    }

    /** A rectangle in dp (the page's CSS px) from the top left of the page. */
    static final class Rect {
        final double x;
        final double y;
        final double width;
        final double height;

        Rect(double x, double y, double width, double height) {
            this.x = x;
            this.y = y;
            this.width = width;
            this.height = height;
        }

        @Override public boolean equals(Object other) {
            if (!(other instanceof Rect)) return false;
            Rect rect = (Rect) other;
            return x == rect.x && y == rect.y && width == rect.width && height == rect.height;
        }

        @Override public int hashCode() {
            return Double.hashCode(x) * 31 * 31 * 31 + Double.hashCode(y) * 31 * 31 + Double.hashCode(width) * 31
                    + Double.hashCode(height);
        }
    }

    /** The script whose result {@link #place} reads; undefined (no answer) when the page lacks it. */
    static final String PAGE_RECT = "JSON.stringify(window.echoSelfView && window.echoSelfView())";

    /**
     * Where the tile goes on a {@code widthDp} by {@code heightDp} page. {@code evaluated} is WebView's
     * result of {@link #PAGE_RECT}: a JSON string holding the page's rectangle, or holding null when
     * the page shows no tile (hidden: returns null). With no answer yet ({@code evaluated} null or
     * JSON null) or an unreadable one, the corner MARGIN_DP from both edges is the fallback.
     */
    static Rect place(String evaluated, SelfView view, double widthDp, double heightDp) {
        if (evaluated != null && !"null".equals(evaluated.trim())) {
            try {
                Json outer = new Json(evaluated);
                Json inner = new Json(outer.string());
                outer.end();
                if (inner.word("null")) {
                    inner.end();
                    return null;
                }
                Rect rect = inner.rect();
                inner.end();
                if (rect.width > 0 && rect.height > 0) return rect;
            } catch (IOException unreadable) {
                // The page has not answered in a usable form; the corner stands in.
            }
        }
        double x = view.left ? MARGIN_DP : widthDp - MARGIN_DP - view.widthDp;
        double y = view.top ? MARGIN_DP : heightDp - MARGIN_DP - view.heightDp;
        return new Rect(x, y, view.widthDp, view.heightDp);
    }

    /** A strict reader for the one JSON object; other members are skipped, never interpreted. */
    private static final class Json {
        private final String text;
        private int at;

        Json(String text) throws IOException {
            if (text == null) throw new IOException();
            this.text = text;
        }

        private char look() throws IOException {
            while (at < text.length() && " \t\r\n".indexOf(text.charAt(at)) >= 0) at++;
            if (at >= text.length()) throw new IOException();
            return text.charAt(at);
        }

        boolean peek(char ch) throws IOException {
            return look() == ch;
        }

        boolean next(char ch) throws IOException {
            if (look() != ch) return false;
            at++;
            return true;
        }

        void expect(char ch) throws IOException {
            if (!next(ch)) throw new IOException();
        }

        void end() throws IOException {
            while (at < text.length() && " \t\r\n".indexOf(text.charAt(at)) >= 0) at++;
            if (at != text.length()) throw new IOException();
        }

        /** {x, y, width, height}, each exactly once, as finite numbers; nothing else. */
        Rect rect() throws IOException {
            double[] values = {Double.NaN, Double.NaN, Double.NaN, Double.NaN};
            List<String> keys = Arrays.asList("x", "y", "width", "height");
            expect('{');
            do {
                int index = keys.indexOf(string());
                if (index < 0 || !Double.isNaN(values[index])) throw new IOException();
                expect(':');
                values[index] = number();
            } while (next(','));
            expect('}');
            for (double value : values) if (Double.isNaN(value)) throw new IOException();
            return new Rect(values[0], values[1], values[2], values[3]);
        }

        private double number() throws IOException {
            look();
            int start = at;
            while (at < text.length() && "+-0123456789.eE".indexOf(text.charAt(at)) >= 0) at++;
            try {
                double value = Double.parseDouble(text.substring(start, at));
                if (Double.isInfinite(value) || Double.isNaN(value) || start == at) throw new IOException();
                return value;
            } catch (NumberFormatException bad) {
                throw new IOException();
            }
        }

        boolean word(String literal) throws IOException {
            look();
            if (!text.startsWith(literal, at)) return false;
            at += literal.length();
            return true;
        }

        SelfView skipNull() throws IOException {
            if (!word("null")) throw new IOException();
            return null;
        }

        boolean bool() throws IOException {
            if (word("true")) return true;
            if (word("false")) return false;
            throw new IOException();
        }

        String string() throws IOException {
            expect('"');
            StringBuilder out = new StringBuilder();
            while (at < text.length()) {
                char ch = text.charAt(at++);
                if (ch == '"') return out.toString();
                if (ch < 0x20) throw new IOException();
                if (ch != '\\') {
                    out.append(ch);
                    continue;
                }
                if (at >= text.length()) break;
                char escaped = text.charAt(at++);
                int simple = "\"\\/bfnrt".indexOf(escaped);
                if (simple >= 0) {
                    out.append("\"\\/\b\f\n\r\t".charAt(simple));
                } else if (escaped == 'u' && at + 4 <= text.length()) {
                    try {
                        out.append((char) Integer.parseInt(text.substring(at, at + 4), 16));
                    } catch (NumberFormatException bad) {
                        throw new IOException();
                    }
                    at += 4;
                } else {
                    throw new IOException();
                }
            }
            throw new IOException();
        }

        /** Skips one value of any shape. */
        void skip() throws IOException {
            char ch = look();
            if (ch == '"') {
                string();
            } else if (ch == '{' || ch == '[') {
                char close = ch == '{' ? '}' : ']';
                at++;
                if (next(close)) return;
                do {
                    if (close == '}') {
                        string();
                        expect(':');
                    }
                    skip();
                } while (next(','));
                expect(close);
            } else if (!word("true") && !word("false") && !word("null")) {
                int start = at;
                while (at < text.length() && "+-0123456789.eE".indexOf(text.charAt(at)) >= 0) at++;
                if (at == start) throw new IOException();
            }
        }
    }
}
