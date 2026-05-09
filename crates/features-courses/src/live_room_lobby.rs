use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct LiveRoomLobbyProps {
    pub course_title: String,
    pub instructor_name: Option<String>,
    pub scheduled_starts_at_iso: String,
}

pub fn LiveRoomLobby(props: LiveRoomLobbyProps) -> Element {
    let _ = &props;
    rsx! { div { class: "live-room-lobby", "(lobby UI coming in Task 28)" } }
}
