package org.portos.echoscreen;

/**
 * WebView policy kept free of Android types so the host JVM test can prove it.
 * The top frame shows only the trusted page URL; subframes follow the page's own policy.
 */
final class NavigationGuard {
    /** A video asked for by voice must start, and resume after the page pauses it, without a touch. */
    static final boolean MEDIA_NEEDS_GESTURE = false;
    /** {@code window.open} and {@code target=_blank} never open a second window. */
    static final boolean MULTIPLE_WINDOWS = false;

    private NavigationGuard() {}

    /**
     * Whether a navigation may proceed. A main-frame navigation must equal the trusted page URL exactly;
     * a subframe (the page's own iframe, such as a {@code WebVideo} embed) is left to the page.
     */
    static boolean allows(String trusted, String requested, boolean mainFrame) {
        if (!mainFrame) return true;
        return trusted != null && !trusted.isEmpty() && trusted.equals(requested);
    }
}
