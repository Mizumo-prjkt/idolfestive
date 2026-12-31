package com.idolfestive.billing;

import android.app.Activity;
import android.app.Dialog;
import android.content.DialogInterface;
import android.graphics.Typeface;
import android.graphics.drawable.ColorDrawable;
import android.os.Build;
import android.text.TextUtils;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.ScrollView;
import android.widget.TextView;
import java.text.NumberFormat;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Native Android Material 3 adaptive checkout overlay for IdolFestive Private Exchange.
 *
 * Layout behavior matches the approved prototype:
 * - Landscape / wide viewports (>= 500dp, including Sony Xperia XZ1 640x360dp):
 *   centered rounded dialog with a two-pane split (left: offer details + deliverables + term note;
 *   right: currency selector + live balance math + Cancel/Pay CTAs + disclosure) and a compact
 *   height register (<= 430dp) that fits cleanly without vertical scrolling while keeping every
 *   interactive touch target >= 44dp.
 * - Portrait / narrow viewports (< 500dp, e.g. 360x640dp):
 *   bottom-docked rounded sheet with drag handle and vertically stacked panes.
 */
public final class PrivateExchangeDialog {
    public interface Callback {
        void onPurchaseSucceeded(String purchaseJson);
        void onPurchaseCanceled();
        void onPurchaseFailed(int responseCode, String message);
    }

    private static final class PaymentOption {
        final String id;
        final String currency;
        final String label;
        final int amount;

        PaymentOption(String id, String currency, String label, int amount) {
            this.id = id;
            this.currency = currency;
            this.label = label;
            this.amount = amount;
        }
    }

    private final Activity activity;
    private final ExecutorService executor;
    private final String sku;
    private final String accountId;
    private final String profileId;
    private final Callback callback;

    private final Material3Theme theme;
    private final boolean isTwoPane;
    private final boolean isCompactHeight;
    private final int dialogWidthPx;
    private final int dialogMaxHeightPx;

    private Dialog dialog;
    private TextView headerOriginMeta;
    private LinearLayout bodyContainer;

    private String serverOrigin = "127.0.0.1:8080";
    private int walletGold = 0;
    private int walletMemberCoins = 0;
    private String offerTitle = "";
    private String offerCategory = "Private Exchange";
    private final List<String> offerDeliveries = new ArrayList<String>();
    private String offerTermNote = "";
    private final List<PaymentOption> paymentOptions = new ArrayList<PaymentOption>();
    private String selectedPaymentId = "gold";

    private String rpcErrorTitle = null;
    private String rpcErrorDetail = null;
    private boolean submitting = false;
    private boolean callbackDelivered = false;
    private String completedPurchaseJson = null;

    public PrivateExchangeDialog(
            Activity activity,
            ExecutorService executor,
            String sku,
            String accountId,
            String profileId,
            Callback callback) {
        this.activity = activity;
        this.executor = executor;
        this.sku = sku;
        this.accountId = accountId;
        this.profileId = profileId;
        this.callback = callback;
        this.theme = Material3Theme.fromContext(activity);

        DisplayMetrics dm = activity.getResources().getDisplayMetrics();
        float density = dm.density > 0f ? dm.density : 1f;
        float screenWdp = dm.widthPixels / density;
        float screenHdp = dm.heightPixels / density;

        this.isTwoPane = screenWdp >= 500f;
        this.isCompactHeight = screenHdp <= 430f;

        float targetWdp;
        if (isTwoPane) {
            float maxWdp = isCompactHeight ? 616f : 680f;
            targetWdp = Math.min(maxWdp, Math.max(460f, screenWdp - 24f));
        } else {
            targetWdp = Math.min(360f, screenWdp);
        }
        this.dialogWidthPx = Material3Theme.dp(activity, targetWdp);
        this.dialogMaxHeightPx = Material3Theme.dp(activity, Math.max(260f, screenHdp - 12f));
    }

    public void show() {
        dialog = new Dialog(activity, android.R.style.Theme_Translucent_NoTitleBar);
        dialog.requestWindowFeature(Window.FEATURE_NO_TITLE);
        dialog.setCancelable(true);
        dialog.setCanceledOnTouchOutside(true);

        LinearLayout rootCard = new LinearLayout(activity);
        rootCard.setOrientation(LinearLayout.VERTICAL);
        int borderPx = Math.max(1, Material3Theme.dp(activity, 1));
        if (isTwoPane) {
            float cornerPx = Material3Theme.dpF(activity, isCompactHeight ? 20f : 24f);
            rootCard.setBackground(
                    Material3Theme.roundedBox(theme.bgPanel, theme.outlineSubtle, borderPx, cornerPx));
        } else {
            float cornerPx = Material3Theme.dpF(activity, 24f);
            rootCard.setBackground(
                    Material3Theme.topRoundedBox(theme.bgPanel, theme.outlineSubtle, borderPx, cornerPx));
            View handle = new View(activity);
            LinearLayout.LayoutParams hlp = new LinearLayout.LayoutParams(
                    Material3Theme.dp(activity, 34), Material3Theme.dp(activity, 4));
            hlp.gravity = Gravity.CENTER_HORIZONTAL;
            hlp.topMargin = Material3Theme.dp(activity, 8);
            handle.setLayoutParams(hlp);
            handle.setBackground(Material3Theme.roundedBox(
                    theme.outline, 0, 0, Material3Theme.dpF(activity, 2)));
            handle.setAlpha(0.6f);
            rootCard.addView(handle);
        }

        rootCard.addView(buildHeader());

        View divider = new View(activity);
        divider.setLayoutParams(new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, Math.max(1, Material3Theme.dp(activity, 1))));
        divider.setBackgroundColor(theme.outlineSubtle);
        rootCard.addView(divider);

