package org.portos.echoscreen;

/** T2 screen-app guards: the top frame stays on the trusted page URL; media needs no gesture. */
public final class NavigationGuardTest {
    private static final String TRUSTED =
            "http://localhost:8123/screen?token=synthetic-only&events=synthetic-only&actions=synthetic-only";

    private static void equal(Object actual, Object expected) {
        if (!expected.equals(actual)) throw new AssertionError("guard assertion failed");
    }

    private static void topFrame() {
        equal(NavigationGuard.allows(TRUSTED, TRUSTED, true), true);
        String[] refused = {
            "http://localhost:8123/other?token=synthetic-only&events=synthetic-only&actions=synthetic-only",
            "http://localhost:8123/screen?token=synthetic-other&events=synthetic-only&actions=synthetic-only",
            "http://localhost:8123/screen",
            TRUSTED + "&extra=1",
            "http://localhost:8124/screen?token=synthetic-only&events=synthetic-only&actions=synthetic-only",
            "https://localhost:8123/screen?token=synthetic-only&events=synthetic-only&actions=synthetic-only",
            "javascript:alert(1)",
            "intent://scan/#Intent;scheme=zxing;package=com.example.invalid;end",
            "file:///sdcard/page.html",
            "data:text/html,<p>synthetic</p>",
            "about:blank",
            "https://www.youtube-nocookie.com/embed/synthetic",
            "https://example.invalid/",
            "",
            null,
        };
        for (String target : refused) equal(NavigationGuard.allows(TRUSTED, target, true), false);
        equal(NavigationGuard.allows(null, null, true), false);
        equal(NavigationGuard.allows("", "", true), false);
        equal(NavigationGuard.allows(null, TRUSTED, true), false);
        System.out.println("screen-guard-top: trusted=allowed; refused=" + refused.length
                + " (path, query, port, scheme, javascript, intent, file, data, about, https host, empty, null)");
    }

    private static void subframe() {
        equal(NavigationGuard.allows(TRUSTED, "https://www.youtube-nocookie.com/embed/synthetic", false), true);
        equal(NavigationGuard.allows(TRUSTED, TRUSTED, false), true);
        System.out.println("screen-guard-subframe: left to the page");
    }

    private static void settings() {
        equal(NavigationGuard.MEDIA_NEEDS_GESTURE, false);
        equal(NavigationGuard.MULTIPLE_WINDOWS, false);
        System.out.println("screen-guard-settings: mediaPlaybackRequiresUserGesture=false; multipleWindows=false");
    }

    public static void main(String[] args) {
        topFrame();
        subframe();
        settings();
    }
}
