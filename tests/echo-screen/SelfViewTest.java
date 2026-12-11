package org.portos.echoscreen;

import java.util.Arrays;

/** Where the self-view overlay goes: the page's rectangle, hidden on its null, the corner until it answers. */
public final class SelfViewTest {
    private static final String SMALL_BOTTOM_RIGHT = "{\"seq\":2,\"state\":{\"state\":\"listening\"},"
            + "\"self_view\":{\"visible\":true,\"corner\":\"bottom_right\",\"size\":\"small\"}}";

    private static void check(boolean condition) {
        if (!condition) throw new AssertionError("self-view placement differs");
    }

    /** WebView's evaluateJavascript result: the stringified answer, itself encoded as a JSON string. */
    private static String evaluated(String answer) {
        return "\"" + answer.replace("\\", "\\\\").replace("\"", "\\\"") + "\"";
    }

    public static void main(String[] args) {
        SelfView view = SelfView.of(SMALL_BOTTOM_RIGHT);
        SelfView.Rect corner = new SelfView.Rect(1024 - 16 - 240, 600 - 16 - 180, 240, 180);

        // The page's raised tile, 16 px above the clock, wins over the corner.
        String raised = evaluated("{\"x\":768,\"y\":301.5,\"width\":240,\"height\":180}");
        check(SelfView.place(raised, view, 1024, 600).equals(new SelfView.Rect(768, 301.5, 240, 180)));
        // The page shows no tile: hidden.
        check(SelfView.place(evaluated("null"), view, 1024, 600) == null);
        // No answer yet (no page, no function, undefined result) or an unreadable one: the corner.
        for (String unanswered : Arrays.asList(null, "null", "", evaluated("{\"x\":1,\"y\":2,\"width\":3}"),
                evaluated("{\"x\":1,\"y\":2,\"width\":0,\"height\":4}"),
                evaluated("{\"x\":1,\"x\":2,\"width\":3,\"height\":4}"), "{\"x\":1,\"y\":2,\"width\":3,\"height\":4}",
                evaluated("{\"x\":\"1\",\"y\":2,\"width\":3,\"height\":4}"))) {
            check(corner.equals(SelfView.place(unanswered, view, 1024, 600)));
        }
        SelfView topLeft = SelfView.of(SMALL_BOTTOM_RIGHT.replace("bottom_right", "top_left"));
        check(SelfView.place(null, topLeft, 1024, 600).equals(new SelfView.Rect(16, 16, 240, 180)));
        System.out.println("self-view placement JVM: page rect wins, page null hides, corner+"
                + SelfView.MARGIN_DP + "dp until the page answers");
    }
}
