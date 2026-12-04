// crates/backend/src/handlers/member_invitations.rs
//
// Admin tenant member-invitation endpoints (org-admin / platform-admin only).
//
// A member invitation issues (or re-activates) a `tenant_memberships` seat for
// an email under a role. The TENANT-WIDE seat cap check and pending-invitation
// reservation happen atomically behind the tenant row lock in
// `db::member_invitations::create_invitation_with_seat_reservation`.
//
// The invited account is JIT-provisioned on first sign-in, at which point
// `accept_tenant_invitations_for_email` (re)activates the membership.
use axum::extract::{Extension, Path, State};
use axum::{routing, Json, Router};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

/// Stable machine code returned (as the `ApiError::Conflict` reason) when the
/// tenant-wide seat cap blocks a seat-consuming action. Shared so both this
/// handler and `handlers::admin::patch_membership` surface the SAME code.
pub use crate::db::seats::SEAT_LIMIT_REACHED;

// ===========================================================================
// DTOs
// ===========================================================================

#[derive(Serialize)]
pub struct InvitationDto {
    pub id: Uuid,
    pub email: String,
    pub role: String,
    pub status: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    /// Organization-entered enrollment number (student invitations only).
    pub enrollment_number: Option<String>,
    /// Set only on the create response: whether the invitation email went out.
    /// `false` means the invitation is saved and still works (the invitee
    /// joins on first sign-in with this email) but nobody was notified.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email_sent: Option<bool>,
}

#[derive(Deserialize)]
pub struct CreateMemberInvitation {
    pub email: String,
    pub role: String,
    /// Students only: the organization's enrollment number for this person.
    #[serde(default)]
    pub enrollment_number: Option<String>,
}

// ===========================================================================
// Authorization
// ===========================================================================

/// org_admin OR platform admin.
fn is_org_admin(ctx: &RequestContext) -> bool {
    ctx.can_manage_members()
}

/// Validate the requested role against the tenant_invitations CHECK constraint.
fn valid_role(role: &str) -> bool {
    matches!(role, "org_admin" | "teacher" | "ta" | "student" | "parent")
}

/// Trim + lowercase the invited address and reject an implausible one. The
/// column is CITEXT with no format CHECK and the pending row RESERVES A SEAT,
/// so an unsendable address would otherwise consume a seat until an admin
/// noticed and revoked it.
fn normalize_email(raw: &str) -> Result<String, ApiError> {
    let email = raw.trim().to_lowercase();
    let bad_chars = email
        .bytes()
        .any(|b| b.is_ascii_whitespace() || b.is_ascii_control());
    if email.is_empty() || email.len() > 254 || bad_chars {
        return Err(ApiError::Validation("email_invalid".into()));
    }
    let mut parts = email.split('@');
    let local = parts.next().unwrap_or_default();
    let domain = parts.next().unwrap_or_default();
    let shaped = !local.is_empty()
        && local.len() <= 64
        && domain.len() <= 253
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && parts.next().is_none();
    if !shaped {
        return Err(ApiError::Validation("email_invalid".into()));
    }
    Ok(email)
}

// ===========================================================================
// Routers
// ===========================================================================

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/admin/member-invitations",
            routing::post(create_member_invitation).get(list_member_invitations),
        )
        .route(
            "/v1/admin/member-invitations/{id}",
            routing::delete(revoke_member_invitation),
        )
}

#[doc(hidden)]
pub fn router_for_tests(
    pool: PgPool,
    sender: std::sync::Arc<dyn crate::services::invitations::EmailLinkSender>,
    app_origin: String,
) -> Router {
    router_for_tests_with_mailer(
        pool,
        crate::services::invite_delivery::InviteMailer::firebase_only(sender),
        app_origin,
    )
}

/// Like [`router_for_tests`] with an explicit mailer (both flag states).
#[doc(hidden)]
pub fn router_for_tests_with_mailer(
    pool: PgPool,
    mailer: crate::services::invite_delivery::InviteMailer,
    app_origin: String,
) -> Router {
    let state = TestState {
        pool,
        mailer,
        app_origin,
    };
    Router::new()
        .route(
            "/v1/admin/member-invitations",
            routing::post(create_member_invitation_t).get(list_member_invitations_t),
        )
        .route(
            "/v1/admin/member-invitations/{id}",
            routing::delete(revoke_member_invitation_t),
        )
        .with_state(state)
}

