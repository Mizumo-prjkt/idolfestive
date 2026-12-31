use anyhow::{Context, Result, bail};
use chrono::Utc;
use idolfestive_core::enums::*;
use idolfestive_core::{
    RsaKeys, RuntimeConfig, SubscriptionMode, constant_time_eq, format_commas,
    generate_random_token_hex, hmac_sha256_hex, subscription_tier_name,
};
use idolfestive_gamedata::LocaleContext;
use idolfestive_protocol::Content;
use idolfestive_userdata::{ALL_STARS_PASS_MASTER_ID, BillingReceiptRecord, UserDataStore};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::account::{default_billing_state_info_json, default_pickup_info_json};
use crate::content::grant_content;

pub const PACKAGE_NAME_GL: &str = "com.klab.lovelive.allstars.global";
pub const ALL_STARS_PASS_TICKET_ID: i32 = 9034;

pub const SKU_ALL_STARS_PASS_30D: &str = "idolfestive_pass_30d";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrivatePaymentOption {
    pub id: String,
    pub currency: String,
    pub label: String,
    pub amount: i32,
}

#[derive(Debug, Clone)]
pub struct PrivateOfferGrant {
    pub content_type: i32,
    pub content_id: i32,
    pub amount: i32,
    pub is_paid_sns_coin: bool,
}

#[derive(Debug, Clone)]
pub struct PrivateBillingOffer {
    pub sku: String,
    pub item_type: &'static str,
    pub shop_product_master_id: i32,
    pub billing_product_type: i32,
    pub category: &'static str,
    pub title: String,
    pub description: String,
    pub deliveries: Vec<String>,
    pub term_note: String,
    pub payment_options: Vec<PrivatePaymentOption>,
    pub grants: Vec<PrivateOfferGrant>,
    pub is_subscription: bool,
}

impl PrivateBillingOffer {
    pub fn primary_formatted_price(&self) -> String {
        if let Some(opt) = self.payment_options.first() {
            format!("{} {}", format_commas(opt.amount), opt.label)
        } else {
            "In-Game Exchange".to_string()
        }
    }

    pub fn to_shop_billing_product_json(&self) -> Value {
        let mut obj = serde_json::Map::new();
        obj.insert(
            "shop_product_master_id".into(),
            json!(self.shop_product_master_id),
        );
        obj.insert(
            "billing_product_type".into(),
            json!(self.billing_product_type),
        );
        obj.insert("price".into(), json!(0));

        let contents: Vec<Value> = self
            .grants
            .iter()
            .map(|g| {
                json!({
                    "amount": g.amount,
                    "content_type": g.content_type,
                    "content_master_id": g.content_id,
                    "is_paid_content": g.is_paid_sns_coin,
                })
            })
            .collect();
        obj.insert("shop_billing_product_content".into(), json!(contents));
        obj.insert(
            "shop_billing_platform_product".into(),
            json!({
                "platform_product_id": self.sku,
            }),
        );
        if self.is_subscription {
            obj.insert(
                "subscription".into(),
                json!({
                    "subscription_master_id": ALL_STARS_PASS_MASTER_ID,
                    "is_trial": false,
                }),
            );
        }
        Value::Object(obj)
    }

    pub fn to_sku_details_json(&self) -> Value {
        json!({
            "productId": self.sku,
            "type": self.item_type,
            "price": self.primary_formatted_price(),
            "price_amount_micros": 0i64,
            "price_currency_code": "GLD",
            "title": self.title,
            "description": self.description,
        })
    }
}

