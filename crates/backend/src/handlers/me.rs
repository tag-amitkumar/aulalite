use axum::extract::{Extension, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::context::RequestContext;
use crate::db;
use crate::error::ApiError;
use crate::AppState;

#[derive(Serialize)]
pub struct MeResponse {
    pub user_id: uuid::Uuid,
    pub firebase_uid: String,
    pub email: String,
    pub display_name: Option<String>,
    pub tenant_id: Option<uuid::Uuid>,
    pub tenant_role: Option<core_types::TenantRole>,
    pub is_platform_admin: bool,
}

pub async fn me(Extension(ctx): Extension<RequestContext>) -> Result<Json<MeResponse>, ApiError> {
    Ok(Json(MeResponse {
        user_id: ctx.user_id,
        firebase_uid: ctx.firebase_uid,
        email: ctx.email,
        display_name: ctx.display_name,
        tenant_id: ctx.tenant_id,
        tenant_role: ctx.tenant_role,
        is_platform_admin: ctx.is_platform_admin,
    }))
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct MyWorkspace {
    pub tenant_id: Uuid,
    pub name: String,
    pub slug: String,
    pub role: String,
    pub current: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct MyWorkspacesResponse {
    pub current_tenant_id: Option<Uuid>,
    pub workspaces: Vec<MyWorkspace>,
}

/// Returns only ACTIVE tenant memberships for the signed-in user. The narrow
/// DB function can read tenant display names across those memberships without
/// granting a platform admin implicit tenant access.
pub async fn my_workspaces(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<MyWorkspacesResponse>, ApiError> {
    let mut tx = db::begin_with_context(&state.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows: Vec<(Uuid, String, String, String)> =
        sqlx::query_as("SELECT tenant_id, name, slug, role FROM list_my_workspaces()")
            .fetch_all(&mut *tx)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;

    Ok(Json(MyWorkspacesResponse {
        current_tenant_id: ctx.tenant_id,
        workspaces: rows
            .into_iter()
            .map(|(tenant_id, name, slug, role)| MyWorkspace {
                tenant_id,
                name,
                slug,
                role,
                current: Some(tenant_id) == ctx.tenant_id,
            })
            .collect(),
    }))
}

#[derive(Serialize)]
pub struct MyCourse {
    pub course_id: Uuid,
    pub slug: String,
    pub title: String,
    pub status: String,
    pub role: String,
    pub next_session_at: Option<chrono::DateTime<chrono::Utc>>,
}

pub async fn my_courses(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<Vec<MyCourse>>, ApiError> {
    // Wrap reads in a tx with RLS GUCs so this works under the
    // non-superuser `aulalite_app` role (see migration 20260517000020).
    let mut tx = db::begin_with_context(&state.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows: Vec<(
        Uuid,
        String,
        String,
        String,
        String,
        Option<chrono::DateTime<chrono::Utc>>,
    )> = sqlx::query_as(
        r#"
            SELECT
                c.id, c.slug, c.title, c.status,
                cm.role,
                (SELECT MIN(starts_at) FROM live_sessions
                  WHERE course_id = c.id
                    AND starts_at >= now()
                    AND status IN ('scheduled','live')) AS next_session_at
              FROM course_memberships cm
              JOIN courses c ON c.id = cm.course_id
             WHERE cm.user_id = $1 AND cm.status = 'active'
             ORDER BY c.title
            "#,
    )
    .bind(ctx.user_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(
        rows.into_iter()
            .map(
                |(course_id, slug, title, status, role, next_session_at)| MyCourse {
                    course_id,
                    slug,
                    title,
                    status,
                    role,
                    next_session_at,
                },
            )
            .collect(),
    ))
}

#[derive(Serialize)]
pub struct MyActiveSession {
    pub session_id: Uuid,
    pub course_id: Uuid,
    pub title: String,
    pub starts_at: chrono::DateTime<chrono::Utc>,
    pub transport_mode: String,
}

#[derive(Serialize)]
pub struct MyActiveSessionResponse {
    pub active: Option<MyActiveSession>,
}

/// Returns the caller's currently-live session in the active tenant, if
/// any. Lets the UI surface a "you already have a live session in X"
/// banner before the user hits the Start button a second time. Paired
/// with the `live_sessions_one_live_per_user` DB partial unique index
/// for atomic enforcement.
pub async fn my_active_session(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<MyActiveSessionResponse>, ApiError> {
    let row =
        db::live_sessions::find_live_for_user_with_context(&state.pool, ctx.user_id, ctx.tenant_id)
            .await
            .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(MyActiveSessionResponse {
        active: row.map(|r| MyActiveSession {
            session_id: r.id,
            course_id: r.course_id,
            title: r.title,
            starts_at: r.actual_started_at.unwrap_or(r.starts_at),
            transport_mode: r.transport_mode,
        }),
    }))
}

#[derive(Deserialize)]
pub struct ScheduleQuery {
    pub days: Option<i64>,
}
#[derive(Serialize)]
pub struct ScheduleEntry {
    pub session_id: Uuid,
    pub course_id: Uuid,
    pub course_title: String,
    pub title: String,
    pub starts_at: chrono::DateTime<chrono::Utc>,
    pub duration_minutes: i32,
    pub status: String,
}

fn normalize_schedule_days(days: Option<i64>) -> Result<i32, ApiError> {
    let days = days.unwrap_or(30);
    if !(1..=180).contains(&days) {
        return Err(ApiError::BadRequest(
            "days must be between 1 and 180".into(),
        ));
    }
    Ok(days as i32)
}

pub async fn my_schedule(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Query(q): Query<ScheduleQuery>,
) -> Result<Json<Vec<ScheduleEntry>>, ApiError> {
    let days = normalize_schedule_days(q.days)?;
    let mut tx = db::begin_with_context(&state.pool, ctx.user_id, ctx.tenant_id)
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let rows: Vec<(
        Uuid,
        Uuid,
        String,
        String,
        chrono::DateTime<chrono::Utc>,
        i32,
        String,
    )> = sqlx::query_as(
        r#"
            SELECT ls.id, ls.course_id, c.title, ls.title, ls.starts_at,
                   ls.duration_minutes, ls.status
              FROM live_sessions ls
              JOIN course_memberships cm
                ON cm.course_id = ls.course_id
               AND cm.user_id = $1
               AND cm.status = 'active'
              JOIN courses c ON c.id = ls.course_id
             WHERE (ls.starts_at + make_interval(mins => ls.duration_minutes)) >= now()
               AND ls.starts_at <= now() + ($2::int || ' days')::interval
               AND ls.status IN ('scheduled','live')
             ORDER BY ls.starts_at
            "#,
    )
    .bind(ctx.user_id)
    .bind(days)
    .fetch_all(&mut *tx)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    tx.commit()
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(
        rows.into_iter()
            .map(
                |(session_id, course_id, course_title, title, starts_at, dur, status)| {
                    ScheduleEntry {
                        session_id,
                        course_id,
                        course_title,
                        title,
                        starts_at,
                        duration_minutes: dur,
                        status,
                    }
                },
            )
            .collect(),
    ))
}

#[derive(Serialize, Deserialize)]
pub struct PreferencesResponse {
    pub theme: String,
    pub density: String,
    pub tour_dismissed: bool,
}

#[derive(Deserialize)]
pub struct PreferencesPatch {
    pub theme: Option<String>,
    pub density: Option<String>,
    pub tour_dismissed: Option<bool>,
}

const THEMES: [&str; 3] = ["system", "light", "dark"];
const DENSITIES: [&str; 3] = ["compact", "comfortable", "spacious"];

fn validate_preference(
    value: &Option<String>,
    allowed: &[&str],
    field: &str,
) -> Result<(), ApiError> {
    match value {
        Some(v) if !allowed.contains(&v.as_str()) => Err(ApiError::BadRequest(format!(
            "invalid {field} preference `{v}`; expected one of {allowed:?}"
        ))),
        _ => Ok(()),
    }
}

pub async fn my_preferences(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
) -> Result<Json<PreferencesResponse>, ApiError> {
    let (theme, density, tour_dismissed): (String, String, bool) = sqlx::query_as(
        "SELECT theme_preference, density_preference, tour_dismissed FROM users WHERE id = $1",
    )
    .bind(ctx.user_id)
    .fetch_one(&state.pool)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(PreferencesResponse {
        theme,
        density,
        tour_dismissed,
    }))
}

pub async fn patch_my_preferences(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    Json(patch): Json<PreferencesPatch>,
) -> Result<Json<PreferencesResponse>, ApiError> {
    validate_preference(&patch.theme, &THEMES, "theme")?;
    validate_preference(&patch.density, &DENSITIES, "density")?;
    let (theme, density, tour_dismissed): (String, String, bool) = sqlx::query_as(
        "UPDATE users SET theme_preference = COALESCE($2, theme_preference), \
         density_preference = COALESCE($3, density_preference), \
         tour_dismissed = COALESCE($4, tour_dismissed) \
         WHERE id = $1 RETURNING theme_preference, density_preference, tour_dismissed",
    )
    .bind(ctx.user_id)
    .bind(patch.theme)
    .bind(patch.density)
    .bind(patch.tour_dismissed)
    .fetch_one(&state.pool)
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))?;
    Ok(Json(PreferencesResponse {
        theme,
        density,
        tour_dismissed,
    }))
}

#[cfg(test)]
mod tests {
    use super::{normalize_schedule_days, validate_preference, DENSITIES, THEMES};

    #[test]
    fn preference_validation_accepts_known_values_and_none() {
        for theme in ["system", "light", "dark"] {
            assert!(validate_preference(&Some(theme.into()), &THEMES, "theme").is_ok());
        }
        for density in ["compact", "comfortable", "spacious"] {
            assert!(validate_preference(&Some(density.into()), &DENSITIES, "density").is_ok());
        }
        assert!(validate_preference(&None, &THEMES, "theme").is_ok());
    }

    #[test]
    fn preference_validation_rejects_unknown_values() {
        assert!(validate_preference(&Some("midnight".into()), &THEMES, "theme").is_err());
        assert!(validate_preference(&Some("dense".into()), &DENSITIES, "density").is_err());
    }

    #[test]
    fn schedule_days_defaults_to_thirty() {
        assert_eq!(normalize_schedule_days(None).unwrap(), 30);
    }

    #[test]
    fn schedule_days_accepts_bounds() {
        assert_eq!(normalize_schedule_days(Some(1)).unwrap(), 1);
        assert_eq!(normalize_schedule_days(Some(180)).unwrap(), 180);
    }

    #[test]
    fn schedule_days_rejects_zero_negative_and_large_values() {
        assert!(normalize_schedule_days(Some(0)).is_err());
        assert!(normalize_schedule_days(Some(-1)).is_err());
        assert!(normalize_schedule_days(Some(181)).is_err());
    }
}
