//! One place that sends every invitation email.
//!
//! With `INVITE_TOKEN_ACCEPT` off (the default) an invite is exactly what it
//! always was: a Firebase email-link sign-in to the site's continue URL.
//! With it on, the email is app-composed (spec §5: inviter, organization and
//! what the recipient is invited to) and sent through the `EmailNotifier`
//! (Resend), carrying `{app_origin}/accept-invite/{raw_token}`.

use std::sync::Arc;

use sqlx::PgPool;
use uuid::Uuid;

use crate::services::invitations::{EmailLinkSender, SendError};
use crate::services::invite_email::{build_invite_email, InviteEmailContext, InviteEmailKind};
use crate::services::notifications::{EmailNotifier, NotifyError};

#[derive(Clone)]
pub struct InviteMailer {
    pub link_sender: Arc<dyn EmailLinkSender>,
    pub notifier: Arc<dyn EmailNotifier>,
    /// The `INVITE_TOKEN_ACCEPT` decision for this request.
    pub token_accept: bool,
}

/// Who invited whom to what, resolved to display names only when an
/// app-composed email is actually sent.
#[derive(Debug, Clone)]
pub struct InviteFacts {
    pub tenant_id: Uuid,
    pub inviter_user_id: Uuid,
    pub course_id: Option<Uuid>,
    pub student_user_id: Option<Uuid>,
    /// Tenant role code for member invites (`teacher`, `ta`, `org_admin`, …).
    pub role: Option<String>,
    /// `None` for invitations that never expire (member/parent/owner).
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, thiserror::Error)]
pub enum DeliveryError {
    #[error("{0}")]
    Link(#[from] SendError),
    #[error("{0}")]
    Email(#[from] NotifyError),
    #[error("invite details lookup failed: {0}")]
    Db(#[from] sqlx::Error),
    #[error("no invite token to put in the accept link")]
    MissingToken,
}

/// The email kind for a course invitation with this course role.
pub fn course_invite_kind(role: &str) -> InviteEmailKind {
    match role {
        "teacher" => InviteEmailKind::CourseTeacher,
        "ta" => InviteEmailKind::CourseTa,
        _ => InviteEmailKind::CourseStudent,
    }
}

impl InviteMailer {
    /// Production mailer: the flag is read from the environment.
    pub fn from_env(
        link_sender: Arc<dyn EmailLinkSender>,
        notifier: Arc<dyn EmailNotifier>,
    ) -> Self {
        Self {
            link_sender,
            notifier,
            token_accept: crate::services::invite_flags::invite_token_accept_enabled(),
        }
    }

    /// The pre-token-accept behavior only (Firebase email link); used by
    /// test routers that predate the flag.
    pub fn firebase_only(link_sender: Arc<dyn EmailLinkSender>) -> Self {
        Self {
            link_sender,
            notifier: Arc::new(crate::services::notifications::mock::MockEmailNotifier::new()),
            token_accept: false,
        }
    }

    /// Send one invitation to `to`. Flag off: Firebase email link to
    /// `firebase_continue_url`, byte-for-byte as before. Flag on: the
    /// contextual email of `kind` with an accept link built from `raw_token`.
    #[allow(clippy::too_many_arguments)]
    pub async fn deliver(
        &self,
        pool: &PgPool,
        app_origin: &str,
        to: &str,
        firebase_continue_url: &str,
        raw_token: Option<&str>,
        kind: InviteEmailKind,
        facts: &InviteFacts,
    ) -> Result<(), DeliveryError> {
        if !self.token_accept {
            self.link_sender
                .send_invite(to, firebase_continue_url)
                .await?;
            return Ok(());
        }
        let raw_token = raw_token.ok_or(DeliveryError::MissingToken)?;
        let accept_url = format!(
            "{}/accept-invite/{}",
            app_origin.trim_end_matches('/'),
            raw_token
        );
        let names = lookup_names(pool, facts).await?;
        let expiry = facts
            .expires_at
            .map(|at| at.format("%-d %B %Y").to_string());
        let email = build_invite_email(
            kind,
            &InviteEmailContext {
                inviter: &names.inviter,
                org: &names.org,
                course: names.course.as_deref(),
                role: facts.role.as_deref(),
                student: names.student.as_deref(),
                accept_url: &accept_url,
                expiry: expiry.as_deref(),
            },
        );
        self.notifier
            .send_email(to, &email.subject, &email.html, &email.text)
            .await?;
        Ok(())
    }
}

struct Names {
    inviter: String,
    org: String,
    course: Option<String>,
    student: Option<String>,
}

/// Display names for the email, read under the inviter's request GUCs so the
/// tenant/course RLS policies admit the rows.
async fn lookup_names(pool: &PgPool, facts: &InviteFacts) -> sqlx::Result<Names> {
    let mut tx =
        crate::db::begin_with_context(pool, facts.inviter_user_id, Some(facts.tenant_id)).await?;
    let (inviter, org, course, student): (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT
            (SELECT COALESCE(NULLIF(btrim(display_name), ''), email::text)
               FROM users WHERE id = $1),
            (SELECT name FROM tenants WHERE id = $2),
            (SELECT title FROM courses WHERE id = $3),
            (SELECT COALESCE(NULLIF(btrim(display_name), ''), email::text)
               FROM users WHERE id = $4)",
    )
    .bind(facts.inviter_user_id)
    .bind(facts.tenant_id)
    .bind(facts.course_id)
    .bind(facts.student_user_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Names {
        inviter: inviter.unwrap_or_else(|| "Someone".into()),
        org: org.unwrap_or_else(|| "your academy".into()),
        course,
        student,
    })
}