/// Builds the server-authoritative Private Exchange catalog (All Stars Pass, Special Deals Packs,
/// and Star Gem bundles). Every offer uses strictly in-game currency (Gold or Member Coins)
/// and verified `m_billing_product_asset` IDs with confirmed local textures.
pub fn build_private_billing_catalog(cfg: &RuntimeConfig) -> Vec<PrivateBillingOffer> {
    let pass_gold = cfg.subscription_gold_price.max(1);
    let pass_coins = cfg.subscription_coin_price.max(1);

    vec![
        // 1. All Stars Pass (Subscription, product_type = 3, master_id = 13001)
        PrivateBillingOffer {
            sku: SKU_ALL_STARS_PASS_30D.to_string(),
            item_type: "subs",
            shop_product_master_id: ALL_STARS_PASS_MASTER_ID,
            billing_product_type: BILLING_PRODUCT_TYPE_SUBSCRIPTION,
            category: "Membership Pass",
            title: "All Stars Pass (30 Days)".to_string(),
            description: "30 days of All Stars Pass membership using in-game Gold or Member Coins."
                .to_string(),
            deliveries: vec![
                "30 days active All Stars Pass (+50 daily Member Coins on login)".to_string(),
                "Official Veteran Bonus items sent to Present Box".to_string(),
                "1x All Stars Pass Scouting Ticket (#9034)".to_string(),
            ],
            term_note: "Expires in 30 days. Does not auto-renew or charge real money.".to_string(),
            payment_options: vec![
                PrivatePaymentOption {
                    id: "gold".to_string(),
                    currency: "gold".to_string(),
                    label: "Gold".to_string(),
                    amount: pass_gold,
                },
                PrivatePaymentOption {
                    id: "member_coins".to_string(),
                    currency: "member_coins".to_string(),
                    label: "Member Coins".to_string(),
                    amount: pass_coins,
                },
            ],
            grants: vec![],
            is_subscription: true,
        },
        // 2. Special Deals Packs (product_type = 2, verified in m_billing_product_asset & asset_a_en.db)
        PrivateBillingOffer {
            sku: "idolfestive_pack_10003".to_string(),
            item_type: "inapp",
            shop_product_master_id: 10003,
            billing_product_type: BILLING_PRODUCT_TYPE_PACK,
            category: "Special Deal Pack",
            title: "UR Guaranteed! All Stars Set".to_string(),
            description: "Premium UR Scout Ticket + 1 SR+ Scout 10 Ticket.".to_string(),
            deliveries: vec![
                "1x Premium UR Scouting Ticket (#9003)".to_string(),
                "1x Premium 1 SR+ Scout 10 Ticket (#9001)".to_string(),
            ],
            term_note: "One-time in-game currency exchange. Delivered immediately.".to_string(),
            payment_options: vec![
                PrivatePaymentOption {
                    id: "gold".to_string(),
                    currency: "gold".to_string(),
                    label: "Gold".to_string(),
                    amount: 5_000_000,
                },
                PrivatePaymentOption {
                    id: "member_coins".to_string(),
                    currency: "member_coins".to_string(),
                    label: "Member Coins".to_string(),
                    amount: 250,
                },
            ],
            grants: vec![
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_GACHA_TICKET,
                    content_id: 9003,
                    amount: 1,
                    is_paid_sns_coin: false,
                },
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_GACHA_TICKET,
                    content_id: 9001,
                    amount: 1,
                    is_paid_sns_coin: false,
                },
            ],
            is_subscription: false,
        },
        PrivateBillingOffer {
            sku: "idolfestive_pack_10001".to_string(),
            item_type: "inapp",
            shop_product_master_id: 10001,
            billing_product_type: BILLING_PRODUCT_TYPE_PACK,
            category: "Special Deal Pack",
            title: "UR Guaranteed! u's Special Set".to_string(),
            description: "Premium u's UR Scout Ticket + u's 1 SR+ Scout 10 Ticket.".to_string(),
            deliveries: vec![
                "1x Premium u's UR Scouting Ticket (#9006)".to_string(),
                "1x Premium u's 1 SR+ Scout 10 Ticket (#9005)".to_string(),
            ],
            term_note: "One-time in-game currency exchange. Delivered immediately.".to_string(),
            payment_options: vec![
                PrivatePaymentOption {
                    id: "gold".to_string(),
                    currency: "gold".to_string(),
                    label: "Gold".to_string(),
                    amount: 5_000_000,
                },
                PrivatePaymentOption {
                    id: "member_coins".to_string(),
                    currency: "member_coins".to_string(),
                    label: "Member Coins".to_string(),
                    amount: 250,
                },
            ],
            grants: vec![
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_GACHA_TICKET,
                    content_id: 9006,
                    amount: 1,
                    is_paid_sns_coin: false,
                },
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_GACHA_TICKET,
                    content_id: 9005,
                    amount: 1,
                    is_paid_sns_coin: false,
                },
            ],
            is_subscription: false,
        },
        PrivateBillingOffer {
            sku: "idolfestive_pack_10002".to_string(),
            item_type: "inapp",
            shop_product_master_id: 10002,
            billing_product_type: BILLING_PRODUCT_TYPE_PACK,
            category: "Special Deal Pack",
            title: "UR Guaranteed! Aqours Special Set".to_string(),
            description: "Premium Aqours UR Scout Ticket + Aqours 1 SR+ Scout 10 Ticket.".to_string(),
            deliveries: vec![
                "1x Premium Aqours UR Scouting Ticket (#9009)".to_string(),
                "1x Premium Aqours 1 SR+ Scout 10 Ticket (#9008)".to_string(),
            ],
            term_note: "One-time in-game currency exchange. Delivered immediately.".to_string(),
            payment_options: vec![
                PrivatePaymentOption {
                    id: "gold".to_string(),
                    currency: "gold".to_string(),
                    label: "Gold".to_string(),
                    amount: 5_000_000,
                },
                PrivatePaymentOption {
                    id: "member_coins".to_string(),
                    currency: "member_coins".to_string(),
                    label: "Member Coins".to_string(),
                    amount: 250,
                },
            ],
            grants: vec![
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_GACHA_TICKET,
                    content_id: 9009,
                    amount: 1,
                    is_paid_sns_coin: false,
                },
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_GACHA_TICKET,
                    content_id: 9008,
                    amount: 1,
                    is_paid_sns_coin: false,
                },
            ],
            is_subscription: false,
        },
        PrivateBillingOffer {
            sku: "idolfestive_pack_10010".to_string(),
            item_type: "inapp",
            shop_product_master_id: 10010,
            billing_product_type: BILLING_PRODUCT_TYPE_PACK,
            category: "Special Deal Pack",
            title: "Idolization Set".to_string(),
            description: "120 Star Gems (Paid) + 25x School Idol Badges.".to_string(),
            deliveries: vec![
                "120x Star Gems (Paid)".to_string(),
                "25x School Idol Badges (#1700)".to_string(),
            ],
            term_note: "One-time in-game currency exchange. Delivered immediately.".to_string(),
            payment_options: vec![
                PrivatePaymentOption {
                    id: "gold".to_string(),
                    currency: "gold".to_string(),
                    label: "Gold".to_string(),
                    amount: 2_000_000,
                },
                PrivatePaymentOption {
                    id: "member_coins".to_string(),
                    currency: "member_coins".to_string(),
                    label: "Member Coins".to_string(),
                    amount: 100,
                },
            ],
            grants: vec![
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_SNS_COIN,
                    content_id: 0,
                    amount: 120,
                    is_paid_sns_coin: true,
                },
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_TRAINING_MATERIAL,
                    content_id: 1700,
                    amount: 25,
                    is_paid_sns_coin: false,
                },
            ],
            is_subscription: false,
        },
        PrivateBillingOffer {
            sku: "idolfestive_pack_10015".to_string(),
            item_type: "inapp",
            shop_product_master_id: 10015,
            billing_product_type: BILLING_PRODUCT_TYPE_PACK,
            category: "Special Deal Pack",
            title: "Practice Set A".to_string(),
            description: "120 Star Gems (Paid), 1-star Macarons of every color, and Badges."
                .to_string(),
            deliveries: vec![
                "120x Star Gems (Paid)".to_string(),
                "60x 1-Star Macarons (all 6 colors)".to_string(),
                "15x School Idol Badges (#1700)".to_string(),
            ],
            term_note: "One-time in-game currency exchange. Delivered immediately.".to_string(),
            payment_options: vec![
                PrivatePaymentOption {
                    id: "gold".to_string(),
                    currency: "gold".to_string(),
                    label: "Gold".to_string(),
                    amount: 1_500_000,
                },
                PrivatePaymentOption {
                    id: "member_coins".to_string(),
                    currency: "member_coins".to_string(),
                    label: "Member Coins".to_string(),
                    amount: 75,
                },
            ],
            grants: vec![
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_SNS_COIN,
                    content_id: 0,
                    amount: 120,
                    is_paid_sns_coin: true,
                },
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_TRAINING_MATERIAL,
                    content_id: 1900,
                    amount: 60,
                    is_paid_sns_coin: false,
                },
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_TRAINING_MATERIAL,
                    content_id: 1910,
                    amount: 60,
                    is_paid_sns_coin: false,
                },
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_TRAINING_MATERIAL,
                    content_id: 1920,
                    amount: 60,
                    is_paid_sns_coin: false,
                },
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_TRAINING_MATERIAL,
                    content_id: 1930,
                    amount: 60,
                    is_paid_sns_coin: false,
                },
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_TRAINING_MATERIAL,
                    content_id: 1940,
                    amount: 60,
                    is_paid_sns_coin: false,
                },
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_TRAINING_MATERIAL,
                    content_id: 1950,
                    amount: 60,
                    is_paid_sns_coin: false,
                },
                PrivateOfferGrant {
                    content_type: CONTENT_TYPE_TRAINING_MATERIAL,
                    content_id: 1700,
                    amount: 15,
                    is_paid_sns_coin: false,
                },
            ],
            is_subscription: false,
        },
        // 3. Purchase Star Gems bundles (product_type = 1, verified IDs 1..7 in m_billing_product_asset)
        make_gem_bundle(1, 10, 100_000, 10),
        make_gem_bundle(2, 60, 500_000, 40),
        make_gem_bundle(3, 120, 1_000_000, 75),
        make_gem_bundle(4, 300, 2_500_000, 180),
        make_gem_bundle(5, 600, 5_000_000, 340),
        make_gem_bundle(6, 800, 6_500_000, 440),
        make_gem_bundle(7, 1750, 12_000_000, 800),
    ]
}

