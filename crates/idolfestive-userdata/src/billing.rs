use anyhow::{Context, Result};
use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::store::UserDataStore;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BillingReceiptRecord {
    pub order_id: String,
    pub user_id: i32,
    pub sku: String,
    pub item_type: String,
    pub shop_product_master_id: i32,
    pub billing_product_type: i32,
    pub title: String,
    pub payment_currency: String,
    pub payment_amount: i32,
    pub remaining_balance: i32,
    pub purchase_token: String,
    pub original_json: String,
    pub signature: String,
    pub deliveries_json: String,
    pub purchase_time_ms: i64,
    pub fulfilled: bool,
    pub acknowledged: bool,
    pub consumed: bool,
    pub created_at: i64,
}

impl BillingReceiptRecord {
    pub fn deliveries(&self) -> Vec<String> {
        serde_json::from_str::<Vec<String>>(&self.deliveries_json).unwrap_or_default()
    }

    pub fn currency_label(&self) -> &'static str {
        match self.payment_currency.trim().to_ascii_lowercase().as_str() {
            "member_coins" | "member_coin" | "coins" => "Member Coins",
            _ => "Gold",
        }
    }

    pub fn is_finalized(&self) -> bool {
        self.fulfilled && (self.acknowledged || self.consumed)
    }

    pub fn status_label(&self) -> &'static str {
        if self.is_finalized() {
            "Completed"
        } else if self.fulfilled {
            "Fulfilled (awaiting ack)"
        } else {
            "Pending"
        }
    }
}

impl UserDataStore {
    pub(crate) fn init_billing_receipts_schema(&self) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS u_billing_receipts (
                 order_id TEXT PRIMARY KEY,
                 user_id INTEGER NOT NULL,
                 sku TEXT NOT NULL,
                 item_type TEXT NOT NULL,
                 shop_product_master_id INTEGER NOT NULL,
                 billing_product_type INTEGER NOT NULL,
                 title TEXT NOT NULL,
                 payment_currency TEXT NOT NULL,
                 payment_amount INTEGER NOT NULL,
                 remaining_balance INTEGER NOT NULL,
                 purchase_token TEXT NOT NULL UNIQUE,
                 original_json TEXT NOT NULL,
                 signature TEXT NOT NULL,
                 deliveries_json TEXT NOT NULL DEFAULT '[]',
                 purchase_time_ms INTEGER NOT NULL,
                 fulfilled INTEGER NOT NULL DEFAULT 1,
                 acknowledged INTEGER NOT NULL DEFAULT 0,
                 consumed INTEGER NOT NULL DEFAULT 0,
                 created_at INTEGER NOT NULL
             );

