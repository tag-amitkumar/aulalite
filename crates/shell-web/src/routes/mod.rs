// crates/shell-web/src/routes/mod.rs
//! Per-route components. Each file owns one `Routable` variant.

use dioxus::prelude::*;
use features_courses::api::ApiContext;

use crate::contexts::UserContextSignal;

pub mod login;
pub use login::Login;

/// Shorthand to read the signed-in user from context (None until /v1/me resolves).
pub fn use_user_context() -> UserContextSignal {
    use_context::<UserContextSignal>()
}

/// Shorthand to read ApiContext from the live signal.
pub fn use_api() -> ApiContext {
    use_context::<Signal<ApiContext>>().read().clone()
}

// Stubs for routes whose real implementations land in Tasks 7-17.
// As each task lands, the corresponding stub is removed and a real
// `pub mod foo; pub use foo::Foo;` declaration is added above.

mod stubs {
    use dioxus::prelude::*;

    #[component]
    pub fn Signup() -> Element {
        rsx! { p { "Signup not yet wired (Phase 1.5 Task 7)" } }
    }

    #[component]
    pub fn Forgot() -> Element {
        rsx! { p { "Forgot not yet wired (Phase 1.5 Task 7)" } }
    }

    #[component]
    pub fn Dashboard() -> Element {
        rsx! { p { "Dashboard not yet wired (Phase 1.5 Task 8)" } }
    }

    #[component]
    pub fn AcceptInvite(token: String) -> Element {
        let _ = token;
        rsx! { p { "AcceptInvite not yet wired (Phase 1.5 Task 11)" } }
    }

    #[component]
    pub fn CourseList() -> Element {
        rsx! { p { "CourseList not yet wired (Phase 1.5 Task 9)" } }
    }

    #[component]
    pub fn CourseNew() -> Element {
        rsx! { p { "CourseNew not yet wired (Phase 1.5 Task 9)" } }
    }

    #[component]
    pub fn CourseDetail(slug: String) -> Element {
        let _ = slug;
        rsx! { p { "CourseDetail not yet wired (Phase 1.5 Task 10)" } }
    }

    #[component]
    pub fn CoursePeople(slug: String) -> Element {
        let _ = slug;
        rsx! { p { "CoursePeople not yet wired (Phase 1.5 Task 10)" } }
    }

    #[component]
    pub fn CourseEdit(slug: String) -> Element {
        let _ = slug;
        rsx! { p { "CourseEdit not yet wired (Phase 1.5 Task 10)" } }
    }

    #[component]
    pub fn CourseSchedule(slug: String) -> Element {
        let _ = slug;
        rsx! { p { "CourseSchedule not yet wired (Phase 1.5 Task 10)" } }
    }

    #[component]
    pub fn LiveSession(slug: String, session_id: String) -> Element {
        let _ = (slug, session_id);
        rsx! { p { "LiveSession not yet wired (Phase 1.5 Task 13)" } }
    }

    #[component]
    pub fn AssignmentList(slug: String) -> Element {
        let _ = slug;
        rsx! { p { "AssignmentList not yet wired (Phase 1.5 Task 14)" } }
    }

    #[component]
    pub fn AssignmentNew(slug: String) -> Element {
        let _ = slug;
        rsx! { p { "AssignmentNew not yet wired (Phase 1.5 Task 15)" } }
    }

    #[component]
    pub fn AssignmentDetail(slug: String, id: String) -> Element {
        let _ = (slug, id);
        rsx! { p { "AssignmentDetail not yet wired (Phase 1.5 Task 16)" } }
    }

    #[component]
    pub fn AssignmentEdit(slug: String, id: String) -> Element {
        let _ = (slug, id);
        rsx! { p { "AssignmentEdit not yet wired (Phase 1.5 Task 15)" } }
    }

    #[component]
    pub fn AssignmentGrade(slug: String, id: String) -> Element {
        let _ = (slug, id);
        rsx! { p { "AssignmentGrade not yet wired (Phase 1.5 Task 17)" } }
    }

    #[component]
    pub fn Redeem() -> Element {
        rsx! { p { "Redeem not yet wired (Phase 1.5 Task 12)" } }
    }

    #[component]
    pub fn MySchedule() -> Element {
        rsx! { p { "MySchedule not yet wired (Phase 1.5 Task 12)" } }
    }
}

pub use stubs::*;