fn make_gem_bundle(
    master_id: i32,
    gem_amount: i32,
    gold_cost: i32,
    coin_cost: i32,
) -> PrivateBillingOffer {
    PrivateBillingOffer {
        sku: format!("idolfestive_gems_{}", master_id),
        item_type: "inapp",
        shop_product_master_id: master_id,
        billing_product_type: BILLING_PRODUCT_TYPE_NORMAL,
        category: "Star Gems",
        title: format!("{} Star Gems (Paid)", format_commas(gem_amount)),
        description: format!(
            "Exchange in-game Gold or Member Coins for {} Star Gems (Paid).",
            format_commas(gem_amount)
        ),
        deliveries: vec![
            format!("{}x Star Gems (Paid) added to balance", format_commas(gem_amount)),
            "Usable on standard and Paid-Gem-only Scouting banners".to_string(),
        ],
        term_note: "One-time in-game currency exchange. No real money is used.".to_string(),
        payment_options: vec![
            PrivatePaymentOption {
                id: "gold".to_string(),
                currency: "gold".to_string(),
                label: "Gold".to_string(),
                amount: gold_cost,
            },
            PrivatePaymentOption {
                id: "member_coins".to_string(),
                currency: "member_coins".to_string(),
                label: "Member Coins".to_string(),
                amount: coin_cost,
            },
        ],
        grants: vec![PrivateOfferGrant {
            content_type: CONTENT_TYPE_SNS_COIN,
            content_id: 0,
            amount: gem_amount,
            is_paid_sns_coin: true,
        }],
        is_subscription: false,
    }
}

