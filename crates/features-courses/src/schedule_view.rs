// crates/features-courses/src/schedule_view.rs
use design_system::{Badge, BadgeTone, Card, EmptyState};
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
                        rsx! {
                            li { class: if cancelled { "schedule-item cancelled" } else { "schedule-item" },
                                Card {
                                    div { class: "row-1",
                                        span { class: "title", "{e.title}" }
                                        Badge {
                                            label: e.status.clone(),
                                            tone: match e.status.as_str() {
                                                "cancelled" => BadgeTone::Danger,
                                                "live" => BadgeTone::Success,
                                                "ended" => BadgeTone::Neutral,
                                                _ => BadgeTone::Info,
                                            },
                                        }
                                        if e.diverged {
                                            Badge { label: "edited".to_string(), tone: BadgeTone::Warning }
                                        }
                                    }
                                    div { class: "row-2",
                                        span { "{e.starts_at_display} · {e.duration_minutes} min" }
                                        a { href: "/courses/{e.course_slug}", "{e.course_title}" }
                                    }
                                    if e.can_edit && !cancelled {
                                        div { class: "row-3 actions",
                                            button { class: "linkish",
                                                onclick: move |_| on_cancel.call(cancel_id.clone()),
                                                "Cancel" }
                                            button { class: "linkish",
                                                onclick: move |_| on_resched.call(resched_id.clone()),
                                                "Reschedule" }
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
