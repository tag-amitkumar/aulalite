use dioxus::prelude::*;
use crate::live_room_shell::SessionStatus;

#[derive(Props, Clone, PartialEq)]
pub struct LiveRoomBroadcastProps {
    pub session_id: String,
    pub status: SessionStatus,
}

pub fn LiveRoomBroadcast(props: LiveRoomBroadcastProps) -> Element {
    let _ = &props;
    rsx! { div { class: "live-room-broadcast", "(broadcast UI coming in Task 29)" } }
}
