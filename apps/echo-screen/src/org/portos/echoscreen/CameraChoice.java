package org.portos.echoscreen;

import java.util.List;

/**
 * Picks the lens and the preview size from what the camera advertises, never from a device model:
 * an Echo Show 8's camera2 HAL and an Echo Show 5's Camera1 HAL behind the LEGACY shim offer
 * different ids and sizes for the same front camera.
 */
final class CameraChoice {
    /** {@code CameraCharacteristics.LENS_FACING_FRONT}: the lens that faces the room in front of the screen. */
    static final int FRONT = 0;
    /** The stream's and the still's warm-up preview: the sensor's 4:3 view, at most this large. */
    static final int PREVIEW_WIDTH = 640;
    static final int PREVIEW_HEIGHT = 480;

    private CameraChoice() {
    }

    /** One camera the system lists, with its {@code LENS_FACING}, or null when it does not say. */
    static final class Lens {
        final String id;
        final Integer facing;

        Lens(String id, Integer facing) {
            this.id = id;
            this.facing = facing;
        }
    }

    /**
     * The configured id when the system lists it; otherwise the first front lens, then the first
     * lens of any facing. Null when the system lists none.
     */
    static String lens(String requested, List<Lens> lenses) {
        for (Lens lens : lenses) if (lens.id.equals(requested)) return lens.id;
        for (Lens lens : lenses) if (lens.facing != null && lens.facing == FRONT) return lens.id;
        return lenses.isEmpty() ? null : lenses.get(0).id;
    }

    /**
     * The preview size: the largest 4:3 size within the budget, else the largest of any shape
     * within it, else the smallest size offered. Only even sizes, as NV21 needs. Null when none.
     */
    static int[] preview(Iterable<int[]> sizes, int maxWidth, int maxHeight) {
        int[] fourByThree = null;
        int[] within = null;
        int[] smallest = null;
        for (int[] size : sizes) {
            int width = size[0];
            int height = size[1];
            if (width < 2 || height < 2 || width % 2 != 0 || height % 2 != 0) continue;
            if (smallest == null || area(size) < area(smallest)) smallest = size;
            if (width > maxWidth || height > maxHeight) continue;
            if (within == null || area(size) > area(within)) within = size;
            if (width * 3 == height * 4 && (fourByThree == null || area(size) > area(fourByThree))) fourByThree = size;
        }
        int[] chosen = fourByThree != null ? fourByThree : within != null ? within : smallest;
        return chosen == null ? null : new int[] {chosen[0], chosen[1]};
    }

    private static long area(int[] size) {
        return (long) size[0] * size[1];
    }
}
