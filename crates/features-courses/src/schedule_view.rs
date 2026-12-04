// crates/features-courses/src/schedule_view.rs
use design_system::{Badge, BadgeTone, Button, ButtonVariant, Card, EmptyState};
use dioxus::prelude::*;

#[derive(Clone, PartialEq)]
pub struct ScheduleEntry {
    pub session_id: String,
    pub course_title: String,
    pub course_slug: String,
    pub title: String,
    pub starts_at_display: String,
    pub duration_minutes: i32,
    pub status: String,
    pub diverged: bool,
    pub can_edit: bool,
}

#[derive(Props, Clone, PartialEq)]
pub struct ScheduleViewProps {
    pub entries: Vec<ScheduleEntry>,
    pub on_cancel: EventHandler<String>,
    pub on_reschedule: EventHandler<String>,
}

/// Format a raw session timestamp for display, falling back to the raw string
/// when parsing fails (same pattern as shell-web's `parent_home::format_ts`).
///
/// On wasm the instant is rendered in the VIEWER'S LOCAL timezone, so `/schedule`,
/// the course Sessions tab and the calendar agenda all agree on the hour (see
/// `format_session_ts_local`). Off-wasm (SSR/tests) — and whenever the browser
/// cannot resolve the instant — we fall back to [`format_session_ts_utc`].
pub(crate) fn format_session_ts(raw: &str) -> String {
    #[cfg(target_arch = "wasm32")]
    {
        if let Some(local) = format_session_ts_local(raw) {
            return local;
        }
    }
    format_session_ts_utc(raw)
}

/// Render `raw` in the browser's local timezone, e.g. "Jun 17, 2026 10:39 PM".
///
/// Deliberately rebuilds the SAME shape [`format_session_ts_utc`] produces from
/// the local clock fields rather than using `toLocaleString`: the only thing that
/// should change between the SSR pass and the hydrated browser render is the
/// zone, never the format (a locale string would swap `/schedule` and the
/// dashboard over to "6/17/2026, 10:39:04 PM" and add seconds to an agenda).
/// Returns `None` when the instant cannot be resolved so the caller can fall
/// back to the UTC humanizer.
#[cfg(target_arch = "wasm32")]
fn format_session_ts_local(raw: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // Zone-less backend timestamps (e.g. "2026-06-17T22:39:04.5996892") are UTC
    // instants, but ECMAScript parses that shape as LOCAL time — normalize with
    // chrono first so `Date` can't misread the instant by the viewer's offset.
    let normalized = if chrono::DateTime::parse_from_rfc3339(raw).is_ok() {
        raw.to_string()
    } else {
        let naive = raw.parse::<chrono::NaiveDateTime>().ok()?;
        format!("{}Z", naive.format("%Y-%m-%dT%H:%M:%S%.f"))
    };
    let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_str(&normalized));
    if d.get_time().is_nan() {
        return None;
    }
    // `get_month()` is 0-based; every other getter here is already local-zone.
    let month = *MONTHS.get(d.get_month() as usize)?;
    let day = d.get_date();
    let year = d.get_full_year();
    let hour24 = d.get_hours();
    let minute = d.get_minutes();
    let meridiem = if hour24 < 12 { "AM" } else { "PM" };
    let hour12 = if hour24.is_multiple_of(12) {
        12
    } else {
        hour24 % 12
    };
    Some(format!(
        "{month} {day}, {year} {hour12}:{minute:02} {meridiem}"
    ))
}

/// Humanize a raw session timestamp in its own zone, e.g. "Jun 17, 2026 10:39 PM".
/// Backend timestamps sometimes arrive without a zone (e.g.
/// "2026-06-17T22:39:04.5996892"), which is not valid RFC3339, so we also try a
/// naive-datetime parse before giving up. This is the SSR / non-browser path.
pub(crate) fn format_session_ts_utc(raw: &str) -> String {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(raw) {
        return dt.format("%b %-d, %Y %-I:%M %p").to_string();
    }
    raw.parse::<chrono::NaiveDateTime>()
        .map(|dt| dt.format("%b %-d, %Y %-I:%M %p").to_string())
        .unwrap_or_else(|_| raw.to_string())
}