pub fn find_offer_by_sku(cfg: &RuntimeConfig, sku: &str) -> Option<PrivateBillingOffer> {
    build_private_billing_catalog(cfg)
        .into_iter()
        .find(|o| o.sku == sku)
}

/// `/shop/fetchShopSubscription` -> `FetchShopSubscriptionResponse`
pub fn handle_fetch_shop_subscription(cfg: &RuntimeConfig) -> Value {
    let products: Vec<Value> = build_private_billing_catalog(cfg)
        .into_iter()
        .filter(|o| o.billing_product_type == BILLING_PRODUCT_TYPE_SUBSCRIPTION)
        .map(|o| o.to_shop_billing_product_json())
        .collect();
    json!({
        "product_list": products,
        "billing_state_info": default_billing_state_info_json()
    })
}

/// `/shop/fetchShopPack` -> `FetchShopPackResponse`
pub fn handle_fetch_shop_pack(cfg: &RuntimeConfig) -> Value {
    let products: Vec<Value> = build_private_billing_catalog(cfg)
        .into_iter()
        .filter(|o| o.billing_product_type == BILLING_PRODUCT_TYPE_PACK)
        .map(|o| o.to_shop_billing_product_json())
        .collect();
    json!({
        "product_list": products,
        "billing_state_info": default_billing_state_info_json(),
        "in_period_gift_box": []
    })
}

/// `/shop/fetchShopSnsCoin` -> `FetchShopSnsCoinResponse`
pub fn handle_fetch_shop_sns_coin(cfg: &RuntimeConfig) -> Value {
    let products: Vec<Value> = build_private_billing_catalog(cfg)
        .into_iter()
        .filter(|o| o.billing_product_type == BILLING_PRODUCT_TYPE_NORMAL)
        .map(|o| o.to_shop_billing_product_json())
        .collect();
    json!({
        "product_list": products,
        "billing_state_info": default_billing_state_info_json(),
        "bootstrap_pickup_info": default_pickup_info_json()
    })
}

/// `/billing/saveUserBirth` -> `SaveUserBirthResponse`
pub fn handle_save_user_birth() -> Value {
    json!({
        "billing_state_info": default_billing_state_info_json()
    })
}

/// `/billing/saveOperationLog` -> `SaveOperationLogResponse` (empty JSON object `{}`).
/// SIFAS sends this before and after billing operations; missing it triggers a 404 return-to-title error.
pub fn handle_save_operation_log(user_id: i32, raw_payload: &str) -> Value {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let product_type = req.get("product_type").and_then(Value::as_i64).unwrap_or(0);
    let product_id = req.get("product_id").and_then(Value::as_i64).unwrap_or(0);
    let status = req.get("status").and_then(Value::as_i64).unwrap_or(0);
    let message = req.get("message").and_then(Value::as_str).unwrap_or("");
    tracing::info!(
        user_id,
        product_type,
        product_id,
        status,
        message,
        "Billing operation log"
    );
    json!({})
}

/// `/billing/prePurchase` -> validates that the requested SKU is offered by the server.
pub fn handle_pre_purchase(cfg: &RuntimeConfig, raw_payload: &str) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let sku = req
        .get("platform_product_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if !sku.is_empty() && find_offer_by_sku(cfg, sku).is_none() {
        bail!("unknown private billing SKU '{}'", sku);
    }
    Ok(json!({}))
}

/// `/billing/googlePurchase` -> verifies the server-signed Private Exchange receipt produced by
/// `/api/client-billing/execute` and returns the fresh `user_model` + `billing_state_info`.
pub fn handle_google_purchase(
    store: &UserDataStore,
    rsa: &RsaKeys,
    user_id: i32,
    raw_payload: &str,
) -> Result<Value> {
    let req: Value = serde_json::from_str(raw_payload).unwrap_or_default();
    let signed_data = req
        .get("signed_data")
        .and_then(Value::as_str)
        .unwrap_or("");
    let signature = req
        .get("signature")
        .and_then(Value::as_str)
        .unwrap_or("");
    let platform_product_id = req
        .get("platform_product_id")
        .and_then(Value::as_str)
        .unwrap_or("");

    if signed_data.is_empty() || signature.is_empty() {
        bail!("missing signed_data or signature in /billing/googlePurchase");
    }

    let hmac_key = rsa.derive_billing_hmac_key();
    let expected_sig = hmac_sha256_hex(signed_data.as_bytes(), &hmac_key);
    if !constant_time_eq(signature.as_bytes(), expected_sig.as_bytes()) {
        bail!("invalid Private Exchange receipt signature");
    }

    let receipt_json: Value =
        serde_json::from_str(signed_data).context("malformed signed_data JSON")?;
    let order_id = receipt_json
        .get("orderId")
        .and_then(Value::as_str)
        .context("signed_data missing orderId")?;
    let receipt_sku = receipt_json
        .get("productId")
        .and_then(Value::as_str)
        .unwrap_or("");

    if !platform_product_id.is_empty() && receipt_sku != platform_product_id {
        bail!(
            "receipt SKU mismatch ('{}' != '{}')",
            receipt_sku,
            platform_product_id
        );
    }

    let stored = store
        .get_billing_receipt_by_order(order_id)?
        .with_context(|| format!("unknown billing order '{}'", order_id))?;
    if stored.user_id != user_id {
        bail!("receipt order '{}' belongs to another user", order_id);
    }
    if !stored.fulfilled {
        bail!("receipt order '{}' was not fulfilled", order_id);
    }

    // Acknowledge the verified receipt server-side (matching Google Play Billing's server-side
    // subscription acknowledgment flow; SIFAS does not call client-side UnityBridge.acknowledge
    // for `subs`, so leaving `acknowledged = 0` caused repeated "Processing purchase has been
    // cleared." popups on every Home/Shop resume).
    store.mark_billing_receipt_finalized(user_id, &stored.purchase_token, true, false)?;

    let (model, _) = store
        .load_user_model(user_id)?
        .context("user not found")?;

    Ok(json!({
        "user_model": model,
        "billing_state_info": default_billing_state_info_json()
    }))
}

