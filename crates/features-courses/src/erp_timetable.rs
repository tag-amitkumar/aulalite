// crates/features-courses/src/erp_timetable.rs
//! AulaLite ERP — timetable (rooms, weekly slots, ad-hoc room bookings).
//!
//! DTO mirrors track `crates/backend/src/handlers/erp_timetable.rs`. Times
//! cross the wire as `HH:MM[:SS]` strings (and RFC3339 for bookings); the UI
//! treats them opaquely and never parses them except for display.

use crate::api::{fetch_json, use_api, ApiContext, ApiError};
use crate::erp_foundation::list_batches;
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

/// Client-side HH:MM check (accepts HH:MM and HH:MM:SS).
pub fn is_valid_hm(s: &str) -> bool {
    let t = s.trim();
    chrono::NaiveTime::parse_from_str(t, "%H:%M").is_ok()
        || chrono::NaiveTime::parse_from_str(t, "%H:%M:%S").is_ok()
}

/// Client-side day 0–6 check.
pub fn is_valid_dow(s: &str) -> bool {
    matches!(s.trim().parse::<i16>(), Ok(0..=6))
}

/// Client-side RFC3339 check for ad-hoc room bookings (the backend parses
/// `starts_at` / `ends_at` as `DateTime<Utc>`).
pub fn is_valid_rfc3339(s: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(s.trim()).is_ok()
}

// ---------------------------------------------------------------------------
// DTO mirrors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct RoomDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub campus_id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub capacity: i32,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub facilities: serde_json::Value,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct SlotDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub batch_id: String,
    #[serde(default)]
    pub academic_year_id: Option<String>,
    #[serde(default)]
    pub term_id: Option<String>,
    #[serde(default)]
    pub day_of_week: i16,
    #[serde(default)]
    pub starts_at: String,
    #[serde(default)]
    pub ends_at: String,
    #[serde(default)]
    pub course_id: Option<String>,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub teacher_id: Option<String>,
    #[serde(default)]
    pub room_id: Option<String>,
    #[serde(default)]
    pub valid_from: String,
    #[serde(default)]
    pub valid_to: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct RoomBookingDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub tenant_id: String,
    #[serde(default)]
    pub room_id: String,
    #[serde(default)]
    pub booked_by: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub starts_at: String,
    #[serde(default)]
    pub ends_at: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

// ---------------------------------------------------------------------------
// Fetch helpers
// ---------------------------------------------------------------------------

fn page(limit: i64, offset: i64) -> String {
    format!("limit={limit}&offset={offset}")
}

pub async fn list_rooms(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<RoomDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/rooms?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateRoomBody<'a> {
    pub name: &'a str,
    pub code: &'a str,
    pub capacity: i32,
}

pub async fn create_room(
    cx: &ApiContext,
    name: &str,
    code: &str,
    capacity: i32,
) -> Result<RoomDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/rooms",
        Some(&CreateRoomBody {
            name,
            code,
            capacity,
        }),
    )
    .await
}

pub async fn delete_room(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(cx, "DELETE", &format!("/v1/rooms/{id}"), None::<&()>).await
}

pub async fn list_slots(
    cx: &ApiContext,
    batch_id: Option<&str>,
    day: Option<i16>,
    limit: i64,
    offset: i64,
) -> Result<Vec<SlotDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(b) = batch_id.filter(|b| !b.is_empty()) {
        qstr.push_str(&format!("&batch_id={}", q(b)));
    }
    if let Some(d) = day {
        qstr.push_str(&format!("&day_of_week={d}"));
    }
    fetch_json(cx, "GET", &format!("/v1/timetable?{qstr}"), None::<&()>).await
}

