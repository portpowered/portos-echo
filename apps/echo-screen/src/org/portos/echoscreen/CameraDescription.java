package org.portos.echoscreen;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/**
 * The camera a still opened, as the system describes it: its id, its facing, its Camera2 hardware
 * level and the JPEG sizes it advertises. Fixed words and numbers only, never a device model, so a
 * camera self-check on an unknown Echo can say what the app found and chose.
 */
final class CameraDescription {
    /** {@code CameraCharacteristics.LENS_FACING}: FRONT 0, BACK 1, EXTERNAL 2. */
    static final String[] FACING = {"front", "back", "external"};
    /** {@code INFO_SUPPORTED_HARDWARE_LEVEL}: LIMITED 0, FULL 1, LEGACY 2, LEVEL_3 3, EXTERNAL 4. */
    static final String[] LEVEL = {"limited", "full", "legacy", "level_3", "external"};
    /** The largest advertised sizes the report carries; a camera that lists more is cut to these. */
    static final int MAX_SIZES = 16;
    private static final int MAX_ID = 16;
    private static final int MAX_SIDE = 8192;

    final String id;
    final String facing;
    final String level;

    private CameraDescription(String id, String facing, String level) {
        this.id = id;
        this.facing = facing;
        this.level = level;
    }

    /** Null when the id is not a short plain token, so the report never carries arbitrary text. */
    static CameraDescription of(String id, Integer facing, Integer level) {
        if (!plain(id)) return null;
        return new CameraDescription(id, word(facing, FACING), word(level, LEVEL));
    }

    /** A short plain camera id: 1 to MAX_ID of {@code [0-9A-Za-z_.-]}. */
    static boolean plain(String id) {
        if (id == null || id.isEmpty() || id.length() > MAX_ID) return false;
        for (int i = 0; i < id.length(); i++) {
            char c = id.charAt(i);
            boolean plain = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z')
                    || c == '_' || c == '.' || c == '-';
            if (!plain) return false;
        }
        return true;
    }

    static String word(Integer value, String[] words) {
        return value == null || value < 0 || value >= words.length ? "unknown" : words[value];
    }

    /** {@code ;camera=ID;facing=W;level=W;jpeg_sizes=WxH,...}: the largest first, at most MAX_SIZES. */
    String fields(Iterable<StillCapture.Mode> advertised) {
        List<StillCapture.Mode> sizes = new ArrayList<>();
        for (StillCapture.Mode mode : advertised) {
            if (mode.width >= 1 && mode.width <= MAX_SIDE && mode.height >= 1 && mode.height <= MAX_SIDE) {
                sizes.add(mode);
            }
        }
        Collections.sort(sizes, (a, b) -> Long.compare((long) b.width * b.height, (long) a.width * a.height));
        StringBuilder text = new StringBuilder(";camera=").append(id).append(";facing=").append(facing)
                .append(";level=").append(level).append(";jpeg_sizes=");
        for (int i = 0; i < Math.min(sizes.size(), MAX_SIZES); i++) {
            if (i > 0) text.append(',');
            text.append(sizes.get(i).width).append('x').append(sizes.get(i).height);
        }
        return text.toString();
    }
}