/// `/billing/restoreGoogleSubscription` -> `RestoreGoogleSubscriptionResponse`
pub fn handle_restore_google_subscription(
    store: &UserDataStore,
    user_id: i32,
) -> Result<Value> {
    let (model, _) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    Ok(json!({
        "user_model": model,
        "billing_state_info": default_billing_state_info_json()
    }))
}

/// `/billing/purchaseSubscriptionTrial` -> `PurchaseSubscriptionTrialResponse`
pub fn handle_purchase_subscription_trial(
    store: &UserDataStore,
    user_id: i32,
) -> Result<Value> {
    let (model, _) = store
        .load_user_model(user_id)?
        .context("user not found")?;
    Ok(json!({
        "user_model": model,
        "billing_state_info": default_billing_state_info_json()
    }))
}

/// `/billing/fetchBillingHistory` -> `BillingHistoryResponse` backed by `u_billing_receipts`.
pub fn handle_fetch_billing_history_for_user(
    store: &UserDataStore,
    user_id: i32,
) -> Result<Value> {
    let receipts = store.list_user_billing_receipts(user_id, 50)?;
    let deposits: Vec<Value> = receipts
        .into_iter()
        .map(|r| {
            json!({
                "shop_product_id": r.shop_product_master_id,
                "billing_product_type": r.billing_product_type,
                "price": 0,
                "executed_at": r.created_at
            })
        })
        .collect();
    Ok(json!({
        "billing_balance_history_list": [],
        "billing_deposit_history_list": deposits,
        "billing_consume_history_list": []
    }))
}

/// Builds the exact `{"Skus": [...]}` payload expected by `BillingListener.queryInventorySucceeded`.
pub fn build_inventory_json(
    cfg: &RuntimeConfig,
    inapp_skus: &[String],
    subs_skus: &[String],
) -> Value {
    let catalog = build_private_billing_catalog(cfg);
    let mut skus = Vec::new();
    let filter_empty = inapp_skus.is_empty() && subs_skus.is_empty();
    for offer in &catalog {
        let matched = filter_empty
            || (offer.item_type == "inapp" && inapp_skus.iter().any(|s| s == &offer.sku))
            || (offer.item_type == "subs" && subs_skus.iter().any(|s| s == &offer.sku));
        if matched {
            skus.push(offer.to_sku_details_json());
        }
    }
    json!({ "Skus": skus })
}

/// Builds the live checkout offer + player wallet payload rendered by our native Android Material 3
/// two-pane overlay dialog (`PrivateExchangeDialog`).
pub fn build_offer_overlay_json(
    store: &UserDataStore,
    cfg: &RuntimeConfig,
    user_id: i32,
    sku: &str,
    server_origin: &str,
) -> Result<Value> {
    let offer = find_offer_by_sku(cfg, sku)
        .with_context(|| format!("Unknown private shop SKU '{}'", sku))?;
    let (model, _) = store
        .load_user_model(user_id)?
        .context("user account not found")?;

    let st = &model.user_status;
    let total_gems = st
        .free_sns_coin
        .saturating_add(st.google_sns_coin)
        .saturating_add(st.apple_sns_coin);
    let active_sub = model
        .user_subscription_status_by_id
        .get(&ALL_STARS_PASS_MASTER_ID);
    let now = Utc::now().timestamp();
    let pass_active = active_sub.is_some_and(|s| s.expire_date > now);
    let pass_months = active_sub.map(|s| s.continue_count).unwrap_or(0);

    Ok(json!({
        "ok": true,
        "server_origin": server_origin,
        "wallet": {
            "user_id": user_id,
            "player_name": st.name.dot_under_text,
            "gold": st.game_money,
            "member_coins": st.subscription_coin,
            "star_gems": total_gems,
            "pass_active": pass_active,
            "pass_months": pass_months,
            "pass_tier": subscription_tier_name(pass_months),
        },
        "offer": {
            "sku": offer.sku,
            "item_type": offer.item_type,
            "category": offer.category,
            "title": offer.title,
            "description": offer.description,
            "deliveries": offer.deliveries,
            "term_note": offer.term_note,
            "payment_options": offer.payment_options,
        }
    }))
}

#[derive(Debug, Clone, Serialize)]
pub struct ExecutedExchangeOutcome {
    pub receipt_id: String,
    pub title: String,
    pub paid_label: String,
    pub remaining_label: String,
    pub deliveries: Vec<String>,
    pub purchase_json: Value,
    pub purchase_token: String,
}

