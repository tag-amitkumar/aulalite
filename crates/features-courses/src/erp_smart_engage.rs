// crates/features-courses/src/erp_smart_engage.rs
//! AulaLite ERP — engagement + governance surfaces (`/v1/engage/*`,
//! `/v1/gov/*`, `/v1/bi/*`, mirroring
//! `crates/backend/src/handlers/erp_engage.rs`): WhatsApp templates + sends +
//! prefs, dunning rules + runs, finance period locks, the consent registry,
//! saved BI dashboards, vendor DPAs and the UDISE export.
//!
//! Follows the erp_finance panel conventions: lenient DTO mirrors
//! (`#[serde(default)]` on every field), `limit + 1` pagers, two-step
//! destructive confirms, inline numeric/JSON validation, and pure helpers
//! that stay SSR-testable.

use crate::api::{fetch_json, use_api, ApiContext, ApiError};
use crate::erp_finance::{is_valid_ymd, q};
use design_system::kinetics_ui::{DataTable, DataTableColumn, DataTableRow};
use design_system::{Button, ButtonSize, ButtonVariant, Card, EmptyState, Input, SkeletonLine};
use dioxus::prelude::*;
use serde_json::Value;

const LIST_LIMIT: i64 = 20;

fn page(limit: i64, offset: i64) -> String {
    format!("limit={limit}&offset={offset}")
}

// ---------------------------------------------------------------------------
// DTO mirrors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct WaTemplateDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub body_text: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct WaOutboxDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub to_phone: String,
    #[serde(default)]
    pub template: String,
    #[serde(default)]
    pub params: Value,
    #[serde(default)]
    pub event_kind: String,
    #[serde(default)]
    pub related_id: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub provider_msg_id: Option<String>,
    #[serde(default)]
    pub scheduled_at: String,
    #[serde(default)]
    pub sent_at: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct WaPrefsDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub opted_out: bool,
    #[serde(default)]
    pub quiet_hours: Value,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct DunningRuleDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub min_days_overdue: i32,
    #[serde(default)]
    pub max_days: Option<i32>,
    #[serde(default)]
    pub channel: String,
    #[serde(default)]
    pub template: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct DunningRunDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub rule_id: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub stats: Value,
    #[serde(default)]
    pub created_by: Option<String>,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct PeriodLockDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub academic_year_id: String,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub locked_by: Option<String>,
    #[serde(default)]
    pub locked_at: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct ConsentDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub purpose: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub recorded_at: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct DashboardDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub definition: Value,
    #[serde(default)]
    pub created_by: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct VendorDpaDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub signed_on: Option<String>,
    #[serde(default)]
    pub expires_on: Option<String>,
    #[serde(default)]
    pub doc_key: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

// ---------------------------------------------------------------------------
// Fetch helpers
// ---------------------------------------------------------------------------

pub async fn list_templates(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<WaTemplateDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/engage/templates?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
struct CreateTemplateBody<'a> {
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    lang: Option<&'a str>,
    category: &'a str,
    body_text: &'a str,
}

pub async fn create_template(
    cx: &ApiContext,
    name: &str,
    lang: Option<&str>,
    category: &str,
    body_text: &str,
) -> Result<WaTemplateDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/engage/templates",
        Some(&CreateTemplateBody {
            name,
            lang: lang.filter(|l| !l.is_empty()),
            category,
            body_text,
        }),
    )
    .await
}

pub async fn delete_template(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(
        cx,
        "DELETE",
        &format!("/v1/engage/templates/{id}"),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
struct SendWaBody<'a> {
    to: &'a str,
    template: &'a str,
    params: &'a [String],
}

pub async fn send_wa(
    cx: &ApiContext,
    to: &str,
    template: &str,
    params: &[String],
) -> Result<WaOutboxDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/engage/send",
        Some(&SendWaBody {
            to,
            template,
            params,
        }),
    )
    .await
}

pub async fn get_own_prefs(cx: &ApiContext) -> Result<Option<WaPrefsDto>, ApiError> {
    fetch_json(cx, "GET", "/v1/engage/prefs", None::<&()>).await
}

#[derive(serde::Serialize)]
struct UpsertPrefsBody<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    lang: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    opted_out: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    quiet_hours: Option<&'a Value>,
}

pub async fn upsert_own_prefs(
    cx: &ApiContext,
    lang: Option<&str>,
    opted_out: Option<bool>,
    quiet_hours: Option<&Value>,
) -> Result<WaPrefsDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/engage/prefs",
        Some(&UpsertPrefsBody {
            lang: lang.filter(|l| !l.is_empty()),
            opted_out,
            quiet_hours,
        }),
    )
    .await
}

pub async fn list_dunning_rules(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<DunningRuleDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/engage/dunning-rules?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
struct CreateRuleBody<'a> {
    name: &'a str,
    min_days_overdue: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_days: Option<i32>,
    channel: &'a str,
    template: &'a str,
}

pub async fn create_dunning_rule(
    cx: &ApiContext,
    name: &str,
    min_days_overdue: i32,
    max_days: Option<i32>,
    channel: &str,
    template: &str,
) -> Result<DunningRuleDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/engage/dunning-rules",
        Some(&CreateRuleBody {
            name,
            min_days_overdue,
            max_days,
            channel,
            template,
        }),
    )
    .await
}

pub async fn delete_dunning_rule(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(
        cx,
        "DELETE",
        &format!("/v1/engage/dunning-rules/{id}"),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
struct RunDunningBody<'a> {
    rule_id: &'a str,
}

pub async fn run_dunning(cx: &ApiContext, rule_id: &str) -> Result<DunningRunDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/engage/dunning/run",
        Some(&RunDunningBody { rule_id }),
    )
    .await
}

pub async fn list_dunning_runs(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<DunningRunDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/engage/dunning/runs?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

pub async fn list_period_locks(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<PeriodLockDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/gov/period-locks?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
struct UpsertLockBody<'a> {
    academic_year_id: &'a str,
}

pub async fn upsert_period_lock(
    cx: &ApiContext,
    academic_year_id: &str,
) -> Result<PeriodLockDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/gov/period-locks",
        Some(&UpsertLockBody { academic_year_id }),
    )
    .await
}

pub async fn set_period_lock(
    cx: &ApiContext,
    id: &str,
    locked: bool,
) -> Result<PeriodLockDto, ApiError> {
    let suffix = if locked { "lock" } else { "unlock" };
    fetch_json(
        cx,
        "POST",
        &format!("/v1/gov/period-locks/{id}/{suffix}"),
        Some(&serde_json::json!({})),
    )
    .await
}

