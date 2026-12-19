package org.portos.echoscreen;

import android.app.Activity;
import android.content.BroadcastReceiver;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.Point;
import android.graphics.Rect;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.UserManager;
import android.view.Display;
import android.view.Gravity;
import android.view.View;
import android.view.WindowManager;
import android.webkit.RenderProcessGoneDetail;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.FrameLayout;
import android.widget.TextView;

/** Thin Android adapters. No URL, intent, error description or token is logged. */
public final class MainActivity extends Activity implements ScreenLoad.Port {
    private static final String ENABLE_CHROME =
            "document.documentElement.setAttribute('data-echo-screen-chrome','page')";
    private static final String DISABLE_CHROME =
            "document.documentElement.removeAttribute('data-echo-screen-chrome')";
    private final Handler handler = new Handler(Looper.getMainLooper());
    private ScreenLoad load;
    private FrameLayout frame;
    private TextView message;
    private WebView web;
    private Secret trustedDocument;
    private boolean markedPageOwned;
    private CameraPairing pairing;
    private AndroidStillCapture camera;
    private AndroidStreamCapture streamCamera;
    private NativeCameraClient nativeCamera;
    private boolean started;
    private boolean listeningForUnlock;
    private final BroadcastReceiver unlockReceiver = new BroadcastReceiver() {
        @Override public void onReceive(Context context, Intent intent) {
            if (Intent.ACTION_USER_UNLOCKED.equals(intent.getAction())) checkUnlock();
        }
    };

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        // No system input method opens over the page, which brings its own keyboard. The
        // Echo Show 5's only one is a voice dictation pad that covers the screen and types
        // nothing. A hardware keyboard still types: its keys reach the focused WebView.
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_ALT_FOCUSABLE_IM);
        frame = new FrameLayout(this);
        frame.setBackgroundColor(Color.BLACK);
        // Raw physical pixels: hassmic's grip and light band overlay the app.
        frame.setPadding(0, ScreenConfig.TOP, 0, ScreenConfig.BOTTOM);
        message = new TextView(this);
        message.setTextColor(Color.WHITE);
        message.setBackgroundColor(Color.BLACK);
        message.setGravity(Gravity.CENTER);
        message.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        frame.addView(message, fill());
        setContentView(frame);
        frame.getViewTreeObserver().addOnGlobalLayoutListener(this::refreshChrome);
        load = new ScreenLoad(this);
        startLoad(getIntent());
        if (!userUnlocked()) {
            registerReceiver(unlockReceiver, new IntentFilter(Intent.ACTION_USER_UNLOCKED));
            listeningForUnlock = true;
        }
        checkUnlock();
        immersive();
    }

    @Override protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        startLoad(intent);
    }

    private void startLoad(Intent intent) {
        load.start(() -> configure(intent));
    }

    @Override public boolean userUnlocked() {
        UserManager user = getSystemService(UserManager.class);
        return user != null && user.isUserUnlocked();
    }

    private void checkUnlock() {
        if (!userUnlocked()) return;
        stopListeningForUnlock();
        load.onUserUnlocked();
    }

    private void stopListeningForUnlock() {
        if (listeningForUnlock) {
            unregisterReceiver(unlockReceiver);
            listeningForUnlock = false;
        }
    }

    private ScreenConfig configure(Intent intent) {
        stopCamera();
        SharedPreferences preferences = getSharedPreferences("echo-screen", MODE_PRIVATE);
        ScreenConfig.Store store = new ScreenConfig.Store() {
            public Secret read() {
                String value = preferences.getString("url", null);
                return value == null ? null : new Secret(value);
            }
            public void save(Secret url) {
                preferences.edit().putString("url", url.expose())
                        .putBoolean("camera_trusted", CameraPairing.parse(url) != null).apply();
            }
        };
        // Any app may start the `.Home` alias, so its extras are ignored; MainActivity needs DUMP.
        ComponentName target = intent.getComponent();
        boolean supplied = target != null && ScreenConfig.guarded(target.getClassName())
                && intent.hasExtra("url");
        String extra = supplied ? intent.getStringExtra("url") : null;
        ScreenConfig config = ScreenConfig.select(supplied, extra == null ? null : new Secret(extra), store);
        if (supplied && config.url == null) preferences.edit().putBoolean("camera_trusted", false).apply();
        pairing = preferences.getBoolean("camera_trusted", false) ? CameraPairing.parse(config.url) : null;
        startCamera();
        return config;
    }

    @Override protected void onStart() {
        super.onStart();
        started = true;
        startCamera();
    }

    @Override protected void onResume() {
        super.onResume();
        refreshChrome();
    }

    @Override protected void onStop() {
        started = false;
        stopCamera();
        super.onStop();
    }

    private void startCamera() {
        if (started && pairing != null && nativeCamera == null) {
            if (camera == null) camera = new AndroidStillCapture(this);
            if (streamCamera == null) streamCamera = new AndroidStreamCapture(this);
            nativeCamera = new NativeCameraClient(pairing, camera, streamCamera);
            nativeCamera.start();
        }
    }

    private void stopCamera() {
        if (nativeCamera != null) {
            nativeCamera.close();
            nativeCamera = null;
        }
    }

    private FrameLayout.LayoutParams fill() {
        return new FrameLayout.LayoutParams(-1, -1);
    }

    private void immersive() {
        getWindow().getDecorView().setSystemUiVisibility(
                View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY | View.SYSTEM_UI_FLAG_FULLSCREEN
                | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
    }

    @Override public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (focused) immersive();
        refreshChrome();
    }

    private boolean legacyHomeAvailable() {
        Intent home = new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_HOME)
                .setPackage("org.hassmic.home");
        int flags = PackageManager.MATCH_DEFAULT_ONLY | PackageManager.MATCH_DIRECT_BOOT_AWARE
                | PackageManager.MATCH_DIRECT_BOOT_UNAWARE;
        try {
            return !getPackageManager().queryIntentActivities(home, flags).isEmpty();
        } catch (SecurityException ignored) {
            return true;
        }
    }

    private boolean fullPanel() {
        Display display = frame.getDisplay();
        if (display == null || display.getDisplayId() != Display.DEFAULT_DISPLAY
                || isInMultiWindowMode() || !frame.isLaidOut()) return false;
        Point panel = new Point();
        display.getRealSize(panel);
        int[] origin = new int[2];
        frame.getLocationOnScreen(origin);
        Rect visible = new Rect();
        frame.getWindowVisibleDisplayFrame(visible);
        return panel.x > 0 && panel.y > 0 && origin[0] == 0 && origin[1] == 0
                && frame.getWidth() == panel.x && frame.getHeight() == panel.y
                && visible.left == 0 && visible.top == 0
                && visible.right == panel.x && visible.bottom == panel.y;
    }

    private void refreshChrome() {
        if (frame == null) return;
        boolean trusted = web != null && trustedDocument != null
                && trustedDocument.expose().equals(web.getUrl());
        ScreenConfig.Chrome chrome = ScreenConfig.chrome(
                trusted && legacyHomeAvailable(), trusted && fullPanel(), trusted);
        if (frame.getPaddingTop() != chrome.top || frame.getPaddingBottom() != chrome.bottom) {
            frame.setPadding(0, chrome.top, 0, chrome.bottom);
        }
        boolean enabled = chrome == ScreenConfig.Chrome.PAGE;
        if (trusted && enabled != markedPageOwned) {
            markedPageOwned = enabled;
            web.evaluateJavascript(enabled ? ENABLE_CHROME : DISABLE_CHROME, null);
        }
    }

    @Override public void cancel() {
        clearSchedule();
        WebView view = web;
        if (view != null) {
            view.stopLoading();
            discard(view);
        }
    }

    private void discard(WebView view) {
        web = null;
        trustedDocument = null;
        markedPageOwned = false;
        refreshChrome();
        frame.removeView(view);
        view.destroy();
    }

    @Override public void waiting(String text) {
        if (!text.contentEquals(message.getText())) message.setText(text);
        message.setVisibility(View.VISIBLE);
        if (web != null) web.setVisibility(View.INVISIBLE);
        message.bringToFront();
    }

    @Override public void load(Secret url, long attempt) {
        // A fresh view per attempt isolates late Android callbacks from older loads.
        web = new WebView(this);
        web.setVisibility(View.INVISIBLE);
        web.getSettings().setJavaScriptEnabled(true);
        web.getSettings().setDomStorageEnabled(true);
        web.getSettings().setMediaPlaybackRequiresUserGesture(NavigationGuard.MEDIA_NEEDS_GESTURE);
        web.getSettings().setSupportMultipleWindows(NavigationGuard.MULTIPLE_WINDOWS);
        web.getSettings().setJavaScriptCanOpenWindowsAutomatically(false);
        // API 26 added the renderer-gone callback and its RenderProcessGoneDetail; only a client
        // made there names them. On API 25 (Android 7.1) WebView renders in this process by
        // default, so a lost renderer ends the app rather than reaching a callback.
        web.setWebViewClient(Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                ? new RendererClient(url, attempt) : new PageClient(url, attempt));
        frame.addView(web, fill());
        message.bringToFront();
        web.loadUrl(url.expose());
    }

    @Override public void schedule(long delay, Runnable retry) {
        handler.postDelayed(retry, delay);
    }

    @Override public void clearSchedule() {
        handler.removeCallbacksAndMessages(null);
    }

    @Override public void showPage() {
        message.setVisibility(View.GONE);
        if (web != null) web.setVisibility(View.VISIBLE);
    }

    /** One load attempt's client: navigation policy, errors and the trusted document. */
    private class PageClient extends WebViewClient {
        final Secret url;
        final long attempt;

        PageClient(Secret url, long attempt) {
            this.url = url;
            this.attempt = attempt;
        }

        // API 24 and later: WebView calls this overload; its default would fall back to the String one.
        @Override public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
            String target = request.getUrl() == null ? null : request.getUrl().toString();
            return !NavigationGuard.allows(url.expose(), target, request.isForMainFrame());
        }

        @Override public void onPageStarted(WebView view, String location, Bitmap icon) {
            if (view != web) return;
            trustedDocument = null;
            markedPageOwned = false;
            refreshChrome();
        }

        @Override public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError error) {
            load.error(attempt, request.isForMainFrame());
        }

        @Override public void onReceivedHttpError(WebView view, WebResourceRequest request,
                WebResourceResponse response) {
            load.error(attempt, request.isForMainFrame());
        }

        @Override public void onPageFinished(WebView view, String location) {
            if (view != web) return;
            if (url.expose().equals(location)) trustedDocument = url;
            load.finished(attempt);
            refreshChrome();
        }
    }

    /** API 26 and later: a crashed or killed renderer retries the load instead of ending the app. */
    private final class RendererClient extends PageClient {
        RendererClient(Secret url, long attempt) {
            super(url, attempt);
        }

        @Override public boolean onRenderProcessGone(WebView view, RenderProcessGoneDetail detail) {
            if (view == web) {
                discard(view);
                load.rendererGone(attempt);
            }
            return true;
        }
    }

    @Override protected void onDestroy() {
        stopListeningForUnlock();
        stopCamera();
        if (load != null) load.destroy();
        super.onDestroy();
    }
}
