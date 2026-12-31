package com.idolfestive.billing;

import android.app.Activity;
import android.util.Log;
import android.widget.Toast;
import com.klab.jackpot.billing.BillingListener;
import com.unity3d.player.UnityPlayer;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.ThreadFactory;
import org.json.JSONObject;

/**
 * Runtime backing {@link com.klab.jackpot.billing.UnityBridge}.
 *
 * Kept in the {@code com.idolfestive.billing} package so {@code com.klab.jackpot.billing.UnityBridge}
 * compiles with zero anonymous inner classes ({@code UnityBridge$*}), completely avoiding
 * classloader shadowing by stock {@code UnityBridge$1..$7} classes still present in {@code classes.dex}.
 */
public final class PrivateBillingRuntime {
    private static final String TAG = "IdolFestiveBilling";
    private static final int BILLING_RESPONSE_USER_CANCELED = 1;
    private static final int BILLING_RESPONSE_SERVICE_UNAVAILABLE = 2;
    private static final int BILLING_SERVICE_ERROR = 100;

    private static volatile BillingListener sListener;
    private static volatile boolean sLoggingEnabled = false;
    private static volatile boolean sInPurchase = false;
    private static volatile boolean sShownReadyToast = false;

    private static final ExecutorService EXECUTOR = Executors.newSingleThreadExecutor(new ThreadFactory() {
        @Override
        public Thread newThread(Runnable r) {
            Thread t = new Thread(r, "idolfestive-billing");
            t.setDaemon(true);
            return t;
        }
    });

    private PrivateBillingRuntime() {
    }

    public static void enableLogging(boolean enabled) {
        sLoggingEnabled = enabled;
        logDebug("enableLogging=" + enabled);
    }

