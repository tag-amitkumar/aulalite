// crates/features-courses/src/erp_smart_ops.rs
//! AulaLite ERP — smart operations suite (Phase F): the deterministic solver
//! jobs, weekly teacher workload, substitute offers, GPS telemetry, demand
//! forecasts, HR signals, and the family Q&A (stub RAG) thread.
//!
//! DTO mirrors track `crates/backend/src/handlers/erp_optimize.rs`. NUMERIC
//! columns (`load_index`, `score`, `qty`) may serialize as JSON string or
//! number, so they use the lenient `de_num_str` deserializer into a
//! display-ready `String`.

use crate::api::{fetch_json, use_api, ApiContext, ApiError};
use design_system::kinetics_ui::{DataTable, DataTableColumn, DataTableRow};
use design_system::{Button, ButtonSize, ButtonVariant, Card, EmptyState, Input, SkeletonLine};
use dioxus::prelude::*;

// ---------------------------------------------------------------------------
// Shared tiny helpers (no new deps)
// ---------------------------------------------------------------------------

/// Percent-encode a query value.
pub fn q(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for b in v.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn page(limit: i64, offset: i64) -> String {
    format!("limit={limit}&offset={offset}")
}

/// Lenient numeric deserializer: accepts `"12.5"`, `12.5`, or `12`.
fn de_num_str<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{self, Visitor};
    struct V;
    impl Visitor<'_> for V {
        type Value = String;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a number as string or number")
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<String, E> {
            Ok(v.trim().to_string())
        }
        fn visit_string<E: de::Error>(self, v: String) -> Result<String, E> {
            Ok(v.trim().to_string())
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<String, E> {
            Ok(v.to_string())
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<String, E> {
            Ok(v.to_string())
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<String, E> {
            Ok(v.to_string())
        }
    }
    d.deserialize_any(V)
}

fn default_zero_num() -> String {
    "0".to_string()
}

/// Client-side YYYY-MM-DD check for week/period inputs.
pub fn is_valid_ymd(s: &str) -> bool {
    chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").is_ok()
}

/// Short label for buttons and tables (first 8 chars of a UUID).
pub fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

/// Pretty-print JSON with a compact fallback for non-object values.
pub fn pretty_json(v: &serde_json::Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())
}

// ---------------------------------------------------------------------------
// DTO mirrors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct SolverJobDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub input: serde_json::Value,
    #[serde(default)]
    pub solution: Option<serde_json::Value>,
    #[serde(default)]
    pub score: Option<f64>,
    #[serde(default)]
    pub requested_by: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct WorkloadDto {
    #[serde(default)]
    pub teacher: String,
    #[serde(default)]
    pub week_start: String,
    #[serde(default)]
    pub periods: i64,
    #[serde(default)]
    pub back_to_back: i64,
    #[serde(deserialize_with = "de_num_str", default = "default_zero_num")]
    pub load_index: String,
    #[serde(default)]
    pub computed_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct WorkloadRecomputeDto {
    #[serde(default)]
    pub week_start: String,
    #[serde(default)]
    pub teachers: i64,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct SubstituteOfferDto {
    #[serde(default)]
    pub slot: String,
    #[serde(default)]
    pub absent_teacher: String,
    #[serde(default)]
    pub candidate: String,
    #[serde(default)]
    pub same_subject: bool,
    #[serde(default)]
    pub weekly_load: i64,
    #[serde(deserialize_with = "de_num_str", default = "default_zero_num")]
    pub score: String,
    #[serde(default)]
    pub status: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct GpsPositionDto {
    #[serde(default)]
    pub vehicle: String,
    #[serde(default)]
    pub lat: f64,
    #[serde(default)]
    pub lon: f64,
    #[serde(default)]
    pub speed: i64,
    #[serde(default)]
    pub recorded_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct GpsIngestResult {
    #[serde(default)]
    pub accepted: i64,
    #[serde(default)]
    pub events: i64,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct GeofenceEventDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub vehicle: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub meta: serde_json::Value,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct ForecastRecomputeDto {
    #[serde(default)]
    pub item_kind: String,
    #[serde(default)]
    pub period_start: String,
    #[serde(default)]
    pub forecasts: i64,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct ForecastDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub item_kind: String,
    #[serde(default)]
    pub item_ref: Option<String>,
    #[serde(default)]
    pub period_start: String,
    #[serde(deserialize_with = "de_num_str", default = "default_zero_num")]
    pub qty: String,
    #[serde(default)]
    pub method: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct HrRecomputeDto {
    #[serde(default)]
    pub staff: i64,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct HrSignalDto {
    #[serde(default)]
    pub staff: String,
    #[serde(default)]
    pub leave_spike: bool,
    #[serde(default)]
    pub overload: bool,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub computed_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct FamilyCitationDto {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct FamilyAskResponse {
    #[serde(default)]
    pub thread_id: String,
    #[serde(default)]
    pub answer: String,
    #[serde(default)]
    pub citations: Vec<FamilyCitationDto>,
}

// ---------------------------------------------------------------------------
// Fetch helpers
// ---------------------------------------------------------------------------

pub async fn create_solver_job(
    cx: &ApiContext,
    kind: &str,
    input: &serde_json::Value,
) -> Result<SolverJobDto, ApiError> {
    #[derive(serde::Serialize)]
    struct Body<'a> {
        kind: &'a str,
        input: &'a serde_json::Value,
    }
    fetch_json(
        cx,
        "POST",
        "/v1/optimize/solver",
        Some(&Body { kind, input }),
    )
    .await
}

pub async fn get_solver_job(cx: &ApiContext, id: &str) -> Result<SolverJobDto, ApiError> {
    fetch_json(cx, "GET", &format!("/v1/optimize/solver/{id}"), None::<&()>).await
}

pub async fn list_workload(
    cx: &ApiContext,
    week: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<WorkloadDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(w) = week.filter(|w| !w.is_empty()) {
        qstr.push_str(&format!("&week={}", q(w)));
    }
    fetch_json(
        cx,
        "GET",
        &format!("/v1/optimize/workload?{qstr}"),
        None::<&()>,
    )
    .await
}

pub async fn recompute_workload(
    cx: &ApiContext,
    week: Option<&str>,
) -> Result<WorkloadRecomputeDto, ApiError> {
    #[derive(serde::Serialize, Default)]
    struct Body<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        week: Option<&'a str>,
    }
    fetch_json(
        cx,
        "POST",
        "/v1/optimize/workload/recompute",
        Some(&Body {
            week: week.filter(|w| !w.is_empty()),
        }),
    )
    .await
}

pub async fn list_substitutes(
    cx: &ApiContext,
    slot_id: &str,
) -> Result<Vec<SubstituteOfferDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/optimize/substitutes?slot_id={}&limit=10", q(slot_id)),
        None::<&()>,
    )
    .await
}

pub async fn gps_ingest(
    cx: &ApiContext,
    payload: &serde_json::Value,
) -> Result<GpsIngestResult, ApiError> {
    fetch_json(cx, "POST", "/v1/optimize/gps/ingest", Some(payload)).await
}

pub async fn gps_live(
    cx: &ApiContext,
    vehicle_id: Option<&str>,
) -> Result<Vec<GpsPositionDto>, ApiError> {
    let mut qstr = String::from("limit=100");
    if let Some(v) = vehicle_id.filter(|v| !v.is_empty()) {
        qstr.push_str(&format!("&vehicle_id={}", q(v)));
    }
    fetch_json(
        cx,
        "GET",
        &format!("/v1/optimize/gps/live?{qstr}"),
        None::<&()>,
    )
    .await
}

pub async fn list_gps_events(
    cx: &ApiContext,
    vehicle_id: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<GeofenceEventDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(v) = vehicle_id.filter(|v| !v.is_empty()) {
        qstr.push_str(&format!("&vehicle_id={}", q(v)));
    }
    fetch_json(
        cx,
        "GET",
        &format!("/v1/optimize/gps/events?{qstr}"),
        None::<&()>,
    )
    .await
}

pub async fn recompute_forecast(
    cx: &ApiContext,
    body: &serde_json::Value,
) -> Result<ForecastRecomputeDto, ApiError> {
    fetch_json(cx, "POST", "/v1/optimize/forecast/recompute", Some(body)).await
}

pub async fn list_forecast(
    cx: &ApiContext,
    item_kind: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<ForecastDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(k) = item_kind.filter(|k| !k.is_empty()) {
        qstr.push_str(&format!("&item_kind={}", q(k)));
    }
    fetch_json(
        cx,
        "GET",
        &format!("/v1/optimize/forecast?{qstr}"),
        None::<&()>,
    )
    .await
}

pub async fn recompute_hr_signals(cx: &ApiContext) -> Result<HrRecomputeDto, ApiError> {
    fetch_json(cx, "POST", "/v1/optimize/hr/recompute", None::<&()>).await
}

pub async fn list_hr_signals(
    cx: &ApiContext,
    leave_spike: Option<bool>,
    overload: Option<bool>,
    limit: i64,
    offset: i64,
) -> Result<Vec<HrSignalDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(v) = leave_spike {
        qstr.push_str(&format!("&leave_spike={v}"));
    }
    if let Some(v) = overload {
        qstr.push_str(&format!("&overload={v}"));
    }
    fetch_json(cx, "GET", &format!("/v1/optimize/hr?{qstr}"), None::<&()>).await
}

pub async fn family_ask(
    cx: &ApiContext,
    student_profile_id: &str,
    question: &str,
    channel: &str,
) -> Result<FamilyAskResponse, ApiError> {
    #[derive(serde::Serialize)]
    struct Body<'a> {
        student_profile_id: &'a str,
        question: &'a str,
        channel: &'a str,
    }
    fetch_json(
        cx,
        "POST",
        "/v1/family/ask",
        Some(&Body {
            student_profile_id,
            question,
            channel,
        }),
    )
    .await
}

// ---------------------------------------------------------------------------
// Pure payload validators + row builders (SSR-testable)
// ---------------------------------------------------------------------------

pub const SOLVER_INPUT_EXAMPLE: &str = r#"{
  "entries": [
    { "id": "m1", "group": "10A", "teacher": "t1", "subject": "math" },
    { "id": "m2", "group": "10B", "teacher": "t2", "subject": "science" }
  ],
  "rooms": ["R1", "R2"],
  "days": 5,
  "periods_per_day": 8
}"#;

pub const GPS_INGEST_EXAMPLE: &str = r#"{
  "positions": [
    { "vehicle": "vehicle-uuid", "lat": 12.9716, "lon": 77.5946, "speed": 90 }
  ],
  "speed_limit": 80
}"#;

pub const FORECAST_ITEMS_EXAMPLE: &str = r#"[
  { "item_ref": null, "history": [10, 12, 9, 14] }
]"#;

/// Validate the solver JSON textarea and return the parsed input object.
/// Client-side mirror of the backend spec checks: non-empty `entries`, each
/// with a non-empty id, and a non-empty `rooms` array.
pub fn validate_solver_input(raw: &str) -> Result<serde_json::Value, String> {
    let v: serde_json::Value =
        serde_json::from_str(raw.trim()).map_err(|e| format!("invalid JSON: {e}"))?;
    let entries = v
        .get("entries")
        .and_then(serde_json::Value::as_array)
        .ok_or("entries array is required")?;
    if entries.is_empty() {
        return Err("entries must not be empty".to_string());
    }
    for e in entries {
        let id = e
            .get("id")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if id.is_empty() {
            return Err("every entry needs a non-empty id".to_string());
        }
    }
    let rooms = v
        .get("rooms")
        .and_then(serde_json::Value::as_array)
        .ok_or("rooms array is required")?;
    if rooms.is_empty() {
        return Err("rooms must not be empty".to_string());
    }
    Ok(v)
}

/// Validate the GPS ingest textarea and return the request body. Accepts
/// either a bare array of positions or `{"positions": [...], "speed_limit"}`,
/// with lat/lon range checks mirroring the backend.
pub fn validate_gps_ingest(raw: &str) -> Result<serde_json::Value, String> {
    let v: serde_json::Value =
        serde_json::from_str(raw.trim()).map_err(|e| format!("invalid JSON: {e}"))?;
    let positions = match &v {
        serde_json::Value::Array(items) => items.clone(),
        serde_json::Value::Object(_) => v
            .get("positions")
            .and_then(serde_json::Value::as_array)
            .ok_or("positions array is required")?
            .clone(),
        _ => return Err("expected a positions array or an object with positions".to_string()),
    };
    if positions.is_empty() {
        return Err("positions must not be empty".to_string());
    }
    if positions.len() > 500 {
        return Err("at most 500 positions per batch".to_string());
    }
    for p in &positions {
        let lat = p.get("lat").and_then(serde_json::Value::as_f64);
        let lon = p.get("lon").and_then(serde_json::Value::as_f64);
        let vehicle = p
            .get("vehicle")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        match (lat, lon) {
            (Some(lat), Some(lon))
                if (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) => {}
            (Some(_), Some(_)) => {
                return Err("lat must be in [-90, 90] and lon in [-180, 180]".to_string())
            }
            _ => return Err("every position needs numeric lat and lon".to_string()),
        }
        if vehicle.is_empty() {
            return Err("every position needs a vehicle id".to_string());
        }
    }
    if v.is_object() {
        Ok(v)
    } else {
        Ok(serde_json::json!({ "positions": positions }))
    }
}

/// Validate the forecast items textarea: a non-empty array of items, each
/// with an optional history of non-negative numbers.
pub fn validate_forecast_items(raw: &str) -> Result<serde_json::Value, String> {
    let v: serde_json::Value =
        serde_json::from_str(raw.trim()).map_err(|e| format!("invalid JSON: {e}"))?;
    let items = v
        .as_array()
        .ok_or("items must be a JSON array of { item_ref, history }")?;
    if items.is_empty() {
        return Err("items must not be empty".to_string());
    }
    if items.len() > 100 {
        return Err("at most 100 items per recompute".to_string());
    }
    for item in items {
        if let Some(history) = item.get("history") {
            let vals = history
                .as_array()
                .ok_or("history must be an array of numbers")?;
            for h in vals {
                match h.as_f64() {
                    Some(x) if x.is_finite() && x >= 0.0 => {}
                    _ => return Err("history values must be non-negative numbers".to_string()),
                }
            }
        }
    }
    Ok(v)
}

/// Compose the forecast recompute body from the form fields.
pub fn build_forecast_body(
    item_kind: &str,
    period_start: &str,
    items: serde_json::Value,
) -> serde_json::Value {
    let mut body = serde_json::json!({ "item_kind": item_kind, "items": items });
    let period = period_start.trim();
    if !period.is_empty() {
        body["period_start"] = serde_json::Value::String(period.to_string());
    }
    body
}

/// One-line label for a live GPS position.
pub fn gps_position_label(p: &GpsPositionDto) -> String {
    format!(
        "{:.5}, {:.5} · {} km/h · {}",
        p.lat, p.lon, p.speed, p.recorded_at
    )
}

/// One-line label for a geofence/overspeed event.
pub fn gps_event_label(e: &GeofenceEventDto) -> String {
    let speed = e
        .meta
        .get("speed")
        .and_then(serde_json::Value::as_i64)
        .map(|s| s.to_string())
        .unwrap_or_else(|| "—".to_string());
    format!(
        "{} · vehicle {} · speed {}",
        e.kind,
        short_id(&e.vehicle),
        speed
    )
}

pub fn workload_table_rows(items: &[WorkloadDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|w| {
            DataTableRow::new(
                format!("{}-{}", w.teacher, w.week_start),
                vec![
                    short_id(&w.teacher),
                    w.week_start.clone(),
                    w.periods.to_string(),
                    w.back_to_back.to_string(),
                    w.load_index.clone(),
                ],
            )
        })
        .collect()
}

pub fn substitutes_table_rows(items: &[SubstituteOfferDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|s| {
            DataTableRow::new(
                format!("{}-{}", s.slot, s.candidate),
                vec![
                    short_id(&s.candidate),
                    if s.same_subject {
                        "Yes".to_string()
                    } else {
                        "No".to_string()
                    },
                    s.weekly_load.to_string(),
                    s.score.clone(),
                    s.status.clone(),
                ],
            )
        })
        .collect()
}

pub fn forecast_table_rows(items: &[ForecastDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|f| {
            DataTableRow::new(
                f.id.clone(),
                vec![
                    f.item_kind.clone(),
                    f.item_ref
                        .as_deref()
                        .map(short_id)
                        .unwrap_or_else(|| "—".to_string()),
                    f.period_start.clone(),
                    f.qty.clone(),
                    f.method.clone(),
                ],
            )
        })
        .collect()
}

pub fn hr_table_rows(items: &[HrSignalDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|h| {
            DataTableRow::new(
                format!("{}-hr", h.staff),
                vec![
                    short_id(&h.staff),
                    if h.leave_spike {
                        "Yes".to_string()
                    } else {
                        "No".to_string()
                    },
                    if h.overload {
                        "Yes".to_string()
                    } else {
                        "No".to_string()
                    },
                    h.note.clone(),
                    h.computed_at.clone(),
                ],
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

/// Smart operations suite: solver jobs, weekly workload, substitutes, GPS
/// telemetry, demand forecasts, HR signals, and family Q&A. `can_write`
/// gates solver runs, recomputes, and telemetry ingest.
#[component]
pub fn OpsSmartPanel(can_write: bool) -> Element {
    let cx = use_api();
    let limit = 20i64;
    let mut msg = use_signal(|| None::<String>);
    let mut confirm_armed = use_signal(|| None::<String>);

    // --- Solver ------------------------------------------------------------
    let mut solver_kind = use_signal(|| "timetable".to_string());
    let mut solver_input = use_signal(|| SOLVER_INPUT_EXAMPLE.to_string());
    let mut solver_job = use_signal(|| None::<SolverJobDto>);
    let mut solver_lookup = use_signal(String::new);
    let solver_input_parsed = validate_solver_input(&solver_input());
    let solver_submit_disabled = !can_write || solver_input_parsed.is_err();

    // --- Workload ----------------------------------------------------------
    let mut week = use_signal(String::new);
    let mut week_applied = use_signal(String::new);
    let week_invalid = !week().trim().is_empty() && !is_valid_ymd(&week());
    let workload = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let applied = week_applied();
            let applied = applied.clone();
            async move {
                let wk = if applied.is_empty() {
                    None
                } else {
                    Some(applied.as_str())
                };
                list_workload(&cx, wk, 50, 0).await
            }
        }
    });
    let workload_handle = workload;

    // --- Substitutes -------------------------------------------------------
    let mut slot_id = use_signal(String::new);
    let mut slot_applied = use_signal(String::new);
    let substitutes = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let applied = slot_applied();
            let applied = applied.clone();
            async move {
                if applied.trim().chars().count() < 8 {
                    return None;
                }
                Some(list_substitutes(&cx, applied.trim()).await)
            }
        }
    });

    // --- GPS ---------------------------------------------------------------
    let mut gps_vehicle = use_signal(String::new);
    let mut gps_vehicle_applied = use_signal(String::new);
    let mut gps_ingest_text = use_signal(|| GPS_INGEST_EXAMPLE.to_string());
    let mut gps_offset = use_signal(|| 0i64);
    // The applied filter must be read INSIDE each resource closure, otherwise
    // the ReactiveContext never subscribes to it and the resource never
    // re-runs when the vehicle changes.
    let gps_live_handle = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let vehicle = gps_vehicle_applied().trim().to_string();
            async move {
                let v = if vehicle.is_empty() {
                    None
                } else {
                    Some(vehicle.as_str())
                };
                gps_live(&cx, v).await
            }
        }
    });
    let gps_ingest_parsed = validate_gps_ingest(&gps_ingest_text());
    let gps_events = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let (vehicle, o) = (gps_vehicle_applied().trim().to_string(), gps_offset());
            async move {
                let v = if vehicle.is_empty() {
                    None
                } else {
                    Some(vehicle.as_str())
                };
                // Fetch one extra row to fix the has_more off-by-one.
                list_gps_events(&cx, v, limit + 1, o).await
            }
        }
    });
    let gps_events_handle = gps_events;

    // --- Forecast ----------------------------------------------------------
    let mut forecast_kind = use_signal(String::new);
    let mut forecast_period = use_signal(String::new);
    let mut forecast_items = use_signal(|| FORECAST_ITEMS_EXAMPLE.to_string());
    let forecast_items_parsed = validate_forecast_items(&forecast_items());
    let forecast_kind_filter = forecast_kind();
    let forecast = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let kind = forecast_kind();
            let kind = kind.clone();
            async move {
                let k = if kind.is_empty() {
                    None
                } else {
                    Some(kind.as_str())
                };
                list_forecast(&cx, k, 50, 0).await
            }
        }
    });
    let forecast_handle = forecast;

    // --- HR signals --------------------------------------------------------
    let mut hr_leave_only = use_signal(|| false);
    let mut hr_overload_only = use_signal(|| false);
    let hr = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let (leave, overload) = (hr_leave_only(), hr_overload_only());
            async move {
                list_hr_signals(
                    &cx,
                    if leave { Some(true) } else { None },
                    if overload { Some(true) } else { None },
                    50,
                    0,
                )
                .await
            }
        }
    });
    let hr_handle = hr;

    // --- Family ask --------------------------------------------------------
    let mut fam_student = use_signal(String::new);
    let mut fam_question = use_signal(String::new);
    let mut fam_channel = use_signal(|| "portal".to_string());
    let mut fam_result = use_signal(|| None::<FamilyAskResponse>);
    let fam_channel_value = fam_channel();

    // --- Body builders -----------------------------------------------------
    let workload_body: Element = match &*workload.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load workload: {e}" }
        },
        Some(Ok(items)) if items.is_empty() => rsx! {
            EmptyState {
                title: "No workload stats".to_string(),
                description: "Recompute a week to derive per-teacher load.".to_string(),
            }
        },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("teacher", "Teacher"),
                    DataTableColumn::new("week", "Week start"),
                    DataTableColumn::new("periods", "Periods"),
                    DataTableColumn::new("b2b", "Back-to-back"),
                    DataTableColumn::new("load", "Load index"),
                ],
                rows: workload_table_rows(items),
                caption: "Weekly workload".to_string(),
            }
            p { class: "muted", "Showing first 50 workload rows." }
        },
    };

    let substitutes_body: Element = match &*substitutes.read() {
        None => rsx! { p { class: "muted", "Enter a slot id to fetch substitute offers." } },
        Some(Some(Err(e))) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load substitutes: {e}" }
        },
        Some(Some(Ok(items))) if items.is_empty() => rsx! {
            p { class: "muted", "No free candidates found for this slot." }
        },
        Some(Some(Ok(items))) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("candidate", "Candidate"),
                    DataTableColumn::new("subject", "Same subject"),
                    DataTableColumn::new("load", "Weekly load"),
                    DataTableColumn::new("score", "Score"),
                    DataTableColumn::new("status", "Status"),
                ],
                rows: substitutes_table_rows(items),
                caption: "Substitute offers".to_string(),
            }
        },
        _ => rsx! {},
    };

    let gps_live_body: Element = match &*gps_live_handle.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load live positions: {e}" }
        },
        Some(Ok(items)) if items.is_empty() => rsx! {
            p { class: "muted", "No GPS positions recorded yet." }
        },
        Some(Ok(items)) => rsx! {
            ul { class: "erp-timeline",
                for p in items {
                    li { key: "{p.vehicle}-{p.recorded_at}", class: "erp-timeline-item",
                        "{gps_position_label(p)}"
                    }
                }
            }
        },
    };

    let gps_events_body: Element = match &*gps_events.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load GPS events: {e}" }
        },
        Some(Ok(items)) if items.is_empty() && gps_offset() == 0 => rsx! {
            p { class: "muted", "No GPS events recorded." }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let page_items: Vec<GeofenceEventDto> =
                items.iter().take(limit as usize).cloned().collect();
            rsx! {
                ul { class: "erp-timeline",
                    for e in &page_items {
                        li { key: "{e.id}", class: "erp-timeline-item", "{gps_event_label(e)}" }
                    }
                }
                div { class: "erp-pager",
                    Button {
                        label: "← Prev".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: gps_offset() == 0,
                        on_click: move |_| gps_offset.set((gps_offset() - limit).max(0)),
                    }
                    span { class: "muted", "Offset {gps_offset()}" }
                    Button {
                        label: "Next →".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: !has_more,
                        on_click: move |_| gps_offset.set(gps_offset() + limit),
                    }
                }
            }
        }
    };

    let forecast_body: Element = match &*forecast.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load forecasts: {e}" }
        },
        Some(Ok(items)) if items.is_empty() => rsx! {
            EmptyState {
                title: "No forecasts".to_string(),
                description: "Recompute demand to fill the moving-average forecast table.".to_string(),
            }
        },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("kind", "Item kind"),
                    DataTableColumn::new("item", "Item"),
                    DataTableColumn::new("period", "Period"),
                    DataTableColumn::new("qty", "Forecast qty"),
                    DataTableColumn::new("method", "Method"),
                ],
                rows: forecast_table_rows(items),
                caption: "Demand forecasts".to_string(),
            }
            p { class: "muted", "Showing first 50 forecast rows." }
        },
    };

    let hr_body: Element = match &*hr.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load HR signals: {e}" }
        },
        Some(Ok(items)) if items.is_empty() => rsx! {
            EmptyState {
                title: "No HR signals".to_string(),
                description: "Recompute signals from staff leaves and timetable load.".to_string(),
            }
        },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("staff", "Staff"),
                    DataTableColumn::new("leave", "Leave spike"),
                    DataTableColumn::new("overload", "Overload"),
                    DataTableColumn::new("note", "Note"),
                    DataTableColumn::new("at", "Computed"),
                ],
                rows: hr_table_rows(items),
                caption: "HR signals".to_string(),
            }
            p { class: "muted", "Showing first 50 HR signal rows." }
        },
    };

    let solver_job_body: Element = match solver_job() {
        None => {
            rsx! { p { class: "muted", "Run the solver or look up a job id to see its solution." } }
        }
        Some(job) => {
            let status_line = format!(
                "{} · {} · score {}",
                job.kind,
                job.status,
                job.score
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "—".to_string())
            );
            let solution_text = job
                .solution
                .as_ref()
                .map(pretty_json)
                .unwrap_or_else(|| "No solution yet.".to_string());
            let input_text = pretty_json(&job.input);
            rsx! {
                Card {
                    div { class: "erp-detail",
                        p { class: "muted", "{status_line}" }
                        p { class: "muted", "Job {short_id(&job.id)}" }
                        pre { class: "erp-json-view", "{solution_text}" }
                        details {
                            summary { "Input" }
                            pre { class: "erp-json-view", "{input_text}" }
                        }
                    }
                }
            }
        }
    };

    rsx! {
        section { class: "erp-panel erp-smart-ops",
            h2 { class: "erp-panel-title", "Smart operations" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            h3 { class: "erp-subhead", "Solver" }
            div { class: "erp-form erp-form--inline",
                label { r#for: "solver-kind", "Kind" }
                select {
                    id: "solver-kind",
                    value: "{solver_kind()}",
                    onchange: move |evt| solver_kind.set(evt.value()),
                    option { value: "timetable", "Timetable" }
                    option { value: "exam", "Exam" }
                    option { value: "routes", "Routes" }
                }
            }
            div { class: "erp-form",
                textarea {
                    class: "ds-input erp-json-input",
                    rows: "10",
                    value: "{solver_input()}",
                    oninput: move |evt| solver_input.set(evt.value()),
                }
                if let Err(e) = &solver_input_parsed {
                    p { class: "error", "Solver input invalid: {e}" }
                }
                if can_write {
                    Button {
                        label: if confirm_armed() == Some("solver".to_string()) { "Click again to run".to_string() } else { "Run solver".to_string() },
                        disabled: solver_submit_disabled,
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                if confirm_armed() != Some("solver".to_string()) {
                                    confirm_armed.set(Some("solver".to_string()));
                                    return;
                                }
                                confirm_armed.set(None);
                                let cx = cx.clone();
                                let kind = solver_kind().trim().to_string();
                                let Ok(input) = validate_solver_input(&solver_input()) else {
                                    msg.set(Some("Solver input is invalid.".to_string()));
                                    return;
                                };
                                spawn(async move {
                                    match create_solver_job(&cx, &kind, &input).await {
                                        Ok(job) => {
                                            msg.set(Some(format!("Solver job {} finished: {}.", job.status, job.id)));
                                            solver_job.set(Some(job));
                                        }
                                        Err(e) => msg.set(Some(format!("Solver failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            div { class: "erp-form erp-form--inline",
                Input {
                    value: solver_lookup(),
                    placeholder: "Job id (UUID)".to_string(),
                    on_input: move |v| solver_lookup.set(v),
                }
                Button {
                    label: "Fetch job".to_string(),
                    variant: ButtonVariant::Secondary,
                    size: ButtonSize::Sm,
                    disabled: solver_lookup().trim().chars().count() < 8,
                    on_click: {
                        let cx = cx.clone();
                        move |_| {
                            let cx = cx.clone();
                            let id = solver_lookup().trim().to_string();
                            spawn(async move {
                                match get_solver_job(&cx, &id).await {
                                    Ok(job) => solver_job.set(Some(job)),
                                    Err(e) => msg.set(Some(format!("Lookup failed: {e}"))),
                                }
                            });
                        }
                    },
                }
            }
            {solver_job_body}
            h3 { class: "erp-subhead", "Weekly workload" }
            div { class: "erp-filters",
                label { r#for: "workload-week", "Week of (YYYY-MM-DD)" }
                Input {
                    value: week(),
                    placeholder: "Defaults to the current week".to_string(),
                    on_input: move |v| week.set(v),
                }
                Button {
                    label: "Apply".to_string(),
                    variant: ButtonVariant::Secondary,
                    size: ButtonSize::Sm,
                    disabled: week_invalid,
                    on_click: move |_| week_applied.set(week().trim().to_string()),
                }
                if can_write {
                    Button {
                        label: if confirm_armed() == Some("workload".to_string()) { "Click again to recompute".to_string() } else { "Recompute workload".to_string() },
                        disabled: week_invalid,
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                if confirm_armed() != Some("workload".to_string()) {
                                    confirm_armed.set(Some("workload".to_string()));
                                    return;
                                }
                                confirm_armed.set(None);
                                let cx = cx.clone();
                                let mut workload_handle = workload_handle;
                                let raw = week().trim().to_string();
                                if !raw.is_empty() && !is_valid_ymd(&raw) {
                                    msg.set(Some("Week must be YYYY-MM-DD.".to_string()));
                                    return;
                                }
                                let wk_owned = if raw.is_empty() { None } else { Some(raw) };
                                spawn(async move {
                                    match recompute_workload(&cx, wk_owned.as_deref()).await {
                                        Ok(r) => {
                                            msg.set(Some(format!(
                                                "Recomputed workload for {} teachers (week {}).",
                                                r.teachers, r.week_start
                                            )));
                                            workload_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Recompute failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            if week_invalid {
                p { class: "error", "Week must be YYYY-MM-DD." }
            }
            {workload_body}
            h3 { class: "erp-subhead", "Substitutes" }
            div { class: "erp-form erp-form--inline",
                Input {
                    value: slot_id(),
                    placeholder: "Slot id (UUID)".to_string(),
                    on_input: move |v| slot_id.set(v),
                }
                Button {
                    label: "Find offers".to_string(),
                    variant: ButtonVariant::Secondary,
                    size: ButtonSize::Sm,
                    disabled: slot_id().trim().chars().count() < 8,
                    on_click: move |_| slot_applied.set(slot_id().trim().to_string()),
                }
            }
            {substitutes_body}
            h3 { class: "erp-subhead", "GPS telemetry" }
            div { class: "erp-form erp-form--inline",
                Input {
                    value: gps_vehicle(),
                    placeholder: "Vehicle id (optional — empty shows the fleet)".to_string(),
                    on_input: move |v| gps_vehicle.set(v),
                }
                Button {
                    label: "Apply".to_string(),
                    variant: ButtonVariant::Secondary,
                    size: ButtonSize::Sm,
                    on_click: move |_| {
                        gps_vehicle_applied.set(gps_vehicle().trim().to_string());
                        gps_offset.set(0);
                    },
                }
            }
            {gps_live_body}
            if can_write {
                div { class: "erp-form",
                    textarea {
                        class: "ds-input erp-json-input",
                        rows: "6",
                        value: "{gps_ingest_text()}",
                        oninput: move |evt| gps_ingest_text.set(evt.value()),
                    }
                    if let Err(e) = &gps_ingest_parsed {
                        p { class: "error", "Ingest payload invalid: {e}" }
                    }
                    Button {
                        label: "Ingest batch".to_string(),
                        disabled: gps_ingest_parsed.is_err(),
                        on_click: {
                            let cx = cx.clone();
                            let gps_events_handle = gps_events_handle;
                            move |_| {
                                let cx = cx.clone();
                                let mut gps_events_handle = gps_events_handle;
                                let Ok(payload) = validate_gps_ingest(&gps_ingest_text()) else {
                                    msg.set(Some("Ingest payload is invalid.".to_string()));
                                    return;
                                };
                                spawn(async move {
                                    match gps_ingest(&cx, &payload).await {
                                        Ok(r) => {
                                            msg.set(Some(format!(
                                                "Ingested {} positions; {} overspeed events.",
                                                r.accepted, r.events
                                            )));
                                            gps_events_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Ingest failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            h3 { class: "erp-subhead", "GPS events" }
            {gps_events_body}
            h3 { class: "erp-subhead", "Demand forecast" }
            div { class: "erp-filters",
                label { r#for: "forecast-kind", "Item kind" }
                select {
                    id: "forecast-kind",
                    value: "{forecast_kind_filter}",
                    onchange: move |evt| forecast_kind.set(evt.value()),
                    option { value: "", "All" }
                    option { value: "inventory", "Inventory" }
                    option { value: "library", "Library" }
                    option { value: "canteen", "Canteen" }
                }
            }
            if can_write {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: forecast_period(),
                        placeholder: "Period start (YYYY-MM-DD, optional)".to_string(),
                        on_input: move |v| forecast_period.set(v),
                    }
                    if !forecast_period().trim().is_empty() && !is_valid_ymd(&forecast_period()) {
                        p { class: "error", "Period start must be YYYY-MM-DD." }
                    }
                }
                div { class: "erp-form",
                    textarea {
                        class: "ds-input erp-json-input",
                        rows: "6",
                        value: "{forecast_items()}",
                        oninput: move |evt| forecast_items.set(evt.value()),
                    }
                    if let Err(e) = &forecast_items_parsed {
                        p { class: "error", "Items invalid: {e}" }
                    }
                    Button {
                        label: if confirm_armed() == Some("forecast".to_string()) { "Click again to recompute".to_string() } else { "Recompute forecast".to_string() },
                        disabled: forecast_items_parsed.is_err()
                            || (!forecast_period().trim().is_empty() && !is_valid_ymd(&forecast_period())),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                if confirm_armed() != Some("forecast".to_string()) {
                                    confirm_armed.set(Some("forecast".to_string()));
                                    return;
                                }
                                confirm_armed.set(None);
                                let cx = cx.clone();
                                let mut forecast_handle = forecast_handle;
                                let kind = forecast_kind();
                                let kind = if kind.is_empty() { "inventory".to_string() } else { kind };
                                let period = forecast_period().trim().to_string();
                                let Ok(items) = validate_forecast_items(&forecast_items()) else {
                                    msg.set(Some("Forecast items are invalid.".to_string()));
                                    return;
                                };
                                if !period.is_empty() && !is_valid_ymd(&period) {
                                    msg.set(Some("Period start must be YYYY-MM-DD.".to_string()));
                                    return;
                                }
                                spawn(async move {
                                    let body = build_forecast_body(&kind, &period, items);
                                    match recompute_forecast(&cx, &body).await {
                                        Ok(r) => {
                                            msg.set(Some(format!(
                                                "Forecasted {} items ({} for {}).",
                                                r.forecasts, r.item_kind, r.period_start
                                            )));
                                            forecast_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Forecast failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {forecast_body}
            h3 { class: "erp-subhead", "HR signals" }
            div { class: "erp-filters",
                label {
                    input {
                        r#type: "checkbox",
                        checked: hr_leave_only(),
                        onchange: move |evt| hr_leave_only.set(evt.checked()),
                    }
                    " Leave spike only"
                }
                label {
                    input {
                        r#type: "checkbox",
                        checked: hr_overload_only(),
                        onchange: move |evt| hr_overload_only.set(evt.checked()),
                    }
                    " Overload only"
                }
                if can_write {
                    Button {
                        label: if confirm_armed() == Some("hr".to_string()) { "Click again to recompute".to_string() } else { "Recompute HR signals".to_string() },
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                if confirm_armed() != Some("hr".to_string()) {
                                    confirm_armed.set(Some("hr".to_string()));
                                    return;
                                }
                                confirm_armed.set(None);
                                let cx = cx.clone();
                                let mut hr_handle = hr_handle;
                                spawn(async move {
                                    match recompute_hr_signals(&cx).await {
                                        Ok(r) => {
                                            msg.set(Some(format!("Recomputed HR signals for {} staff.", r.staff)));
                                            hr_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Recompute failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {hr_body}
            h3 { class: "erp-subhead", "Family Q&A" }
            div { class: "erp-form erp-form--inline",
                Input {
                    value: fam_student(),
                    placeholder: "Student profile id (UUID)".to_string(),
                    on_input: move |v| fam_student.set(v),
                }
                label { r#for: "fam-channel", "Channel" }
                select {
                    id: "fam-channel",
                    value: "{fam_channel_value}",
                    onchange: move |evt| fam_channel.set(evt.value()),
                    option { value: "portal", "Portal" }
                    option { value: "wa", "WhatsApp" }
                }
            }
            div { class: "erp-form",
                textarea {
                    class: "ds-input erp-json-input",
                    rows: "3",
                    placeholder: "Ask about dues, attendance, or circulars…".to_string(),
                    value: "{fam_question()}",
                    oninput: move |evt| fam_question.set(evt.value()),
                }
                Button {
                    label: "Ask".to_string(),
                    disabled: fam_student().trim().chars().count() < 8 || fam_question().trim().is_empty(),
                    on_click: {
                        let cx = cx.clone();
                        move |_| {
                            let cx = cx.clone();
                            let (student, question, channel) = (
                                fam_student().trim().to_string(),
                                fam_question().trim().to_string(),
                                fam_channel().trim().to_string(),
                            );
                            spawn(async move {
                                match family_ask(&cx, &student, &question, &channel).await {
                                    Ok(r) => {
                                        fam_question.set(String::new());
                                        fam_result.set(Some(r));
                                    }
                                    Err(e) => msg.set(Some(format!("Ask failed: {e}"))),
                                }
                            });
                        }
                    },
                }
            }
            if let Some(r) = fam_result() {
                Card {
                    div { class: "erp-detail",
                        p { class: "muted", "Thread {short_id(&r.thread_id)}" }
                        p { "{r.answer}" }
                        if r.citations.is_empty() {
                            p { class: "muted", "No citations." }
                        } else {
                            ul { class: "erp-timeline",
                                for c in &r.citations {
                                    li { key: "{c.kind}-{c.id}", class: "erp-timeline-item",
                                        "{c.kind}: {c.label}"
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solver_input_validation() {
        assert!(validate_solver_input(SOLVER_INPUT_EXAMPLE).is_ok());
        assert!(validate_solver_input("{\"entries\": [], \"rooms\": [\"R1\"]}").is_err());
        assert!(validate_solver_input("{\"entries\": [{\"id\": \"a\"}], \"rooms\": []}").is_err());
        assert!(
            validate_solver_input("{\"entries\": [{\"id\": \"\"}], \"rooms\": [\"R1\"]}").is_err()
        );
        assert!(validate_solver_input("not json").is_err());
    }

    #[test]
    fn gps_ingest_validation_wraps_bare_arrays() {
        let bare = r#"[{ "vehicle": "v1", "lat": 10.0, "lon": 20.0 }]"#;
        let wrapped = validate_gps_ingest(bare).unwrap();
        assert!(wrapped.get("positions").is_some(), "got: {wrapped}");
        assert!(validate_gps_ingest(GPS_INGEST_EXAMPLE).is_ok());
        assert!(validate_gps_ingest("[]").is_err());
        let bad_lat = r#"[{ "vehicle": "v1", "lat": 99.0, "lon": 20.0 }]"#;
        assert!(validate_gps_ingest(bad_lat).is_err());
        let no_vehicle = r#"[{ "lat": 10.0, "lon": 20.0 }]"#;
        assert!(validate_gps_ingest(no_vehicle).is_err());
    }

    #[test]
    fn forecast_items_validation_and_body() {
        assert!(validate_forecast_items(FORECAST_ITEMS_EXAMPLE).is_ok());
        assert!(validate_forecast_items("[]").is_err());
        let negative = r#"[{ "history": [1, -2] }]"#;
        assert!(validate_forecast_items(negative).is_err());
        let body = build_forecast_body(
            "inventory",
            " 2026-09-07 ",
            validate_forecast_items(FORECAST_ITEMS_EXAMPLE).unwrap(),
        );
        assert_eq!(body["item_kind"], "inventory");
        assert_eq!(body["period_start"], "2026-09-07");
        let body_no_period = build_forecast_body("library", "", serde_json::json!([]));
        assert!(body_no_period.get("period_start").is_none());
    }

    #[test]
    fn labels_and_rows_render() {
        let p = GpsPositionDto {
            vehicle: "v1".to_string(),
            lat: 12.9716,
            lon: 77.5946,
            speed: 90,
            recorded_at: "2026-09-12T10:00:00Z".to_string(),
        };
        let label = gps_position_label(&p);
        assert!(label.contains("12.97160"), "got: {label}");
        let e = GeofenceEventDto {
            id: "e1".to_string(),
            vehicle: "abcd1234-ffff".to_string(),
            kind: "overspeed".to_string(),
            meta: serde_json::json!({ "speed": 95, "limit": 80 }),
            created_at: String::new(),
        };
        assert!(
            gps_event_label(&e).contains("95"),
            "got: {}",
            gps_event_label(&e)
        );

        fn app(rows: Vec<DataTableRow>) -> Element {
            rsx! {
                DataTable {
                    columns: vec![DataTableColumn::new("teacher", "Teacher")],
                    rows,
                    caption: "Weekly workload".to_string(),
                }
            }
        }
        let items = vec![WorkloadDto {
            teacher: "abcd1234-0000".to_string(),
            week_start: "2026-09-07".to_string(),
            periods: 24,
            back_to_back: 3,
            load_index: "25.5".to_string(),
            computed_at: String::new(),
        }];
        let mut vdom = VirtualDom::new_with_props(app, workload_table_rows(&items));
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("25.5"), "got: {html}");
        assert!(html.contains("abcd1234"), "got: {html}");
    }
}
