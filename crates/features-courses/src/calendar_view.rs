// crates/features-courses/src/calendar_view.rs
//! Personal calendar — an agenda list of the caller's upcoming live sessions
//! and assignment due dates, grouped by day, each linking out to its session
//! room or assignment page. Plus a "Download .ics" / "Subscribe" affordance.
//!
//! Reads `use_api()` and calls `api::list_my_calendar`. Timestamps are rendered
//! through the shared `schedule_view::format_session_ts`, which is local-time on
//! wasm and the UTC humanizer off-wasm (SSR tests), so every session surface
//! agrees on the hour.
use design_system::{
    use_toast_sender, Badge, BadgeTone, Button, ButtonVariant, Card, EmptyState, ToastLevel,
};
use dioxus::prelude::*;

use crate::api::{fetch_json, ApiContext, ApiError};

/// One calendar event from `GET /v1/me/calendar`. Mirrors the backend
/// `handlers::calendar::CalendarEvent`: UUID + timestamp fields are serialized
/// as JSON strings, so they're decoded here as `String`.
///
/// Defined in this module (rather than the shared `api` module) so the calendar
/// feature stays self-contained.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
pub struct CalendarEventDto {
    /// `"session"` | `"assignment_due"`.
    pub kind: String,
    pub id: String,
    pub course_id: String,
    pub course_title: String,
    pub title: String,
    pub starts_at: String,
    pub duration_minutes: Option<i32>,
    pub status: Option<String>,
    pub link: String,
}

/// Fetch the caller's calendar events. `from`/`to` are optional RFC3339 bounds;
/// when omitted the backend uses its default window (now-7d .. now+60d).
pub async fn list_my_calendar(
    ctx: &ApiContext,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<Vec<CalendarEventDto>, ApiError> {
    let mut path = String::from("/v1/me/calendar");
    let mut parts: Vec<String> = Vec::new();
    if let Some(f) = from {
        parts.push(format!("from={}", urlencoding::encode(f)));
    }
    if let Some(t) = to {
        parts.push(format!("to={}", urlencoding::encode(t)));
    }
    if !parts.is_empty() {
        path.push('?');
        path.push_str(&parts.join("&"));
    }
    fetch_json(ctx, "GET", &path, None::<&()>).await
}

/// Humanize an RFC3339 UTC timestamp into the browser's LOCAL timezone, e.g.
/// "Jun 17, 2026 10:39 PM".
///
/// The local/UTC split now lives in `schedule_view::format_session_ts`, which
/// every session-time surface shares, so this is a thin alias kept for the
/// calendar's own call sites and docs.
pub(crate) fn format_local_ts(raw: &str) -> String {
    crate::schedule_view::format_session_ts(raw)
}

/// Local-date "day key" used to group events into agenda sections. On wasm this
/// is the local calendar date ("Wed, Jun 17, 2026"); off-wasm it's the UTC date
/// derived from the leading `YYYY-MM-DD` of the timestamp, which keeps SSR
/// grouping deterministic.
pub(crate) fn day_key(raw: &str) -> String {
    #[cfg(target_arch = "wasm32")]
    {
        let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_str(raw));
        if !d.get_time().is_nan() {
            let opts = js_sys::Object::new();
            // weekday: short, year: numeric, month: short, day: numeric
            let _ = js_sys::Reflect::set(&opts, &"weekday".into(), &"short".into());
            let _ = js_sys::Reflect::set(&opts, &"year".into(), &"numeric".into());
            let _ = js_sys::Reflect::set(&opts, &"month".into(), &"short".into());
            let _ = js_sys::Reflect::set(&opts, &"day".into(), &"numeric".into());
            let s = String::from(d.to_locale_date_string("en-US", &opts));
            if !s.is_empty() {
                return s;
            }
        }
        // Fall through to the date prefix when Date parsing fails.
    }
    raw.split('T').next().unwrap_or(raw).to_string()
}

/// The badge tone for an event row: assignment due → Warning, live session →
/// Live, ended → Success, anything else (scheduled) → Neutral.
fn event_tone(kind: &str, status: Option<&str>) -> BadgeTone {
    match (kind, status) {
        ("assignment_due", _) => BadgeTone::Warning,
        (_, Some("live")) => BadgeTone::Live,
        (_, Some("ended")) => BadgeTone::Success,
        _ => BadgeTone::Neutral,
    }
}

/// The short type label shown on each row.
fn event_label(kind: &str, status: Option<&str>) -> String {
    match (kind, status) {
        ("assignment_due", _) => "Due".to_string(),
        (_, Some(s)) => s.to_string(),
        _ => "session".to_string(),
    }
}

