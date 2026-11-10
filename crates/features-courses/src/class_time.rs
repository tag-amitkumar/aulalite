// crates/features-courses/src/class_time.rs
//! A course's regular class time (e.g. 09:00–10:30): display helpers, the
//! morning→evening sort key, and a small presentational editor shared by the
//! dashboard course tiles and the course settings tab.
//!
//! Times travel as "HH:MM" 24-hour wall-clock strings (the backend stores a
//! zone-less `TIME`), so they render as-is — no timezone conversion.

use dioxus::prelude::*;

/// Parse "HH:MM" (or "HH:MM:SS") into minutes since midnight.
pub fn minutes_since_midnight(raw: &str) -> Option<u32> {
    let mut parts = raw.trim().split(':');
    let h: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    if h > 23 || m > 59 {
        return None;
    }
    Some(h * 60 + m)
}

fn twelve_hour(minutes: u32) -> (u32, u32, &'static str) {
    let (h, m) = (minutes / 60, minutes % 60);
    let meridiem = if h < 12 { "AM" } else { "PM" };
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    (h12, m, meridiem)
}

/// "9:00 AM"
pub fn format_clock(raw: &str) -> Option<String> {
    let (h, m, ampm) = twelve_hour(minutes_since_midnight(raw)?);
    Some(format!("{h}:{m:02} {ampm}"))
}

/// "9:00 – 10:30 AM" when both ends share a meridiem, otherwise
/// "11:30 AM – 1:00 PM". `None` if either end is missing or unparseable.
pub fn format_class_time_range(start: Option<&str>, end: Option<&str>) -> Option<String> {
    let (sh, sm, sa) = twelve_hour(minutes_since_midnight(start?)?);
    let (eh, em, ea) = twelve_hour(minutes_since_midnight(end?)?);
    Some(if sa == ea {
        format!("{sh}:{sm:02} – {eh}:{em:02} {ea}")
    } else {
        format!("{sh}:{sm:02} {sa} – {eh}:{em:02} {ea}")
    })
}

/// Morning → evening ordering key; courses without a class time sort last.
pub fn class_time_sort_key(start: Option<&str>) -> u32 {
    start.and_then(minutes_since_midnight).unwrap_or(u32::MAX)
}

/// Rough part of day for the tile's accent ("morning" / "afternoon" /
/// "evening"), or `None` when no time is set.
pub fn day_part(start: Option<&str>) -> Option<&'static str> {
    let m = minutes_since_midnight(start?)?;
    Some(match m {
        0..=719 => "morning",
        720..=1019 => "afternoon",
        _ => "evening",
    })
}

/// Client-side validation mirroring the backend: both set, end after start.
pub fn validate_class_time(start: &str, end: &str) -> Result<(), &'static str> {
    let s = minutes_since_midnight(start).ok_or("Pick a start time.")?;
    let e = minutes_since_midnight(end).ok_or("Pick an end time.")?;
    if e <= s {
        return Err("End time must be after the start time.");
    }
    Ok(())
}

#[derive(Props, Clone, PartialEq)]
pub struct ClassTimeEditorProps {
    /// Current start/end ("HH:MM"), if any.
    #[props(default)]
    pub start: Option<String>,
    #[props(default)]
    pub end: Option<String>,
    /// Disable inputs while the parent saves.
    #[props(default)]
    pub saving: bool,
    /// Compact layout for use inside a dashboard tile.
    #[props(default)]
    pub compact: bool,
    /// `Some((start, end))` to set, `None` to clear.
    pub on_save: EventHandler<Option<(String, String)>>,
    /// Shown as a Cancel button when provided.
    #[props(default)]
    pub on_cancel: Option<EventHandler<()>>,
}