        ScrollView scrollView = new ScrollView(activity);
        scrollView.setFillViewport(true);
        scrollView.setVerticalScrollBarEnabled(true);
        LinearLayout.LayoutParams slp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f);
        scrollView.setLayoutParams(slp);

        bodyContainer = new LinearLayout(activity);
        bodyContainer.setOrientation(LinearLayout.VERTICAL);
        int padH = Material3Theme.dp(activity, isCompactHeight ? 14 : 16);
        int padV = Material3Theme.dp(activity, isCompactHeight ? 10 : 14);
        bodyContainer.setPadding(padH, padV, padH, padV);
        scrollView.addView(bodyContainer, new ScrollView.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        rootCard.addView(scrollView);

        dialog.setContentView(rootCard, new ViewGroup.LayoutParams(
                dialogWidthPx, ViewGroup.LayoutParams.WRAP_CONTENT));

        Window win = dialog.getWindow();
        if (win != null) {
            win.setBackgroundDrawable(new ColorDrawable(0x00000000));
            win.addFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND);
            WindowManager.LayoutParams lp = win.getAttributes();
            lp.width = dialogWidthPx;
            lp.height = WindowManager.LayoutParams.WRAP_CONTENT;
            lp.dimAmount = 0.58f;
            lp.gravity = isTwoPane ? Gravity.CENTER : Gravity.BOTTOM;
            win.setAttributes(lp);
        }

        dialog.setOnCancelListener(new DialogInterface.OnCancelListener() {
            @Override
            public void onCancel(DialogInterface d) {
                finishOnDismiss();
            }
        });
        dialog.setOnDismissListener(new DialogInterface.OnDismissListener() {
            @Override
            public void onDismiss(DialogInterface d) {
                finishOnDismiss();
            }
        });

        renderLoadingView(
                "Loading private shop offer",
                "Fetching your live in-game balance from your local IdolFestive server...");
        dialog.show();
        fetchOfferAsync();
    }

    private LinearLayout buildHeader() {
        LinearLayout header = new LinearLayout(activity);
        header.setOrientation(LinearLayout.HORIZONTAL);
        header.setGravity(Gravity.CENTER_VERTICAL);
        int padL = Material3Theme.dp(activity, isCompactHeight ? 14 : 16);
        int padR = Material3Theme.dp(activity, isCompactHeight ? 8 : 12);
        int padV = Material3Theme.dp(activity, isCompactHeight ? 4 : 8);
        header.setPadding(padL, padV, padR, padV);

        LinearLayout mark = new LinearLayout(activity);
        mark.setGravity(Gravity.CENTER);
        int markSz = Material3Theme.dp(activity, 30);
        LinearLayout.LayoutParams mlp = new LinearLayout.LayoutParams(markSz, markSz);
        mlp.rightMargin = Material3Theme.dp(activity, 10);
        mark.setLayoutParams(mlp);
        mark.setBackground(Material3Theme.roundedBox(
                theme.accentTint, 0, 0, Material3Theme.dpF(activity, 9)));
        ImageView markIcon = new ImageView(activity);
        markIcon.setImageDrawable(Material3Theme.vectorIcon(
                activity, Material3Theme.ICON_CARD, theme.onAccentTint, 18f));
        mark.addView(markIcon, new LinearLayout.LayoutParams(
                Material3Theme.dp(activity, 18), Material3Theme.dp(activity, 18)));
        header.addView(mark);

        LinearLayout titleCol = new LinearLayout(activity);
        titleCol.setOrientation(LinearLayout.VERTICAL);
        titleCol.setLayoutParams(new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView titleView = new TextView(activity);
        titleView.setText("IdolFestive Private Exchange");
        titleView.setTextColor(theme.ink);
        titleView.setTextSize(TypedValue.COMPLEX_UNIT_SP, isCompactHeight ? 13.5f : 14.5f);
        titleView.setTypeface(Typeface.DEFAULT_BOLD);
        titleView.setSingleLine(true);
        titleView.setEllipsize(TextUtils.TruncateAt.END);
        titleCol.addView(titleView);

        headerOriginMeta = new TextView(activity);
        headerOriginMeta.setText("Local server: " + serverOrigin + " | In-game currency only");
        headerOriginMeta.setTextColor(theme.inkMuted);
        headerOriginMeta.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        headerOriginMeta.setSingleLine(true);
        headerOriginMeta.setEllipsize(TextUtils.TruncateAt.END);
        titleCol.addView(headerOriginMeta);

        header.addView(titleCol);

        int closeSz = Material3Theme.dp(activity, 44);
        LinearLayout closeBtn = new LinearLayout(activity);
        closeBtn.setGravity(Gravity.CENTER);
        closeBtn.setClickable(true);
        closeBtn.setFocusable(true);
        closeBtn.setContentDescription("Close checkout sheet");
        closeBtn.setLayoutParams(new LinearLayout.LayoutParams(closeSz, closeSz));
        closeBtn.setBackground(Material3Theme.rippleRounded(
                0x00000000, 0, 0, Material3Theme.dpF(activity, 22), theme.surfaceRipple));
        ImageView closeIcon = new ImageView(activity);
        closeIcon.setImageDrawable(Material3Theme.vectorIcon(
                activity, Material3Theme.ICON_CLOSE, theme.inkMuted, 19f));
        closeBtn.addView(closeIcon, new LinearLayout.LayoutParams(
                Material3Theme.dp(activity, 19), Material3Theme.dp(activity, 19)));
        closeBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                if (!submitting) {
                    safeDismiss();
                }
            }
        });
        header.addView(closeBtn);
        return header;
    }

    private void fetchOfferAsync() {
        executor.execute(new Runnable() {
            @Override
            public void run() {
                final PrivateBillingClient.HttpResult res = PrivateBillingClient.fetchOffer(sku);
                activity.runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        if (dialog == null || !dialog.isShowing()) {
                            return;
                        }
                        JSONObject json = res.optJson();
                        if (!res.isOk() || json == null || !json.optBoolean("ok", false)) {
                            String title = "Could not load offer";
                            String detail = res.transportError != null
                                    ? "Local bridge or server unreachable (" + res.transportError + ")."
                                    : (json != null
                                            ? joinMsg(json.optString("message", "Server declined offer."),
                                                    json.optString("recovery", ""))
                                            : "Server returned HTTP " + res.statusCode + ".");
                            renderFatalLoadError(title, detail);
                            return;
                        }
                        parseOfferJson(json);
                        renderCheckoutView();
                    }
                });
            }
        });
    }

    private void parseOfferJson(JSONObject root) {
        serverOrigin = root.optString("server_origin", "127.0.0.1:8080");
        headerOriginMeta.setText("Local server: " + serverOrigin + " | In-game currency only");

        JSONObject wallet = root.optJSONObject("wallet");
        if (wallet != null) {
            walletGold = wallet.optInt("gold", 0);
            walletMemberCoins = wallet.optInt("member_coins", 0);
        }

        JSONObject offer = root.optJSONObject("offer");
        offerDeliveries.clear();
        paymentOptions.clear();
        if (offer != null) {
            offerTitle = offer.optString("title", sku);
            offerCategory = offer.optString("category", "Private Exchange");
            offerTermNote = offer.optString(
                    "term_note", "In-game currency exchange. No real money is used.");
            JSONArray delivs = offer.optJSONArray("deliveries");
            if (delivs != null) {
                for (int i = 0; i < delivs.length(); i++) {
                    String line = delivs.optString(i, "");
                    if (!line.isEmpty()) {
                        offerDeliveries.add(line);
                    }
                }
            }
            JSONArray opts = offer.optJSONArray("payment_options");
            if (opts != null) {
                for (int i = 0; i < opts.length(); i++) {
                    JSONObject o = opts.optJSONObject(i);
                    if (o != null) {
                        paymentOptions.add(new PaymentOption(
                                o.optString("id", "gold"),
                                o.optString("currency", "gold"),
                                o.optString("label", "Gold"),
                                o.optInt("amount", 0)));
                    }
                }
            }
        }

        // Default to first affordable currency option if available
        PaymentOption firstAffordable = null;
        for (PaymentOption o : paymentOptions) {
            if (balanceFor(o.currency) >= o.amount) {
                firstAffordable = o;
                break;
            }
        }
        if (firstAffordable != null) {
            selectedPaymentId = firstAffordable.id;
        } else if (!paymentOptions.isEmpty()) {
            selectedPaymentId = paymentOptions.get(0).id;
        }
        rpcErrorTitle = null;
        rpcErrorDetail = null;
    }

    private void renderLoadingView(String title, String detail) {
        bodyContainer.removeAllViews();

        LinearLayout card = new LinearLayout(activity);
        card.setOrientation(LinearLayout.HORIZONTAL);
        card.setGravity(Gravity.CENTER_VERTICAL);
        int pad = Material3Theme.dp(activity, 14);
        card.setPadding(pad, pad, pad, pad);
        card.setBackground(Material3Theme.roundedBox(
                theme.bgSurface, theme.outlineSubtle,
                Math.max(1, Material3Theme.dp(activity, 1)), Material3Theme.dpF(activity, 14)));

        ProgressBar pb = new ProgressBar(activity);
        pb.setIndeterminate(true);
        int pbSz = Material3Theme.dp(activity, 26);
        LinearLayout.LayoutParams pblp = new LinearLayout.LayoutParams(pbSz, pbSz);
        pblp.rightMargin = Material3Theme.dp(activity, 12);
        card.addView(pb, pblp);

        LinearLayout textCol = new LinearLayout(activity);
        textCol.setOrientation(LinearLayout.VERTICAL);
        textCol.setLayoutParams(new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView t = new TextView(activity);
        t.setText(title);
        t.setTextColor(theme.ink);
        t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f);
        t.setTypeface(Typeface.DEFAULT_BOLD);
        textCol.addView(t);

        TextView d = new TextView(activity);
        d.setText(detail);
        d.setTextColor(theme.inkSurfaceMuted);
        d.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        d.setPadding(0, Material3Theme.dp(activity, 3), 0, 0);
        textCol.addView(d);

        card.addView(textCol);
        bodyContainer.addView(card, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
    }

    private void renderFatalLoadError(String title, String detail) {
        bodyContainer.removeAllViews();
        bodyContainer.addView(buildCallout(Material3Theme.ICON_ERROR, theme.errorBg, theme.errorInk, title, detail));

        LinearLayout actions = new LinearLayout(activity);
        actions.setOrientation(LinearLayout.HORIZONTAL);
        actions.setGravity(Gravity.END);
        LinearLayout.LayoutParams alp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        alp.topMargin = Material3Theme.dp(activity, 12);
        actions.setLayoutParams(alp);

        TextView cancelBtn = buildSecondaryButton("Cancel");
        cancelBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                safeDismiss();
            }
        });
        LinearLayout.LayoutParams clp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, Material3Theme.dp(activity, 44));
        clp.rightMargin = Material3Theme.dp(activity, 8);
        actions.addView(cancelBtn, clp);

        TextView retryBtn = buildPrimaryButton("Retry", true);
        retryBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                renderLoadingView(
                        "Loading private shop offer",
                        "Reconnecting to " + serverOrigin + "...");
                fetchOfferAsync();
            }
        });
        actions.addView(retryBtn, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, Material3Theme.dp(activity, 44)));

        bodyContainer.addView(actions);
    }

    private void renderCheckoutView() {
        bodyContainer.removeAllViews();

        LinearLayout split = new LinearLayout(activity);
        split.setOrientation(isTwoPane ? LinearLayout.HORIZONTAL : LinearLayout.VERTICAL);
        split.setLayoutParams(new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        // Left pane: item summary card
        LinearLayout leftCard = buildItemSummaryCard();
        if (isTwoPane) {
            LinearLayout.LayoutParams llp = new LinearLayout.LayoutParams(
                    0, ViewGroup.LayoutParams.MATCH_PARENT, 0.96f);
            llp.rightMargin = Material3Theme.dp(activity, 14);
            split.addView(leftCard, llp);
        } else {
            LinearLayout.LayoutParams llp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            llp.bottomMargin = Material3Theme.dp(activity, 10);
            split.addView(leftCard, llp);
        }

        // Right pane: currency radios + live remaining balance + callouts + actions + disclosure
        LinearLayout rightPane = buildPaymentPane();
        if (isTwoPane) {
            split.addView(rightPane, new LinearLayout.LayoutParams(
                    0, ViewGroup.LayoutParams.WRAP_CONTENT, 1.08f));
        } else {
            split.addView(rightPane, new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        }

        bodyContainer.addView(split);
        clampDialogHeight();
    }

    private LinearLayout buildItemSummaryCard() {
        LinearLayout card = new LinearLayout(activity);
        card.setOrientation(LinearLayout.VERTICAL);
        int padH = Material3Theme.dp(activity, isCompactHeight ? 12 : 14);
        int padV = Material3Theme.dp(activity, isCompactHeight ? 10 : 12);
        card.setPadding(padH, padV, padH, padV);
        card.setBackground(Material3Theme.roundedBox(
                theme.bgSurface, 0, 0, Material3Theme.dpF(activity, 16)));

        TextView title = new TextView(activity);
        title.setText(offerTitle);
        title.setTextColor(theme.ink);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, isCompactHeight ? 14.5f : 15.5f);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        card.addView(title);

        TextView badge = new TextView(activity);
        badge.setText(offerCategory);
        badge.setTextColor(theme.onAccentTint);
        badge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.5f);
        badge.setTypeface(Typeface.DEFAULT_BOLD);
        badge.setPadding(
                Material3Theme.dp(activity, 8),
                Material3Theme.dp(activity, 2),
                Material3Theme.dp(activity, 8),
                Material3Theme.dp(activity, 2));
        badge.setBackground(Material3Theme.roundedBox(
                theme.accentTint, 0, 0, Material3Theme.dpF(activity, 8)));
        LinearLayout.LayoutParams blp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        blp.topMargin = Material3Theme.dp(activity, 5);
        blp.bottomMargin = Material3Theme.dp(activity, 7);
        card.addView(badge, blp);

        for (String line : offerDeliveries) {
            TextView bullet = new TextView(activity);
            bullet.setText("\u2022  " + line);
            bullet.setTextColor(theme.ink);
            bullet.setTextSize(TypedValue.COMPLEX_UNIT_SP, isCompactHeight ? 12f : 12.5f);
            bullet.setLineSpacing(0f, 1.15f);
            LinearLayout.LayoutParams dlp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            dlp.bottomMargin = Material3Theme.dp(activity, 4);
            card.addView(bullet, dlp);
        }

        if (isTwoPane) {
            View spacer = new View(activity);
            card.addView(spacer, new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));
        }

        View sep = new View(activity);
        LinearLayout.LayoutParams sepLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, Math.max(1, Material3Theme.dp(activity, 1)));
        sepLp.topMargin = Material3Theme.dp(activity, 6);
        sepLp.bottomMargin = Material3Theme.dp(activity, 6);
        sep.setBackgroundColor(theme.outlineSubtle);
        card.addView(sep, sepLp);

        TextView term = new TextView(activity);
        term.setText(offerTermNote);
        term.setTextColor(theme.inkSurfaceMuted);
        term.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.2f);
        term.setLineSpacing(0f, 1.12f);
        card.addView(term);

        return card;
    }

    private LinearLayout buildPaymentPane() {
        LinearLayout pane = new LinearLayout(activity);
        pane.setOrientation(LinearLayout.VERTICAL);

        TextView legend = new TextView(activity);
        legend.setText("Pay with in-game currency");
        legend.setTextColor(theme.inkMuted);
        legend.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        legend.setTypeface(Typeface.DEFAULT_BOLD);
        LinearLayout.LayoutParams lgLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lgLp.bottomMargin = Material3Theme.dp(activity, 6);
        pane.addView(legend, lgLp);

        PaymentOption selectedOpt = selectedOption();
        for (final PaymentOption opt : paymentOptions) {
            boolean checked = selectedOpt != null && opt.id.equals(selectedOpt.id);
            LinearLayout optCard = buildCurrencyOptionCard(opt, checked);
            LinearLayout.LayoutParams olp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            olp.bottomMargin = Material3Theme.dp(activity, 6);
            pane.addView(optCard, olp);
        }

        int currentBal = selectedOpt != null ? balanceFor(selectedOpt.currency) : 0;
        int reqAmt = selectedOpt != null ? selectedOpt.amount : 0;
        String curLabel = selectedOpt != null ? selectedOpt.label : "Gold";
        int after = currentBal - reqAmt;
        boolean affordable = selectedOpt != null && after >= 0;

        // Live remaining balance pill (eliminates mental math)
        LinearLayout mathRow = buildMathRow(
                curLabel + " after exchange",
                affordable
                        ? formatNum(after) + " " + curLabel
                        : "Short by " + formatNum(-after) + " " + curLabel);
        LinearLayout.LayoutParams mlp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        mlp.bottomMargin = Material3Theme.dp(activity, 7);
        pane.addView(mathRow, mlp);

        if (!affordable && selectedOpt != null) {
            PaymentOption alt = findAffordableAlternative(selectedOpt.id);
            String detail = alt != null
                    ? "Need " + formatNum(-after) + " more " + curLabel + ". Switch to " + alt.label + " above."
                    : "Need " + formatNum(-after) + " more " + curLabel + ". Earn more in Live Shows or Exchange.";
            LinearLayout warnBox = buildCallout(
                    Material3Theme.ICON_WARN, theme.errorBg, theme.errorInk,
                    "Not enough " + curLabel, detail);
            LinearLayout.LayoutParams wlp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            wlp.bottomMargin = Material3Theme.dp(activity, 7);
            pane.addView(warnBox, wlp);
        }

        if (rpcErrorTitle != null) {
            LinearLayout errBox = buildCallout(
                    Material3Theme.ICON_ERROR, theme.errorBg, theme.errorInk,
                    rpcErrorTitle, rpcErrorDetail != null ? rpcErrorDetail : "");
            LinearLayout.LayoutParams elp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            elp.bottomMargin = Material3Theme.dp(activity, 7);
            pane.addView(errBox, elp);
        }

        // Action bar: Cancel + Primary Pay CTA (>= 44dp touch targets)
        LinearLayout actions = new LinearLayout(activity);
        actions.setOrientation(LinearLayout.HORIZONTAL);
        actions.setGravity(Gravity.CENTER_VERTICAL);

        TextView cancelBtn = buildSecondaryButton("Cancel");
        cancelBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                if (!submitting) {
                    safeDismiss();
                }
            }
        });
        LinearLayout.LayoutParams clp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, Material3Theme.dp(activity, 44));
        clp.rightMargin = Material3Theme.dp(activity, 8);
        actions.addView(cancelBtn, clp);

        String payText = affordable
                ? "Pay " + formatNum(reqAmt) + " " + curLabel
                : "Insufficient " + curLabel;
        TextView payBtn = buildPrimaryButton(payText, affordable);
        payBtn.setEnabled(affordable && !submitting);
        payBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                executeSelectedPurchase();
            }
        });
        actions.addView(payBtn, new LinearLayout.LayoutParams(
                0, Material3Theme.dp(activity, 44), 1f));

        LinearLayout.LayoutParams alp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        alp.bottomMargin = Material3Theme.dp(activity, 6);
        pane.addView(actions, alp);

        TextView disclosure = new TextView(activity);
        disclosure.setText("No real money or Google Play used. Verified by your private server.");
        disclosure.setTextColor(theme.inkMuted);
        disclosure.setTextSize(TypedValue.COMPLEX_UNIT_SP, 10.8f);
        disclosure.setLineSpacing(0f, 1.15f);
        pane.addView(disclosure);

        return pane;
    }

    private LinearLayout buildCurrencyOptionCard(final PaymentOption opt, boolean checked) {
        LinearLayout row = new LinearLayout(activity);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setMinimumHeight(Material3Theme.dp(activity, isCompactHeight ? 44 : 48));
        int padH = Material3Theme.dp(activity, isCompactHeight ? 10 : 12);
        int padV = Material3Theme.dp(activity, isCompactHeight ? 5 : 7);
        row.setPadding(padH, padV, padH, padV);
        row.setClickable(true);
        row.setFocusable(true);

        int strokePx = Math.max(1, Material3Theme.dp(activity, 1.5f));
        row.setBackground(Material3Theme.rippleRounded(
                checked ? theme.accentTint : theme.bgPanel,
                checked ? theme.accent : theme.outlineSubtle,
                strokePx,
                Material3Theme.dpF(activity, 14),
                theme.surfaceRipple));

        ImageView radio = new ImageView(activity);
        radio.setImageDrawable(Material3Theme.radioIndicator(
                activity, checked, theme.accent, theme.outline));
        LinearLayout.LayoutParams rlp = new LinearLayout.LayoutParams(
                Material3Theme.dp(activity, 20), Material3Theme.dp(activity, 20));
        rlp.rightMargin = Material3Theme.dp(activity, 10);
        row.addView(radio, rlp);

        LinearLayout metaCol = new LinearLayout(activity);
        metaCol.setOrientation(LinearLayout.VERTICAL);
        metaCol.setLayoutParams(new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView label = new TextView(activity);
        label.setText(opt.label);
        label.setTextColor(theme.ink);
        label.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        label.setTypeface(Typeface.DEFAULT_BOLD);
        metaCol.addView(label);

        TextView balView = new TextView(activity);
        balView.setText("Current balance: " + formatNum(balanceFor(opt.currency)));
        balView.setTextColor(checked ? theme.onAccentTint : theme.inkMuted);
        balView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.2f);
        metaCol.addView(balView);

        row.addView(metaCol);

        TextView costView = new TextView(activity);
        costView.setText(formatNum(opt.amount));
        costView.setTextColor(theme.ink);
        costView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        costView.setTypeface(Typeface.DEFAULT_BOLD);
        costView.setPadding(Material3Theme.dp(activity, 8), 0, 0, 0);
        row.addView(costView);

        row.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                if (!submitting && !opt.id.equals(selectedPaymentId)) {
                    selectedPaymentId = opt.id;
                    rpcErrorTitle = null;
                    rpcErrorDetail = null;
                    renderCheckoutView();
                }
            }
        });
        return row;
    }

    private LinearLayout buildMathRow(String labelText, String valueText) {
        LinearLayout row = new LinearLayout(activity);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        int padH = Material3Theme.dp(activity, isCompactHeight ? 10 : 12);
        int padV = Material3Theme.dp(activity, isCompactHeight ? 6 : 8);
        row.setPadding(padH, padV, padH, padV);
        row.setBackground(Material3Theme.roundedBox(
                theme.bgSurface, 0, 0, Material3Theme.dpF(activity, 10)));

        TextView left = new TextView(activity);
        left.setText(labelText);
        left.setTextColor(theme.inkSurfaceMuted);
        left.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12f);
        left.setLayoutParams(new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        row.addView(left);

        TextView right = new TextView(activity);
        right.setText(valueText);
        right.setTextColor(theme.ink);
        right.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        right.setTypeface(Typeface.DEFAULT_BOLD);
        right.setPadding(Material3Theme.dp(activity, 8), 0, 0, 0);
        row.addView(right);

        return row;
    }

    private LinearLayout buildCallout(int iconKind, int bgColor, int inkColor, String title, String detail) {
        LinearLayout box = new LinearLayout(activity);
        box.setOrientation(LinearLayout.HORIZONTAL);
        box.setGravity(Gravity.TOP);
        int padH = Material3Theme.dp(activity, 11);
        int padV = Material3Theme.dp(activity, 8);
        box.setPadding(padH, padV, padH, padV);
        box.setBackground(Material3Theme.roundedBox(
                bgColor, 0, 0, Material3Theme.dpF(activity, 12)));

        ImageView icon = new ImageView(activity);
        icon.setImageDrawable(Material3Theme.vectorIcon(activity, iconKind, inkColor, 18f));
        LinearLayout.LayoutParams ilp = new LinearLayout.LayoutParams(
                Material3Theme.dp(activity, 18), Material3Theme.dp(activity, 18));
        ilp.rightMargin = Material3Theme.dp(activity, 8);
        ilp.topMargin = Material3Theme.dp(activity, 1);
        box.addView(icon, ilp);

        LinearLayout col = new LinearLayout(activity);
        col.setOrientation(LinearLayout.VERTICAL);
        col.setLayoutParams(new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView t = new TextView(activity);
        t.setText(title);
        t.setTextColor(inkColor);
        t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        t.setTypeface(Typeface.DEFAULT_BOLD);
        col.addView(t);

        if (detail != null && !detail.isEmpty()) {
            TextView d = new TextView(activity);
            d.setText(detail);
            d.setTextColor(inkColor);
            d.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
            d.setLineSpacing(0f, 1.15f);
            d.setPadding(0, Material3Theme.dp(activity, 2), 0, 0);
            col.addView(d);
        }

        box.addView(col);
        return box;
    }

    private TextView buildSecondaryButton(String label) {
        TextView btn = new TextView(activity);
        btn.setText(label);
        btn.setTextColor(theme.ink);
        btn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12.5f);
        btn.setTypeface(Typeface.DEFAULT_BOLD);
        btn.setGravity(Gravity.CENTER);
        btn.setMinHeight(Material3Theme.dp(activity, 44));
        btn.setPadding(Material3Theme.dp(activity, 15), 0, Material3Theme.dp(activity, 15), 0);
        btn.setClickable(true);
        btn.setFocusable(true);
        btn.setBackground(Material3Theme.rippleRounded(
                theme.bgPanel, theme.outline,
                Math.max(1, Material3Theme.dp(activity, 1)),
                Material3Theme.dpF(activity, 22), theme.surfaceRipple));
        return btn;
    }

    private TextView buildPrimaryButton(String label, boolean enabled) {
        TextView btn = new TextView(activity);
        btn.setText(label);
        btn.setTextColor(enabled ? theme.onAccent : theme.inkMuted);
        btn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        btn.setTypeface(Typeface.DEFAULT_BOLD);
        btn.setGravity(Gravity.CENTER);
        btn.setMinHeight(Material3Theme.dp(activity, 44));
        btn.setPadding(Material3Theme.dp(activity, 16), 0, Material3Theme.dp(activity, 16), 0);
        btn.setClickable(enabled);
        btn.setFocusable(enabled);
        btn.setSingleLine(true);
        btn.setEllipsize(TextUtils.TruncateAt.END);
        if (enabled) {
            btn.setBackground(Material3Theme.rippleRounded(
                    theme.accent, 0, 0, Material3Theme.dpF(activity, 22), theme.accentRipple));
        } else {
            btn.setBackground(Material3Theme.roundedBox(
                    theme.bgSurfaceHigh, theme.outlineSubtle,
                    Math.max(1, Material3Theme.dp(activity, 1)),
                    Material3Theme.dpF(activity, 22)));
        }
        return btn;
    }

    private void executeSelectedPurchase() {
        final PaymentOption opt = selectedOption();
        if (submitting || opt == null) {
            return;
        }
        submitting = true;
        dialog.setCancelable(false);
        dialog.setCanceledOnTouchOutside(false);
        renderLoadingView(
                "Verifying with " + serverOrigin,
                "Confirming your balance and applying fulfillment on your private server...");

        executor.execute(new Runnable() {
            @Override
            public void run() {
                final PrivateBillingClient.HttpResult res = PrivateBillingClient.executePurchase(
                        sku, opt.currency, accountId, profileId);
                activity.runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        submitting = false;
                        if (dialog == null || !dialog.isShowing()) {
                            return;
                        }
                        dialog.setCancelable(true);
                        dialog.setCanceledOnTouchOutside(true);

                        JSONObject json = res.optJson();
                        if (!res.isOk() || json == null || !json.optBoolean("ok", false)) {
                            String code = json != null ? json.optString("code", "") : "";
                            rpcErrorTitle = "SERVER_UNREACHABLE".equals(code) || res.transportError != null
                                    ? "Server unreachable"
                                    : "Exchange declined";
                            rpcErrorDetail = res.transportError != null
                                    ? "Could not reach your private server. Nothing was deducted."
                                    : joinMsg(
                                            json != null ? json.optString("message", "Server rejected exchange.") : "HTTP " + res.statusCode,
                                            json != null ? json.optString("recovery", "") : "");
                            renderCheckoutView();
                            return;
                        }

                        JSONObject purchaseObj = json.optJSONObject("purchase_json");
                        if (purchaseObj == null) {
                            rpcErrorTitle = "Invalid receipt";
                            rpcErrorDetail = "Server returned an incomplete receipt payload.";
                            renderCheckoutView();
                            return;
                        }
                        completedPurchaseJson = purchaseObj.toString();
                        String origin = json.optString("server_origin", serverOrigin);
                        serverOrigin = origin;
                        headerOriginMeta.setText("Local server: " + serverOrigin + " | In-game currency only");

                        JSONObject receipt = json.optJSONObject("receipt");
                        renderSuccessReceiptView(receipt);
                    }
                });
            }
        });
    }

    private void renderSuccessReceiptView(JSONObject receipt) {
        bodyContainer.removeAllViews();

        String title = receipt != null ? receipt.optString("title", offerTitle) : offerTitle;
        String paidLabel = receipt != null ? receipt.optString("paid_label", "") : "";
        String receiptId = receipt != null ? receipt.optString("receipt_id", "ELK-LOCAL") : "ELK-LOCAL";
        String remaining = receipt != null ? receipt.optString("remaining_label", "") : "";
        List<String> delivs = new ArrayList<String>();
        if (receipt != null) {
            JSONArray arr = receipt.optJSONArray("deliveries");
            if (arr != null) {
                for (int i = 0; i < arr.length(); i++) {
                    String s = arr.optString(i, "");
                    if (!s.isEmpty()) {
                        delivs.add(s);
                    }
                }
            }
        }
        if (delivs.isEmpty()) {
            delivs.addAll(offerDeliveries);
        }

        // Full-width green confirmation banner (matching the verified 640x360 receipt layout)
        LinearLayout banner = buildCallout(
                Material3Theme.ICON_CHECK,
                theme.successBg,
                theme.successInk,
                title + " activated",
                "Paid " + paidLabel + " on " + serverOrigin + ". Confirmed by private server.");
        LinearLayout.LayoutParams blp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        blp.bottomMargin = Material3Theme.dp(activity, 10);
        bodyContainer.addView(banner, blp);

        LinearLayout split = new LinearLayout(activity);
        split.setOrientation(isTwoPane ? LinearLayout.HORIZONTAL : LinearLayout.VERTICAL);

        // Left: Delivered to account card
        LinearLayout leftCard = new LinearLayout(activity);
        leftCard.setOrientation(LinearLayout.VERTICAL);
        int padH = Material3Theme.dp(activity, isCompactHeight ? 12 : 14);
        int padV = Material3Theme.dp(activity, isCompactHeight ? 10 : 12);
        leftCard.setPadding(padH, padV, padH, padV);
        leftCard.setBackground(Material3Theme.roundedBox(
                theme.bgSurface, 0, 0, Material3Theme.dpF(activity, 16)));

        TextView delivHead = new TextView(activity);
        delivHead.setText("Delivered to account");
        delivHead.setTextColor(theme.inkSurfaceMuted);
        delivHead.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11.5f);
        delivHead.setTypeface(Typeface.DEFAULT_BOLD);
        LinearLayout.LayoutParams dhlp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        dhlp.bottomMargin = Material3Theme.dp(activity, 6);
        leftCard.addView(delivHead, dhlp);

        for (String line : delivs) {
            TextView bullet = new TextView(activity);
            bullet.setText("\u2022  " + line);
            bullet.setTextColor(theme.ink);
            bullet.setTextSize(TypedValue.COMPLEX_UNIT_SP, isCompactHeight ? 12f : 12.5f);
            bullet.setLineSpacing(0f, 1.15f);
            LinearLayout.LayoutParams ilp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            ilp.bottomMargin = Material3Theme.dp(activity, 4);
            leftCard.addView(bullet, ilp);
        }

        if (isTwoPane) {
            LinearLayout.LayoutParams llp = new LinearLayout.LayoutParams(
                    0, ViewGroup.LayoutParams.MATCH_PARENT, 0.96f);
            llp.rightMargin = Material3Theme.dp(activity, 14);
            split.addView(leftCard, llp);
        } else {
            LinearLayout.LayoutParams llp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            llp.bottomMargin = Material3Theme.dp(activity, 10);
            split.addView(leftCard, llp);
        }

        // Right: Receipt ID + Remaining Balance + Return to game CTA
        LinearLayout rightPane = new LinearLayout(activity);
        rightPane.setOrientation(LinearLayout.VERTICAL);

        LinearLayout idRow = buildMathRow("Server Receipt ID", receiptId);
        LinearLayout.LayoutParams r1 = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        r1.bottomMargin = Material3Theme.dp(activity, 8);
        rightPane.addView(idRow, r1);

        LinearLayout remRow = buildMathRow("Remaining Balance", remaining);
        LinearLayout.LayoutParams r2 = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        r2.bottomMargin = Material3Theme.dp(activity, 10);
        rightPane.addView(remRow, r2);

        if (isTwoPane) {
            rightPane.addView(new View(activity), new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));
        }

        TextView doneBtn = buildPrimaryButton("Return to game", true);
        doneBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                safeDismiss();
            }
        });
        rightPane.addView(doneBtn, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, Material3Theme.dp(activity, 44)));

        if (isTwoPane) {
            split.addView(rightPane, new LinearLayout.LayoutParams(
                    0, ViewGroup.LayoutParams.MATCH_PARENT, 1.08f));
        } else {
            split.addView(rightPane, new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        }

        bodyContainer.addView(split, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        clampDialogHeight();
    }

    private void clampDialogHeight() {
        if (dialog == null || dialog.getWindow() == null) {
            return;
        }
        final View decor = dialog.getWindow().getDecorView();
        decor.post(new Runnable() {
            @Override
            public void run() {
                if (dialog == null || !dialog.isShowing() || dialog.getWindow() == null) {
                    return;
                }
                int h = decor.getHeight();
                if (h > dialogMaxHeightPx) {
                    WindowManager.LayoutParams lp = dialog.getWindow().getAttributes();
                    lp.height = dialogMaxHeightPx;
                    dialog.getWindow().setAttributes(lp);
                }
            }
        });
    }

    private PaymentOption selectedOption() {
        for (PaymentOption o : paymentOptions) {
            if (o.id.equals(selectedPaymentId)) {
                return o;
            }
        }
        return paymentOptions.isEmpty() ? null : paymentOptions.get(0);
    }

    private PaymentOption findAffordableAlternative(String excludeId) {
        for (PaymentOption o : paymentOptions) {
            if (!o.id.equals(excludeId) && balanceFor(o.currency) >= o.amount) {
                return o;
            }
        }
        return null;
    }

    private int balanceFor(String currency) {
        if ("member_coins".equals(currency)) {
            return walletMemberCoins;
        }
        return walletGold;
    }

    private static String formatNum(int n) {
        return NumberFormat.getIntegerInstance(Locale.US).format(n);
    }

    private static String joinMsg(String a, String b) {
        String ca = a == null ? "" : a.trim();
        String cb = b == null ? "" : b.trim();
        if (ca.isEmpty()) {
            return cb;
        }
        if (cb.isEmpty()) {
            return ca;
        }
        return ca + " " + cb;
    }

    private void safeDismiss() {
        if (dialog != null && dialog.isShowing()) {
            try {
                dialog.dismiss();
            } catch (Exception ignored) {
            }
        }
        finishOnDismiss();
    }

    private void finishOnDismiss() {
        if (callbackDelivered) {
            return;
        }
        callbackDelivered = true;
        if (completedPurchaseJson != null) {
            callback.onPurchaseSucceeded(completedPurchaseJson);
        } else {
            callback.onPurchaseCanceled();
        }
    }
}
