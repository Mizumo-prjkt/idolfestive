package com.klab.jackpot.billing;

/**
 * Compile-time stub matching the existing interface in SIFAS classes.dex.
 * Excluded from classes2.dex during packaging so classes.dex remains the single definition.
 */
public interface BillingListener {
    void acknowledgeFailed(int responseCode, String message);
    void acknowledgeSucceeded(String json);
    void consumeFailed(int responseCode, String message);
    void consumeSucceeded(String json);
    void purchaseFailed(int responseCode, String message);
    void purchaseSucceeded();
    void purchaseSucceeded(String json);
    void queryInventoryFailed(int responseCode, String message);
    void queryInventorySucceeded(String json);
    void queryPurchasesFailed(int responseCode, String message);
    void queryPurchasesSucceeded(String json);
    void setupFailed(int responseCode, String message);
    void setupSucceeded();
}