#[derive(Clone)]
struct TestState {
    pool: PgPool,
    mailer: crate::services::invite_delivery::InviteMailer,
    app_origin: String,
}

// ===========================================================================
// Production handlers
// ===========================================================================

async fn create_member_invitation(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(b): Json<CreateMemberInvitation>,
) -> Result<Json<InvitationDto>, ApiError> {
    create_inner(
        &s.pool,
        &crate::services::invite_delivery::InviteMailer::from_env(
            s.email_link_sender.clone(),
            s.email_notifier.clone(),
        ),
        &s.app_origin,
        &ctx,
        b,
    )
    .await
}

async fn list_member_invitations(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Vec<InvitationDto>>, ApiError> {
    list_inner(&s.pool, &ctx).await
}

async fn revoke_member_invitation(
    State(s): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    revoke_inner(&s.pool, &ctx, id).await
}

// ===========================================================================
// Test wrappers
// ===========================================================================

async fn create_member_invitation_t(
    State(s): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Json(b): Json<CreateMemberInvitation>,
) -> Result<Json<InvitationDto>, ApiError> {
    create_inner(&s.pool, &s.mailer, &s.app_origin, &ctx, b).await
}

async fn list_member_invitations_t(
    State(s): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Vec<InvitationDto>>, ApiError> {
    list_inner(&s.pool, &ctx).await
}

async fn revoke_member_invitation_t(
    State(s): State<TestState>,
    Extension(ctx): Extension<RequestContext>,
    Path(id): Path<Uuid>,
) -> Result<axum::http::StatusCode, ApiError> {
    revoke_inner(&s.pool, &ctx, id).await
}

// ===========================================================================
// Inner logic
// ===========================================================================

async fn create_inner(
    pool: &PgPool,
    mailer: &crate::services::invite_delivery::InviteMailer,
    app_origin: &str,
    ctx: &RequestContext,
    b: CreateMemberInvitation,
) -> Result<Json<InvitationDto>, ApiError> {
    if !is_org_admin(ctx) {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("no tenant".into()))?;

    // Validate the address BEFORE the seat is reserved.
    let email = normalize_email(&b.email)?;

    // Validate the role against the CHECK constraint.
    if !valid_role(&b.role) {
        return Err(ApiError::BadRequest(format!("invalid role: {}", b.role)));
    }
    if b.role == "org_admin" && !ctx.owns_organization() {
        return Err(ApiError::Forbidden);
    }
    let enrollment_number = match b.enrollment_number.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            if b.role != "student" {
                return Err(ApiError::Validation(
                    "enrollment_number_only_for_students".into(),
                ));
            }
            Some(
                crate::services::validate::normalize_enrollment_number(raw)
                    .map_err(|code| ApiError::Validation(code.into()))?,
            )
        }
        _ => None,
    };

    let invitation = match db::member_invitations::create_invitation_with_seat_reservation(
        pool,
        tenant_id,
        &email,
        &b.role,
        ctx.user_id,
        enrollment_number.as_deref(),
        mailer.token_accept,
    )
    .await
    .map_err(|e| {
        if db::org_enrollment::is_unique_violation(&e) {
            ApiError::Conflict("enrollment_number_taken".into())
        } else {
            ApiError::Internal(e.to_string())
        }
    })? {
        db::member_invitations::SeatReservationOutcome::Reserved(invitation) => invitation,
        db::member_invitations::SeatReservationOutcome::SeatLimitReached => {
            return Err(ApiError::Conflict(SEAT_LIMIT_REACHED.into()));
        }
        db::member_invitations::SeatReservationOutcome::EnrollmentNumberTaken => {
            return Err(ApiError::Conflict("enrollment_number_taken".into()));
        }
    };
    if invitation.role != b.role {
        return Err(ApiError::Conflict(
            "pending_invitation_role_conflict".into(),
        ));
    }
    let same_number = match (&invitation.enrollment_number, &enrollment_number) {
        (Some(existing), Some(requested)) => existing.eq_ignore_ascii_case(requested),
        (None, None) => true,
        _ => false,
    };
    if !same_number {
        return Err(ApiError::Conflict(
            "pending_invitation_enrollment_number_conflict".into(),
        ));
    }

    // Audit-log the creation in its own GUC-scoped tx.
    {
        let mut tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
        db::audit::emit_audit_event(
            &mut tx,
            tenant_id,
            ctx.user_id,
            "member_invitation.create",
            "tenant_invitation",
            invitation.id,
            None,
        )
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
        tx.commit()
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    }

    // Send the Firebase email-link sign-in, mirroring parent/course invitations:
    // the continue URL is built from `app_origin`.
    //
    // The email is only a notification: acceptance happens on the invitee's
    // first sign-in with this address (JIT), whether or not it arrived. So a
    // failed send (e.g. Firebase's daily email quota) keeps the invitation and
    // tells the admin, who can revoke it from the pending list to free the seat.
    let continue_url = format!("{}/accept-invite", app_origin.trim_end_matches('/'));
    let email_sent = match mailer
        .deliver(
            pool,
            app_origin,
            &email,
            &continue_url,
            invitation.raw_token.as_deref(),
            crate::services::invite_email::InviteEmailKind::OrgMember,
            &crate::services::invite_delivery::InviteFacts {
                tenant_id,
                inviter_user_id: ctx.user_id,
                course_id: None,
                student_user_id: None,
                role: Some(invitation.role.clone()),
                expires_at: None,
            },
        )
        .await
    {
        Ok(()) => true,
        Err(send_err) => {
            tracing::warn!(
                invitation_id = %invitation.id,
                error = %send_err,
                "member invitation email send failed; invitation kept, admin told to notify the invitee"
            );
            false
        }
    };

    Ok(Json(InvitationDto {
        id: invitation.id,
        email: invitation.email,
        role: invitation.role,
        status: invitation.status,
        created_at: invitation.created_at,
        enrollment_number: invitation.enrollment_number,
        email_sent: Some(email_sent),
    }))
}

