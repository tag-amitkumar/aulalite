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
    /// Create a new tenant and assign an existing user as org_admin.
    CreateTenant {
        #[arg(long)]
        slug: String,
        #[arg(long)]
        name: String,
        #[arg(long)]
        admin_email: String,
    },
    /// Promote a user to platform super admin.
    PromotePlatformAdmin {
        #[arg(long)]
        email: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let database_url = std::env::var("DATABASE_URL").context("DATABASE_URL must be set")?;
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect(&database_url)
        .await?;

    match cli.cmd {
        Cmd::CreateTenant {
            slug,
            name,
            admin_email,
        } => {
            let mut tx = pool.begin().await?;

            let user_id: Option<uuid::Uuid> =
                sqlx::query_scalar("SELECT id FROM users WHERE email = $1::citext")
                    .bind(&admin_email)
                    .fetch_optional(&mut *tx)
                    .await?;

            let user_id = user_id.ok_or_else(|| {
                anyhow!("no user with email {admin_email}; have them sign up first, then re-run")
            })?;

            let tenant_id: uuid::Uuid = sqlx::query_scalar(
                "INSERT INTO tenants (slug, name, status) VALUES ($1, $2, 'active') RETURNING id",
            )
            .bind(&slug)
            .bind(&name)
            .fetch_one(&mut *tx)
            .await?;

            sqlx::query(
                "INSERT INTO tenant_memberships (tenant_id, user_id, role, status) VALUES ($1, $2, 'org_admin', 'active')",
            )
            .bind(tenant_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await?;

            tx.commit().await?;
            println!("Created tenant {slug} ({tenant_id}) with org_admin {admin_email}");
        }
        Cmd::PromotePlatformAdmin { email } => {
            let updated =
                sqlx::query("UPDATE users SET is_platform_admin = TRUE WHERE email = $1::citext")
                    .bind(&email)
                    .execute(&pool)
                    .await?;

            if updated.rows_affected() == 0 {
                return Err(anyhow!("no user with email {email}"));
            }

            println!("Promoted {email} to platform admin");
        }
    }

    Ok(())
}
