// crates/backend/src/db/audit.rs
use serde_json::Value;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

/// Insert an audit_events row in the same transaction as the mutation.
/// `tenant_id` and `actor_user_id` MUST be set by the caller from the
/// authenticated request context.
pub async fn emit_audit_event(
    tx: &mut Transaction<'_, Postgres>,
    tenant_id: Uuid,
    actor_user_id: Uuid,
    action: &str,
    resource_type: &str,
    resource_id: Uuid,
    metadata: Option<Value>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO audit_events
            (tenant_id, actor_user_id, action, resource_type, resource_id, metadata)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(tenant_id)
    .bind(actor_user_id)
    .bind(action)
    .bind(resource_type)
    .bind(resource_id)
    .bind(metadata)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
