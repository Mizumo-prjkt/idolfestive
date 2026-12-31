package com.klab.jackpot.billing;

import com.idolfestive.billing.PrivateBillingRuntime;

/**
 * Zero-inner-class facade for SIFAS {@code com.klab.jackpot.billing.UnityBridge}.
 *
 * IMPORTANT: Never declare anonymous inner classes, lambdas, or nested types in this file!
 * Stock {@code classes.dex} still contains {@code UnityBridge$1..$7}, which come earlier on
 * Android's multi-DEX {@code PathClassLoader} search path. Keeping all runtime logic inside
 * {@link PrivateBillingRuntime} ensures zero class-name collisions across DEX files.
 */
public class UnityBridge {
    public UnityBridge() {
    }

    public static void enableLogging(boolean enabled) {
        PrivateBillingRuntime.enableLogging(enabled);
    }

    public static void startSetup(BillingListener listener) {
        PrivateBillingRuntime.startSetup(listener);
    }

    public static void queryInventory(String[] itemSkus, String[] subsSkus) {
        PrivateBillingRuntime.queryInventory(itemSkus, subsSkus);
    }

    public static void purchase(String sku, String accountId, String profileId) {
        PrivateBillingRuntime.launchPrivateCheckout(sku, accountId, profileId);
    }

    public static void purchaseWithTimeProration(
            String sku, String accountId, String profileId, String oldSku) {
        PrivateBillingRuntime.launchPrivateCheckout(sku, accountId, profileId);
    }

    public static void purchaseWithChargeProratedPrice(
            String sku, String accountId, String profileId, String oldSku) {
        PrivateBillingRuntime.launchPrivateCheckout(sku, accountId, profileId);
    }

    public static void purchaseWithoutProration(
            String sku, String accountId, String profileId, String oldSku) {
        PrivateBillingRuntime.launchPrivateCheckout(sku, accountId, profileId);
    }

    public static void purchaseWithDeferred(
            String sku, String accountId, String profileId, String oldSku) {
        PrivateBillingRuntime.launchPrivateCheckout(sku, accountId, profileId);
    }

    public static boolean ensureFinishPausedPurchase() {
        return PrivateBillingRuntime.ensureFinishPausedPurchase();
    }

    public static void consume(String sku, String purchaseToken) {
        PrivateBillingRuntime.consume(sku, purchaseToken, null);
    }

    public static void consume(String sku, String purchaseToken, String developerPayload) {
        PrivateBillingRuntime.consume(sku, purchaseToken, developerPayload);
    }

    public static void acknowledge(String sku, String purchaseToken) {
        PrivateBillingRuntime.acknowledge(sku, purchaseToken, null);
    }

    public static void acknowledge(String sku, String purchaseToken, String developerPayload) {
        PrivateBillingRuntime.acknowledge(sku, purchaseToken, developerPayload);
    }

    public static void queryPurchases() {
        PrivateBillingRuntime.queryPurchases(null);
    }

    public static void queryPurchases(String skuType) {
        PrivateBillingRuntime.queryPurchases(skuType);
    }

    public static void dispose() {
        PrivateBillingRuntime.dispose();
    }
}
