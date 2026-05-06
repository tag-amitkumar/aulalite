//! Verifies Postgres RLS prevents cross-tenant reads when app.tenant_id is set.

use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

async fn pool() -> sqlx::PgPool {
    let url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://aulalite:changeme@localhost:55432/aulalite".into());
    PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await
        .expect("connect to test DB")
}

fn role_ident(role_name: &str) -> String {
    format!(r#""{role_name}""#)
}

async fn create_rls_test_role(conn: &mut sqlx::PgConnection) -> anyhow::Result<String> {
    let role_name = format!("rls_test_{}", Uuid::new_v4().simple());
    let role = role_ident(&role_name);

    sqlx::query(&format!("CREATE ROLE {role}"))
        .execute(&mut *conn)
        .await?;
    sqlx::query(&format!("GRANT USAGE ON SCHEMA public TO {role}"))
        .execute(&mut *conn)
        .await?;
    sqlx::query(&format!(
        "GRANT SELECT ON tenants, tenant_memberships TO {role}"
    ))
    .execute(&mut *conn)
    .await?;

    Ok(role_name)
}

async fn seed_membership(
    conn: &mut sqlx::PgConnection,
    tenant_id: Uuid,
    label: &str,
) -> anyhow::Result<()> {
    sqlx::query("INSERT INTO tenants (id, slug, name, status) VALUES ($1, $2, $3, 'active')")
        .bind(tenant_id)
        .bind(format!("ten_{}_{}", label, tenant_id.simple()))
        .bind(format!("Tenant {label}"))
        .execute(&mut *conn)
        .await?;

    Ok(())
}

async fn seed_user(conn: &mut sqlx::PgConnection, user_id: Uuid) -> anyhow::Result<()> {
    let firebase_uid = format!("fbuid_{}", Uuid::new_v4().simple());
    let email = format!("user_{}@example.test", Uuid::new_v4().simple());

    sqlx::query("INSERT INTO users (id, firebase_uid, email) VALUES ($1, $2, $3)")
        .bind(user_id)
        .bind(firebase_uid)
        .bind(email)
        .execute(&mut *conn)
        .await?;

    Ok(())
}

async fn set_local_tenant(conn: &mut sqlx::PgConnection, tenant_id: Uuid) -> anyhow::Result<()> {
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant_id.to_string())
        .execute(&mut *conn)
        .await?;
    Ok(())
}

#[tokio::test]
async fn rls_tables_force_row_security() -> anyhow::Result<()> {
    let pool = pool().await;
    let forced: Vec<(String, bool)> = sqlx::query_as(
        "SELECT relname, relforcerowsecurity
         FROM pg_class
         WHERE oid IN ('tenants'::regclass, 'tenant_memberships'::regclass)
         ORDER BY relname",
    )
    .fetch_all(&pool)
    .await?;

    assert_eq!(
        forced,
        vec![
            ("tenant_memberships".to_string(), true),
            ("tenants".to_string(), true),
        ],
        "tenant-scoped tables must force RLS so table owners cannot bypass policies"
    );

    Ok(())
}

#[tokio::test]
async fn rls_blocks_cross_tenant_reads_on_tenant_memberships() -> anyhow::Result<()> {
    let pool = pool().await;

    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let user_id = Uuid::new_v4();

    let mut conn = pool.acquire().await?;
    sqlx::query("BEGIN").execute(&mut *conn).await?;

    let test_result = async {
        seed_membership(&mut *conn, tenant_a, "a").await?;
        seed_membership(&mut *conn, tenant_b, "b").await?;
        seed_user(&mut *conn, user_id).await?;
        sqlx::query(
            "INSERT INTO tenant_memberships (tenant_id, user_id, role) VALUES ($1, $2, 'org_admin')",
        )
        .bind(tenant_a)
        .bind(user_id)
        .execute(&mut *conn)
        .await?;

        let role_name = create_rls_test_role(&mut *conn).await?;
        sqlx::query(&format!("SET LOCAL ROLE {}", role_ident(&role_name)))
            .execute(&mut *conn)
            .await?;
        set_local_tenant(&mut *conn, tenant_b).await?;

        let visible: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM tenant_memberships WHERE tenant_id = $1",
        )
        .bind(tenant_a)
        .fetch_one(&mut *conn)
        .await?;

        anyhow::Ok(visible.0)
    }
    .await;

    let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;

    assert_eq!(
        test_result?,
        0,
        "tenant B must not see tenant A's memberships"
    );

    Ok(())
}

#[tokio::test]
async fn rls_allows_same_tenant_reads_on_tenant_memberships() -> anyhow::Result<()> {
    let pool = pool().await;

    let tenant = Uuid::new_v4();
    let user_id = Uuid::new_v4();

    let mut conn = pool.acquire().await?;
    sqlx::query("BEGIN").execute(&mut *conn).await?;

    let test_result = async {
        seed_membership(&mut *conn, tenant, "same").await?;
        seed_user(&mut *conn, user_id).await?;
        sqlx::query(
            "INSERT INTO tenant_memberships (tenant_id, user_id, role) VALUES ($1, $2, 'org_admin')",
        )
        .bind(tenant)
        .bind(user_id)
        .execute(&mut *conn)
        .await?;

        let role_name = create_rls_test_role(&mut *conn).await?;
        sqlx::query(&format!("SET LOCAL ROLE {}", role_ident(&role_name)))
            .execute(&mut *conn)
            .await?;
        set_local_tenant(&mut *conn, tenant).await?;

        let visible: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM tenant_memberships WHERE tenant_id = $1",
        )
        .bind(tenant)
        .fetch_one(&mut *conn)
        .await?;

        anyhow::Ok(visible.0)
    }
    .await;

    let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;

    assert_eq!(
        test_result?,
        1,
        "same tenant must see its own memberships"
    );

    Ok(())
}
