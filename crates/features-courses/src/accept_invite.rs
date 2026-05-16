// crates/features-courses/src/accept_invite.rs
use design_system::{Card, Spinner};
use dioxus::prelude::*;

#[derive(Clone, PartialEq)]
pub enum AcceptState {
    Loading,
    Success {
        course_title: String,
        course_slug: String,
    },
    Failure {
        reason: String,
    },
}

#[derive(Props, Clone, PartialEq)]
pub struct AcceptInviteProps {
    pub state: AcceptState,
}

#[component]
pub fn AcceptInvite(props: AcceptInviteProps) -> Element {
    rsx! {
        div { class: "accept-page workflow-page motion-page",
            Card {
                match &props.state {
                    AcceptState::Loading => rsx! {
                        h2 { "Accepting your invitation…" }
                        Spinner {}
                    },
                    AcceptState::Success { course_title, course_slug } => rsx! {
                        h2 { "Welcome to {course_title}" }
                        p { "You're now enrolled." }
                        a { class: "primary-link", href: "/courses/{course_slug}", "Go to course →" }
                    },
                    AcceptState::Failure { reason } => rsx! {
                        h2 { "We couldn't accept this invite" }
                        p { "{reason}" }
                        a { href: "/dashboard", "Back to dashboard" }
                    },
                }
            }
        }
    }
}