#[component]
pub fn ClassTimeEditor(props: ClassTimeEditorProps) -> Element {
    let mut start = use_signal(|| props.start.clone().unwrap_or_else(|| "09:00".into()));
    let mut end = use_signal(|| props.end.clone().unwrap_or_else(|| "10:00".into()));
    let mut error: Signal<Option<&'static str>> = use_signal(|| None);
    let has_time = props.start.is_some();
    let on_save = props.on_save;
    let class = if props.compact {
        "class-time-editor class-time-editor--compact"
    } else {
        "class-time-editor"
    };

    rsx! {
        div { class: "{class}", role: "group", "aria-label": "Class time",
            div { class: "class-time-editor-fields",
                label { class: "class-time-editor-field",
                    span { "Starts" }
                    input {
                        class: "ds-input",
                        r#type: "time",
                        step: "300",
                        value: "{start}",
                        disabled: props.saving,
                        oninput: move |e| { start.set(e.value()); error.set(None); },
                    }
                }
                label { class: "class-time-editor-field",
                    span { "Ends" }
                    input {
                        class: "ds-input",
                        r#type: "time",
                        step: "300",
                        value: "{end}",
                        disabled: props.saving,
                        oninput: move |e| { end.set(e.value()); error.set(None); },
                    }
                }
            }
            if let Some(msg) = *error.read() {
                p { class: "class-time-editor-error", role: "alert", "{msg}" }
            }
            div { class: "class-time-editor-actions",
                button {
                    r#type: "button",
                    class: "ds-button ds-button--primary",
                    disabled: props.saving,
                    onclick: move |_| {
                        let (s, e) = (start.read().clone(), end.read().clone());
                        match validate_class_time(&s, &e) {
                            Ok(()) => on_save.call(Some((s, e))),
                            Err(msg) => error.set(Some(msg)),
                        }
                    },
                    if props.saving { "Saving…" } else { "Save time" }
                }
                if has_time {
                    button {
                        r#type: "button",
                        class: "ds-button ds-button--secondary",
                        disabled: props.saving,
                        onclick: move |_| on_save.call(None),
                        "Clear"
                    }
                }
                if let Some(cancel) = props.on_cancel {
                    button {
                        r#type: "button",
                        class: "ds-button ds-button--ghost",
                        disabled: props.saving,
                        onclick: move |_| cancel.call(()),
                        "Cancel"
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
    fn formats_ranges_in_twelve_hour_clock() {
        assert_eq!(
            format_class_time_range(Some("09:00"), Some("10:30")).as_deref(),
            Some("9:00 – 10:30 AM")
        );
        assert_eq!(
            format_class_time_range(Some("11:30"), Some("13:00")).as_deref(),
            Some("11:30 AM – 1:00 PM")
        );
        assert_eq!(
            format_class_time_range(Some("00:15"), Some("12:00")).as_deref(),
            Some("12:15 AM – 12:00 PM")
        );
        assert_eq!(format_class_time_range(None, Some("10:00")), None);
        assert_eq!(format_class_time_range(Some("25:00"), Some("26:00")), None);
        assert_eq!(format_clock("18:05:00").as_deref(), Some("6:05 PM"));
    }

    #[test]
    fn sorts_morning_to_evening_with_unset_last() {
        let mut v = vec![Some("18:00"), None, Some("07:30"), Some("13:00")];
        v.sort_by_key(|s| class_time_sort_key(*s));
        assert_eq!(v, vec![Some("07:30"), Some("13:00"), Some("18:00"), None]);
    }

    #[test]
    fn day_parts() {
        assert_eq!(day_part(Some("08:00")), Some("morning"));
        assert_eq!(day_part(Some("12:00")), Some("afternoon"));
        assert_eq!(day_part(Some("17:00")), Some("evening"));
        assert_eq!(day_part(None), None);
    }

    #[test]
    fn validation_requires_end_after_start() {
        assert!(validate_class_time("09:00", "10:00").is_ok());
        assert!(validate_class_time("10:00", "10:00").is_err());
        assert!(validate_class_time("", "10:00").is_err());
    }

    #[test]
    fn editor_renders_time_inputs_and_clear_only_when_set() {
        fn with_time() -> Element {
            rsx! {
                ClassTimeEditor {
                    start: Some("08:30".to_string()),
                    end: Some("09:45".to_string()),
                    on_save: move |_| {},
                }
            }
        }
        fn without_time() -> Element {
            rsx! { ClassTimeEditor { on_save: move |_| {} } }
        }
        let mut dom = VirtualDom::new(with_time);
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        assert!(html.contains("type=\"time\""), "{html}");
        assert!(html.contains("08:30") && html.contains("09:45"), "{html}");
        assert!(html.contains("Clear"), "{html}");

        let mut dom = VirtualDom::new(without_time);
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        assert!(!html.contains("Clear"), "{html}");
    }
}
