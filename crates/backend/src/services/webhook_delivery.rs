// crates/backend/src/services/webhook_delivery.rs
//! Outbound webhook delivery.
//!
//! Two halves:
//!   * `emit_event` — called from request handlers (or other in-process code)
//!     to ENQUEUE a tenant-scoped event into `webhook_deliveries` for every
//!     active subscription matching the event. Cheap; does no network I/O.
//!   * `run_delivery_worker` — a background loop the main stream spawns. Each
//!     tick it claims a batch of due deliveries (CROSS-TENANT via the system
//!     context), signs each payload with the subscription's HMAC-SHA256 secret,
//!     POSTs it via `reqwest`, and records the result with retry/backoff.
//!
//! SIGNING: the `X-Aula-Signature` header is `t=<unix>,v1=<hex>` where the hex
//! is HMAC-SHA256 over the literal `"{t}.{raw_body}"` keyed by the subscription
//! secret — the same construction `services::billing::verify_webhook_signature`
//! checks for inbound Stripe webhooks, so integrators can reuse that logic. The
//! raw body we sign is the EXACT bytes we POST (serialized once, no re-encode).
//!
//! Uses only existing deps: reqwest (POST), hmac + sha2 (signing), serde_json.

use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use sqlx::PgPool;
use uuid::Uuid;

use crate::db;

type HmacSha256 = Hmac<Sha256>;

/// Max delivery attempts before a delivery is marked terminally `failed`. Mirror
/// of the backoff ladder length in `db::webhooks::claim_due_deliveries` (1m, 5m,
/// 15m, 1h, 6h) — 6 attempts total.
const MAX_ATTEMPTS: i32 = 6;

/// Per-request timeout for the outbound POST. Kept short so one slow/blackholed
/// endpoint can't stall the worker tick; a timeout is recorded as a failed
/// attempt and retried on the backoff schedule.
const POST_TIMEOUT: Duration = Duration::from_secs(10);

/// How many due deliveries one worker tick claims + attempts (sequentially).
const BATCH: i64 = 20;

/// Enqueue `event` (with `payload`) for every active subscription in `tenant_id`
/// subscribed to it. Best-effort by contract for the CALLER: most call sites
/// invoke this after their primary action has committed and must not fail on a
/// webhook-enqueue error, so they should log-and-ignore the `Err`. Returns the
/// number of deliveries enqueued.
pub async fn emit_event(
    pool: &PgPool,
    tenant_id: Uuid,
    event: &str,
    payload: serde_json::Value,
) -> sqlx::Result<u64> {
    db::webhooks::enqueue_for_event(pool, tenant_id, event, &payload).await
}

/// Compute the `X-Aula-Signature` header value for a raw body at unix time `t`.
/// Format: `t=<t>,v1=<hex HMAC-SHA256 of "{t}.{body}">`. Pure + unit-tested.
pub fn sign_payload(secret: &str, raw_body: &[u8], t: i64) -> String {
    // `new_from_slice` accepts any key length for HMAC, so this never errors in
    // practice; on the impossible error we fall back to an all-zero sig, which
    // simply fails verification at the receiver.
    let sig_hex = match HmacSha256::new_from_slice(secret.as_bytes()) {
        Ok(mut mac) => {
            mac.update(t.to_string().as_bytes());
            mac.update(b".");
            mac.update(raw_body);
            let bytes = mac.finalize().into_bytes();
            let mut out = String::with_capacity(bytes.len() * 2);
            for b in bytes {
                out.push_str(&format!("{b:02x}"));
            }
            out
        }
        Err(_) => String::new(),
    };
    format!("t={t},v1={sig_hex}")
}

/// One worker tick: claim due deliveries and attempt each. Returns how many were
/// attempted (0 when the queue is idle). Separated from the loop so it is easy
/// to drive once from a test/manual trigger.
pub async fn run_once(pool: &PgPool, http: &reqwest::Client) -> anyhow::Result<usize> {
    let due = db::webhooks::claim_due_deliveries(pool, BATCH).await?;
    let n = due.len();
    for d in due {
        attempt_delivery(pool, http, d).await;
    }
    Ok(n)
}