             CREATE INDEX IF NOT EXISTS idx_u_billing_receipts_user
                 ON u_billing_receipts (user_id, created_at DESC);",
        )?;
        Ok(())
    }

    pub fn insert_billing_receipt(&self, rec: &BillingReceiptRecord) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO u_billing_receipts (
                order_id, user_id, sku, item_type, shop_product_master_id, billing_product_type,
                title, payment_currency, payment_amount, remaining_balance,
                purchase_token, original_json, signature, deliveries_json,
                purchase_time_ms, fulfilled, acknowledged, consumed, created_at
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9, ?10,
                ?11, ?12, ?13, ?14,
                ?15, ?16, ?17, ?18, ?19
             )",
            params![
                rec.order_id,
                rec.user_id,
                rec.sku,
                rec.item_type,
                rec.shop_product_master_id,
                rec.billing_product_type,
                rec.title,
                rec.payment_currency,
                rec.payment_amount,
                rec.remaining_balance,
                rec.purchase_token,
                rec.original_json,
                rec.signature,
                rec.deliveries_json,
                rec.purchase_time_ms,
                if rec.fulfilled { 1 } else { 0 },
                if rec.acknowledged { 1 } else { 0 },
                if rec.consumed { 1 } else { 0 },
                rec.created_at,
            ],
        )
        .context("failed inserting billing receipt")?;
        Ok(())
    }

    pub fn get_billing_receipt_by_order(
        &self,
        order_id: &str,
    ) -> Result<Option<BillingReceiptRecord>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT order_id, user_id, sku, item_type, shop_product_master_id, billing_product_type,
                    title, payment_currency, payment_amount, remaining_balance,
                    purchase_token, original_json, signature, deliveries_json,
                    purchase_time_ms, fulfilled, acknowledged, consumed, created_at
             FROM u_billing_receipts
             WHERE order_id = ?1",
            [order_id],
            row_to_receipt,
        )
        .optional()
        .context("failed querying billing receipt by order_id")
    }

    pub fn get_billing_receipt_by_token(
        &self,
        purchase_token: &str,
    ) -> Result<Option<BillingReceiptRecord>> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT order_id, user_id, sku, item_type, shop_product_master_id, billing_product_type,
                    title, payment_currency, payment_amount, remaining_balance,
                    purchase_token, original_json, signature, deliveries_json,
                    purchase_time_ms, fulfilled, acknowledged, consumed, created_at
             FROM u_billing_receipts
             WHERE purchase_token = ?1",
            [purchase_token],
            row_to_receipt,
        )
        .optional()
        .context("failed querying billing receipt by purchase_token")
    }

    pub fn list_user_billing_receipts(
        &self,
        user_id: i32,
        limit: i64,
    ) -> Result<Vec<BillingReceiptRecord>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT order_id, user_id, sku, item_type, shop_product_master_id, billing_product_type,
                    title, payment_currency, payment_amount, remaining_balance,
                    purchase_token, original_json, signature, deliveries_json,
                    purchase_time_ms, fulfilled, acknowledged, consumed, created_at
             FROM u_billing_receipts
             WHERE user_id = ?1
             ORDER BY created_at DESC, purchase_time_ms DESC
             LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![user_id, limit.max(1)], row_to_receipt)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn list_recent_billing_receipts(
        &self,
        query: Option<&str>,
        limit: i64,
    ) -> Result<Vec<BillingReceiptRecord>> {
        let conn = self.conn.lock();
        let q = query.map(str::trim).filter(|s| !s.is_empty());
        if let Some(needle) = q {
            let like = format!("%{}%", needle);
            let mut stmt = conn.prepare(
                "SELECT order_id, user_id, sku, item_type, shop_product_master_id, billing_product_type,
                        title, payment_currency, payment_amount, remaining_balance,
                        purchase_token, original_json, signature, deliveries_json,
                        purchase_time_ms, fulfilled, acknowledged, consumed, created_at
                 FROM u_billing_receipts
                 WHERE order_id LIKE ?1
                    OR sku LIKE ?1
                    OR title LIKE ?1
                    OR CAST(user_id AS TEXT) LIKE ?1
                 ORDER BY created_at DESC, purchase_time_ms DESC
                 LIMIT ?2",
            )?;
            let rows = stmt
                .query_map(params![like, limit.max(1)], row_to_receipt)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        } else {
            let mut stmt = conn.prepare(
                "SELECT order_id, user_id, sku, item_type, shop_product_master_id, billing_product_type,
                        title, payment_currency, payment_amount, remaining_balance,
                        purchase_token, original_json, signature, deliveries_json,
                        purchase_time_ms, fulfilled, acknowledged, consumed, created_at
                 FROM u_billing_receipts
                 ORDER BY created_at DESC, purchase_time_ms DESC
                 LIMIT ?1",
            )?;
            let rows = stmt
                .query_map(params![limit.max(1)], row_to_receipt)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        }
    }

    pub fn billing_receipt_count(&self) -> Result<i64> {
        let conn = self.conn.lock();
        let count: i64 =
            conn.query_row("SELECT COUNT(*) FROM u_billing_receipts", [], |r| r.get(0))?;
        Ok(count)
    }

    pub fn list_unfinalized_billing_receipts(
        &self,
        user_id: i32,
        item_type_filter: Option<&str>,
    ) -> Result<Vec<BillingReceiptRecord>> {
        let conn = self.conn.lock();
        let mut out = Vec::new();
        let mut stmt = conn.prepare(
            "SELECT order_id, user_id, sku, item_type, shop_product_master_id, billing_product_type,
                    title, payment_currency, payment_amount, remaining_balance,
                    purchase_token, original_json, signature, deliveries_json,
                    purchase_time_ms, fulfilled, acknowledged, consumed, created_at
             FROM u_billing_receipts
             WHERE user_id = ?1
               AND ((item_type = 'subs' AND acknowledged = 0)
                    OR (item_type != 'subs' AND consumed = 0))
             ORDER BY created_at DESC
             LIMIT 32",
        )?;
        let rows = stmt.query_map([user_id], row_to_receipt)?;
        for row in rows {
            let rec = row?;
            if let Some(ft) = item_type_filter
                && !ft.is_empty()
                && rec.item_type != ft
            {
                continue;
            }
            out.push(rec);
        }
        Ok(out)
    }

    pub fn mark_billing_receipt_finalized(
        &self,
        user_id: i32,
        purchase_token: &str,
        acknowledge: bool,
        consume: bool,
    ) -> Result<bool> {
        let conn = self.conn.lock();
        let changed = conn.execute(
            "UPDATE u_billing_receipts
             SET acknowledged = CASE WHEN ?3 != 0 THEN 1 ELSE acknowledged END,
                 consumed = CASE WHEN ?4 != 0 THEN 1 ELSE consumed END
             WHERE user_id = ?1 AND purchase_token = ?2",
            params![
                user_id,
                purchase_token,
                if acknowledge { 1 } else { 0 },
                if consume { 1 } else { 0 },
            ],
        )?;
        Ok(changed > 0)
    }

    pub fn next_billing_order_id(&self) -> Result<String> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM u_billing_receipts",
            [],
            |r| r.get(0),
        )?;
        let ts = Utc::now().timestamp() % 100_000;
        Ok(format!("ELK-{:05}-{:04}", ts, count + 1))
    }
}

fn row_to_receipt(r: &rusqlite::Row<'_>) -> rusqlite::Result<BillingReceiptRecord> {
    Ok(BillingReceiptRecord {
        order_id: r.get(0)?,
        user_id: r.get(1)?,
        sku: r.get(2)?,
        item_type: r.get(3)?,
        shop_product_master_id: r.get(4)?,
        billing_product_type: r.get(5)?,
        title: r.get(6)?,
        payment_currency: r.get(7)?,
        payment_amount: r.get(8)?,
        remaining_balance: r.get(9)?,
        purchase_token: r.get(10)?,
        original_json: r.get(11)?,
        signature: r.get(12)?,
        deliveries_json: r.get(13)?,
        purchase_time_ms: r.get(14)?,
        fulfilled: r.get::<_, i32>(15)? != 0,
        acknowledged: r.get::<_, i32>(16)? != 0,
        consumed: r.get::<_, i32>(17)? != 0,
        created_at: r.get(18)?,
    })
}
