package org.portos.echoscreen;

import java.util.Arrays;
import java.util.Collections;
import java.util.List;

/** The lens and the preview size come from what the camera advertises, for camera2 and LEGACY HALs alike. */
public final class CameraChoiceTest {
    private static final int BACK = 1;

    private static void check(boolean condition) {
        if (!condition) throw new AssertionError("camera choice differs");
    }

    public static void main(String[] args) {
        lenses();
        previews();
        System.out.println("camera choice JVM: configured id when listed, else the first front lens, else the first;"
                + " preview = largest 4:3 within 640x480, else largest within, else smallest, even sizes only");
    }

    private static CameraChoice.Lens lens(String id, Integer facing) {
        return new CameraChoice.Lens(id, facing);
    }

    private static void lenses() {
        // An Echo Show 8: two front lenses; the configured "0" is kept.
        List<CameraChoice.Lens> show8 = Arrays.asList(lens("0", CameraChoice.FRONT), lens("1", CameraChoice.FRONT));
        check("0".equals(CameraChoice.lens("0", show8)));
        check("1".equals(CameraChoice.lens("1", show8)));
        // An Echo Show 5 (HAL1 behind the LEGACY shim): one front lens, id "0".
        check("0".equals(CameraChoice.lens("0", Collections.singletonList(lens("0", CameraChoice.FRONT)))));
        // A configured id the camera does not list falls to the front lens, whatever its id or order.
        List<CameraChoice.Lens> other = Arrays.asList(lens("5", BACK), lens("7", null), lens("9", CameraChoice.FRONT));
        check("9".equals(CameraChoice.lens("0", other)));
        check("5".equals(CameraChoice.lens("0", Arrays.asList(lens("5", BACK), lens("7", null)))));
        check(CameraChoice.lens("0", Collections.<CameraChoice.Lens>emptyList()) == null);
    }

    private static int[] preview(int[]... sizes) {
        return CameraChoice.preview(Arrays.asList(sizes), CameraChoice.PREVIEW_WIDTH, CameraChoice.PREVIEW_HEIGHT);
    }

    private static boolean is(int[] size, int width, int height) {
        return size != null && size[0] == width && size[1] == height;
    }

    private static void previews() {
        // The Show 5's LEGACY YUV sizes are its Camera1 preview sizes.
        check(is(preview(new int[] {176, 144}, new int[] {320, 240}, new int[] {352, 288}, new int[] {480, 320},
                new int[] {480, 368}, new int[] {640, 480}, new int[] {720, 480}, new int[] {800, 600},
                new int[] {1280, 720}, new int[] {1280, 960}), 640, 480));
        // No 640x480: the largest 4:3 size within the budget keeps the full view.
        check(is(preview(new int[] {1280, 720}, new int[] {352, 288}, new int[] {320, 240}, new int[] {176, 144}),
                320, 240));
        // No 4:3 size within: the largest of any shape within.
        check(is(preview(new int[] {1280, 720}, new int[] {480, 320}, new int[] {176, 144}), 480, 320));
        // Nothing within: the smallest offered, which the stream's fit scales.
        check(is(preview(new int[] {1920, 1080}, new int[] {1280, 720}), 1280, 720));
        // Odd sizes cannot be NV21.
        check(is(preview(new int[] {639, 479}, new int[] {320, 240}), 320, 240));
        check(preview() == null && preview(new int[] {641, 481}) == null);
    }
}