pub async fn list_consents(
    cx: &ApiContext,
    user_id: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<ConsentDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(u) = user_id.filter(|u| !u.is_empty()) {
        qstr.push_str(&format!("&user_id={}", q(u)));
    }
    fetch_json(cx, "GET", &format!("/v1/gov/consents?{qstr}"), None::<&()>).await
}

#[derive(serde::Serialize)]
struct UpsertConsentBody<'a> {
    purpose: &'a str,
    status: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    user_id: Option<&'a str>,
}

pub async fn upsert_consent(
    cx: &ApiContext,
    purpose: &str,
    status: &str,
    user_id: Option<&str>,
) -> Result<ConsentDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/gov/consents",
        Some(&UpsertConsentBody {
            purpose,
            status,
            user_id: user_id.filter(|u| !u.is_empty()),
        }),
    )
    .await
}

pub async fn list_dashboards(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<DashboardDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/bi/dashboards?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
struct CreateDashboardBody<'a> {
    name: &'a str,
    definition: &'a Value,
}

pub async fn create_dashboard(
    cx: &ApiContext,
    name: &str,
    definition: &Value,
) -> Result<DashboardDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/bi/dashboards",
        Some(&CreateDashboardBody { name, definition }),
    )
    .await
}

pub async fn delete_dashboard(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(
        cx,
        "DELETE",
        &format!("/v1/bi/dashboards/{id}"),
        None::<&()>,
    )
    .await
}

pub async fn list_vendor_dpas(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<VendorDpaDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/gov/vendor-dpas?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
struct CreateDpaBody<'a> {
    vendor: &'a str,
    scope: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    signed_on: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_on: Option<&'a str>,
}

pub async fn create_vendor_dpa(
    cx: &ApiContext,
    vendor: &str,
    scope: &str,
    signed_on: Option<&str>,
    expires_on: Option<&str>,
) -> Result<VendorDpaDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/gov/vendor-dpas",
        Some(&CreateDpaBody {
            vendor,
            scope,
            signed_on: signed_on.filter(|d| !d.is_empty()),
            expires_on: expires_on.filter(|d| !d.is_empty()),
        }),
    )
    .await
}

pub async fn delete_vendor_dpa(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(
        cx,
        "DELETE",
        &format!("/v1/gov/vendor-dpas/{id}"),
        None::<&()>,
    )
    .await
}

pub async fn udise_export(
    cx: &ApiContext,
    academic_year_id: Option<&str>,
) -> Result<Value, ApiError> {
    let suffix = match academic_year_id.filter(|y| !y.is_empty()) {
        Some(y) => format!("?academic_year_id={}", q(y)),
        None => String::new(),
    };
    fetch_json(
        cx,
        "GET",
        &format!("/v1/gov/udise/export{suffix}"),
        None::<&()>,
    )
    .await
}

// ---------------------------------------------------------------------------
// Pure helpers (SSR-testable)
// ---------------------------------------------------------------------------

pub fn is_valid_uuid(raw: &str) -> bool {
    uuid::Uuid::parse_str(raw.trim()).is_ok()
}

pub fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

pub fn trunc(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let head: String = s.chars().take(n).collect();
        format!("{head}…")
    }
}

pub fn json_pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

/// E.164-ish destination check: `+` followed by 7-31 digits.
pub fn is_valid_phone(raw: &str) -> bool {
    let v = raw.trim();
    let digits = v.strip_prefix('+').unwrap_or(v);
    (7..=31).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Highest positional `{{N}}` marker in a WhatsApp template body — mirrors
/// the backend helper so the form can pre-validate the params count.
pub fn template_var_count(body: &str) -> usize {
    let mut max = 0usize;
    let mut rest = body;
    while let Some(start) = rest.find("{{") {
        let Some(end_rel) = rest[start + 2..].find("}}") else {
            break;
        };
        let inner = &rest[start + 2..start + 2 + end_rel];
        if let Ok(n) = inner.trim().parse::<usize>() {
            max = max.max(n);
        }
        rest = &rest[start + 2 + end_rel + 2..];
    }
    max
}

/// `params json` textarea -> positional string array.
pub fn params_from_json(raw: &str) -> Result<Vec<String>, String> {
    let v: Value = serde_json::from_str(raw.trim()).map_err(|e| e.to_string())?;
    let arr = v.as_array().ok_or("params must be a JSON array")?;
    arr.iter()
        .map(|item| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| "every param must be a string".to_string())
        })
        .collect()
}

/// Quiet hours must be a JSON object, e.g. `{"start":"22:00","end":"07:00"}`.
pub fn quiet_hours_from_json(raw: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(raw.trim()).map_err(|e| e.to_string())?;
    if v.is_object() {
        Ok(v)
    } else {
        Err("quiet hours must be a JSON object".into())
    }
}

/// One-line summary of a dunning run's stats blob.
pub fn dunning_stats_text(stats: &Value) -> String {
    let g = |k: &str| stats.get(k).and_then(Value::as_i64).unwrap_or(0);
    format!(
        "scanned {} · queued {} · no phone {} · opted out {}",
        g("scanned"),
        g("queued"),
        g("skipped_no_phone"),
        g("skipped_opted_out")
    )
}