pub async fn get_slot(cx: &ApiContext, id: &str) -> Result<SlotDto, ApiError> {
    fetch_json(cx, "GET", &format!("/v1/timetable/{id}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct CreateSlotBody<'a> {
    pub batch_id: &'a str,
    pub day_of_week: i16,
    pub starts_at: &'a str,
    pub ends_at: &'a str,
    pub subject: Option<&'a str>,
}

pub async fn create_slot(cx: &ApiContext, body: &CreateSlotBody<'_>) -> Result<SlotDto, ApiError> {
    fetch_json(cx, "POST", "/v1/timetable", Some(body)).await
}

pub async fn delete_slot(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(cx, "DELETE", &format!("/v1/timetable/{id}"), None::<&()>).await
}

pub async fn list_bookings(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<RoomBookingDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/room-bookings?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateBookingBody<'a> {
    pub room_id: &'a str,
    pub title: &'a str,
    pub starts_at: &'a str,
    pub ends_at: &'a str,
}

pub async fn create_booking(
    cx: &ApiContext,
    body: &CreateBookingBody<'_>,
) -> Result<RoomBookingDto, ApiError> {
    fetch_json(cx, "POST", "/v1/room-bookings", Some(body)).await
}

pub async fn delete_booking(cx: &ApiContext, id: &str) -> Result<(), ApiError> {
    fetch_json(
        cx,
        "DELETE",
        &format!("/v1/room-bookings/{id}"),
        None::<&()>,
    )
    .await
}

// ---------------------------------------------------------------------------
// Pure helpers (SSR-testable)
// ---------------------------------------------------------------------------

/// Weekday label for the backend's 0–6 (Monday-first) convention.
pub fn weekday_label(day: i16) -> String {
    match day {
        0 => "Mon",
        1 => "Tue",
        2 => "Wed",
        3 => "Thu",
        4 => "Fri",
        5 => "Sat",
        6 => "Sun",
        _ => "?",
    }
    .to_string()
}

/// "Mon 09:00–09:45" compact cell.
pub fn slot_when(s: &SlotDto) -> String {
    format!(
        "{} {}–{}",
        weekday_label(s.day_of_week),
        s.starts_at,
        s.ends_at
    )
}

pub fn slot_table_rows(items: &[SlotDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|s| {
            DataTableRow::new(
                s.id.clone(),
                vec![
                    slot_when(s),
                    s.subject.clone().unwrap_or_else(|| "—".to_string()),
                    s.status.clone(),
                ],
            )
        })
        .collect()
}

pub fn room_table_rows(items: &[RoomDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|r| {
            DataTableRow::new(
                r.id.clone(),
                vec![
                    r.name.clone(),
                    r.code.clone(),
                    r.capacity.to_string(),
                    r.kind.clone(),
                    if r.active {
                        "Active".to_string()
                    } else {
                        "Inactive".to_string()
                    },
                ],
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

/// Timetable hub: rooms CRUD, weekly slots (day filter + detail + delete),
/// and ad-hoc room bookings.
#[component]
pub fn TimetablePanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut day = use_signal(|| None::<i16>);
    let mut msg = use_signal(|| None::<String>);
    let mut room_name = use_signal(String::new);
    let mut room_code = use_signal(String::new);
    let mut room_cap = use_signal(|| "40".to_string());
    let mut selected_slot = use_signal(|| None::<String>);
    let mut slot_batch = use_signal(String::new);
    let mut slot_day = use_signal(|| "0".to_string());
    let mut slot_start = use_signal(|| "09:00".to_string());
    let mut slot_end = use_signal(|| "09:45".to_string());
    let mut slot_subject = use_signal(String::new);
    let mut booking_room = use_signal(String::new);
    let mut booking_title = use_signal(String::new);
    let mut booking_start = use_signal(String::new);
    let mut booking_end = use_signal(String::new);
    let confirm_armed = use_signal(|| None::<String>);

    let rooms = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let o = offset();
            // Fetch one extra row to fix the has_more off-by-one.
            async move { list_rooms(&cx, limit + 1, o).await }
        }
    });
    let rooms_handle = rooms;
    let slots = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let d = day();
            async move { list_slots(&cx, None, d, 100, 0).await }
        }
    });
    let slots_handle = slots;
    let bookings = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_bookings(&cx, 50, 0).await }
        }
    });
    let bookings_handle = bookings;
    // Batch picker for the slot form — a raw UUID box is unusable because no
    // screen surfaces batch ids.
    let batches = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_batches(&cx, 100, 0).await }
        }
    });
    let slot_detail = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let id = selected_slot();
            async move {
                match id {
                    Some(id) if id.trim().len() >= 8 => Some(get_slot(&cx, &id).await),
                    _ => None,
                }
            }
        }
    });

    let day_filter: Option<i16> = day();
    let rooms_body: Element = match &*rooms.read() {
        None => rsx! {
            div { class: "erp-loading",
                SkeletonLine { width: "70%".to_string() }
                SkeletonLine { width: "55%".to_string() }
            }
        },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error", "Couldn't load rooms: {e}" }
        },
        Some(Ok(items)) if items.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No rooms yet".to_string(),
                description: "Add classrooms, labs, and halls to schedule against.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let page_items: Vec<RoomDto> = items.iter().take(limit as usize).cloned().collect();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("name", "Room"),
                        DataTableColumn::new("code", "Code"),
                        DataTableColumn::new("cap", "Capacity"),
                        DataTableColumn::new("kind", "Kind"),
                        DataTableColumn::new("status", "Status"),
                    ],
                    rows: room_table_rows(&page_items),
                    caption: "Rooms".to_string(),
                }
                div { class: "erp-pager",
                    Button {
                        label: "← Prev".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: offset() == 0,
                        on_click: move |_| offset.set((offset() - limit).max(0)),
                    }
                    span { class: "muted", "Offset {offset()}" }
                    Button {
                        label: "Next →".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: !has_more,
                        on_click: move |_| offset.set(offset() + limit),
                    }
                }
                if can_write {
                    div { class: "erp-inline-actions",
                        for r in &page_items {
                            span { key: "{r.id}",
                                Button {
                                    label: if confirm_armed() == Some(format!("room:{}", r.id)) { "Click again to confirm".to_string() } else { format!("Delete {}", r.code) },
                                    variant: ButtonVariant::Ghost,
                                    size: ButtonSize::Sm,
                                    on_click: {
                                        let cx = cx.clone();
                                        let id = r.id.clone();
                                        let rooms_handle = rooms_handle;
                                        let mut confirm_armed = confirm_armed;
                                        move |_| {
                                            let key = format!("room:{id}");
                                            if confirm_armed() != Some(key.clone()) {
                                                confirm_armed.set(Some(key));
                                                return;
                                            }
                                            confirm_armed.set(None);
                                            let cx = cx.clone();
                                            let id = id.clone();
                                            let mut rooms_handle = rooms_handle;
                                            spawn(async move {
                                                match delete_room(&cx, &id).await {
                                                    Ok(_) => rooms_handle.restart(),
                                                    Err(e) => msg.set(Some(format!("Delete failed: {e}"))),
                                                }
                                            });
                                        }
                                    },
                                }
                            }
                        }
                    }
                }
            }
        }
    };

    let slots_body: Element = match &*slots.read() {
        None => rsx! { SkeletonLine { width: "65%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load timetable: {e}" } },
        Some(Ok(items)) if items.is_empty() => {
            rsx! { p { class: "muted", "No slots for this filter." } }
        }
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("when", "When"),
                    DataTableColumn::new("subject", "Subject"),
                    DataTableColumn::new("status", "Status"),
                ],
                rows: slot_table_rows(items),
                caption: "Timetable slots".to_string(),
            }
            p { class: "muted", "Showing first 100 slots for this filter." }
            div { class: "erp-detail-picker",
                label { r#for: "slot-detail", "Slot detail" }
                select {
                    id: "slot-detail",
                    onchange: move |evt| {
                        let v = evt.value();
                        selected_slot.set(if v.is_empty() { None } else { Some(v) });
                    },
                    option { value: "", "Pick a slot…" }
                    for s in items {
                        option { key: "{s.id}", value: "{s.id}", "{slot_when(s)}" }
                    }
                }
            }
        },
    };

    let slot_detail_body: Element = match &*slot_detail.read() {
        Some(Some(Ok(s))) => {
            let armed = confirm_armed() == Some(format!("slot:{}", s.id));
            rsx! {
            Card {
                div { class: "erp-detail",
                    h3 { "{slot_when(s)}" }
                    p { class: "muted",
                        "Subject: {s.subject.clone().unwrap_or_else(|| \"—\".to_string())} · Valid from {s.valid_from}" }
                    if can_write {
                        Button {
                            label: if armed { "Click again to confirm".to_string() } else { "Delete slot".to_string() },
                            variant: ButtonVariant::Destructive,
                            size: ButtonSize::Sm,
                            on_click: {
                                let cx = cx.clone();
                                let id = s.id.clone();
                                let slots_handle = slots_handle;
                                let mut confirm_armed = confirm_armed;
                                move |_| {
                                    let key = format!("slot:{id}");
                                    if confirm_armed() != Some(key.clone()) {
                                        confirm_armed.set(Some(key));
                                        return;
                                    }
                                    confirm_armed.set(None);
                                    let cx = cx.clone();
                                    let id = id.clone();
                                    let mut slots_handle = slots_handle;
                                    spawn(async move {
                                        match delete_slot(&cx, &id).await {
                                            Ok(_) => {
                                                selected_slot.set(None);
                                                slots_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Delete failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
            }
            }
        }
        Some(Some(Err(e))) => rsx! { p { class: "error", "Couldn't load slot: {e}" } },
        _ => rsx! {},
    };

    let bookings_body: Element = match &*bookings.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load bookings: {e}" }
        },
        Some(Ok(items)) if items.is_empty() => rsx! {
            EmptyState {
                title: "No bookings yet".to_string(),
                description: "No bookings yet.".to_string(),
            }
        },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("title", "Title"),
                    DataTableColumn::new("at", "Starts"),
                    DataTableColumn::new("status", "Status"),
                ],
                rows: items
                    .iter()
                    .map(|b| DataTableRow::new(b.id.clone(), vec![b.title.clone(), b.starts_at.clone(), b.status.clone()]))
                    .collect(),
                caption: "Room bookings".to_string(),
            }
            p { class: "muted", "Showing first 50 bookings." }
            if can_write {
                div { class: "erp-inline-actions",
                    for b in items {
                        span { key: "{b.id}",
                            Button {
                                label: if confirm_armed() == Some(format!("booking:{}", b.id)) { "Click again to confirm".to_string() } else { format!("Cancel {}", b.title) },
                                variant: ButtonVariant::Ghost,
                                size: ButtonSize::Sm,
                                on_click: {
                                    let cx = cx.clone();
                                    let id = b.id.clone();
                                    let bookings_handle = bookings_handle;
                                    let mut confirm_armed = confirm_armed;
                                    move |_| {
                                        let key = format!("booking:{id}");
                                        if confirm_armed() != Some(key.clone()) {
                                            confirm_armed.set(Some(key));
                                            return;
                                        }
                                        confirm_armed.set(None);
                                        let cx = cx.clone();
                                        let id = id.clone();
                                        let mut bookings_handle = bookings_handle;
                                        spawn(async move {
                                            match delete_booking(&cx, &id).await {
                                                Ok(_) => bookings_handle.restart(),
                                                Err(e) => msg.set(Some(format!("Cancel failed: {e}"))),
                                            }
                                        });
                                    }
                                },
                            }
                        }
                    }
                }
            }
        },
    };

    // Room picker for the ad-hoc booking form.
    let room_options: Vec<(String, String)> = match &*rooms.read() {
        Some(Ok(items)) => items
            .iter()
            .take(limit as usize)
            .map(|r| (r.id.clone(), format!("{} ({})", r.name, r.code)))
            .collect(),
        _ => Vec::new(),
    };
    let batch_options: Vec<(String, String)> = match &*batches.read() {
        Some(Ok(items)) => items
            .iter()
            .map(|b| (b.id.clone(), b.name.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let slot_batch_value = slot_batch();
    let booking_room_value = booking_room();
    let booking_form_invalid = booking_room().trim().is_empty()
        || booking_title().trim().is_empty()
        || !is_valid_rfc3339(&booking_start())
        || !is_valid_rfc3339(&booking_end());

    rsx! {
        section { class: "erp-panel erp-timetable",
            h2 { class: "erp-panel-title", "Timetable & rooms" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            h3 { class: "erp-subhead", "Rooms" }
            if can_write {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: room_name(),
                        placeholder: "Room name".to_string(),
                        on_input: move |v| room_name.set(v),
                    }
                    Input {
                        value: room_code(),
                        placeholder: "Code".to_string(),
                        on_input: move |v| room_code.set(v),
                    }
                    Input {
                        value: room_cap(),
                        placeholder: "Capacity (default 40)".to_string(),
                        on_input: move |v| room_cap.set(v),
                    }
                    if !room_cap().trim().is_empty() && room_cap().trim().parse::<i32>().is_err() {
                        p { class: "error", "Capacity must be a whole number." }
                    }
                    Button {
                        label: "Add room".to_string(),
                        disabled: room_name().trim().is_empty() || room_code().trim().is_empty() || (!room_cap().trim().is_empty() && room_cap().trim().parse::<i32>().is_err()),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut rooms_handle = rooms_handle;
                                let (n, c, cap_raw) = (room_name().trim().to_string(), room_code().trim().to_string(), room_cap().trim().to_string());
                                if !cap_raw.is_empty() && cap_raw.parse::<i32>().is_err() {
                                    msg.set(Some("Capacity must be a whole number.".to_string()));
                                    return;
                                }
                                spawn(async move {
                                    let cap: i32 = if cap_raw.is_empty() { 40 } else { cap_raw.parse::<i32>().unwrap_or(40) }.max(1);
                                    match create_room(&cx, &n, &c, cap).await {
                                        Ok(_) => {
                                            room_name.set(String::new());
                                            room_code.set(String::new());
                                            rooms_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Create failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {rooms_body}
            h3 { class: "erp-subhead", "Weekly slots" }
            div { class: "erp-filters",
                label { r#for: "slot-day", "Day" }
                select {
                    id: "slot-day",
                    value: if day_filter.is_some() { day_filter.unwrap_or(0).to_string() } else { "all".to_string() },
                    onchange: move |evt| {
                        let v = evt.value();
                        day.set(v.parse::<i16>().ok());
                    },
                    option { value: "all", "All days" }
                    option { value: "0", "Monday" }
                    option { value: "1", "Tuesday" }
                    option { value: "2", "Wednesday" }
                    option { value: "3", "Thursday" }
                    option { value: "4", "Friday" }
                    option { value: "5", "Saturday" }
                    option { value: "6", "Sunday" }
                }
            }
            if can_write {
                Card {
                    div { class: "erp-form",
                        label { r#for: "slot-batch", "Batch" }
                        select {
                            id: "slot-batch",
                            value: "{slot_batch_value}",
                            onchange: move |evt| slot_batch.set(evt.value()),
                            option { value: "", "Pick a batch…" }
                            for (id, label) in batch_options.iter() {
                                option { key: "{id}", value: "{id}", "{label}" }
                            }
                        }
                        div { class: "erp-form-row",
                            Input {
                                value: slot_day(),
                                placeholder: "Day 0–6".to_string(),
                                on_input: move |v| slot_day.set(v),
                            }
                            Input {
                                value: slot_start(),
                                placeholder: "Starts HH:MM".to_string(),
                                on_input: move |v| slot_start.set(v),
                            }
                            Input {
                                value: slot_end(),
                                placeholder: "Ends HH:MM".to_string(),
                                on_input: move |v| slot_end.set(v),
                            }
                        }
                        if !slot_day().trim().is_empty() && !is_valid_dow(&slot_day()) {
                            p { class: "error", "Day must be 0–6." }
                        }
                        if !slot_start().trim().is_empty() && !is_valid_hm(&slot_start()) {
                            p { class: "error", "Starts must be HH:MM." }
                        }
                        if !slot_end().trim().is_empty() && !is_valid_hm(&slot_end()) {
                            p { class: "error", "Ends must be HH:MM." }
                        }
                        Input {
                            value: slot_subject(),
                            placeholder: "Subject (optional)".to_string(),
                            on_input: move |v| slot_subject.set(v),
                        }
                        Button {
                            label: "Add slot".to_string(),
                            disabled: slot_batch().trim().is_empty() || !is_valid_dow(&slot_day()) || !is_valid_hm(&slot_start()) || !is_valid_hm(&slot_end()),
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut slots_handle = slots_handle;
                                    let (batch, start, end, subj, day_raw) = (slot_batch().trim().to_string(), slot_start().trim().to_string(), slot_end().trim().to_string(), slot_subject().trim().to_string(), slot_day().trim().to_string());
                                    if !is_valid_dow(&day_raw) {
                                        msg.set(Some("Day must be 0–6.".to_string()));
                                        return;
                                    }
                                    if !is_valid_hm(&start) || !is_valid_hm(&end) {
                                        msg.set(Some("Times must be HH:MM.".to_string()));
                                        return;
                                    }
                                    spawn(async move {
                                        let dow: i16 = day_raw.parse::<i16>().unwrap_or_default();
                                        let body = CreateSlotBody {
                                            batch_id: &batch,
                                            day_of_week: dow,
                                            starts_at: &start,
                                            ends_at: &end,
                                            subject: if subj.is_empty() { None } else { Some(subj.as_str()) },
                                        };
                                        match create_slot(&cx, &body).await {
                                            Ok(_) => {
                                                slot_batch.set(String::new());
                                                slot_subject.set(String::new());
                                                slots_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Create failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
            }
            {slots_body}
            {slot_detail_body}
            h3 { class: "erp-subhead", "Room bookings" }
            if can_write {
                Card {
                    div { class: "erp-form",
                        label { r#for: "booking-room", "Room" }
                        select {
                            id: "booking-room",
                            value: "{booking_room_value}",
                            onchange: move |evt| booking_room.set(evt.value()),
                            option { value: "", "Pick a room…" }
                            for (id, label) in room_options.iter() {
                                option { key: "{id}", value: "{id}", "{label}" }
                            }
                        }
                        Input {
                            value: booking_title(),
                            placeholder: "Booking title".to_string(),
                            on_input: move |v| booking_title.set(v),
                        }
                        div { class: "erp-form-row",
                            Input {
                                value: booking_start(),
                                placeholder: "Starts at (2026-09-12T09:00:00Z)".to_string(),
                                on_input: move |v| booking_start.set(v),
                            }
                            Input {
                                value: booking_end(),
                                placeholder: "Ends at (2026-09-12T10:00:00Z)".to_string(),
                                on_input: move |v| booking_end.set(v),
                            }
                        }
                        if !booking_start().trim().is_empty() && !is_valid_rfc3339(&booking_start()) {
                            p { class: "error", "Starts at must be RFC3339 (e.g. 2026-09-12T09:00:00Z)." }
                        }
                        if !booking_end().trim().is_empty() && !is_valid_rfc3339(&booking_end()) {
                            p { class: "error", "Ends at must be RFC3339 (e.g. 2026-09-12T10:00:00Z)." }
                        }
                        Button {
                            label: "Add booking".to_string(),
                            disabled: booking_form_invalid,
                            on_click: {
                                let cx = cx.clone();
                                move |_| {
                                    let cx = cx.clone();
                                    let mut bookings_handle = bookings_handle;
                                    let (room, title) = (booking_room().trim().to_string(), booking_title().trim().to_string());
                                    let (start, end) = (booking_start().trim().to_string(), booking_end().trim().to_string());
                                    if room.is_empty() || !is_valid_rfc3339(&start) || !is_valid_rfc3339(&end) {
                                        msg.set(Some("Pick a room and use RFC3339 timestamps.".to_string()));
                                        return;
                                    }
                                    spawn(async move {
                                        let body = CreateBookingBody {
                                            room_id: &room,
                                            title: &title,
                                            starts_at: &start,
                                            ends_at: &end,
                                        };
                                        match create_booking(&cx, &body).await {
                                            Ok(_) => {
                                                booking_title.set(String::new());
                                                booking_start.set(String::new());
                                                booking_end.set(String::new());
                                                msg.set(None);
                                                bookings_handle.restart();
                                            }
                                            Err(e) => msg.set(Some(format!("Booking failed: {e}"))),
                                        }
                                    });
                                }
                            },
                        }
                    }
                }
            }
            {bookings_body}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(day: i16, subject: &str) -> SlotDto {
        SlotDto {
            id: format!("slot-{day}"),
            tenant_id: "t".to_string(),
            batch_id: "b".to_string(),
            academic_year_id: None,
            term_id: None,
            day_of_week: day,
            starts_at: "09:00".to_string(),
            ends_at: "09:45".to_string(),
            course_id: None,
            subject: Some(subject.to_string()),
            teacher_id: None,
            room_id: None,
            valid_from: "2026-04-01".to_string(),
            valid_to: None,
            status: "active".to_string(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn weekday_labels_follow_monday_first() {
        assert_eq!(weekday_label(0), "Mon");
        assert_eq!(weekday_label(6), "Sun");
        assert_eq!(weekday_label(9), "?");
    }

    #[test]
    fn booking_timestamps_need_rfc3339() {
        assert!(is_valid_rfc3339(" 2026-09-12T09:00:00Z "));
        assert!(is_valid_rfc3339("2026-09-12T09:00:00+05:30"));
        assert!(!is_valid_rfc3339("2026-09-12 09:00"));
        assert!(!is_valid_rfc3339(""));
    }

    #[test]
    fn slot_when_combines_day_and_range() {
        assert_eq!(slot_when(&slot(0, "Maths")), "Mon 09:00–09:45");
    }

    #[test]
    fn slot_rows_render_subject_and_status() {
        fn app(rows: Vec<DataTableRow>) -> Element {
            rsx! {
                DataTable {
                    columns: vec![DataTableColumn::new("when", "When")],
                    rows,
                    caption: "Slots".to_string(),
                }
            }
        }
        let mut vdom = VirtualDom::new_with_props(app, slot_table_rows(&[slot(2, "Science")]));
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Wed 09:00"), "got: {html}");
        assert!(html.contains("Science"), "got: {html}");
    }

    #[test]
    fn room_dto_forward_compat() {
        let r: RoomDto = serde_json::from_str(r#"{"name":"Lab 1","capacity":30}"#).unwrap();
        assert_eq!(r.capacity, 30);
        assert!(r.campus_id.is_none());
    }
}
