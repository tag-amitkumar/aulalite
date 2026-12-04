// crates/features-courses/src/live_room_shell.rs
//! State-machine wrapper that picks Lobby / Broadcast / View based on
//! (caller_role, session_status).

use design_system::{EmptyState, EmptyStateVariant};
use dioxus::prelude::*;

#[derive(Clone, PartialEq, Debug)]
pub enum CallerRole {
    Teacher,
    Student,
}

#[derive(Clone, PartialEq, Debug)]
pub enum SessionStatus {
    Scheduled,
    Live,
    Ended,
    Cancelled,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Branch {
    Broadcast,
    Lobby,
    View,
    Ended,
    Cancelled,
}

pub fn route_for(role: &CallerRole, status: &SessionStatus) -> Branch {
    match (role, status) {
        (CallerRole::Teacher, SessionStatus::Scheduled) => Branch::Broadcast,
        (CallerRole::Teacher, SessionStatus::Live) => Branch::Broadcast,
        (CallerRole::Student, SessionStatus::Scheduled) => Branch::Lobby,
        (CallerRole::Student, SessionStatus::Live) => Branch::View,
        (_, SessionStatus::Ended) => Branch::Ended,
        (_, SessionStatus::Cancelled) => Branch::Cancelled,
    }
}

/// Props for [`LiveRoomShell`].
///
/// Deliberately frozen at the media/routing props this shell already forwards.
/// Per-session data that only the leaf rooms care about — the ICE server list
/// ([`crate::live_room_whep::SessionIceServers`]) and the end-of-class control
/// ([`crate::live_room_session::SessionEndControl`], which carries
/// `auto_end_at` / `extended_minutes` for the header countdown) — travels from
/// the route as a **context value** instead, so the shell does not have to
/// grow a prop per feature. Both are optional at the leaf: absent means
/// "unchanged behaviour" (STUN-only, and no countdown at all).
#[derive(Props, Clone, PartialEq)]
pub struct LiveRoomShellProps {
    pub session_id: String,
    pub course_slug: String,
    pub caller_role: CallerRole,
    pub status: SessionStatus,
    pub course_title: String,
    pub instructor_name: Option<String>,
    pub scheduled_starts_at_iso: String,
    pub transport_mode: String,
    pub viewer_jwt: Option<String>,
    pub main_url: Option<String>,
    pub screen_url: Option<String>,
    #[props(default)]
    pub hls_main_url: Option<String>,
    #[props(default)]
    pub hls_screen_url: Option<String>,
    #[props(default)]
    pub has_recording: bool,
    #[props(default)]
    pub is_teacher: bool,
}

pub fn LiveRoomShell(props: LiveRoomShellProps) -> Element {
    let branch = route_for(&props.caller_role, &props.status);
    match branch {
        Branch::Broadcast => rsx! {
            div { class: "live-room-shell",
                crate::live_room_broadcast::LiveRoomBroadcast {
                    session_id: props.session_id.clone(),
                    status: props.status.clone(),
                    course_title: props.course_title.clone(),
                }
            }
        },
        Branch::Lobby => rsx! {
            div { class: "live-room-shell",
                crate::live_room_lobby::LiveRoomLobby {
                    course_title: props.course_title.clone(),
                    instructor_name: props.instructor_name.clone(),
                    scheduled_starts_at_iso: props.scheduled_starts_at_iso.clone(),
                }
            }
        },
        Branch::View => rsx! {
            div { class: "live-room-shell",
                crate::live_room_view::LiveRoomView {
                    session_id: props.session_id.clone(),
                    transport_mode: props.transport_mode.clone(),
                    viewer_jwt: props.viewer_jwt.clone(),
                    main_url: props.main_url.clone(),
                    screen_url: props.screen_url.clone(),
                    hls_main_url: props.hls_main_url.clone(),
                    hls_screen_url: props.hls_screen_url.clone(),
                }
            }
        },
        Branch::Ended => {
            if props.has_recording {
                rsx! {
                    div { class: "live-room-shell",
                        crate::live_room_replay::LiveRoomReplay {
                            session_id: props.session_id.clone(),
                            course_title: props.course_title.clone(),
                            instructor_name: props.instructor_name.clone(),
                            is_teacher: props.is_teacher,
                        }
                    }
                }
            } else {
                rsx! {
                    div { class: "live-room-shell motion-page",
                        div { class: "live-room-ended",
                            EmptyState {
                                title: "Class has ended".to_string(),
                                description: "No recording is available for this session.".to_string(),
                                variant: EmptyStateVariant::Subtle,
                                cta: rsx! {
                                    a { class: "ds-button ds-button--secondary", href: "/", "Back to dashboard" }
                                },
                            }
                        }
                    }
                }
            }
        }
        Branch::Cancelled => rsx! {
            div { class: "live-room-shell motion-page",
                div { class: "live-room-cancelled",
                    EmptyState {
                        title: "Class was cancelled".to_string(),
                        description: "This session won't be held. Check the schedule for upcoming classes.".to_string(),
                        variant: EmptyStateVariant::Subtle,
                        cta: rsx! {
                            a { class: "ds-button ds-button--secondary", href: "/schedule", "View schedule" }
                        },
                    }
                }
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teacher_scheduled_renders_broadcast() {
        assert_eq!(
            route_for(&CallerRole::Teacher, &SessionStatus::Scheduled),
            Branch::Broadcast
        );
    }
    #[test]
    fn teacher_live_renders_broadcast() {
        assert_eq!(
            route_for(&CallerRole::Teacher, &SessionStatus::Live),
            Branch::Broadcast
        );
    }
    #[test]
    fn student_scheduled_renders_lobby() {
        assert_eq!(
            route_for(&CallerRole::Student, &SessionStatus::Scheduled),
            Branch::Lobby
        );
    }
    #[test]
    fn student_live_renders_view() {
        assert_eq!(
            route_for(&CallerRole::Student, &SessionStatus::Live),
            Branch::View
        );
    }
    #[test]
    fn ended_for_any_role() {
        assert_eq!(
            route_for(&CallerRole::Teacher, &SessionStatus::Ended),
            Branch::Ended
        );
        assert_eq!(
            route_for(&CallerRole::Student, &SessionStatus::Ended),
            Branch::Ended
        );
    }
    #[test]
    fn cancelled_for_any_role() {
        assert_eq!(
            route_for(&CallerRole::Teacher, &SessionStatus::Cancelled),
            Branch::Cancelled
        );
        assert_eq!(
            route_for(&CallerRole::Student, &SessionStatus::Cancelled),
            Branch::Cancelled
        );
    }
}