    public static void startSetup(final BillingListener listener) {
        sListener = listener;
        Log.i(TAG, "startSetup: IdolFestive Private Exchange billing bridge ready (in-game currency mode)");
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                if (!sShownReadyToast) {
                    sShownReadyToast = true;
                    showToast("IdolFestive Private Exchange active (in-game currency)");
                }
                BillingListener l = sListener;
                if (l != null) {
                    l.setupSucceeded();
                }
            }
        });
    }

    public static void queryInventory(final String[] itemSkus, final String[] subsSkus) {
        int inappLen = itemSkus == null ? 0 : itemSkus.length;
        int subsLen = subsSkus == null ? 0 : subsSkus.length;
        Log.i(TAG, "queryInventory(inapp=" + inappLen + ", subs=" + subsLen + ")");
        EXECUTOR.execute(new Runnable() {
            @Override
            public void run() {
                final PrivateBillingClient.HttpResult res =
                        PrivateBillingClient.queryInventory(itemSkus, subsSkus);
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        BillingListener l = sListener;
                        if (l == null) {
                            return;
                        }
                        if (res.isOk() && res.body != null && !res.body.isEmpty()) {
                            Log.i(TAG, "queryInventory -> OK (" + res.body.length() + " bytes)");
                            l.queryInventorySucceeded(res.body);
                        } else {
                            String msg = res.transportError != null
                                    ? "Private Exchange unreachable: " + res.transportError
                                    : "Private Exchange inventory HTTP " + res.statusCode;
                            Log.w(TAG, "queryInventory -> FAILED: " + msg);
                            showToast("IdolFestive Private Exchange: " + msg);
                            l.queryInventoryFailed(BILLING_RESPONSE_SERVICE_UNAVAILABLE, msg);
                        }
                    }
                });
            }
        });
    }

    public static void launchPrivateCheckout(
            final String sku, final String accountId, final String profileId) {
        Log.i(TAG, "launchPrivateCheckout(sku=" + sku + ")");
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                final BillingListener l = sListener;
                if (l == null) {
                    return;
                }
                if (sInPurchase) {
                    l.purchaseFailed(BILLING_SERVICE_ERROR, "Purchase processing now.");
                    return;
                }
                Activity act = UnityPlayer.currentActivity;
                if (act == null || act.isFinishing()) {
                    l.purchaseFailed(BILLING_SERVICE_ERROR, "Foreground Activity unavailable.");
                    return;
                }
                sInPurchase = true;
                showToast("IdolFestive Private Exchange: Opening checkout...");
                PrivateExchangeDialog sheet = new PrivateExchangeDialog(
                        act,
                        EXECUTOR,
                        sku,
                        accountId,
                        profileId,
                        new PrivateExchangeDialog.Callback() {
                            @Override
                            public void onPurchaseSucceeded(final String purchaseJson) {
                                sInPurchase = false;
                                Log.i(TAG, "purchaseSucceeded(sku=" + sku + ")");
                                runOnUiThread(new Runnable() {
                                    @Override
                                    public void run() {
                                        showToast("IdolFestive Private Exchange: Verified & delivered!");
                                        BillingListener active = sListener;
                                        if (active != null) {
                                            active.purchaseSucceeded(purchaseJson);
                                        }
                                    }
                                });
                            }

                            @Override
                            public void onPurchaseCanceled() {
                                sInPurchase = false;
                                Log.i(TAG, "purchaseCanceled(sku=" + sku + ")");
                                runOnUiThread(new Runnable() {
                                    @Override
                                    public void run() {
                                        BillingListener active = sListener;
                                        if (active != null) {
                                            active.purchaseFailed(
                                                    BILLING_RESPONSE_USER_CANCELED,
                                                    "User canceled private exchange.");
                                        }
                                    }
                                });
                            }

                            @Override
                            public void onPurchaseFailed(final int code, final String message) {
                                sInPurchase = false;
                                Log.w(TAG, "purchaseFailed(sku=" + sku + ", code=" + code + "): " + message);
                                runOnUiThread(new Runnable() {
                                    @Override
                                    public void run() {
                                        showToast("IdolFestive Private Exchange: " + message);
                                        BillingListener active = sListener;
                                        if (active != null) {
                                            active.purchaseFailed(code, message);
                                        }
                                    }
                                });
                            }
                        });
                sheet.show();
            }
        });
    }

    public static boolean ensureFinishPausedPurchase() {
        return false;
    }

    public static void consume(
            final String sku, final String purchaseToken, final String developerPayload) {
        logDebug("consume sku=" + sku);
        EXECUTOR.execute(new Runnable() {
            @Override
            public void run() {
                PrivateBillingClient.finalizePurchase(purchaseToken, false, true);
                final String resultJson = makeConsumeJson(sku, purchaseToken);
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        BillingListener l = sListener;
                        if (l == null) {
                            return;
                        }
                        if (resultJson != null) {
                            l.consumeSucceeded(resultJson);
                        } else {
                            l.consumeFailed(BILLING_SERVICE_ERROR, "Json Parse Error.");
                        }
                    }
                });
            }
        });
    }

    public static void acknowledge(
            final String sku, final String purchaseToken, final String developerPayload) {
        logDebug("acknowledge sku=" + sku);
        EXECUTOR.execute(new Runnable() {
            @Override
            public void run() {
                PrivateBillingClient.finalizePurchase(purchaseToken, true, false);
                final String resultJson = makeAcknowledgeJson(sku);
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        BillingListener l = sListener;
                        if (l == null) {
                            return;
                        }
                        if (resultJson != null) {
                            l.acknowledgeSucceeded(resultJson);
                        } else {
                            l.acknowledgeFailed(BILLING_SERVICE_ERROR, "Json Parse Error.");
                        }
                    }
                });
            }
        });
    }

    public static void queryPurchases(final String skuType) {
        logDebug("queryPurchases type=" + skuType);
        EXECUTOR.execute(new Runnable() {
            @Override
            public void run() {
                final PrivateBillingClient.HttpResult res =
                        PrivateBillingClient.queryPurchases(skuType);
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        BillingListener l = sListener;
                        if (l == null) {
                            return;
                        }
                        if (res.isOk() && res.body != null && !res.body.isEmpty()) {
                            l.queryPurchasesSucceeded(res.body);
                        } else {
                            l.queryPurchasesSucceeded("{\"Purchases\":[],\"Skus\":[]}");
                        }
                    }
                });
            }
        });
    }

    public static void dispose() {
        logDebug("dispose");
        sInPurchase = false;
        sListener = null;
    }

    private static String makeConsumeJson(String sku, String purchaseToken) {
        try {
            JSONObject obj = new JSONObject();
            obj.put("productId", sku == null ? "" : sku);
            obj.put("purchase_token", purchaseToken == null ? "" : purchaseToken);
            return obj.toString();
        } catch (Exception e) {
            return null;
        }
    }

    private static String makeAcknowledgeJson(String sku) {
        try {
            JSONObject obj = new JSONObject();
            obj.put("productId", sku == null ? "" : sku);
            return obj.toString();
        } catch (Exception e) {
            return null;
        }
    }

    private static void runOnUiThread(Runnable r) {
        Activity act = UnityPlayer.currentActivity;
        if (act != null) {
            act.runOnUiThread(r);
        } else {
            r.run();
        }
    }

    private static void showToast(String message) {
        try {
            Activity act = UnityPlayer.currentActivity;
            if (act != null && !act.isFinishing() && message != null) {
                Toast.makeText(act, message, Toast.LENGTH_SHORT).show();
            }
        } catch (Throwable ignored) {
            // Never let a Toast failure interrupt billing callbacks.
        }
    }

    private static void logDebug(String msg) {
        if (sLoggingEnabled) {
            Log.d(TAG, msg);
        }
    }
}
