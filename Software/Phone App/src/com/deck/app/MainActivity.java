package com.deck.app;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.DialogInterface;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ActivityInfo;
import android.graphics.Color;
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
 * Standard (non-kiosk) Phone Deck Android app.
 * Installs alongside regular apps without device-owner or factory reset requirements.
 * Press Back while using the deck to reload, open connection/display settings, or exit.
 */
public class MainActivity extends Activity {
    private static final String SETUP_PAGE = "file:///android_asset/setup.html";
    private WebView web;
    private boolean onSetupPage = false;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        applyDisplayPreferences();

        web = new WebView(this);
        web.setBackgroundColor(Color.parseColor("#0a0607"));
        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        s.setMediaPlaybackRequiresUserGesture(false);
        web.addJavascriptInterface(new Bridge(), "DeckApp");
        web.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView v, String url) {
                onSetupPage = SETUP_PAGE.equals(url);
            }

            @Override
            public void onReceivedError(WebView v, WebResourceRequest req, WebResourceError err) {
                if (req.isForMainFrame()) {
                    openSetup(true);
                }
            }
        });
        setContentView(web);
        handleIntent(getIntent());
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        handleIntent(intent);
    }

    private void handleIntent(Intent intent) {
        if (intent != null) {
            if ("com.deck.app.SETTINGS".equals(intent.getAction())) {
                openSetup(false);
                return;
            }
            String pairUrl = intent.getStringExtra("pair_url");
            if (pairUrl != null && (pairUrl.startsWith("http://") || pairUrl.startsWith("https://"))) {
                prefs().edit().putString("url", pairUrl.trim()).apply();
                intent.removeExtra("pair_url");
            }
        }
        loadDeckOrSetup();
    }

    private void loadDeckOrSetup() {
        String saved = prefs().getString("url", "");
        if (saved == null || saved.isEmpty()) {
            openSetup(false);
        } else {
            onSetupPage = false;
            web.loadUrl(saved);
        }
    }

    private void openSetup(boolean unreachable) {
        onSetupPage = true;
        web.loadUrl(unreachable ? SETUP_PAGE + "?err=1" : SETUP_PAGE);
    }

    private SharedPreferences prefs() {
        return getSharedPreferences("deck_app", MODE_PRIVATE);
    }

    private void applyDisplayPreferences() {
        SharedPreferences p = prefs();
        String ori = p.getString("orientation", "landscape");
        if ("portrait".equals(ori)) {
            setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_PORTRAIT);
        } else if ("auto".equals(ori)) {
            setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED);
        } else {
            setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE);
        }

        if (p.getBoolean("keep_awake", true)) {
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        } else {
            getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        }

        boolean fs = p.getBoolean("fullscreen", true);
        if (Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(!fs);
        }
        updateSystemBars(fs);
    }

    private void updateSystemBars(boolean fullscreen) {
        if (Build.VERSION.SDK_INT >= 30) {
            WindowInsetsController c = getWindow().getInsetsController();
            if (c != null) {
                if (fullscreen) {
                    c.hide(WindowInsets.Type.statusBars() | WindowInsets.Type.navigationBars());
                    c.setSystemBarsBehavior(
                            WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                } else {
                    c.show(WindowInsets.Type.statusBars() | WindowInsets.Type.navigationBars());
                }
            }
        } else {
            if (fullscreen) {
                getWindow().getDecorView().setSystemUiVisibility(
                        View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                                | View.SYSTEM_UI_FLAG_FULLSCREEN
                                | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                                | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                                | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                                | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
            } else {
                getWindow().getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_VISIBLE);
            }
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        applyDisplayPreferences();
    }

    @Override
    public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (focused) {
            updateSystemBars(prefs().getBoolean("fullscreen", true));
        }
    }

    @Override
    public void onBackPressed() {
        if (onSetupPage) {
            super.onBackPressed();
            return;
        }
        new AlertDialog.Builder(this, android.R.style.Theme_DeviceDefault_Dialog_Alert)
                .setTitle("Phone Deck")
                .setItems(
                        new CharSequence[]{
                            "Resume Deck",
                            "Reload Deck",
                            "Connection & Display Settings",
                            "Exit App"
                        },
                        new DialogInterface.OnClickListener() {
                            @Override
                            public void onClick(DialogInterface dialog, int which) {
                                if (which == 1) {
                                    loadDeckOrSetup();
                                } else if (which == 2) {
                                    openSetup(false);
                                } else if (which == 3) {
                                    finish();
                                }
                            }
                        })
                .show();
    }

    private class Bridge {
        @JavascriptInterface
        public String getConfig() {
            SharedPreferences p = prefs();
            String url = p.getString("url", "");
            String ori = p.getString("orientation", "landscape");
            boolean awake = p.getBoolean("keep_awake", true);
            boolean fs = p.getBoolean("fullscreen", true);
            return escapeJson(url) + "|" + ori + "|" + (awake ? "1" : "0") + "|" + (fs ? "1" : "0");
        }

        @JavascriptInterface
        public void saveAndConnect(final String url, final String ori, final boolean awake, final boolean fs) {
            final String clean = url == null ? "" : url.trim();
            prefs().edit()
                    .putString("url", clean)
                    .putString("orientation", ori == null ? "landscape" : ori)
                    .putBoolean("keep_awake", awake)
                    .putBoolean("fullscreen", fs)
                    .apply();
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    applyDisplayPreferences();
                    if (clean.startsWith("http://") || clean.startsWith("https://")) {
                        onSetupPage = false;
                        web.loadUrl(clean);
                    }
                }
            });
        }

        @JavascriptInterface
        public void retry() {
            runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    loadDeckOrSetup();
                }
            });
        }
    }

    private static String escapeJson(String s) {
        return s == null ? "" : s.replace("|", "");
    }
}
