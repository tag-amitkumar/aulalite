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
                        let on_cancel = props.on_cancel.clone();
                        let on_resched = props.on_reschedule.clone();
                        let cancelled = e.status == "cancelled";
                        let tone = entry_tone(&e.status, e.diverged);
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
                                        span { "{e.starts_at_display} · {e.duration_minutes} min" }
                                        a { href: "/courses/{e.course_slug}", "{e.course_title}" }
                                    }
                                    if e.can_edit && !cancelled {
                                        div { class: "row-3 actions",
                                            Button {
                                                label: "Cancel".to_string(),
                                                variant: ButtonVariant::Danger,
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
}