/// Derive the [`BadgeTone`] for a schedule entry from its status + diverged flag.
///
/// - `live` → `Live` (animated pulse)
/// - `completed` / `ended` → `Success`
/// - `cancelled` → `Danger`
/// - `scheduled` with `diverged = true` → `Warning` (edited from series)
/// - anything else → `Neutral`
fn entry_tone(status: &str, diverged: bool) -> BadgeTone {
    match (status, diverged) {
        ("live", _) => BadgeTone::Live,
        ("completed", _) | ("ended", _) => BadgeTone::Success,
        ("cancelled", _) => BadgeTone::Danger,
        ("scheduled", true) => BadgeTone::Warning,
        _ => BadgeTone::Neutral,
    }
}

#[component]
pub fn ScheduleView(props: ScheduleViewProps) -> Element {
    if props.entries.is_empty() {
        return rsx! {
            EmptyState {
                title: "No sessions scheduled".to_string(),
                description: "When a teacher schedules a class, you'll see it here.".to_string(),
                cta: None,
            }
        };
    }
    rsx! {
        div { class: "schedule-agenda motion-page",
            ul { class: "schedule-list",
                for e in &props.entries {
                    {
                        let session_id = e.session_id.clone();
                        let cancel_id = session_id.clone();
                        let resched_id = session_id.clone();
                        let on_cancel = props.on_cancel;
                        let on_resched = props.on_reschedule;
                        let cancelled = e.status == "cancelled";
                        let tone = entry_tone(&e.status, e.diverged);
                        let starts_at = format_session_ts(&e.starts_at_display);
                        // Rows shouldn't dead-end at the course page: a live
                        // session gets a loud "Join now →", a scheduled one a
                        // quiet "Details" link to the same session room.
                        let session_href =
                            format!("/courses/{}/sessions/{}", e.course_slug, e.session_id);
                        rsx! {
                            li { class: if cancelled { "schedule-item cancelled" } else { "schedule-item" },
                                Card {
                                    div { class: "row-1",
                                        span { class: "title", "{e.title}" }
                                        Badge { label: e.status.clone(), tone }
                                        if e.diverged && !cancelled {
                                            Badge { label: "edited".to_string(), tone: BadgeTone::Warning }
                                        }
                                    }
                                    div { class: "row-2",
                                        span { "{starts_at} · {e.duration_minutes} min" }
                                        a { href: "/courses/{e.course_slug}", "{e.course_title}" }
                                        if e.status == "live" {
                                            a {
                                                class: "ds-button ds-button--primary ds-button--sm schedule-join-now",
                                                href: "{session_href}",
                                                "Join now →"
                                            }
                                        } else if e.status == "scheduled" {
                                            a {
                                                class: "ds-button ds-button--ghost ds-button--sm schedule-session-details",
                                                href: "{session_href}",
                                                "Details"
                                            }
                                        }
                                    }
                                    if e.can_edit && !cancelled {
                                        div { class: "row-3 actions",
                                            // Ghost, not Danger: cancelling is a secondary action
                                            // and shouldn't be the loudest element of the row.
                                            Button {
                                                label: "Cancel".to_string(),
                                                variant: ButtonVariant::Ghost,
                                                on_click: move |_| on_cancel.call(cancel_id.clone()),
                                            }
                                            Button {
                                                label: "Reschedule".to_string(),
                                                variant: ButtonVariant::Link,
                                                on_click: move |_| on_resched.call(resched_id.clone()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_live_takes_priority() {
        assert!(matches!(entry_tone("live", false), BadgeTone::Live));
        assert!(matches!(entry_tone("live", true), BadgeTone::Live));
    }

    #[test]
    fn tone_completed_and_ended_are_success() {
        assert!(matches!(entry_tone("completed", false), BadgeTone::Success));
        assert!(matches!(entry_tone("ended", false), BadgeTone::Success));
    }

    #[test]
    fn tone_cancelled_is_danger() {
        assert!(matches!(entry_tone("cancelled", false), BadgeTone::Danger));
        assert!(matches!(entry_tone("cancelled", true), BadgeTone::Danger));
    }

    #[test]
    fn tone_scheduled_diverged_is_warning() {
        assert!(matches!(entry_tone("scheduled", true), BadgeTone::Warning));
        assert!(matches!(entry_tone("scheduled", false), BadgeTone::Neutral));
    }

    #[test]
    fn tone_unknown_status_is_neutral() {
        assert!(matches!(entry_tone("queued", false), BadgeTone::Neutral));
    }

    // The browser path (`format_session_ts_local`) renders in the viewer's own
    // zone and can only be exercised on wasm; this pins the SSR/native fallback,
    // which is what `format_session_ts` resolves to off-wasm.
    #[test]
    fn format_session_ts_utc_humanizes_rfc3339_and_naive() {
        assert_eq!(
            format_session_ts_utc("2026-06-17T22:39:04Z"),
            "Jun 17, 2026 10:39 PM"
        );
        // Zone-less backend timestamps (not valid RFC3339) still humanize.
        assert_eq!(
            format_session_ts_utc("2026-06-17T22:39:04.5996892"),
            "Jun 17, 2026 10:39 PM"
        );
        // Unparseable input falls back to the raw string.
        assert_eq!(format_session_ts_utc("soon"), "soon");
    }

    #[test]
    fn row_renders_humanized_time_and_ghost_cancel() {
        fn app() -> Element {
            rsx! {
                ScheduleView {
                    entries: vec![ScheduleEntry {
                        session_id: "s1".into(),
                        course_title: "Calc 1".into(),
                        course_slug: "calc-1".into(),
                        title: "Limits".into(),
                        starts_at_display: "2026-06-17T22:39:04.5996892".into(),
                        duration_minutes: 45,
                        status: "scheduled".into(),
                        diverged: false,
                        can_edit: true,
                    }],
                    on_cancel: |_| {},
                    on_reschedule: |_| {},
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            html.contains("Jun 17, 2026 10:39 PM · 45 min"),
            "humanized time missing: {html}"
        );
        assert!(
            !html.contains("2026-06-17T22:39"),
            "raw ISO timestamp leaked: {html}"
        );
        // Cancel is demoted to the ghost variant (no red Danger button).
        assert!(
            html.contains("ds-button--ghost"),
            "ghost cancel missing: {html}"
        );
        assert!(
            !html.contains("ds-button--destructive"),
            "destructive cancel leaked: {html}"
        );
    }

    #[test]
    fn live_row_renders_join_now_link() {
        fn app() -> Element {
            rsx! {
                ScheduleView {
                    entries: vec![ScheduleEntry {
                        session_id: "s1".into(),
                        course_title: "Calc 1".into(),
                        course_slug: "calc-1".into(),
                        title: "Limits".into(),
                        starts_at_display: "2026-06-17T22:39:04Z".into(),
                        duration_minutes: 45,
                        status: "live".into(),
                        diverged: false,
                        can_edit: false,
                    }],
                    on_cancel: |_| {},
                    on_reschedule: |_| {},
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Join now →"), "join CTA missing: {html}");
        assert!(
            html.contains("/courses/calc-1/sessions/s1"),
            "session href missing: {html}"
        );
        assert!(
            html.contains("schedule-join-now"),
            "join CTA class missing: {html}"
        );
        assert!(
            !html.contains("Details"),
            "quiet link leaked on live row: {html}"
        );
    }

    #[test]
    fn scheduled_row_renders_quiet_details_link() {
        fn app() -> Element {
            rsx! {
                ScheduleView {
                    entries: vec![ScheduleEntry {
                        session_id: "s2".into(),
                        course_title: "Calc 1".into(),
                        course_slug: "calc-1".into(),
                        title: "Derivatives".into(),
                        starts_at_display: "2026-06-18T22:39:04Z".into(),
                        duration_minutes: 45,
                        status: "scheduled".into(),
                        diverged: false,
                        can_edit: false,
                    }],
                    on_cancel: |_| {},
                    on_reschedule: |_| {},
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Details"), "details link missing: {html}");
        assert!(
            html.contains("/courses/calc-1/sessions/s2"),
            "session href missing: {html}"
        );
        assert!(
            !html.contains("Join now"),
            "loud join CTA leaked on scheduled row: {html}"
        );
    }

    #[test]
    fn cancelled_row_has_no_session_link() {
        fn app() -> Element {
            rsx! {
                ScheduleView {
                    entries: vec![ScheduleEntry {
                        session_id: "s3".into(),
                        course_title: "Calc 1".into(),
                        course_slug: "calc-1".into(),
                        title: "Integrals".into(),
                        starts_at_display: "2026-06-19T22:39:04Z".into(),
                        duration_minutes: 45,
                        status: "cancelled".into(),
                        diverged: false,
                        can_edit: false,
                    }],
                    on_cancel: |_| {},
                    on_reschedule: |_| {},
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(
            !html.contains("/courses/calc-1/sessions/s3"),
            "session link leaked on cancelled row: {html}"
        );
    }
}
