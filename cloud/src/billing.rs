//! Real-USD ledger: balance summary, checkout (Stripe or instant sandbox
//! credit), and the signed Stripe webhook.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use hmac::{Hmac, Mac};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;

use crate::auth::{self, Auth};
use crate::db::{self, Entry};
use crate::{ApiError, ApiResult, AppState};

/// Monthly Mora Cloud Pro price, charged through Stripe as a subscription.
pub const PRO_MONTHLY_CENTS: i64 = 500;
/// Stripe's per-charge USD bounds.
const MIN_TOPUP_CENTS: i64 = 50;
const MAX_TOPUP_CENTS: i64 = 99_999_999;
/// Stripe rejects webhook payloads signed more than five minutes ago.
const SIGNATURE_TOLERANCE_SECS: i64 = 300;

pub fn usd(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    format!("{sign}${}.{:02}", cents.abs() / 100, cents.abs() % 100)
}

pub async fn summary(State(app): State<AppState>, who: Auth) -> ApiResult<Json<Value>> {
    let conn = app.db.lock();
    let (plan, balance_cents): (String, i64) = conn.query_row(
        "SELECT plan, balance_cents FROM accounts WHERE id = ?1",
        [&who.account_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut stmt = conn.prepare(
        "SELECT id, event_id, mode, kind, amount_cents, description, created_at FROM ledger_entries
         WHERE account_id = ?1 ORDER BY rowid DESC LIMIT 100",
    )?;
    let ledger = stmt
        .query_map([&who.account_id], |r| {
            Ok(json!({
                "id": r.get::<_, String>(0)?,
                "event_id": r.get::<_, String>(1)?,
                "mode": r.get::<_, String>(2)?,
                "kind": r.get::<_, String>(3)?,
                "amount_cents": r.get::<_, i64>(4)?,
                "description": r.get::<_, String>(5)?,
                "created_at": r.get::<_, String>(6)?,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(Json(json!({
        "plan": plan,
        "balance_cents": balance_cents,
        "ledger": ledger,
        "pro_monthly_cents": PRO_MONTHLY_CENTS,
        "stripe_enabled": app.cfg.stripe_secret_key.is_some(),
        "sandbox_allowed": app.cfg.allow_sandbox_billing,
    })))
}

#[derive(Deserialize)]
pub struct CheckoutBody {
    kind: String,
    #[serde(default)]
    amount_cents: Option<i64>,
    #[serde(default)]
    sandbox: bool,
}

pub async fn checkout(
    State(app): State<AppState>,
    who: Auth,
    Json(body): Json<CheckoutBody>,
) -> ApiResult<Json<Value>> {
    let pro = match body.kind.as_str() {
        "topup" => false,
        "pro" => true,
        _ => return Err(ApiError::bad_request("kind must be \"topup\" or \"pro\"")),
    };
    let amount = if pro {
        PRO_MONTHLY_CENTS
    } else {
        body.amount_cents.unwrap_or(1000)
    };
    if !pro && !(MIN_TOPUP_CENTS..=MAX_TOPUP_CENTS).contains(&amount) {
        return Err(ApiError::bad_request(format!(
            "top-up must be between {} and {}",
            usd(MIN_TOPUP_CENTS),
            usd(MAX_TOPUP_CENTS)
        )));
    }

    match (&app.cfg.stripe_secret_key, body.sandbox) {
        (Some(secret), false) => stripe_checkout(&app, secret, &who.account_id, pro, amount).await,
        _ if !app.cfg.allow_sandbox_billing => Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            if app.cfg.stripe_secret_key.is_some() {
                "sandbox billing is disabled"
            } else {
                "billing is not configured"
            },
        )),
        _ => sandbox_credit(&app, &who.account_id, pro, amount),
    }
}

fn sandbox_credit(
    app: &AppState,
    account_id: &str,
    pro: bool,
    amount: i64,
) -> ApiResult<Json<Value>> {
    let mut conn = app.db.lock();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let event_id = format!("sbx_{}", auth::random_hex(12));
    if pro {
        db::apply(
            &tx,
            &Entry {
                account_id,
                event_id: &event_id,
                mode: "sandbox",
                kind: "subscription",
                amount_cents: 0,
                description: &format!(
                    "Sandbox: Mora Cloud Pro activated ({}/mo)",
                    usd(PRO_MONTHLY_CENTS)
                ),
            },
        )?;
        tx.execute(
            "UPDATE accounts SET plan = 'pro' WHERE id = ?1",
            [account_id],
        )?;
    } else {
        db::apply(
            &tx,
            &Entry {
                account_id,
                event_id: &event_id,
                mode: "sandbox",
                kind: "topup",
                amount_cents: amount,
                description: &format!("Sandbox top-up {}", usd(amount)),
            },
        )?;
    }
    let (balance_cents, plan): (i64, String) = tx.query_row(
        "SELECT balance_cents, plan FROM accounts WHERE id = ?1",
        [account_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    tx.commit()?;
    Ok(Json(
        json!({ "ok": true, "mode": "sandbox", "balance_cents": balance_cents, "plan": plan }),
    ))
}

async fn stripe_checkout(
    app: &AppState,
    secret: &str,
    account_id: &str,
    pro: bool,
    amount: i64,
) -> ApiResult<Json<Value>> {
    let (email, customer): (String, Option<String>) = app.db.lock().query_row(
        "SELECT email, stripe_customer_id FROM accounts WHERE id = ?1",
        [account_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let base = &app.cfg.public_url;
    let kind = if pro { "pro" } else { "topup" };
    let mut form: Vec<(&str, String)> = vec![
        ("mode", if pro { "subscription" } else { "payment" }.into()),
        ("success_url", format!("{base}/?checkout=success")),
        ("cancel_url", format!("{base}/?checkout=cancel")),
        ("client_reference_id", account_id.into()),
        ("metadata[account_id]", account_id.into()),
        ("metadata[kind]", kind.into()),
        ("line_items[0][quantity]", "1".into()),
        ("line_items[0][price_data][currency]", "usd".into()),
        ("line_items[0][price_data][unit_amount]", amount.to_string()),
        (
            "line_items[0][price_data][product_data][name]",
            if pro {
                "Mora Cloud Pro".into()
            } else {
                format!("Mora Cloud balance top-up ({})", usd(amount))
            },
        ),
    ];
    if pro {
        form.push((
            "line_items[0][price_data][recurring][interval]",
            "month".into(),
        ));
        form.push(("subscription_data[metadata][account_id]", account_id.into()));
    }
    match customer {
        Some(c) => form.push(("customer", c)),
        None => {
            form.push(("customer_email", email));
            if !pro {
                form.push(("customer_creation", "always".into()));
            }
        }
    }

    let resp = app
        .http
        .post("https://api.stripe.com/v1/checkout/sessions")
        .bearer_auth(secret)
        .form(&form)
        .send()
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, format!("Stripe unreachable: {e}")))?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        let msg = body["error"]["message"]
            .as_str()
            .unwrap_or("Stripe rejected the checkout");
        return Err(ApiError::new(StatusCode::BAD_GATEWAY, msg));
    }
    let url = body["url"]
        .as_str()
        .ok_or_else(|| ApiError::new(StatusCode::BAD_GATEWAY, "Stripe returned no checkout URL"))?;
    Ok(Json(json!({ "checkout_url": url })))
}

/// Verify a `Stripe-Signature: t=...,v1=...` header against the raw payload.
pub fn verify_stripe_signature(secret: &str, header: &str, payload: &[u8], now: i64) -> bool {
    let mut timestamp = None;
    let mut signatures = Vec::new();
    for part in header.split(',') {
        match part.trim().split_once('=') {
            Some(("t", v)) => timestamp = v.parse::<i64>().ok(),
            Some(("v1", v)) => signatures.extend(hex::decode(v).ok()),
            _ => {}
        }
    }
    let Some(t) = timestamp else { return false };
    if (now - t).abs() > SIGNATURE_TOLERANCE_SECS {
        return false;
    }
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(t.to_string().as_bytes());
    mac.update(b".");
    mac.update(payload);
    signatures
        .iter()
        .any(|sig| mac.clone().verify_slice(sig).is_ok())
}

pub async fn stripe_webhook(
    State(app): State<AppState>,
    headers: HeaderMap,
    payload: Bytes,
) -> ApiResult<Json<Value>> {
    let secret = app.cfg.stripe_webhook_secret.as_deref().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "Stripe webhook secret not configured",
        )
    })?;
    let sig = headers
        .get("stripe-signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !verify_stripe_signature(secret, sig, &payload, chrono::Utc::now().timestamp()) {
        return Err(ApiError::bad_request("invalid Stripe signature"));
    }
    let event: Value =
        serde_json::from_slice(&payload).map_err(|_| ApiError::bad_request("invalid JSON"))?;
    let event_id = event["id"]
        .as_str()
        .ok_or_else(|| ApiError::bad_request("event has no id"))?;
    let mode = if event["livemode"].as_bool().unwrap_or(false) {
        "live"
    } else {
        "sandbox"
    };
    let obj = &event["data"]["object"];

    let mut conn = app.db.lock();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let applied = match event["type"].as_str().unwrap_or("") {
        "checkout.session.completed"
            if matches!(
                obj["payment_status"].as_str(),
                Some("paid" | "no_payment_required")
            ) =>
        {
            let account_id = obj["metadata"]["account_id"]
                .as_str()
                .or(obj["client_reference_id"].as_str())
                .unwrap_or("");
            let exists = tx
                .query_row("SELECT 1 FROM accounts WHERE id = ?1", [account_id], |_| {
                    Ok(())
                })
                .optional()?
                .is_some();
            if !exists {
                tracing::warn!(event_id, "Stripe checkout for unknown account");
                false
            } else {
                let paid = obj["amount_total"].as_i64().unwrap_or(0);
                let inserted = if obj["metadata"]["kind"].as_str() == Some("pro") {
                    let inserted = db::apply(
                        &tx,
                        &Entry {
                            account_id,
                            event_id,
                            mode,
                            kind: "subscription",
                            amount_cents: 0,
                            description: &format!(
                                "Mora Cloud Pro subscription ({} paid via Stripe)",
                                usd(paid)
                            ),
                        },
                    )?;
                    if inserted {
                        tx.execute(
                            "UPDATE accounts SET plan = 'pro' WHERE id = ?1",
                            [account_id],
                        )?;
                    }
                    inserted
                } else {
                    db::apply(
                        &tx,
                        &Entry {
                            account_id,
                            event_id,
                            mode,
                            kind: "topup",
                            amount_cents: paid,
                            description: &format!("Top-up {} via Stripe", usd(paid)),
                        },
                    )?
                };
                if inserted && let Some(customer) = obj["customer"].as_str() {
                    tx.execute(
                        "UPDATE accounts SET stripe_customer_id = ?1 WHERE id = ?2",
                        params![customer, account_id],
                    )?;
                }
                inserted
            }
        }
        "customer.subscription.deleted" => {
            let customer = obj["customer"].as_str().unwrap_or("");
            let account: Option<String> = tx
                .query_row(
                    "SELECT id FROM accounts WHERE stripe_customer_id = ?1",
                    [customer],
                    |r| r.get(0),
                )
                .optional()?;
            match account {
                Some(account_id) => {
                    let inserted = db::apply(
                        &tx,
                        &Entry {
                            account_id: &account_id,
                            event_id,
                            mode,
                            kind: "subscription",
                            amount_cents: 0,
                            description: "Mora Cloud Pro subscription ended",
                        },
                    )?;
                    if inserted {
                        tx.execute(
                            "UPDATE accounts SET plan = 'free' WHERE id = ?1",
                            [&account_id],
                        )?;
                    }
                    inserted
                }
                None => false,
            }
        }
        _ => false,
    };
    tx.commit()?;
    Ok(Json(json!({ "received": true, "applied": applied })))
}