#[derive(Props, Clone, PartialEq)]
pub struct CalendarViewProps {
    pub events: Vec<CalendarEventDto>,
}

#[component]
pub fn CalendarView(props: CalendarViewProps) -> Element {
    // Read the live ApiContext so the component can self-serve the .ics
    // download (the endpoint is Bearer-authed, so a plain <a href> won't carry
    // the token). `use_api()` re-reads the signal on every render, so a token
    // rotated by `auth_bootstrap` after mount is picked up — a `use_hook`
    // snapshot would keep fetching with the stale bearer and silently 401.
    let api = crate::api::use_api();
    let toast = use_toast_sender();
    // A best-effort webcal:// subscribe link for desktop calendar apps. The feed
    // requires auth, so this only works where the client can supply credentials;
    // it is surfaced as a secondary affordance next to the (always-working)
    // authenticated Download button. `None` when no absolute origin resolves, so
    // a relative href — which can never be a subscribable feed — is never emitted.
    let subscribe_url = webcal_subscribe_url(&api.base_url);

    let download = {
        let api = api.clone();
        move |_| {
            let api = api.clone();
            let mut toast = toast;
            spawn(async move {
                match download_calendar(&api).await {
                    Ok(true) => toast.push(
                        ToastLevel::Success,
                        "Calendar downloaded",
                        "Your .ics file is ready.",
                    ),
                    // Native save dialog dismissed: nothing failed and nothing
                    // was written, so claiming "downloaded" would be a lie.
                    Ok(false) => {}
                    Err(message) => toast.push(
                        ToastLevel::Danger,
                        "Could not download your calendar",
                        message,
                    ),
                }
            });
        }
    };

    let toolbar = rsx! {
        div { class: "calendar-toolbar",
            Button {
                label: "Download .ics".to_string(),
                variant: ButtonVariant::Secondary,
                on_click: download,
            }
            if let Some(url) = subscribe_url.clone() {
                a {
                    class: "ds-button ds-button--ghost ds-button--sm calendar-subscribe",
                    href: "{url}",
                    "Subscribe"
                }
            }
        }
    };

    if props.events.is_empty() {
        return rsx! {
            div { class: "calendar-view motion-page",
                {toolbar}
                EmptyState {
                    title: "Nothing on your calendar".to_string(),
                    description: "Upcoming classes and assignment due dates will appear here.".to_string(),
                    cta: None,
                }
            }
        };
    }

    // Group consecutive (already time-sorted) events under their day key. The
    // backend returns events ordered by timestamp, so a single pass groups them.
    let mut groups: Vec<(String, Vec<CalendarEventDto>)> = Vec::new();
    for e in &props.events {
        let key = day_key(&e.starts_at);
        match groups.last_mut() {
            Some((k, items)) if *k == key => items.push(e.clone()),
            _ => groups.push((key, vec![e.clone()])),
        }
    }

    rsx! {
        div { class: "calendar-view motion-page",
            {toolbar}
            ul { class: "calendar-agenda",
                for (day, items) in groups {
                    li { class: "calendar-day-group",
                        h3 { class: "calendar-day-heading", "{day}" }
                        ul { class: "calendar-day-list",
                            for e in items {
                                {
                                    let tone = event_tone(&e.kind, e.status.as_deref());
                                    let label = event_label(&e.kind, e.status.as_deref());
                                    let when = format_local_ts(&e.starts_at);
                                    let is_assignment = e.kind == "assignment_due";
                                    let meta = match e.duration_minutes {
                                        Some(m) if m > 0 => format!("{when} · {m} min"),
                                        _ => when.clone(),
                                    };
                                    rsx! {
                                        li { class: if is_assignment { "calendar-item calendar-item--due" } else { "calendar-item" },
                                            Card {
                                                div { class: "row-1",
                                                    span { class: "title", "{e.title}" }
                                                    Badge { label, tone }
                                                }
                                                div { class: "row-2",
                                                    span { class: "calendar-when", "{meta}" }
                                                    a { class: "calendar-course", href: "{e.link}", "{e.course_title}" }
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
        }
    }
}

/// Build the `webcal://` subscribe URL for the calendar feed.
///
/// `base_url` is an absolute API origin on native and on split-origin web
/// deployments, and EMPTY on same-origin web builds — in which case the browsing
/// context's own origin is used. Returns `None` when no absolute `http(s)` origin
/// can be resolved (SSR, native without a base URL), so callers omit the anchor
/// instead of emitting a relative href that is not a subscribable feed.
fn webcal_subscribe_url(base_url: &str) -> Option<String> {
    let origin = if base_url.is_empty() {
        browser_origin()?
    } else {
        base_url.to_string()
    };
    let rest = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"))?
        .trim_end_matches('/');
    if rest.is_empty() {
        return None;
    }
    Some(format!("webcal://{rest}/v1/me/calendar.ics"))
}

/// The browsing context's origin (e.g. `https://app.example.com`), when there is
/// one. Always `None` off wasm.
fn browser_origin() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|w| w.location().origin().ok())
            .filter(|origin| !origin.is_empty())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}

/// Fetch `/v1/me/calendar.ics` WITH the bearer token and save it, reporting the
/// outcome so the caller can toast a real failure instead of pretending success.
/// `Ok(false)` means the save was dismissed by the user (native only).
#[cfg(target_arch = "wasm32")]
async fn download_calendar(ctx: &ApiContext) -> Result<bool, String> {
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    // Mirrors the authenticated fetch → Blob → synthetic anchor pattern in
    // `attendance_panel` / `gradebook_panel` (reads the body via `Response::blob()`
    // so the Content-Type rides along and we avoid constructing a Blob ourselves).
    let url = format!("{}/v1/me/calendar.ics", ctx.base_url);
    let opts = web_sys::RequestInit::new();
    opts.set_method("GET");
    let req = web_sys::Request::new_with_str_and_init(&url, &opts)
        .map_err(|_| "Could not build the calendar request.".to_string())?;
    if !ctx.id_token.is_empty() {
        let _ = req
            .headers()
            .set("authorization", &format!("Bearer {}", ctx.id_token));
    }
    crate::api::apply_workspace_header(&req.headers());
    let window = web_sys::window().ok_or_else(|| "No browser window.".to_string())?;
    let resp_value = JsFuture::from(window.fetch_with_request(&req))
        .await
        .map_err(|_| "The calendar feed could not be reached.".to_string())?;
    let resp = resp_value
        .dyn_into::<web_sys::Response>()
        .map_err(|_| "Unexpected response from the calendar feed.".to_string())?;
    if !(200..300).contains(&resp.status()) {
        return Err(format!(
            "The server returned status {}. Try again in a moment.",
            resp.status()
        ));
    }
    let blob_promise = resp
        .blob()
        .map_err(|_| "Could not read the calendar file.".to_string())?;
    let blob_value = JsFuture::from(blob_promise)
        .await
        .map_err(|_| "Could not read the calendar file.".to_string())?;
    let blob = blob_value
        .dyn_into::<web_sys::Blob>()
        .map_err(|_| "Could not read the calendar file.".to_string())?;
    let object_url = web_sys::Url::create_object_url_with_blob(&blob)
        .map_err(|_| "Could not prepare the download.".to_string())?;
    let anchor = window
        .document()
        .and_then(|document| document.create_element("a").ok())
        .and_then(|element| element.dyn_into::<web_sys::HtmlAnchorElement>().ok());
    let Some(anchor) = anchor else {
        let _ = web_sys::Url::revoke_object_url(&object_url);
        return Err("Could not start the download.".to_string());
    };
    anchor.set_href(&object_url);
    anchor.set_download("aulalite.ics");
    anchor.click();
    // Revoke on the next tick so the click can start the download first.
    let revoke_url = object_url.clone();
    let cb = Closure::once_into_js(move || {
        let _ = web_sys::Url::revoke_object_url(&revoke_url);
    });
    let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(cb.unchecked_ref(), 0);
    Ok(true)
}

/// Native/desktop counterpart: save the authenticated feed through the platform
/// file bridge, surfacing the error instead of swallowing it. `Ok(false)` when
/// the user dismissed the save dialog — not a failure, but not a download either.
#[cfg(not(target_arch = "wasm32"))]
async fn download_calendar(ctx: &ApiContext) -> Result<bool, String> {
    use platform_bridge::native_files::SaveOutcome;
    let outcome = crate::api::save_authenticated_download(
        ctx,
        "/v1/me/calendar.ics",
        "aulalite.ics",
        "text/calendar",
    )
    .await
    .map_err(|err| err.to_string())?;
    Ok(!matches!(outcome, SaveOutcome::Cancelled))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dto(
        kind: &str,
        title: &str,
        ts: &str,
        status: Option<&str>,
        dur: Option<i32>,
    ) -> CalendarEventDto {
        CalendarEventDto {
            kind: kind.into(),
            id: "00000000-0000-0000-0000-000000000000".into(),
            course_id: "c1".into(),
            course_title: "Calc 1".into(),
            title: title.into(),
            starts_at: ts.into(),
            duration_minutes: dur,
            status: status.map(|s| s.into()),
            link: "/courses/calc-1/x".into(),
        }
    }

    #[test]
    fn tone_and_label_distinguish_due_from_sessions() {
        assert!(matches!(
            event_tone("assignment_due", None),
            BadgeTone::Warning
        ));
        assert!(matches!(
            event_tone("session", Some("live")),
            BadgeTone::Live
        ));
        assert!(matches!(
            event_tone("session", Some("ended")),
            BadgeTone::Success
        ));
        assert!(matches!(
            event_tone("session", Some("scheduled")),
            BadgeTone::Neutral
        ));
        assert_eq!(event_label("assignment_due", None), "Due");
        assert_eq!(event_label("session", Some("live")), "live");
    }

    #[test]
    fn day_key_off_wasm_uses_date_prefix() {
        assert_eq!(day_key("2026-06-17T22:39:04Z"), "2026-06-17");
        assert_eq!(day_key("2026-06-20T23:59:00Z"), "2026-06-20");
    }

    /// `CalendarView` reads the live `ApiContext` signal and the toast queue, so
    /// SSR harnesses must provide both (same pattern as `privacy_settings`).
    fn provide_contexts() {
        use_context_provider(|| {
            Signal::new(ApiContext {
                base_url: "https://api.example.test".to_string(),
                id_token: String::new(),
            })
        });
        use_context_provider(|| Signal::new(design_system::ToastQueue::new()));
    }

    #[test]
    fn empty_calendar_renders_empty_state_and_toolbar() {
        fn app() -> Element {
            provide_contexts();
            rsx! { CalendarView { events: vec![] } }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("Nothing on your calendar"),
            "empty state missing: {html}"
        );
        // The download/subscribe affordances always render (download is an
        // authenticated action, so it's a Button rather than a bare link).
        assert!(
            html.contains("Download .ics"),
            "download control missing: {html}"
        );
        assert!(
            html.contains("Subscribe"),
            "subscribe control missing: {html}"
        );
    }

    #[test]
    fn subscribe_url_rewrites_https_to_webcal() {
        assert_eq!(
            webcal_subscribe_url("https://app.example.com").as_deref(),
            Some("webcal://app.example.com/v1/me/calendar.ics")
        );
        // A trailing slash on the configured origin must not double up.
        assert_eq!(
            webcal_subscribe_url("http://localhost:18080/").as_deref(),
            Some("webcal://localhost:18080/v1/me/calendar.ics")
        );
        // No absolute origin resolves off-wasm with an empty base_url, and a
        // non-http(s) origin is never rewritten — the anchor is omitted instead
        // of emitting a relative href.
        assert_eq!(webcal_subscribe_url(""), None);
        assert_eq!(webcal_subscribe_url("ftp://example.com"), None);
    }

    #[test]
    fn agenda_groups_by_day_and_links_out() {
        fn app() -> Element {
            provide_contexts();
            rsx! {
                CalendarView {
                    events: vec![
                        dto("session", "Limits", "2026-06-17T22:39:04Z", Some("scheduled"), Some(45)),
                        dto("assignment_due", "Problem Set 1", "2026-06-20T23:59:00Z", None, None),
                    ],
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        // Two day groups (different dates).
        assert_eq!(
            html.matches("calendar-day-heading").count(),
            2,
            "got: {html}"
        );
        // Session shows duration; assignment shows the Due badge.
        assert!(html.contains("· 45 min"), "session meta missing: {html}");
        assert!(html.contains(">Due<"), "due badge missing: {html}");
        // Rows deep-link out.
        assert!(
            html.contains("/courses/calc-1/x"),
            "deep link missing: {html}"
        );
    }

    #[test]
    fn same_day_events_share_a_group() {
        fn app() -> Element {
            provide_contexts();
            rsx! {
                CalendarView {
                    events: vec![
                        dto("session", "Morning", "2026-06-17T09:00:00Z", Some("scheduled"), Some(30)),
                        dto("session", "Evening", "2026-06-17T20:00:00Z", Some("scheduled"), Some(30)),
                    ],
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert_eq!(
            html.matches("calendar-day-heading").count(),
            1,
            "should be one group: {html}"
        );
        assert!(html.contains("Morning") && html.contains("Evening"));
    }
}
