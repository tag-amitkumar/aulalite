// tools/aulalite-admin/src/main.rs
use anyhow::{anyhow, Context, Result};
use clap::{Parser, Subcommand};
use sqlx::postgres::PgPoolOptions;

#[derive(Parser)]
#[command(name = "aulalite-admin", version)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a workspace (organization) and assign an existing user as its
    /// organization owner. `--status trialing` (default) starts the standard
    /// 14-day trial; `--status active` creates an active subscription with no
    /// trial end.
    CreateTenant {
        #[arg(long)]
        slug: String,
        #[arg(long)]
        name: String,
        // Keep --admin-email for backwards-compatible operator scripts while
        // exposing the role-correct --owner-email spelling for new usage.
        #[arg(long, alias = "owner-email")]
        admin_email: String,
        /// Organization status: `active` or `trialing`.
        #[arg(long, default_value = "trialing")]
        status: String,
        /// Organization type: educational_institution, coaching_centre,
        /// independent_tutor or other.
        #[arg(long, default_value = "educational_institution")]
        organization_type: String,
    },
    /// Promote a user to platform super admin.
    PromotePlatformAdmin {
        #[arg(long)]
        email: String,
    },
}

/// Mirrors the `tenants.organization_type` CHECK constraint.
const ORGANIZATION_TYPES: [&str; 4] = [
    "educational_institution",
    "coaching_centre",
    "independent_tutor",
    "other",
];

/// Reject bad flag values before touching the database.
fn validate(cmd: &Cmd) -> Result<()> {
    if let Cmd::CreateTenant {
        status,
        organization_type,
        ..
    } = cmd
    {
        if !matches!(status.as_str(), "active" | "trialing") {
            return Err(anyhow!("--status must be 'active' or 'trialing'"));
        }
        if !ORGANIZATION_TYPES.contains(&organization_type.as_str()) {
            return Err(anyhow!(
                "--organization-type must be one of: {}",
                ORGANIZATION_TYPES.join(", ")
            ));
        }
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    validate(&cli.cmd)?;
    // This bootstrap utility performs schema-owner-only provisioning. Never
    // point it at the request-traffic role: production deliberately grants
    // `aulalite_app` no direct organization-owner mutation authority.
    let database_url = std::env::var("MIGRATION_DATABASE_URL")
        .context("MIGRATION_DATABASE_URL (the schema-owner connection) must be set")?;
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url)
        .await?;

    match cli.cmd {
        Cmd::CreateTenant {
            slug,
            name,
            admin_email,
            status,
            organization_type,
        } => {
            let mut tx = pool.begin().await?;

            let user_id: Option<uuid::Uuid> = sqlx::query_scalar(
                "SELECT id FROM users
                      WHERE email = $1::citext
                        AND deleted_at IS NULL
                        AND identity_kind = 'global'
                        AND identity_tenant_id IS NULL",
            )
            .bind(&admin_email)
            .fetch_optional(&mut *tx)
            .await?;

            let user_id = user_id.ok_or_else(|| {
                anyhow!("no user with email {admin_email}; have them sign up first, then re-run")
            })?;

            // An `active` organization is a real, running organization: its
            // subscription is active with no trial end, so it never locks when
            // a trial window would have closed. `trialing` keeps the 14-day trial.
            let tenant_id: uuid::Uuid = sqlx::query_scalar(
                "INSERT INTO tenants (slug, name, status, trial_ends_at, organization_type)
                 VALUES ($1, $2, $3,
                         CASE WHEN $3 = 'active' THEN NULL ELSE now() + interval '14 days' END,
                         $4)
                 RETURNING id",
            )
            .bind(&slug)
            .bind(&name)
            .bind(&status)
            .bind(&organization_type)
            .fetch_one(&mut *tx)
            .await?;

            sqlx::query(
                "INSERT INTO tenant_memberships (tenant_id, user_id, role, status)
                 VALUES ($1, $2, 'org_owner', 'active')",
            )
            .bind(tenant_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "INSERT INTO subscriptions (
                     tenant_id, plan_id, status, trial_ends_at, overage_behavior
                 ) VALUES (
                     $1, 'starter', $2,
                     CASE WHEN $2 = 'active' THEN NULL ELSE now() + interval '14 days' END,
                     'block'
                 )",
            )
            .bind(tenant_id)
            .bind(&status)
            .execute(&mut *tx)
            .await?;

            tx.commit().await?;
            let subscription = if status == "active" {
                "active, no trial end"
            } else {
                "14-day trial"
            };
            println!(
                "Created {status} {organization_type} tenant {slug} ({tenant_id}) with organization owner {admin_email} (subscription: {subscription})"
            );
        }
        Cmd::PromotePlatformAdmin { email } => {
            let mut tx = pool.begin().await?;
            let candidates: Vec<uuid::Uuid> = sqlx::query_scalar(
                "SELECT id
                   FROM users
                  WHERE email = $1::citext
                    AND deleted_at IS NULL
                    AND identity_kind = 'global'
                    AND identity_tenant_id IS NULL
                  FOR UPDATE",
            )
            .bind(&email)
            .fetch_all(&mut *tx)
            .await?;

            let [user_id] = candidates.as_slice() else {
                if candidates.is_empty() {
                    return Err(anyhow!("no live global user with email {email}"));
                }
                return Err(anyhow!(
                    "multiple live global users share {email}; refusing ambiguous platform promotion"
                ));
            };

            let updated = sqlx::query("UPDATE users SET is_platform_admin = TRUE WHERE id = $1")
                .bind(user_id)
                .execute(&mut *tx)
                .await?;
            if updated.rows_affected() != 1 {
                return Err(anyhow!("no user with email {email}"));
            }

            tx.commit().await?;

            println!("Promoted {email} to platform admin");
        }
    }

    Ok(())
}
