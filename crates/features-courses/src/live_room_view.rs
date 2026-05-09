use dioxus::prelude::*;

#[derive(Props, Clone, PartialEq)]
pub struct LiveRoomViewProps {
    pub transport_mode: String,
    pub viewer_jwt: Option<String>,
    pub main_url: Option<String>,
    pub screen_url: Option<String>,
}

pub fn LiveRoomView(props: LiveRoomViewProps) -> Element {
    let _ = &props;
    rsx! { div { class: "live-room-view", "(view UI coming in Task 30)" } }
}
