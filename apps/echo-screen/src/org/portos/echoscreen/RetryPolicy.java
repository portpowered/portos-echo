package org.portos.echoscreen;

/**
 * Initial page-load backoff and the per-attempt load budget. Time and scheduling belong to the caller.
 * A slow board under boot load can need more than one fixed budget to build a WebView and run its
 * synchronous script, so each stalled attempt gets twice the last one's, up to 30 s.
 */
final class RetryPolicy {
    private long delay = 1000;
    private long timeout = 4000;

    long nextDelay() {
        long result = delay;
        delay = Math.min(30000, delay * 2);
        return result;
    }

    long nextTimeout() {
        long result = timeout;
        timeout = Math.min(30000, timeout * 2);
        return result;
    }

    void reset() {
        delay = 1000;
        timeout = 4000;
    }
}