/// Card for the latest run result.
pub fn dunning_run_view(run: &DunningRunDto) -> Element {
    let summary = dunning_stats_text(&run.stats);
    rsx! {
        Card {
            div { class: "erp-detail",
                h3 { "Run {short_id(&run.id)}" }
                p { class: "muted", "rule {short_id(&run.rule_id)} · status {run.status}" }
                p { class: "muted", "{summary}" }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

/// Engagement + governance hub: WhatsApp templates/sends/prefs, dunning
/// rules + runs, period locks, consents, BI dashboards, vendor DPAs and the
/// UDISE export.
#[component]
pub fn EngageSmartPanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut msg = use_signal(|| None::<String>);
    let mut confirm_armed = use_signal(|| None::<String>);

    // WhatsApp templates.
    let mut tpl_name = use_signal(String::new);
    let mut tpl_lang = use_signal(String::new);
    let mut tpl_category = use_signal(|| "fee".to_string());
    let mut tpl_body = use_signal(String::new);
    let mut tpl_offset = use_signal(|| 0i64);

    // WhatsApp send.
    let mut send_to = use_signal(String::new);
    let mut send_template = use_signal(String::new);
    let mut send_params = use_signal(String::new);
    let mut send_result = use_signal(|| None::<WaOutboxDto>);

    // Own prefs.
    let mut pref_lang = use_signal(String::new);
    let mut pref_optout = use_signal(|| false);
    let mut pref_quiet = use_signal(String::new);

    // Dunning rules + runs.
    let mut rule_name = use_signal(String::new);
    let mut rule_min = use_signal(String::new);
    let mut rule_max = use_signal(String::new);
    let mut rule_channel = use_signal(|| "wa".to_string());
    let mut rule_template = use_signal(String::new);
    let mut run_rule = use_signal(String::new);
    let mut run_result = use_signal(|| None::<DunningRunDto>);
    let mut runs_offset = use_signal(|| 0i64);

    // Period locks.
    let mut lock_year = use_signal(String::new);

    // Consents.
    let mut consent_purpose = use_signal(|| "photos".to_string());
    let mut consent_user = use_signal(String::new);
    let mut consent_user_applied = use_signal(String::new);

    // BI dashboards.
    let mut dash_name = use_signal(String::new);
    let mut dash_def = use_signal(String::new);
    let mut dash_offset = use_signal(|| 0i64);

    // Vendor DPAs.
    let mut dpa_vendor = use_signal(String::new);
    let mut dpa_scope = use_signal(String::new);
    let mut dpa_signed = use_signal(String::new);
    let mut dpa_expires = use_signal(String::new);
    let mut dpa_offset = use_signal(|| 0i64);

    // UDISE.
    let mut udise_year = use_signal(String::new);
    let mut udise_result = use_signal(|| None::<Value>);

    let templates = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = tpl_offset();
            async move { list_templates(&cx, LIST_LIMIT + 1, o).await }
        }
    });
    let templates_handle = templates;

    let prefs = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { get_own_prefs(&cx).await }
        }
    });
    let prefs_handle = prefs;

    let rules = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_dunning_rules(&cx, 50, 0).await }
        }
    });
    let rules_handle = rules;

    let runs = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = runs_offset();
            async move { list_dunning_runs(&cx, LIST_LIMIT + 1, o).await }
        }
    });
    let runs_handle = runs;

    let locks = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_period_locks(&cx, 50, 0).await }
        }
    });
    let locks_handle = locks;

    let consents = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let u = consent_user_applied();
            async move {
                let uid = if u.trim().is_empty() {
                    None
                } else {
                    Some(u.trim().to_string())
                };
                list_consents(&cx, uid.as_deref(), 50, 0).await
            }
        }
    });
    let consents_handle = consents;

    let dashboards = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = dash_offset();
            async move { list_dashboards(&cx, LIST_LIMIT + 1, o).await }
        }
    });
    let dashboards_handle = dashboards;

    let dpas = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = dpa_offset();
            async move { list_vendor_dpas(&cx, LIST_LIMIT + 1, o).await }
        }
    });
    let dpas_handle = dpas;

    // Send-form derivations (template picker + params validation).
    let template_names: Vec<String> = match &*templates.read() {
        Some(Ok(list)) => list
            .iter()
            .filter(|t| t.status != "archived")
            .map(|t| t.name.clone())
            .collect(),
        _ => Vec::new(),
    };
    let selected_body: Option<String> = match &*templates.read() {
        Some(Ok(list)) => list
            .iter()
            .find(|t| t.name == send_template().trim())
            .map(|t| t.body_text.clone()),
        _ => None,
    };
    let params_parsed: Result<Vec<String>, String> = if send_params().trim().is_empty() {
        Ok(Vec::new())
    } else {
        params_from_json(&send_params())
    };
    let expected_params: Option<usize> = selected_body.as_ref().map(|b| template_var_count(b));
    let params_ok = params_parsed.is_ok()
        && expected_params
            .map(|n| params_parsed.as_ref().is_ok_and(|p| p.len() == n))
            .unwrap_or(true);
    let send_inputs_ok =
        is_valid_phone(&send_to()) && !send_template().trim().is_empty() && params_ok;
    let rule_min_value = rule_min().trim().parse::<i32>();
    let rule_max_value = rule_max().trim().parse::<i32>();
    let rule_min_ok = matches!(rule_min_value, Ok(n) if n >= 0);
    let rule_max_ok = rule_max().trim().is_empty() || matches!(rule_max_value, Ok(n) if n >= 0);
    let rule_window_ok = match (rule_min_value, rule_max_value) {
        (Ok(min), Ok(max)) if !rule_max().trim().is_empty() => max >= min,
        _ => true,
    };
    let rule_inputs_ok = !rule_name().trim().is_empty()
        && rule_min_ok
        && rule_max_ok
        && rule_window_ok
        && !rule_template().trim().is_empty();
    let dpa_signed_ok = dpa_signed().trim().is_empty() || is_valid_ymd(&dpa_signed());
    let dpa_expires_ok = dpa_expires().trim().is_empty() || is_valid_ymd(&dpa_expires());
    let dpa_order_ok = if !dpa_signed().trim().is_empty() && !dpa_expires().trim().is_empty() {
        dpa_expires().trim() >= dpa_signed().trim()
    } else {
        true
    };
    let dpa_inputs_ok = !dpa_vendor().trim().is_empty()
        && !dpa_scope().trim().is_empty()
        && dpa_signed_ok
        && dpa_expires_ok
        && dpa_order_ok;
    let quiet_raw = pref_quiet().trim().to_string();
    let quiet_ok = quiet_raw.is_empty() || quiet_hours_from_json(&quiet_raw).is_ok();
    let send_note: Option<String> = send_result().map(|out| {
        let pid = out
            .provider_msg_id
            .clone()
            .unwrap_or_else(|| "—".to_string());
        format!(
            "{} → {} · {} ({})",
            out.template, out.to_phone, out.status, pid
        )
    });
    let dash_def_parsed: Result<Value, String> = if dash_def().trim().is_empty() {
        Ok(Value::Object(Default::default()))
    } else {
        serde_json::from_str::<Value>(dash_def().trim())
            .map_err(|e| e.to_string())
            .and_then(|v| {
                if v.is_object() {
                    Ok(v)
                } else {
                    Err("definition must be a JSON object".to_string())
                }
            })
    };

    let templates_body: Element = match &*templates.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load templates: {e}" } },
        Some(Ok(items)) if items.is_empty() && tpl_offset() == 0 => rsx! {
            EmptyState {
                title: "No WhatsApp templates".to_string(),
                description: "Create a template before sending manual messages.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > LIST_LIMIT;
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("name", "Name"),
                        DataTableColumn::new("category", "Category"),
                        DataTableColumn::new("lang", "Lang"),
                        DataTableColumn::new("status", "Status"),
                        DataTableColumn::new("vars", "Params"),
                    ],
                    rows: items
                        .iter()
                        .take(LIST_LIMIT as usize)
                        .map(|t| {
                            DataTableRow::new(
                                t.id.clone(),
                                vec![
                                    t.name.clone(),
                                    t.category.clone(),
                                    t.lang.clone(),
                                    t.status.clone(),
                                    template_var_count(&t.body_text).to_string(),
                                ],
                            )
                        })
                        .collect(),
                    caption: "WhatsApp templates".to_string(),
                }
                if can_write {
                    div { class: "erp-inline-actions",
                        for t in items.iter().take(LIST_LIMIT as usize) {
                            span { key: "{t.id}",
                                Button {
                                    label: if confirm_armed() == Some(format!("tpl:{}", t.id)) {
                                        "Click again to confirm".to_string()
                                    } else {
                                        format!("Delete {}", t.name)
                                    },
                                    variant: ButtonVariant::Ghost,
                                    size: ButtonSize::Sm,
                                    on_click: {
                                        let cx = cx.clone();
                                        let key = format!("tpl:{}", t.id);
                                        let id = t.id.clone();
                                        move |_| {
                                            let cx = cx.clone();
                                            let id = id.clone();
                                            let mut templates_handle = templates_handle;
                                            if confirm_armed() != Some(key.clone()) {
                                                confirm_armed.set(Some(key.clone()));
                                                return;
                                            }
                                            confirm_armed.set(None);
                                            spawn(async move {
                                                match delete_template(&cx, &id).await {
                                                    Ok(_) => templates_handle.restart(),
                                                    Err(e) => msg.set(Some(format!("Template delete failed: {e}"))),
                                                }
                                            });
                                        }
                                    },
                                }
                            }
                        }
                    }
                }
                div { class: "erp-pager",
                    Button {
                        label: "← Prev".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: tpl_offset() == 0,
                        on_click: move |_| tpl_offset.set((tpl_offset() - LIST_LIMIT).max(0)),
                    }
                    span { class: "muted", "Offset {tpl_offset()}" }
                    Button {
                        label: "Next →".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: !has_more,
                        on_click: move |_| tpl_offset.set(tpl_offset() + LIST_LIMIT),
                    }
                }
            }
        }
    };

    let prefs_body: Element = match &*prefs.read() {
        None => rsx! { SkeletonLine { width: "40%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load preferences: {e}" } },
        Some(Ok(None)) => rsx! {
            p { class: "muted", "No preferences saved yet — defaults apply (lang en, opted in)." }
        },
        Some(Ok(Some(p))) => {
            let quiet = json_pretty(&p.quiet_hours);
            rsx! {
                p { class: "muted",
                    "lang {p.lang} · opted out: {p.opted_out} · quiet hours {quiet}"
                }
            }
        }
    };

    let rules_body: Element = match &*rules.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load dunning rules: {e}" } },
        Some(Ok(items)) if items.is_empty() => rsx! {
            EmptyState {
                title: "No dunning rules".to_string(),
                description: "Create a rule, then run it to scan overdue invoices.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let rule_options: Vec<(String, String)> = items
                .iter()
                .map(|r| (r.id.clone(), r.name.clone()))
                .collect();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("name", "Name"),
                        DataTableColumn::new("window", "Overdue window"),
                        DataTableColumn::new("channel", "Channel"),
                        DataTableColumn::new("template", "Template"),
                        DataTableColumn::new("active", "Active"),
                    ],
                    rows: items
                        .iter()
                        .map(|r| {
                            DataTableRow::new(
                                r.id.clone(),
                                vec![
                                    r.name.clone(),
                                    match r.max_days {
                                        Some(max) => format!("{}-{}d", r.min_days_overdue, max),
                                        None => format!("{}d+", r.min_days_overdue),
                                    },
                                    r.channel.clone(),
                                    r.template.clone(),
                                    if r.active { "yes" } else { "no" }.to_string(),
                                ],
                            )
                        })
                        .collect(),
                    caption: "Dunning rules".to_string(),
                }
                if can_write {
                    div { class: "erp-inline-actions",
                        for r in items {
                            span { key: "{r.id}",
                                Button {
                                    label: if confirm_armed() == Some(format!("rule:{}", r.id)) {
                                        "Click again to confirm".to_string()
                                    } else {
                                        format!("Delete {}", r.name)
                                    },
                                    variant: ButtonVariant::Ghost,
                                    size: ButtonSize::Sm,
                                    on_click: {
                                        let cx = cx.clone();
                                        let key = format!("rule:{}", r.id);
                                        let id = r.id.clone();
                                        move |_| {
                                            let cx = cx.clone();
                                            let id = id.clone();
                                            let mut rules_handle = rules_handle;
                                            let mut runs_handle = runs_handle;
                                            if confirm_armed() != Some(key.clone()) {
                                                confirm_armed.set(Some(key.clone()));
                                                return;
                                            }
                                            confirm_armed.set(None);
                                            spawn(async move {
                                                match delete_dunning_rule(&cx, &id).await {
                                                    Ok(_) => {
                                                        rules_handle.restart();
                                                        runs_handle.restart();
                                                    }
                                                    Err(e) => msg.set(Some(format!("Rule delete failed: {e}"))),
                                                }
                                            });
                                        }
                                    },
                                }
                            }
                        }
                    }
                    div { class: "erp-form erp-form--inline",
                        label { r#for: "run-rule", "Run rule" }
                        select {
                            id: "run-rule",
                            value: "{run_rule()}",
                            onchange: move |evt| run_rule.set(evt.value()),
                            option { value: "", "Select a rule" }
                            for (id, name) in rule_options {
                                option { value: "{id}", "{name}" }
                            }
                        }
                        Button {
                            label: "Run dunning scan".to_string(),
                            disabled: !is_valid_uuid(&run_rule()),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let rule_id = run_rule().trim().to_string();
                                    let mut runs_handle = runs_handle;
                                    spawn(async move {
                                        match run_dunning(&cx, &rule_id).await {
                                            Ok(run) => {
                                                run_result.set(Some(run));
                                                runs_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Dunning run failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
            }
        }
    };

    let runs_body: Element = match &*runs.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load dunning runs: {e}" } },
        Some(Ok(items)) if items.is_empty() && runs_offset() == 0 => rsx! {
            p { class: "muted", "No dunning runs yet." }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > LIST_LIMIT;
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("run", "Run"),
                        DataTableColumn::new("rule", "Rule"),
                        DataTableColumn::new("status", "Status"),
                        DataTableColumn::new("stats", "Stats"),
                        DataTableColumn::new("at", "Created"),
                    ],
                    rows: items
                        .iter()
                        .take(LIST_LIMIT as usize)
                        .map(|r| {
                            DataTableRow::new(
                                r.id.clone(),
                                vec![
                                    short_id(&r.id),
                                    short_id(&r.rule_id),
                                    r.status.clone(),
                                    dunning_stats_text(&r.stats),
                                    trunc(&r.created_at, 19),
                                ],
                            )
                        })
                        .collect(),
                    caption: "Dunning runs".to_string(),
                }
                div { class: "erp-pager",
                    Button {
                        label: "← Prev".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: runs_offset() == 0,
                        on_click: move |_| runs_offset.set((runs_offset() - LIST_LIMIT).max(0)),
                    }
                    span { class: "muted", "Offset {runs_offset()}" }
                    Button {
                        label: "Next →".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: !has_more,
                        on_click: move |_| runs_offset.set(runs_offset() + LIST_LIMIT),
                    }
                }
            }
        }
    };

    let locks_body: Element = match &*locks.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load period locks: {e}" } },
        Some(Ok(items)) if items.is_empty() => rsx! {
            EmptyState {
                title: "No period locks".to_string(),
                description: "Lock an academic year to freeze its finance period.".to_string(),
            }
        },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("year", "Academic year"),
                    DataTableColumn::new("locked", "Locked"),
                    DataTableColumn::new("at", "Locked at"),
                ],
                rows: items
                    .iter()
                    .map(|l| {
                        DataTableRow::new(
                            l.id.clone(),
                            vec![
                                short_id(&l.academic_year_id),
                                if l.locked { "locked" } else { "open" }.to_string(),
                                l.locked_at
                                    .as_deref()
                                    .map(|t| trunc(t, 19))
                                    .unwrap_or_else(|| "—".to_string()),
                            ],
                        )
                    })
                    .collect(),
                caption: "Finance period locks".to_string(),
            }
            if can_write {
                div { class: "erp-inline-actions",
                    for l in items {
                        span { key: "{l.id}",
                            Button {
                                label: if l.locked { "Unlock".to_string() } else { "Lock".to_string() },
                                variant: ButtonVariant::Secondary,
                                size: ButtonSize::Sm,
                                on_click: {
                                    let cx = cx.clone();
                                    let id = l.id.clone();
                                    let target = !l.locked;
                                    move |_| {
                                        let cx = cx.clone();
                                        let id = id.clone();
                                        let mut locks_handle = locks_handle;
                                        spawn(async move {
                                            match set_period_lock(&cx, &id, target).await {
                                                Ok(_) => locks_handle.restart(),
                                                Err(e) => msg.set(Some(format!("Lock toggle failed: {e}"))),
                                            }
                                        });
                                    }
                                },
                            }
                        }
                    }
                }
            }
            p { class: "muted", "Showing first 50 period locks." }
        },
    };

    let consents_body: Element = match &*consents.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load consents: {e}" } },
        Some(Ok(items)) if items.is_empty() => rsx! {
            p { class: "muted", "No consents recorded for this subject yet." }
        },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("purpose", "Purpose"),
                    DataTableColumn::new("status", "Status"),
                    DataTableColumn::new("method", "Method"),
                    DataTableColumn::new("recorded", "Recorded"),
                ],
                rows: items
                    .iter()
                    .map(|c| {
                        DataTableRow::new(
                            c.id.clone(),
                            vec![
                                c.purpose.clone(),
                                c.status.clone(),
                                c.method.clone(),
                                trunc(&c.recorded_at, 19),
                            ],
                        )
                    })
                    .collect(),
                caption: "Consent registry".to_string(),
            }
            p { class: "muted", "Showing first 50 consent rows." }
        },
    };

    let dashboards_body: Element = match &*dashboards.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load dashboards: {e}" } },
        Some(Ok(items)) if items.is_empty() && dash_offset() == 0 => rsx! {
            EmptyState {
                title: "No BI dashboards".to_string(),
                description: "Save a dashboard definition to pin it for your org.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > LIST_LIMIT;
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("name", "Name"),
                        DataTableColumn::new("updated", "Updated"),
                    ],
                    rows: items
                        .iter()
                        .take(LIST_LIMIT as usize)
                        .map(|d| {
                            DataTableRow::new(
                                d.id.clone(),
                                vec![d.name.clone(), trunc(&d.updated_at, 19)],
                            )
                        })
                        .collect(),
                    caption: "BI dashboards".to_string(),
                }
                if can_write {
                    div { class: "erp-inline-actions",
                        for d in items.iter().take(LIST_LIMIT as usize) {
                            span { key: "{d.id}",
                                Button {
                                    label: if confirm_armed() == Some(format!("dash:{}", d.id)) {
                                        "Click again to confirm".to_string()
                                    } else {
                                        format!("Delete {}", d.name)
                                    },
                                    variant: ButtonVariant::Ghost,
                                    size: ButtonSize::Sm,
                                    on_click: {
                                        let cx = cx.clone();
                                        let key = format!("dash:{}", d.id);
                                        let id = d.id.clone();
                                        move |_| {
                                            let cx = cx.clone();
                                            let id = id.clone();
                                            let mut dashboards_handle = dashboards_handle;
                                            if confirm_armed() != Some(key.clone()) {
                                                confirm_armed.set(Some(key.clone()));
                                                return;
                                            }
                                            confirm_armed.set(None);
                                            spawn(async move {
                                                match delete_dashboard(&cx, &id).await {
                                                    Ok(_) => dashboards_handle.restart(),
                                                    Err(e) => msg.set(Some(format!("Dashboard delete failed: {e}"))),
                                                }
                                            });
                                        }
                                    },
                                }
                            }
                        }
                    }
                }
                div { class: "erp-pager",
                    Button {
                        label: "← Prev".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: dash_offset() == 0,
                        on_click: move |_| dash_offset.set((dash_offset() - LIST_LIMIT).max(0)),
                    }
                    span { class: "muted", "Offset {dash_offset()}" }
                    Button {
                        label: "Next →".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: !has_more,
                        on_click: move |_| dash_offset.set(dash_offset() + LIST_LIMIT),
                    }
                }
            }
        }
    };

    let dpas_body: Element = match &*dpas.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load vendor DPAs: {e}" } },
        Some(Ok(items)) if items.is_empty() && dpa_offset() == 0 => rsx! {
            EmptyState {
                title: "No vendor DPAs".to_string(),
                description: "Record processor agreements to keep the register auditable.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > LIST_LIMIT;
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("vendor", "Vendor"),
                        DataTableColumn::new("scope", "Scope"),
                        DataTableColumn::new("signed", "Signed"),
                        DataTableColumn::new("expires", "Expires"),
                    ],
                    rows: items
                        .iter()
                        .take(LIST_LIMIT as usize)
                        .map(|d| {
                            DataTableRow::new(
                                d.id.clone(),
                                vec![
                                    d.vendor.clone(),
                                    trunc(&d.scope, 40),
                                    d.signed_on.clone().unwrap_or_else(|| "—".to_string()),
                                    d.expires_on.clone().unwrap_or_else(|| "—".to_string()),
                                ],
                            )
                        })
                        .collect(),
                    caption: "Vendor DPAs".to_string(),
                }
                if can_write {
                    div { class: "erp-inline-actions",
                        for d in items.iter().take(LIST_LIMIT as usize) {
                            span { key: "{d.id}",
                                Button {
                                    label: if confirm_armed() == Some(format!("dpa:{}", d.id)) {
                                        "Click again to confirm".to_string()
                                    } else {
                                        format!("Delete {}", d.vendor)
                                    },
                                    variant: ButtonVariant::Ghost,
                                    size: ButtonSize::Sm,
                                    on_click: {
                                        let cx = cx.clone();
                                        let key = format!("dpa:{}", d.id);
                                        let id = d.id.clone();
                                        move |_| {
                                            let cx = cx.clone();
                                            let id = id.clone();
                                            let mut dpas_handle = dpas_handle;
                                            if confirm_armed() != Some(key.clone()) {
                                                confirm_armed.set(Some(key.clone()));
                                                return;
                                            }
                                            confirm_armed.set(None);
                                            spawn(async move {
                                                match delete_vendor_dpa(&cx, &id).await {
                                                    Ok(_) => dpas_handle.restart(),
                                                    Err(e) => msg.set(Some(format!("DPA delete failed: {e}"))),
                                                }
                                            });
                                        }
                                    },
                                }
                            }
                        }
                    }
                }
                div { class: "erp-pager",
                    Button {
                        label: "← Prev".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: dpa_offset() == 0,
                        on_click: move |_| dpa_offset.set((dpa_offset() - LIST_LIMIT).max(0)),
                    }
                    span { class: "muted", "Offset {dpa_offset()}" }
                    Button {
                        label: "Next →".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: !has_more,
                        on_click: move |_| dpa_offset.set(dpa_offset() + LIST_LIMIT),
                    }
                }
            }
        }
    };

    rsx! {
        section { class: "erp-panel erp-smart-engage",
            h2 { class: "erp-panel-title", "Engage · Comms & Governance" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }

            if can_write {
                h3 { class: "erp-subhead", "WhatsApp templates" }
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: tpl_name(),
                        placeholder: "Template name".to_string(),
                        on_input: move |v| tpl_name.set(v),
                    }
                    Input {
                        value: tpl_lang(),
                        placeholder: "Lang (default en)".to_string(),
                        on_input: move |v| tpl_lang.set(v),
                    }
                    label { r#for: "tpl-category", "Category" }
                    select {
                        id: "tpl-category",
                        value: "{tpl_category()}",
                        onchange: move |evt| tpl_category.set(evt.value()),
                        option { value: "fee", "Fee" }
                        option { value: "attendance", "Attendance" }
                        option { value: "result", "Result" }
                        option { value: "admission", "Admission" }
                    }
                }
                div { class: "erp-form",
                    textarea {
                        class: "ds-input",
                        rows: 3,
                        value: "{tpl_body}",
                        placeholder: "Body text — positional {{1}} {{2}} placeholders",
                        oninput: move |e| tpl_body.set(e.value()),
                    }
                    Button {
                        label: "Add template".to_string(),
                        disabled: tpl_name().trim().is_empty() || tpl_body().trim().is_empty(),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let (n, b) = (tpl_name().trim().to_string(), tpl_body().trim().to_string());
                                let (l, c) = (tpl_lang().trim().to_string(), tpl_category().trim().to_string());
                                let mut templates_handle = templates_handle;
                                spawn(async move {
                                    match create_template(&cx, &n, if l.is_empty() { None } else { Some(l.as_str()) }, &c, &b).await {
                                        Ok(_) => {
                                            tpl_name.set(String::new());
                                            tpl_lang.set(String::new());
                                            tpl_body.set(String::new());
                                            templates_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Template create failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
                {templates_body}

                h3 { class: "erp-subhead", "Send WhatsApp message" }
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: send_to(),
                        placeholder: "To (+919876543210)".to_string(),
                        on_input: move |v| send_to.set(v),
                    }
                    if template_names.is_empty() {
                        Input {
                            value: send_template(),
                            placeholder: "Template name".to_string(),
                            on_input: move |v| send_template.set(v),
                        }
                    } else {
                        label { r#for: "send-template", "Template" }
                        select {
                            id: "send-template",
                            value: "{send_template()}",
                            onchange: move |evt| send_template.set(evt.value()),
                            option { value: "", "Select a template" }
                            for name in template_names.clone() {
                                option { value: "{name}", "{name}" }
                            }
                        }
                    }
                }
                div { class: "erp-form",
                    textarea {
                        class: "ds-input",
                        rows: 2,
                        value: "{send_params}",
                        placeholder: "[\"Param 1\", \"Param 2\"]",
                        oninput: move |e| send_params.set(e.value()),
                    }
                    if !is_valid_phone(&send_to()) && !send_to().trim().is_empty() {
                        p { class: "error", "Phone must look like +919876543210." }
                    }
                    if params_parsed.is_err() {
                        p { class: "error", "Params must be a JSON array of strings." }
                    }
                    if let Some(n) = expected_params {
                        if params_parsed.is_ok() && !params_ok {
                            p { class: "error", "Template expects {n} params." }
                        }
                    }
                    Button {
                        label: "Send".to_string(),
                        disabled: !send_inputs_ok,
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let to = send_to().trim().to_string();
                                let tpl = send_template().trim().to_string();
                                let params = params_parsed.clone().unwrap_or_default();
                                spawn(async move {
                                    match send_wa(&cx, &to, &tpl, &params).await {
                                        Ok(dto) => {
                                            send_result.set(Some(dto));
                                            send_to.set(String::new());
                                            send_params.set(String::new());
                                        }
                                        Err(e) => msg.set(Some(format!("Send failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
                if let Some(note) = send_note {
                    p { class: "muted", "{note}" }
                }
            }

            h3 { class: "erp-subhead", "My WhatsApp preferences" }
            {prefs_body}
            div { class: "erp-form erp-form--inline",
                Input {
                    value: pref_lang(),
                    placeholder: "Language (e.g. en, hi)".to_string(),
                    on_input: move |v| pref_lang.set(v),
                }
                label {
                    input {
                        r#type: "checkbox",
                        checked: pref_optout(),
                        onchange: move |evt| pref_optout.set(evt.checked()),
                    }
                    " Opt out of WhatsApp messages"
                }
            }
            div { class: "erp-form",
                textarea {
                    class: "ds-input",
                    rows: 2,
                    value: "{pref_quiet}",
                    placeholder: "{{\"start\":\"22:00\",\"end\":\"07:00\"}} (optional)",
                    oninput: move |e| pref_quiet.set(e.value()),
                }
                if !quiet_ok {
                    p { class: "error", "Quiet hours must be a JSON object, e.g. {{\"start\":\"22:00\",\"end\":\"07:00\"}}." }
                }
                Button {
                    label: "Save preferences".to_string(),
                    disabled: !quiet_ok,
                    on_click: {
                        let cx = cx.clone();
                        move |_| {
                            let cx = cx.clone();
                            let lang = pref_lang().trim().to_string();
                            let quiet_raw = pref_quiet().trim().to_string();
                            let opted = pref_optout();
                            let mut prefs_handle = prefs_handle;
                            spawn(async move {
                                let quiet = if quiet_raw.is_empty() {
                                    Ok(None)
                                } else {
                                    quiet_hours_from_json(&quiet_raw).map(Some)
                                };
                                match quiet {
                                    Ok(q) => {
                                        match upsert_own_prefs(
                                            &cx,
                                            if lang.is_empty() { None } else { Some(lang.as_str()) },
                                            Some(opted),
                                            q.as_ref(),
                                        )
                                        .await
                                        {
                                            Ok(_) => {
                                                pref_lang.set(String::new());
                                                pref_quiet.set(String::new());
                                                prefs_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Prefs save failed: {e}"))),
                                        }
                                    }
                                    Err(e) => msg.set(Some(format!("Quiet hours must be a JSON object: {e}"))),
                                }
                            });
                        }
                    },
                }
            }

            if can_write {
                h3 { class: "erp-subhead", "Fee dunning" }
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: rule_name(),
                        placeholder: "Rule name".to_string(),
                        on_input: move |v| rule_name.set(v),
                    }
                    Input {
                        value: rule_min(),
                        placeholder: "Min days overdue".to_string(),
                        on_input: move |v| rule_min.set(v),
                    }
                    Input {
                        value: rule_max(),
                        placeholder: "Max days (optional)".to_string(),
                        on_input: move |v| rule_max.set(v),
                    }
                    label { r#for: "rule-channel", "Channel" }
                    select {
                        id: "rule-channel",
                        value: "{rule_channel()}",
                        onchange: move |evt| rule_channel.set(evt.value()),
                        option { value: "wa", "WhatsApp" }
                        option { value: "sms", "SMS" }
                        option { value: "email", "Email" }
                    }
                    Input {
                        value: rule_template(),
                        placeholder: "Template name".to_string(),
                        on_input: move |v| rule_template.set(v),
                    }
                    if !rule_min().trim().is_empty() && !rule_min_ok {
                        p { class: "error", "Min days must be an integer ≥ 0." }
                    }
                    if !rule_max().trim().is_empty() && !rule_max_ok {
                        p { class: "error", "Max days must be an integer ≥ 0." }
                    }
                    if rule_min_ok && rule_max_ok && !rule_window_ok {
                        p { class: "error", "Max days cannot be below min days." }
                    }
                    Button {
                        label: "Add rule".to_string(),
                        disabled: !rule_inputs_ok,
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let (n, t) = (rule_name().trim().to_string(), rule_template().trim().to_string());
                                let min = rule_min().trim().parse::<i32>().unwrap_or(0);
                                let max = if rule_max().trim().is_empty() {
                                    None
                                } else {
                                    rule_max().trim().parse::<i32>().ok()
                                };
                                let channel = rule_channel().trim().to_string();
                                let mut rules_handle = rules_handle;
                                spawn(async move {
                                    match create_dunning_rule(&cx, &n, min, max, &channel, &t).await {
                                        Ok(_) => {
                                            rule_name.set(String::new());
                                            rule_min.set(String::new());
                                            rule_max.set(String::new());
                                            rule_template.set(String::new());
                                            rules_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Rule create failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
                {rules_body}
                if let Some(run) = run_result() {
                    {dunning_run_view(&run)}
                }
                {runs_body}

                h3 { class: "erp-subhead", "Finance period locks" }
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: lock_year(),
                        placeholder: "Academic year id (UUID)".to_string(),
                        on_input: move |v| lock_year.set(v),
                    }
                    if !lock_year().trim().is_empty() && !is_valid_uuid(&lock_year()) {
                        p { class: "error", "Academic year id must be a UUID." }
                    }
                    Button {
                        label: "Lock year".to_string(),
                        disabled: !is_valid_uuid(&lock_year()),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let year = lock_year().trim().to_string();
                                let mut locks_handle = locks_handle;
                                spawn(async move {
                                    match upsert_period_lock(&cx, &year).await {
                                        Ok(_) => {
                                            lock_year.set(String::new());
                                            locks_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Lock failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
                {locks_body}
            }

            h3 { class: "erp-subhead", "Consents" }
            div { class: "erp-form erp-form--inline",
                label { r#for: "consent-purpose", "Purpose" }
                select {
                    id: "consent-purpose",
                    value: "{consent_purpose()}",
                    onchange: move |evt| consent_purpose.set(evt.value()),
                    option { value: "attendance", "Attendance" }
                    option { value: "photos", "Photos" }
                    option { value: "fees", "Fees" }
                    option { value: "biometric", "Biometric" }
                    option { value: "gps", "GPS" }
                    option { value: "ai", "AI" }
                }
                Input {
                    value: consent_user(),
                    placeholder: "User id (UUID, staff view)".to_string(),
                    on_input: move |v| consent_user.set(v),
                }
                if !consent_user().trim().is_empty() && !is_valid_uuid(&consent_user()) {
                    p { class: "error", "User id must be a UUID." }
                }
                Button {
                    label: "View".to_string(),
                    variant: ButtonVariant::Secondary,
                    size: ButtonSize::Sm,
                    disabled: !consent_user().trim().is_empty() && !is_valid_uuid(&consent_user()),
                    on_click: move |_| consent_user_applied.set(consent_user().trim().to_string()),
                }
                if can_write {
                    Button {
                        label: "Grant".to_string(),
                        size: ButtonSize::Sm,
                        disabled: consent_purpose().trim().is_empty()
                            || (!consent_user().trim().is_empty() && !is_valid_uuid(&consent_user())),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let purpose = consent_purpose().trim().to_string();
                                let user = consent_user().trim().to_string();
                                let mut consents_handle = consents_handle;
                                spawn(async move {
                                    let u = if user.is_empty() { None } else { Some(user.as_str()) };
                                    match upsert_consent(&cx, &purpose, "granted", u).await {
                                        Ok(_) => consents_handle.restart(),
                                        Err(e) => msg.set(Some(format!("Grant failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                    Button {
                        label: "Withdraw".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: consent_purpose().trim().is_empty()
                            || (!consent_user().trim().is_empty() && !is_valid_uuid(&consent_user())),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let purpose = consent_purpose().trim().to_string();
                                let user = consent_user().trim().to_string();
                                let mut consents_handle = consents_handle;
                                spawn(async move {
                                    let u = if user.is_empty() { None } else { Some(user.as_str()) };
                                    match upsert_consent(&cx, &purpose, "withdrawn", u).await {
                                        Ok(_) => consents_handle.restart(),
                                        Err(e) => msg.set(Some(format!("Withdraw failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {consents_body}

            h3 { class: "erp-subhead", "BI dashboards" }
            if can_write {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: dash_name(),
                        placeholder: "Dashboard name".to_string(),
                        on_input: move |v| dash_name.set(v),
                    }
                }
                div { class: "erp-form",
                    textarea {
                        class: "ds-input",
                        rows: 3,
                        value: "{dash_def}",
                        placeholder: "{{\"charts\":[\"collections\",\"overdue\"]}} (optional JSON object)",
                        oninput: move |e| dash_def.set(e.value()),
                    }
                    if !dash_def().trim().is_empty() && dash_def_parsed.is_err() {
                        p { class: "error", "Definition must be a JSON object." }
                    }
                    Button {
                        label: "Save dashboard".to_string(),
                        disabled: dash_name().trim().is_empty() || dash_def_parsed.is_err(),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let name = dash_name().trim().to_string();
                                let definition = dash_def_parsed.clone().unwrap_or(Value::Object(Default::default()));
                                let mut dashboards_handle = dashboards_handle;
                                spawn(async move {
                                    match create_dashboard(&cx, &name, &definition).await {
                                        Ok(_) => {
                                            dash_name.set(String::new());
                                            dash_def.set(String::new());
                                            dashboards_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Dashboard save failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {dashboards_body}

            if can_write {
                h3 { class: "erp-subhead", "Vendor DPAs" }
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: dpa_vendor(),
                        placeholder: "Vendor".to_string(),
                        on_input: move |v| dpa_vendor.set(v),
                    }
                    Input {
                        value: dpa_scope(),
                        placeholder: "Scope".to_string(),
                        on_input: move |v| dpa_scope.set(v),
                    }
                    Input {
                        value: dpa_signed(),
                        placeholder: "Signed on (YYYY-MM-DD)".to_string(),
                        on_input: move |v| dpa_signed.set(v),
                    }
                    Input {
                        value: dpa_expires(),
                        placeholder: "Expires on (YYYY-MM-DD)".to_string(),
                        on_input: move |v| dpa_expires.set(v),
                    }
                    if !dpa_signed_ok {
                        p { class: "error", "Signed-on date must be YYYY-MM-DD." }
                    }
                    if !dpa_expires_ok {
                        p { class: "error", "Expires-on date must be YYYY-MM-DD." }
                    }
                    if dpa_signed_ok && dpa_expires_ok && !dpa_order_ok {
                        p { class: "error", "Expires-on cannot be before signed-on." }
                    }
                    Button {
                        label: "Add DPA".to_string(),
                        disabled: !dpa_inputs_ok,
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let (v, s) = (dpa_vendor().trim().to_string(), dpa_scope().trim().to_string());
                                let signed = dpa_signed().trim().to_string();
                                let expires = dpa_expires().trim().to_string();
                                let mut dpas_handle = dpas_handle;
                                spawn(async move {
                                    match create_vendor_dpa(
                                        &cx,
                                        &v,
                                        &s,
                                        if signed.is_empty() { None } else { Some(signed.as_str()) },
                                        if expires.is_empty() { None } else { Some(expires.as_str()) },
                                    )
                                    .await
                                    {
                                        Ok(_) => {
                                            dpa_vendor.set(String::new());
                                            dpa_scope.set(String::new());
                                            dpa_signed.set(String::new());
                                            dpa_expires.set(String::new());
                                            dpas_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("DPA create failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
                {dpas_body}

                h3 { class: "erp-subhead", "UDISE export" }
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: udise_year(),
                        placeholder: "Academic year id (UUID, optional)".to_string(),
                        on_input: move |v| udise_year.set(v),
                    }
                    if !udise_year().trim().is_empty() && !is_valid_uuid(&udise_year()) {
                        p { class: "error", "Academic year id must be a UUID." }
                    }
                    Button {
                        label: "Export snapshot".to_string(),
                        disabled: !udise_year().trim().is_empty() && !is_valid_uuid(&udise_year()),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let year = udise_year().trim().to_string();
                                spawn(async move {
                                    match udise_export(
                                        &cx,
                                        if year.is_empty() { None } else { Some(year.as_str()) },
                                    )
                                    .await
                                    {
                                        Ok(v) => {
                                            udise_result.set(Some(v));
                                            msg.set(None);
                                        }
                                        Err(e) => msg.set(Some(format!("UDISE export failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
                if let Some(v) = udise_result() {
                    pre { class: "erp-json", {json_pretty(&v)} }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_positional_template_vars() {
        assert_eq!(template_var_count("no vars"), 0);
        assert_eq!(template_var_count("Dear {{1}}, fee {{2}} due {{3}}"), 3);
        assert_eq!(template_var_count("{{1}} used twice {{1}} + {{2}}"), 2);
        assert_eq!(template_var_count("named {{name}} is not positional"), 0);
    }

    #[test]
    fn params_json_parses_string_arrays() {
        let p = params_from_json(r#"["Alice","INV-1"]"#).unwrap();
        assert_eq!(p, vec!["Alice".to_string(), "INV-1".to_string()]);
        assert!(params_from_json("[]").unwrap().is_empty());
        assert!(params_from_json(r#"["a",1]"#).is_err());
        assert!(params_from_json(r#"{"a":1}"#).is_err());
        assert!(params_from_json("nope").is_err());
    }

    #[test]
    fn quiet_hours_and_phone_validation() {
        assert!(quiet_hours_from_json(r#"{"start":"22:00","end":"07:00"}"#).is_ok());
        assert!(quiet_hours_from_json("[1,2]").is_err());
        assert!(is_valid_phone("+919876543210"));
        assert!(is_valid_phone("9876543210"));
        assert!(!is_valid_phone("+91abc"));
        assert!(!is_valid_phone("+12345"));
    }

    #[test]
    fn dunning_stats_summary() {
        let stats: Value = serde_json::from_str(
            r#"{"scanned":10,"queued":7,"skipped_no_phone":2,"skipped_opted_out":1}"#,
        )
        .unwrap();
        assert_eq!(
            dunning_stats_text(&stats),
            "scanned 10 · queued 7 · no phone 2 · opted out 1"
        );
    }

    #[test]
    fn dunning_run_view_renders_stats() {
        fn app(run: DunningRunDto) -> Element {
            dunning_run_view(&run)
        }
        let run = DunningRunDto {
            id: "11111111-2222-3333-4444-555555555555".to_string(),
            rule_id: "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".to_string(),
            status: "completed".to_string(),
            stats: serde_json::json!({
                "scanned": 3, "queued": 2, "skipped_no_phone": 1, "skipped_opted_out": 0
            }),
            created_by: None,
            created_at: "2026-09-12T00:00:00Z".to_string(),
        };
        let mut vdom = VirtualDom::new_with_props(app, run);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("completed"), "got: {html}");
        assert!(html.contains("queued 2"), "got: {html}");
    }
}