#[derive(Debug, Clone)]
pub enum ExecuteExchangeError {
    NotFound(String),
    InsufficientBalance {
        currency_label: String,
        shortfall: i32,
        balance: i32,
        required: i32,
    },
    Internal(String),
}

/// Atomically verifies the player's live in-game balance, deducts the chosen currency
/// (`gold` or `member_coins`), fulfills the offer (All Stars Pass + Veteran Bonuses + Ticket #9034,
/// Special Deal Pack items, or Paid Star Gems), signs the receipt with the server's derived HMAC
/// key, and persists it in `u_billing_receipts`.
#[allow(clippy::too_many_arguments)]
pub fn execute_private_exchange_purchase(
    store: &UserDataStore,
    locale: &LocaleContext,
    cfg: &RuntimeConfig,
    rsa: &RsaKeys,
    user_id: i32,
    sku: &str,
    payment_currency: &str,
    account_id: Option<&str>,
    profile_id: Option<&str>,
) -> std::result::Result<ExecutedExchangeOutcome, ExecuteExchangeError> {
    let Some(offer) = find_offer_by_sku(cfg, sku) else {
        return Err(ExecuteExchangeError::NotFound(format!(
            "Offer '{}' is not enabled on this private server.",
            sku
        )));
    };

    let Some(opt) = offer
        .payment_options
        .iter()
        .find(|o| o.id == payment_currency || o.currency == payment_currency)
    else {
        return Err(ExecuteExchangeError::NotFound(format!(
            "Currency '{}' is not accepted for '{}'.",
            payment_currency, offer.title
        )));
    };

    let (mut model, panels) = store
        .load_user_model(user_id)
        .map_err(|e| ExecuteExchangeError::Internal(e.to_string()))?
        .ok_or_else(|| ExecuteExchangeError::NotFound(format!("User #{} not found.", user_id)))?;

    let remaining_after: i32;
    match opt.currency.as_str() {
        "gold" => {
            let bal = model.user_status.game_money;
            if bal < opt.amount {
                return Err(ExecuteExchangeError::InsufficientBalance {
                    currency_label: opt.label.clone(),
                    shortfall: opt.amount - bal,
                    balance: bal,
                    required: opt.amount,
                });
            }
            model.user_status.game_money = bal - opt.amount;
            remaining_after = model.user_status.game_money;
        }
        "member_coins" => {
            let bal = model.user_status.subscription_coin;
            if bal < opt.amount {
                return Err(ExecuteExchangeError::InsufficientBalance {
                    currency_label: opt.label.clone(),
                    shortfall: opt.amount - bal,
                    balance: bal,
                    required: opt.amount,
                });
            }
            model.user_status.subscription_coin = bal - opt.amount;
            remaining_after = model.user_status.subscription_coin;
        }
        other => {
            return Err(ExecuteExchangeError::NotFound(format!(
                "Unsupported payment currency '{}'.",
                other
            )));
        }
    }

    let mut actual_deliveries = offer.deliveries.clone();
    if offer.is_subscription {
        grant_content(
            store,
            locale,
            user_id,
            &mut model,
            Content {
                content_type: CONTENT_TYPE_GACHA_TICKET,
                content_id: ALL_STARS_PASS_TICKET_ID,
                content_amount: 1,
            },
        )
        .map_err(|e| ExecuteExchangeError::Internal(e.to_string()))?;

        let is_auto = cfg.subscription_mode == SubscriptionMode::FreeAuto;
        let summary = store
            .extend_user_subscription_in_model(locale, user_id, &mut model, 1, is_auto, true)
            .map_err(|e| ExecuteExchangeError::Internal(e.to_string()))?;
        actual_deliveries = vec![
            format!(
                "All Stars Pass active ({} tier, {} month{})",
                summary.tier_name,
                summary.continue_count,
                if summary.continue_count == 1 { "" } else { "s" }
            ),
            if summary.veteran_bonuses_sent > 0 {
                format!(
                    "{} Official Veteran Bonus item(s) sent to Present Box",
                    summary.veteran_bonuses_sent
                )
            } else {
                "Official Veteran Bonus status updated".to_string()
            },
            "1x All Stars Pass Scouting Ticket (#9034)".to_string(),
        ];
    } else {
        for g in &offer.grants {
            if g.content_type == CONTENT_TYPE_SNS_COIN && g.is_paid_sns_coin {
                model.user_status.google_sns_coin = model
                    .user_status
                    .google_sns_coin
                    .saturating_add(g.amount);
            } else {
                grant_content(
                    store,
                    locale,
                    user_id,
                    &mut model,
                    Content {
                        content_type: g.content_type,
                        content_id: g.content_id,
                        content_amount: g.amount,
                    },
                )
                .map_err(|e| ExecuteExchangeError::Internal(e.to_string()))?;
            }
        }
    }

    store
        .save_user_model(user_id, &model, &panels)
        .map_err(|e| ExecuteExchangeError::Internal(e.to_string()))?;

    let order_id = store
        .next_billing_order_id()
        .map_err(|e| ExecuteExchangeError::Internal(e.to_string()))?;
    let purchase_token = format!("idolfestive_tok_{}", generate_random_token_hex(16));
    let purchase_time_ms = Utc::now().timestamp_millis();
    let created_at = Utc::now().timestamp();
    let acct = account_id.unwrap_or("").to_string();
    let prof = profile_id.unwrap_or("").to_string();

    let original_payload = json!({
        "orderId": order_id,
        "packageName": PACKAGE_NAME_GL,
        "productId": offer.sku,
        "purchaseTime": purchase_time_ms,
        "purchaseState": 0,
        "purchaseToken": purchase_token,
        "quantity": 1,
        "autoRenewing": false,
        "acknowledged": false,
        "idolfestiveUserId": user_id,
        "paymentCurrency": opt.currency,
        "paymentAmount": opt.amount,
    });
    let original_json = original_payload.to_string();
    let hmac_key = rsa.derive_billing_hmac_key();
    let signature = hmac_sha256_hex(original_json.as_bytes(), &hmac_key);

    let deliveries_json =
        serde_json::to_string(&actual_deliveries).unwrap_or_else(|_| "[]".to_string());

    let record = BillingReceiptRecord {
        order_id: order_id.clone(),
        user_id,
        sku: offer.sku.clone(),
        item_type: offer.item_type.to_string(),
        shop_product_master_id: offer.shop_product_master_id,
        billing_product_type: offer.billing_product_type,
        title: offer.title.clone(),
        payment_currency: opt.currency.clone(),
        payment_amount: opt.amount,
        remaining_balance: remaining_after,
        purchase_token: purchase_token.clone(),
        original_json: original_json.clone(),
        signature: signature.clone(),
        deliveries_json,
        purchase_time_ms,
        fulfilled: true,
        acknowledged: false,
        consumed: false,
        created_at,
    };
    store
        .insert_billing_receipt(&record)
        .map_err(|e| ExecuteExchangeError::Internal(e.to_string()))?;

    let purchase_json = receipt_to_google_iab_purchase_json(&record, &acct, &prof);

    Ok(ExecutedExchangeOutcome {
        receipt_id: order_id,
        title: offer.title,
        paid_label: format!("{} {}", format_commas(opt.amount), opt.label),
        remaining_label: format!("{} {}", format_commas(remaining_after), opt.label),
        deliveries: actual_deliveries,
        purchase_json,
        purchase_token,
    })
}