/// Sign + POST a single claimed delivery and record its outcome. Never returns
/// an error — every failure path is folded into a recorded attempt (status →
/// `retrying`/`failed`) so the worker loop keeps draining the queue.
async fn attempt_delivery(pool: &PgPool, http: &reqwest::Client, d: db::webhooks::PendingDelivery) {
    // Serialize the envelope ONCE; the exact bytes we POST are the bytes we sign.
    let envelope = serde_json::json!({
        "event": d.event,
        "delivery_id": d.id,
        "tenant_id": d.tenant_id,
        "data": d.payload_json,
    });
    let raw_body = match serde_json::to_vec(&envelope) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(?e, delivery_id = %d.id, "webhook payload serialize failed");
            // Treat as a (likely permanent) failure attempt.
            record(pool, d.id, false, None).await;
            return;
        }
    };

    let t = chrono::Utc::now().timestamp();
    let signature = sign_payload(&d.secret, &raw_body, t);

    let resp = http
        .post(&d.url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header("X-Aula-Signature", signature)
        .header("X-Aula-Event", d.event.clone())
        .header("X-Aula-Delivery", d.id.to_string())
        .timeout(POST_TIMEOUT)
        .body(raw_body)
        .send()
        .await;

    match resp {
        Ok(r) => {
            let code = r.status().as_u16() as i32;
            // 2xx is success; anything else is a retryable failure.
            let success = r.status().is_success();
            if !success {
                tracing::warn!(delivery_id = %d.id, url = %d.url, code, "webhook non-2xx");
            }
            record(pool, d.id, success, Some(code)).await;
        }
        Err(e) => {
            tracing::warn!(?e, delivery_id = %d.id, url = %d.url, "webhook POST failed");
            record(pool, d.id, false, None).await;
        }
    }
}

/// Record an attempt result; log (never propagate) a DB error.
async fn record(pool: &PgPool, delivery_id: Uuid, success: bool, code: Option<i32>) {
    if let Err(e) = db::webhooks::mark_result(pool, delivery_id, success, code, MAX_ATTEMPTS).await
    {
        tracing::warn!(?e, %delivery_id, "webhook mark_result failed");
    }
}

/// Background delivery loop. The main stream spawns this once at startup. Ticks
/// every `interval`; on each tick it drains up to `BATCH` due deliveries. A
/// single shared `reqwest::Client` (connection pool reuse) is built here.
pub async fn run_delivery_worker(pool: PgPool, interval: Duration) {
    let http = reqwest::Client::new();
    let mut ticker = tokio::time::interval(interval);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        ticker.tick().await;
        match run_once(&pool, &http).await {
            Ok(n) if n > 0 => tracing::debug!(attempted = n, "webhook delivery tick"),
            Ok(_) => {}
            Err(e) => tracing::warn!(?e, "webhook delivery tick failed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_payload_is_deterministic_and_verifiable() {
        let secret = "whsec_test_secret";
        let body = br#"{"event":"course.created"}"#;
        let t = 1_700_000_000_i64;
        let header = sign_payload(secret, body, t);
        assert!(header.starts_with(&format!("t={t},v1=")));

        // The signature must verify under the SAME construction the inbound
        // billing verifier uses, so integrators can reuse it.
        let sig_part = header
            .split(',')
            .find_map(|p| p.strip_prefix("v1="))
            .unwrap();
        assert_eq!(sig_part.len(), 64, "hex sha256");

        // Recompute independently.
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(t.to_string().as_bytes());
        mac.update(b".");
        mac.update(body);
        let expected = mac.finalize().into_bytes();
        let expected_hex: String = expected.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(sig_part, expected_hex);
    }
}
