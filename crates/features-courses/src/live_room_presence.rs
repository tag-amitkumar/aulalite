// crates/features-courses/src/live_room_presence.rs
//! Presence indicator. Asymmetric: teachers see full list; students see count.

use dioxus::prelude::*;

#[derive(Clone, PartialEq, Debug)]
pub struct PresenceParticipant {
    pub user_id: String,
    pub display_name: String,
    pub role: String,
}

#[derive(Props, Clone, PartialEq)]
pub struct LiveRoomPresenceProps {
    pub count: u32,
    pub participants: Option<Vec<PresenceParticipant>>,
    pub is_teacher: bool,
}

pub fn LiveRoomPresence(props: LiveRoomPresenceProps) -> Element {
    rsx! {
        div { class: "live-room-presence live-panel",
            div { class: "presence-count",
                span { class: "presence-pulse", "●" }
                "{props.count} watching"
            }
            if props.is_teacher {
                if let Some(list) = &props.participants {
                    div { class: "presence-list",
                        h4 { "Participants" }
                        ul { class: "participant-list",
                            for p in list.iter() {
                                li { key: "{p.user_id}", class: "participant",
                                    span { class: "participant-name", "{p.display_name}" }
                                    span { class: "participant-role", "{p.role}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
