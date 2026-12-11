package org.portos.echoscreen;

import android.app.Activity;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.graphics.Matrix;
import android.graphics.Point;
import android.graphics.Rect;
import android.graphics.SurfaceTexture;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.UserManager;
import android.view.Display;
import android.view.Gravity;
import android.view.Surface;
import android.view.TextureView;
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
    /** The gaps between asking the page where the self-view tile is; the last one repeats. */
    private static final long[] ASK_AFTER = {250, 750, 30000};
    private final Handler handler = new Handler(Looper.getMainLooper());
    /** Self-view updates; separate from the load schedule, which clears all of its own callbacks. */
    private final Handler selfViewHandler = new Handler(Looper.getMainLooper());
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
    private TextureView selfView;
    private Surface selfViewSurface;
    private SelfView.Tile tile;
    private ScreenFrames frames;
    /** The frame's visible self-view, and the page's latest answer for where it is (null until then). */
    private SelfView placing;
    private String pageRect;
    private int asks;
    private final Runnable askPage = this::askPage;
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
        streamCamera = new AndroidStreamCapture(this);
        selfView = selfView();
        frame.addView(selfView, new FrameLayout.LayoutParams(0, 0));
        tile = new SelfView.Tile(new SelfView.Tile.Overlay() {
            @Override public void show(SelfView view) {
                placing = view;
                pageRect = null;
                layoutSelfView();
                askPageSoon();
            }

            @Override public void hide() {
                placing = null;
                pageRect = null;
                selfViewHandler.removeCallbacks(askPage);
                selfView.setVisibility(View.GONE);
            }
        }, streamCamera);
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
        String extra = intent.getStringExtra("url");
        boolean supplied = intent.hasExtra("url");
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
            nativeCamera = new NativeCameraClient(pairing, camera, streamCamera);
            nativeCamera.start();
            followFrames();
        }
    }

    /** The self-view follows the paired page's frames under the same trust as the camera. */
    private void followFrames() {
        ScreenFrames[] following = new ScreenFrames[1];
        following[0] = new ScreenFrames(pairing, view -> selfViewHandler.post(() -> {
            if (frames == following[0]) tile.frame(view);
        }));
        frames = following[0];
        frames.start();
    }

    private void stopCamera() {
        if (frames != null) {
            frames.close();
            frames = null;
        }
        if (tile != null) tile.frame(null);
        if (nativeCamera != null) {
            nativeCamera.close();
            nativeCamera = null;
        }
    }

    /** The camera preview tile, above the page and below the waiting message; hidden until a frame asks. */
    private TextureView selfView() {
        TextureView view = new TextureView(this);
        view.setVisibility(View.GONE);
        view.setSurfaceTextureListener(new TextureView.SurfaceTextureListener() {
            @Override public void onSurfaceTextureAvailable(SurfaceTexture texture, int width, int height) {
                texture.setDefaultBufferSize(AndroidStreamCapture.WIDTH, AndroidStreamCapture.HEIGHT);
                mirror(view, width);
                selfViewSurface = new Surface(texture);
                tile.surface(selfViewSurface);
            }

            @Override public void onSurfaceTextureSizeChanged(SurfaceTexture texture, int width, int height) {
                // TextureView resets the buffer to the view's size; the camera's stays 4:3 640x480.
                texture.setDefaultBufferSize(AndroidStreamCapture.WIDTH, AndroidStreamCapture.HEIGHT);
                mirror(view, width);
            }

            @Override public boolean onSurfaceTextureDestroyed(SurfaceTexture texture) {
                Surface surface = selfViewSurface;
                selfViewSurface = null;
                tile.surface(null);
                // The camera lets go of the surface first; only then is it released.
                streamCamera.afterCamera(() -> {
                    if (surface != null) surface.release();
                    texture.release();
                });
                return false;
            }

            @Override public void onSurfaceTextureUpdated(SurfaceTexture texture) {
            }
        });
        return view;
    }

    /** A self-view reads like a mirror. */
    private static void mirror(TextureView view, int width) {
        Matrix flip = new Matrix();
        flip.setScale(-1f, 1f, width / 2f, 0f);
        view.setTransform(flip);
    }

    /**
     * Asks the page where its tile frame is. The page reads the frame on its own stream and may lag
     * this one, and the clock's words can push a bottom tile up, so it asks again after 250 ms, after
     * another 750 ms, then every 30 s while the tile shows.
     */
    private void askPageSoon() {
        asks = 0;
        selfViewHandler.removeCallbacks(askPage);
        askPage();
    }

    private void askPage() {
        SelfView asked = placing;
        if (asked == null) return;
        WebView view = web;
        if (view != null && trustedDocument != null) {
            view.evaluateJavascript(SelfView.PAGE_RECT, value -> {
                if (view != web || placing != asked) return;
                pageRect = value;
                layoutSelfView();
            });
        }
        selfViewHandler.postDelayed(askPage, ASK_AFTER[Math.min(asks++, ASK_AFTER.length - 1)]);
    }

    /** The page's rectangle in dp (device-width viewport), inside the same padded frame as the page. */
    private void layoutSelfView() {
        if (placing == null) return;
        float density = getResources().getDisplayMetrics().density;
        SelfView.Rect rect = SelfView.place(pageRect, placing,
                (frame.getWidth() - frame.getPaddingLeft() - frame.getPaddingRight()) / density,
                (frame.getHeight() - frame.getPaddingTop() - frame.getPaddingBottom()) / density);
        if (rect == null) {
            selfView.setVisibility(View.GONE);
            return;
        }
        FrameLayout.LayoutParams params = new FrameLayout.LayoutParams(px(rect.width, density),
                px(rect.height, density), Gravity.TOP | Gravity.LEFT);
        params.leftMargin = px(rect.x, density);
        params.topMargin = px(rect.y, density);
        FrameLayout.LayoutParams now = (FrameLayout.LayoutParams) selfView.getLayoutParams();
        if (now == null || now.width != params.width || now.height != params.height || now.gravity != params.gravity
                || now.leftMargin != params.leftMargin || now.topMargin != params.topMargin) {
            selfView.setLayoutParams(params);
        }
        selfView.setVisibility(View.VISIBLE);
    }

    private static int px(double dp, float density) {
        return (int) Math.round(dp * density);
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
        web.setWebViewClient(new WebViewClient() {
            // minSdk 28: WebView calls this overload; its default would fall back to the String one.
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
            @Override public void onReceivedError(WebView view, WebResourceRequest request,
                    WebResourceError error) {
                load.error(attempt, request.isForMainFrame());
            }
            @Override public void onReceivedHttpError(WebView view, WebResourceRequest request,
                    WebResourceResponse response) {
                load.error(attempt, request.isForMainFrame());
            }
            @Override public void onPageFinished(WebView view, String location) {
                if (view != web) return;
                if (url.expose().equals(location)) trustedDocument = url;
                askPageSoon();
                load.finished(attempt);
                refreshChrome();
            }
            @Override public boolean onRenderProcessGone(WebView view, RenderProcessGoneDetail detail) {
                if (view == web) {
                    discard(view);
                    load.rendererGone(attempt);
                }
                return true;
            }
        });
        // The page goes underneath; the self-view tile and the waiting message stay above it.
        frame.addView(web, 0, fill());
        web.addOnLayoutChangeListener((view, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> {
            if (right - left != oldRight - oldLeft || bottom - top != oldBottom - oldTop) askPageSoon();
        });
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

    @Override protected void onDestroy() {
        stopListeningForUnlock();
        stopCamera();
        if (load != null) load.destroy();
        super.onDestroy();
    }
}
