package com.deck.kiosk;

import android.app.Activity;
import android.app.admin.DevicePolicyManager;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.content.pm.ActivityInfo;
import android.os.Build;
import android.os.Bundle;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.webkit.JavascriptInterface;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;

/**
 * Full-screen home-screen kiosk app that shows the PC deck and cannot be exited.
 * Pairing URL is provisioned via ADB intent extra ("pair_url") or the fallback setup screen,
 * keeping the APK universal and free of hardcoded secrets.
 */
public class MainActivity extends Activity {
    private static final String SETUP_PAGE = "file:///android_asset/config.html";
    private WebView web;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        forceFullBrightness();
        if (Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(false);
        }

        DevicePolicyManager dpm =
                (DevicePolicyManager) getSystemService(Context.DEVICE_POLICY_SERVICE);
        if (dpm != null && dpm.isDeviceOwnerApp(getPackageName())) {
            ComponentName admin = new ComponentName(this, AdminReceiver.class);
            dpm.setLockTaskPackages(admin, new String[]{getPackageName()});
            if (Build.VERSION.SDK_INT >= 28) {
                dpm.setLockTaskFeatures(admin, DevicePolicyManager.LOCK_TASK_FEATURE_NONE);
            }
            try {
                dpm.setStatusBarDisabled(admin, true);
            } catch (Exception ignored) {
            }
            IntentFilter home = new IntentFilter(Intent.ACTION_MAIN);
            home.addCategory(Intent.CATEGORY_HOME);
            home.addCategory(Intent.CATEGORY_DEFAULT);
            dpm.addPersistentPreferredActivity(
                    admin, home, new ComponentName(this, MainActivity.class));
        }

        web = new WebView(this);
        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setMediaPlaybackRequiresUserGesture(false);
        web.addJavascriptInterface(new Config(), "Deck");
        web.setWebViewClient(new WebViewClient() {
            @Override
            public void onReceivedError(WebView v, WebResourceRequest req, WebResourceError err) {
                if (req.isForMainFrame()) {
                    v.loadUrl(SETUP_PAGE);
                }
            }
        });
        setContentView(web);
        applyIntentUrl(getIntent());
        loadDeckOrSetup();
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        if (applyIntentUrl(intent)) {
            loadDeckOrSetup();
        }
    }

    private boolean applyIntentUrl(Intent intent) {
        if (intent == null) return false;
        String pairUrl = intent.getStringExtra("pair_url");
        if (pairUrl != null && (pairUrl.startsWith("http://") || pairUrl.startsWith("https://"))) {
            prefs().edit().putString("url", pairUrl.trim()).apply();
            intent.removeExtra("pair_url");
            return true;
        }
        return false;
    }

    private void loadDeckOrSetup() {
        String saved = prefs().getString("url", "");
        if (saved == null || saved.isEmpty()) {
            web.loadUrl(SETUP_PAGE);
        } else {
            web.loadUrl(saved);
        }
    }

    /** Bridge exposed to assets/config.html for saving or retrying the PC pairing URL. */
    private class Config {
        @JavascriptInterface
        public String getUrl() {
            return prefs().getString("url", "");
        }

        @JavascriptInterface
        public void setUrl(final String url) {
            if (url == null) return;
            final String clean = url.trim();
            if (!clean.startsWith("http://") && !clean.startsWith("https://")) return;
            prefs().edit().putString("url", clean).apply();
            runOnUiThread(new Runnable() {
                public void run() { web.loadUrl(clean); }
            });
        }

        @JavascriptInterface
        public void retry() {
            runOnUiThread(new Runnable() {
                public void run() { loadDeckOrSetup(); }
            });
        }
    }

    private SharedPreferences prefs() {
        return getSharedPreferences("deck", MODE_PRIVATE);
    }

    @Override
    protected void onResume() {
        super.onResume();
        forceFullBrightness();
        hideSystemBars();
        try {
            startLockTask();
        } catch (Exception ignored) {
        }
    }

    @Override
    public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (focused) hideSystemBars();
    }

    private void forceFullBrightness() {
        WindowManager.LayoutParams lp = getWindow().getAttributes();
        lp.screenBrightness = 1.0f;
        getWindow().setAttributes(lp);
    }

    private void hideSystemBars() {
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController c = getWindow().getInsetsController();
            if (c != null) {
                c.hide(WindowInsets.Type.statusBars() | WindowInsets.Type.navigationBars());
                c.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
            }
        } else {
            getWindow().getDecorView().setSystemUiVisibility(
                    View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                            | View.SYSTEM_UI_FLAG_FULLSCREEN
                            | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                            | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                            | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                            | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        }
    }

    @Override
    public void onBackPressed() {
        // Swallow Back so the device remains locked to the deck.
    }
}