async fn list_inner(
    pool: &PgPool,
    ctx: &RequestContext,
) -> Result<Json<Vec<InvitationDto>>, ApiError> {
    if !is_org_admin(ctx) {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("no tenant".into()))?;
    let rows = db::member_invitations::list_invitations(pool, tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(
        rows.into_iter()
            .map(|r| InvitationDto {
                id: r.id,
                email: r.email,
                role: r.role,
                status: r.status,
                created_at: r.created_at,
                enrollment_number: r.enrollment_number,
                email_sent: None,
            })
            .collect(),
    ))
}

async fn revoke_inner(
    pool: &PgPool,
    ctx: &RequestContext,
    id: Uuid,
) -> Result<axum::http::StatusCode, ApiError> {
    if !is_org_admin(ctx) {
        return Err(ApiError::Forbidden);
    }
    let tenant_id = ctx
        .tenant_id
        .ok_or_else(|| ApiError::BadRequest("no tenant".into()))?;
    let outcome = db::member_invitations::revoke_invitation(pool, tenant_id, id, ctx.user_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    match outcome {
        db::member_invitations::RevokeInvitationOutcome::Revoked => {}
        db::member_invitations::RevokeInvitationOutcome::NotFound => {
            return Err(ApiError::NotFound)
        }
        db::member_invitations::RevokeInvitationOutcome::PrivilegedRole => {
            return Err(ApiError::Forbidden)
        }
    }
    // Audit-log the revoke in its own GUC-scoped tx.
    let mut tx = db::begin_with_context(pool, ctx.user_id, Some(tenant_id))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    db::audit::emit_audit_event(
        &mut tx,
        tenant_id,
        ctx.user_id,
        "member_invitation.revoke",
        "tenant_invitation",
        id,
        None,
    )
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(axum::http::StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::{normalize_email, valid_role};

    #[test]
    fn normalize_email_trims_lowercases_and_rejects_junk() {
        let ok = normalize_email("  Ada@Example.COM ").expect("plain address");
        assert_eq!(ok, "ada@example.com");

        for bad in [
            "",
            "   ",
            "no-at-sign",
            "@example.com",
            "ada@localhost",
            "ada@@example.com",
            "ada example@example.com",
            "ada@.com",
        ] {
            assert!(
                normalize_email(bad).is_err(),
                "{bad:?} should be rejected before a seat is reserved"
            );
        }
    }

    #[test]
    fn valid_role_accepts_known_roles() {
        for r in ["org_admin", "teacher", "ta", "student", "parent"] {
            assert!(valid_role(r), "{r} should be valid");
        }
    }

    #[test]
    fn valid_role_rejects_unknown() {
        assert!(!valid_role("org_owner"));
        assert!(!valid_role("superuser"));
        assert!(!valid_role(""));
    }
}
