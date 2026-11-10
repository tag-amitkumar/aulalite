// crates/features-courses/src/student_profile.rs
//! Student profile card on the student's dashboard: who they are, which
//! organization they belong to, and their organization enrollment number.

use design_system::{Card, CardVariant};
use dioxus::prelude::*;

#[component]
pub fn StudentProfileCard(
    name: String,
    email: String,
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
                        dd { "{name}" }
                    }
                    div {
                        dt { "Email" }
                        dd { "{email}" }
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

    fn render(enrollment_number: Option<&'static str>) -> String {
        #[derive(Props, Clone, PartialEq)]
        struct HarnessProps {
            enrollment_number: Option<&'static str>,
        }
        #[component]
        fn Harness(props: HarnessProps) -> Element {
            rsx! {
                StudentProfileCard {
                    name: "Sam Student".to_string(),
                    email: "sam@example.com".to_string(),
                    organization: "Resonance".to_string(),
                    enrollment_number: props.enrollment_number.map(str::to_string),
                }
            }
        }
        let mut vdom = VirtualDom::new_with_props(Harness, HarnessProps { enrollment_number });
        vdom.rebuild_in_place();
        dioxus_ssr::render(&vdom)
    }

    #[test]
    fn student_profile_card_shows_number_or_placeholder() {
        let html = render(Some("RES-001"));
        assert!(html.contains("Sam Student"), "{html}");
        assert!(html.contains("sam@example.com"), "{html}");
        assert!(html.contains("Resonance"), "{html}");
        assert!(html.contains("Enrollment number"), "{html}");
        assert!(html.contains("RES-001"), "{html}");

        let html = render(None);
        assert!(html.contains("Not assigned yet"), "{html}");
    }
}
