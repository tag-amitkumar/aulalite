// crates/features-courses/src/student_profile.rs
//! Student profile card on the student's dashboard: their first name, which
//! organization they belong to, and their organization enrollment number.
//! The email address is never shown here (the dashboard uses the first name).

use design_system::{Card, CardVariant};
use dioxus::prelude::*;

#[component]
pub fn StudentProfileCard(
    /// The saved first name; `None` until the student answers "What should
    /// we call you?".
    name: Option<String>,
    organization: String,
    enrollment_number: Option<String>,
) -> Element {
    rsx! {
        Card {
            variant: CardVariant::Default,
            section { class: "student-profile", "aria-labelledby": "student-profile-title",
                div { class: "card-header dashboard-card-header",
                    h2 { id: "student-profile-title", "Your profile" }
                }
                dl { class: "student-profile-facts",
                    div {
                        dt { "Name" }
                        dd {
                            if let Some(name) = name.as_ref() {
                                "{name}"
                            } else {
                                span { class: "muted", "Not set yet" }
                            }
                        }
                    }
                    div {
                        dt { "Organization" }
                        dd { "{organization}" }
                    }
                    div {
                        dt { "Enrollment number" }
                        dd {
                            if let Some(number) = enrollment_number.as_ref() {
                                strong { class: "student-profile-number", "{number}" }
                            } else {
                                span { class: "muted", "Not assigned yet" }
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

    fn render_named(name: Option<&'static str>, enrollment_number: Option<&'static str>) -> String {
        #[derive(Props, Clone, PartialEq)]
        struct HarnessProps {
            name: Option<&'static str>,
            enrollment_number: Option<&'static str>,
        }
        #[component]
        fn Harness(props: HarnessProps) -> Element {
            rsx! {
                StudentProfileCard {
                    name: props.name.map(str::to_string),
                    organization: "Resonance".to_string(),
                    enrollment_number: props.enrollment_number.map(str::to_string),
                }
            }
        }
        let mut vdom = VirtualDom::new_with_props(
            Harness,
            HarnessProps {
                name,
                enrollment_number,
            },
        );
        vdom.rebuild_in_place();
        dioxus_ssr::render(&vdom)
    }

    fn render(enrollment_number: Option<&'static str>) -> String {
        render_named(Some("Sam"), enrollment_number)
    }

    #[test]
    fn student_profile_card_without_a_first_name_shows_a_placeholder() {
        let html = render_named(None, Some("RES-001"));
        assert!(html.contains("Not set yet"), "{html}");
        assert!(html.contains("RES-001"), "{html}");
    }

    #[test]
    fn student_profile_card_shows_number_or_placeholder() {
        let html = render(Some("RES-001"));
        assert!(html.contains("Sam"), "{html}");
        // The dashboard shows the first name only, never the email address.
        assert!(!html.contains("Email"), "{html}");
        assert!(html.contains("Resonance"), "{html}");
        assert!(html.contains("Enrollment number"), "{html}");
        assert!(html.contains("RES-001"), "{html}");

        let html = render(None);
        assert!(html.contains("Not assigned yet"), "{html}");
    }
}