/// Formats a `BillingReceiptRecord` into the exact JSON object consumed by
/// `Jackpot.Billing.GoogleIabPurchase` (`BillingListener.purchaseSucceeded(String)` and
/// `BillingListener.queryPurchasesSucceeded(String)`).
pub fn receipt_to_google_iab_purchase_json(
    rec: &BillingReceiptRecord,
    account_id: &str,
    profile_id: &str,
) -> Value {
    json!({
        "orderId": rec.order_id,
        "packageName": PACKAGE_NAME_GL,
        "productId": rec.sku,
        "purchaseTime": rec.purchase_time_ms,
        "purchaseToken": rec.purchase_token,
        "developerPayload": "",
        "autoRenewing": false,
        "acknowledged": rec.acknowledged,
        "originalJson": rec.original_json,
        "signature": rec.signature,
        "itemType": rec.item_type,
        "isPending": false,
        "accountId": account_id,
        "profileId": profile_id,
    })
}

/// Builds the exact `{"Purchases": [...], "Skus": [...]}` payload expected by
/// `BillingListener.queryPurchasesSucceeded(String)`.
pub fn build_unfinalized_purchases_json(
    store: &UserDataStore,
    cfg: &RuntimeConfig,
    user_id: i32,
    sku_type: Option<&str>,
) -> Result<Value> {
    let pending = store.list_unfinalized_billing_receipts(user_id, sku_type)?;
    let mut purchases = Vec::new();
    let mut skus = Vec::new();
    for rec in &pending {
        if let Some(offer) = find_offer_by_sku(cfg, &rec.sku) {
            purchases.push(receipt_to_google_iab_purchase_json(rec, "", ""));
            skus.push(offer.to_sku_details_json());
        }
    }
    Ok(json!({
        "Purchases": purchases,
        "Skus": skus,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dispatch::dispatch_rpc;
    use idolfestive_core::{DataSourceMode, RegionInitMode, ResolvedPaths};
    use idolfestive_gamedata::LocaleRegistry;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    fn load_test_env() -> Option<(Arc<LocaleContext>, RsaKeys)> {
        let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()?
            .parent()?
            .to_path_buf();
        let paths = ResolvedPaths::resolve(&workspace, None, DataSourceMode::Auto).ok()?;
        let mut versions = HashMap::new();
        versions.insert("gl".to_string(), "c18e802129e1e2f0".to_string());
        let reg =
            LocaleRegistry::load_for(&paths, &versions, false, RegionInitMode::EnOnly).ok()?;
        let rsa = RsaKeys::load(
            &paths.private_key_pem.canonical_path,
            &paths.public_key_pem.canonical_path,
        )
        .ok()?;
        Some((reg.get(Some("en")), rsa))
    }

    #[test]
    fn private_exchange_all_stars_pass_end_to_end_and_tamper_rejection() {
        let Some((locale, rsa)) = load_test_env() else {
            return;
        };
        let mut cfg = RuntimeConfig::default();
        cfg.subscription_mode = SubscriptionMode::InGameExchange;
        cfg.subscription_gold_price = 10_000_000;
        cfg.subscription_coin_price = 500;

        let store = UserDataStore::open(Path::new(":memory:")).expect("in-memory sqlite");
        let (uid, _) = store
            .create_new_account(&locale, &cfg, Some(605_593_199), "")
            .expect("create account");
        let (mut m, p) = store.load_user_model(uid).unwrap().unwrap();
        m.user_status.game_money = 25_000_000;
        m.user_status.subscription_coin = 800;
        store.save_user_model(uid, &m, &p).unwrap();

        // 1. /shop/fetchShopSubscription returns All Stars Pass offer.
        let sub_shop = handle_fetch_shop_subscription(&cfg);
        let prod_list = sub_shop["product_list"].as_array().unwrap();
        assert_eq!(prod_list.len(), 1);
        assert_eq!(
            prod_list[0]["shop_billing_platform_product"]["platform_product_id"],
            SKU_ALL_STARS_PASS_30D
        );
        assert_eq!(sub_shop["billing_state_info"]["age"], 20);

        // 2. Execute Private Exchange with Gold.
        let outcome = execute_private_exchange_purchase(
            &store,
            &locale,
            &cfg,
            &rsa,
            uid,
            SKU_ALL_STARS_PASS_30D,
            "gold",
            Some("acct_1"),
            Some("prof_1"),
        )
        .expect("execute gold exchange");
        assert!(outcome.receipt_id.starts_with("ELK-"));
        assert_eq!(outcome.remaining_label, "15,000,000 Gold");
        assert_eq!(outcome.purchase_json["productId"], SKU_ALL_STARS_PASS_30D);
        assert_eq!(outcome.purchase_json["itemType"], "subs");

        // 2b. Before /billing/googlePurchase runs, the unverified receipt is still pending resume.
        let pending = build_unfinalized_purchases_json(&store, &cfg, uid, Some("subs")).unwrap();
        assert_eq!(pending["Purchases"].as_array().unwrap().len(), 1);

        // 3. Verify Unity /billing/googlePurchase accepts the signed receipt, returns active Pass,
        // and acknowledges the subscription server-side so resume never loops.
        let gp_req = json!({
            "platform_product_id": SKU_ALL_STARS_PASS_30D,
            "signed_data": outcome.purchase_json["originalJson"].as_str().unwrap(),
            "signature": outcome.purchase_json["signature"].as_str().unwrap(),
            "platform_price": 0.0,
            "platform_formatted_price": "10,000,000 Gold",
        })
        .to_string();
        let gp_out = dispatch_rpc(
            "/billing/googlePurchase",
            &store,
            &locale,
            &cfg,
            &rsa,
            std::env::temp_dir().as_path(),
            None,
            Some(uid),
            10,
            &gp_req,
        )
        .expect("googlePurchase succeeds");
        assert_eq!(gp_out.body["user_model"]["user_status"]["game_money"], 15_000_000);
        assert!(
            gp_out.body["user_model"]["user_subscription_status_by_id"]
                .as_array()
                .unwrap()
                .len()
                >= 2
        );

        // 4. Tampered signature is strictly rejected.
        let bad_req = json!({
            "platform_product_id": SKU_ALL_STARS_PASS_30D,
            "signed_data": outcome.purchase_json["originalJson"].as_str().unwrap(),
            "signature": "0000000000000000000000000000000000000000000000000000000000000000",
            "platform_price": 0.0,
            "platform_formatted_price": "10,000,000 Gold",
        })
        .to_string();
        let bad_res = handle_google_purchase(&store, &rsa, uid, &bad_req);
        assert!(bad_res.is_err());

        // 5. Subscription receipt is already acknowledged after /billing/googlePurchase.
        let after_ack = build_unfinalized_purchases_json(&store, &cfg, uid, Some("subs")).unwrap();
        assert_eq!(after_ack["Purchases"].as_array().unwrap().len(), 0);

        // 6. Paid Star Gems bundle adds google_sns_coin and deducts Member Coins.
        let (m_before_gems, _) = store.load_user_model(uid).unwrap().unwrap();
        let gem_outcome = execute_private_exchange_purchase(
            &store,
            &locale,
            &cfg,
            &rsa,
            uid,
            "idolfestive_gems_4",
            "member_coins",
            None,
            None,
        )
        .expect("execute gems bundle");
        assert_eq!(gem_outcome.remaining_label, "620 Member Coins");
        let (m2, _) = store.load_user_model(uid).unwrap().unwrap();
        assert_eq!(
            m2.user_status.google_sns_coin,
            m_before_gems.user_status.google_sns_coin + 300
        );
        assert_eq!(m2.user_status.subscription_coin, 620);

        // 7. Insufficient Gold is rejected cleanly without mutating wallet.
        let err = execute_private_exchange_purchase(
            &store,
            &locale,
            &cfg,
            &rsa,
            uid,
            SKU_ALL_STARS_PASS_30D,
            "gold",
            None,
            None,
        );
        assert!(err.is_ok()); // 15M -> 5M
        let err2 = execute_private_exchange_purchase(
            &store,
            &locale,
            &cfg,
            &rsa,
            uid,
            SKU_ALL_STARS_PASS_30D,
            "gold",
            None,
            None,
        );
        assert!(matches!(
            err2,
            Err(ExecuteExchangeError::InsufficientBalance { shortfall: 5_000_000, .. })
        ));
    }
}
