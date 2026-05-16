// crates/features-courses/src/live_room_lobby.rs
use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct LiveRoomLobbyProps {
    pub course_title: String,
    pub instructor_name: Option<String>,
    pub scheduled_starts_at_iso: String,
}

pub fn LiveRoomLobby(props: LiveRoomLobbyProps) -> Element {
    let instructor = props
        .instructor_name
        .clone()
        .unwrap_or_else(|| "Your instructor".into());
    rsx! {
        div { class: "live-room-lobby",
            h2 { "{props.course_title}" }
            p { class: "lobby-subtitle",
                "Class will begin shortly."
            }
            p { class: "lobby-meta",
                "Instructor: " strong { "{instructor}" }
            }
            p { class: "lobby-meta",
                "Scheduled start: " strong { "{props.scheduled_starts_at_iso}" }
            }
            div { class: "lobby-spinner-row",
                span { class: "lobby-pulse", "●" }
                span { "Waiting for the instructor to start the class…" }
            }
        }
    }
}
