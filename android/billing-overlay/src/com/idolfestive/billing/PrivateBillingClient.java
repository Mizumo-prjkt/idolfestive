package com.idolfestive.billing;

import android.util.Log;
import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.net.URLEncoder;
import java.nio.charset.StandardCharsets;
import org.json.JSONObject;

/**
 * Loopback HTTP client talking to the in-process Rust bridge (`http://127.0.0.1:18088/_billing/*`),
 * which forwards authenticated Private Exchange requests to the active `idolfestive` server.
 */
public final class PrivateBillingClient {
    private static final String TAG = "IdolFestiveBilling";
    private static final String BRIDGE_BASE = "http://127.0.0.1:18088/_billing";
    private static final int CONNECT_TIMEOUT_MS = 4000;
    private static final int READ_TIMEOUT_MS = 10000;

    public static final class HttpResult {
        public final int statusCode;
        public final String body;
        public final String transportError;

        public HttpResult(int statusCode, String body, String transportError) {
            this.statusCode = statusCode;
            this.body = body;
            this.transportError = transportError;
        }

        public boolean isOk() {
            return transportError == null && statusCode >= 200 && statusCode < 300;
        }

        public JSONObject optJson() {
            if (body == null || body.isEmpty()) {
                return null;
            }
            try {
                return new JSONObject(body);
            } catch (Exception ignored) {
                return null;
            }
        }
    }

    public static HttpResult queryInventory(String[] itemSkus, String[] subsSkus) {
        StringBuilder url = new StringBuilder(BRIDGE_BASE).append("/inventory?");
        url.append("inapp=").append(urlEncode(joinCsv(itemSkus)));
        url.append("&subs=").append(urlEncode(joinCsv(subsSkus)));
        return request("GET", url.toString(), null);
    }

    public static HttpResult fetchOffer(String sku) {
        String url = BRIDGE_BASE + "/offer?sku=" + urlEncode(sku == null ? "" : sku);
        return request("GET", url, null);
    }

    public static HttpResult executePurchase(
            String sku, String paymentCurrency, String accountId, String profileId) {
        try {
            JSONObject payload = new JSONObject();
            payload.put("sku", sku == null ? "" : sku);
            payload.put("payment_currency", paymentCurrency == null ? "gold" : paymentCurrency);
            if (accountId != null && !accountId.isEmpty()) {
                payload.put("account_id", accountId);
            }
            if (profileId != null && !profileId.isEmpty()) {
                payload.put("profile_id", profileId);
            }
            return request("POST", BRIDGE_BASE + "/execute", payload.toString());
        } catch (Exception e) {
            return new HttpResult(0, null, "Failed to encode request: " + e.getMessage());
        }
    }

    public static HttpResult queryPurchases(String skuType) {
        String url = BRIDGE_BASE + "/purchases";
        if (skuType != null && !skuType.isEmpty()) {
            url = url + "?sku_type=" + urlEncode(skuType);
        }
        return request("GET", url, null);
    }

    public static HttpResult finalizePurchase(String purchaseToken, boolean acknowledge, boolean consume) {
        try {
            JSONObject payload = new JSONObject();
            payload.put("purchase_token", purchaseToken == null ? "" : purchaseToken);
            payload.put("acknowledge", acknowledge);
            payload.put("consume", consume);
            return request("POST", BRIDGE_BASE + "/finalize", payload.toString());
        } catch (Exception e) {
            return new HttpResult(0, null, "Failed to encode finalize request: " + e.getMessage());
        }
    }

    private static HttpResult request(String method, String urlStr, String jsonBody) {
        HttpURLConnection conn = null;
        try {
            URL url = new URL(urlStr);
            conn = (HttpURLConnection) url.openConnection();
            conn.setRequestMethod(method);
            conn.setConnectTimeout(CONNECT_TIMEOUT_MS);
            conn.setReadTimeout(READ_TIMEOUT_MS);
            conn.setUseCaches(false);
            conn.setRequestProperty("Accept", "application/json");
            if (jsonBody != null) {
                byte[] bytes = jsonBody.getBytes(StandardCharsets.UTF_8);
                conn.setDoOutput(true);
                conn.setRequestProperty("Content-Type", "application/json; charset=utf-8");
                conn.setFixedLengthStreamingMode(bytes.length);
                try (OutputStream os = conn.getOutputStream()) {
                    os.write(bytes);
                }
            }
            int code = conn.getResponseCode();
            InputStream is = (code >= 200 && code < 400) ? conn.getInputStream() : conn.getErrorStream();
            String resp = readAll(is);
            return new HttpResult(code, resp, null);
        } catch (Exception e) {
            Log.w(TAG, "Bridge billing request failed (" + method + " " + urlStr + "): " + e);
            return new HttpResult(0, null, e.getMessage() != null ? e.getMessage() : e.getClass().getSimpleName());
        } finally {
            if (conn != null) {
                conn.disconnect();
            }
        }
    }

    private static String readAll(InputStream is) throws IOException {
        if (is == null) {
            return "";
        }
        StringBuilder sb = new StringBuilder();
        try (BufferedReader br = new BufferedReader(new InputStreamReader(is, StandardCharsets.UTF_8))) {
            String line;
            while ((line = br.readLine()) != null) {
                sb.append(line);
            }
        }
        return sb.toString();
    }

    private static String joinCsv(String[] items) {
        if (items == null || items.length == 0) {
            return "";
        }
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < items.length; i++) {
            if (items[i] == null || items[i].isEmpty()) {
                continue;
            }
            if (sb.length() > 0) {
                sb.append(',');
            }
            sb.append(items[i]);
        }
        return sb.toString();
    }

    private static String urlEncode(String s) {
        try {
            return URLEncoder.encode(s, "UTF-8");
        } catch (Exception e) {
            return s;
        }
    }
}
