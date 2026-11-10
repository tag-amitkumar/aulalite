// crates/features-courses/src/org_overview.rs
//! Organization panel on the organization admin's dashboard.

use design_system::kinetics_ui::{MetricCard, MetricTone};
use design_system::{Card, CardVariant};
use dioxus::prelude::*;

use crate::api::{MembershipDto, MyOrganizationDto};

/// What the organization panel shows. Built by [`organization_summary`].
#[derive(Clone, Debug, PartialEq)]
pub struct OrganizationSummary {
    pub name: String,
    pub organization_type_label: String,
    pub status_label: String,
    /// Active teachers and teaching assistants.
    pub teachers: usize,
    /// Active students.
    pub students: usize,
    pub published: usize,
    pub drafts: usize,
    pub unpublished: usize,
}

pub fn organization_type_label(organization_type: &str) -> &'static str {
    match organization_type {
        "educational_institution" => "Educational institution",
        "coaching_centre" => "Coaching centre",
        "independent_tutor" => "Independent tutor",
        _ => "Other",
    }
}

fn organization_status_label(status: &str) -> &'static str {
    match status {
        "active" => "Active",
        "trialing" => "Trial",
        "suspended" => "Suspended",
        _ => "Inactive",
    }
}

/// Count the organization's active people and its courses by status.
/// Archived courses and parent accounts are not counted.
pub fn organization_summary<'a>(
    org: &MyOrganizationDto,
    memberships: &[MembershipDto],
    course_statuses: impl IntoIterator<Item = &'a str>,
) -> OrganizationSummary {
    let active = |roles: &[&str]| {
        memberships
            .iter()
            .filter(|m| m.status == "active" && roles.contains(&m.role.as_str()))
            .count()
    };
    let mut summary = OrganizationSummary {
        name: org.name.clone(),
        organization_type_label: organization_type_label(&org.organization_type).to_string(),
        status_label: organization_status_label(&org.status).to_string(),
        teachers: active(&["teacher", "ta"]),
        students: active(&["student"]),
        published: 0,
        drafts: 0,
        unpublished: 0,
    };
    for status in course_statuses {
        match status {
            "published" => summary.published += 1,
            "draft" => summary.drafts += 1,
            "unpublished" => summary.unpublished += 1,
            _ => {}
        }
    }
    summary
}

#[component]
pub fn OrganizationPanel(summary: OrganizationSummary) -> Element {
    rsx! {
        Card {
            variant: CardVariant::Default,
            section { class: "org-panel", "aria-labelledby": "org-panel-title",
                div { class: "card-header dashboard-card-header org-panel-header",
                    div { class: "org-panel-identity",
                        p { class: "org-panel-eyebrow", "{summary.organization_type_label}" }
                        h2 { id: "org-panel-title", "{summary.name}" }
                    }
                    span { class: "role-badge org-panel-status", "{summary.status_label}" }
                }
                div { class: "dashboard-metrics org-panel-metrics",
                    MetricCard {
                        label: "Teachers".to_string(),
                        value: summary.teachers.to_string(),
                        tone: MetricTone::Neutral,
                    }
                    MetricCard {
                        label: "Students".to_string(),
                        value: summary.students.to_string(),
                        tone: MetricTone::Info,
                    }
                    MetricCard {
                        label: "Published courses".to_string(),
                        value: summary.published.to_string(),
                        tone: MetricTone::Success,
                    }
                    MetricCard {
                        label: "Draft courses".to_string(),
                        value: summary.drafts.to_string(),
                        tone: MetricTone::Neutral,
                    }
                    MetricCard {
                        label: "Unpublished courses".to_string(),
                        value: summary.unpublished.to_string(),
                        tone: MetricTone::Neutral,
                    }
                }
                nav { class: "org-panel-actions", "aria-label": "Organization actions",
                    a { class: "ds-button ds-button--primary", href: "/courses/new", "Create course" }
                    a { class: "ds-button ds-button--secondary", href: "/admin/tenant", "Teachers & students" }
                    a { class: "ds-button ds-button--secondary", href: "/admin/enrollments", "Enroll a student" }
                    a { class: "dashboard-card-link", href: "/admin/enrollments", "Enrollment history" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn organization_panel_shows_counts_and_links() {
        fn app() -> Element {
            rsx! {
                OrganizationPanel {
                    summary: OrganizationSummary {
                        name: "Resonance".into(),
                        organization_type_label: "Educational institution".into(),
                        status_label: "Active".into(),
                        teachers: 3,
                        students: 42,
                        published: 5,
                        drafts: 2,
                        unpublished: 1,
                    },
                }
            }
        }
        let mut vdom = VirtualDom::new(app);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Resonance"), "{html}");
        assert!(html.contains("Educational institution"), "{html}");
        assert!(html.contains("Active"), "{html}");
        for count in ["3", "42", "5", "2", "1"] {
            assert!(html.contains(count), "missing {count}: {html}");
        }
        for href in ["/courses/new", "/admin/tenant", "/admin/enrollments"] {
            assert!(html.contains(href), "missing link {href}: {html}");
        }
    }

    #[test]
    fn organization_summary_counts_active_people_and_courses_by_status() {
        let org = MyOrganizationDto {
            tenant_id: "t1".into(),
            name: "Resonance".into(),
            slug: "resonance".into(),
            status: "active".into(),
            organization_type: "coaching_centre".into(),
            role: "org_owner".into(),
            enrollment_number: None,
        };
        let member = |role: &str, status: &str| MembershipDto {
            user_id: format!("{role}-{status}"),
            email: None,
            display_name: None,
            role: role.into(),
            status: status.into(),
            joined_at: "2026-11-04T00:00:00Z".into(),
            enrollment_number: None,
        };
        let memberships = vec![
            member("org_owner", "active"),
            member("teacher", "active"),
            member("ta", "active"),
            member("teacher", "suspended"),
            member("student", "active"),
            member("student", "active"),
            member("student", "suspended"),
            member("parent", "active"),
        ];
        let summary = organization_summary(
            &org,
            &memberships,
            ["published", "published", "draft", "unpublished", "archived"],
        );
        assert_eq!(summary.name, "Resonance");
        assert_eq!(summary.organization_type_label, "Coaching centre");
        assert_eq!(summary.status_label, "Active");
        assert_eq!(summary.teachers, 2, "active teachers and TAs");
        assert_eq!(summary.students, 2, "active students only");
        assert_eq!(summary.published, 2);
        assert_eq!(summary.drafts, 1);
        assert_eq!(summary.unpublished, 1);
    }

    #[test]
    fn organization_type_labels_are_human() {
        assert_eq!(
            organization_type_label("educational_institution"),
            "Educational institution"
        );
        assert_eq!(
            organization_type_label("coaching_centre"),
            "Coaching centre"
        );
        assert_eq!(
            organization_type_label("independent_tutor"),
            "Independent tutor"
        );
        assert_eq!(organization_type_label("other"), "Other");
    }
}
