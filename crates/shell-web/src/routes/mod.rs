// crates/shell-web/src/routes/mod.rs
//! Per-route components. Each file owns one `Routable` variant.

use dioxus::prelude::*;
use features_courses::api::ApiContext;

use crate::contexts::UserContextSignal;

pub mod login;
pub use login::Login;

pub mod signup;
pub mod forgot;
pub use signup::Signup;
pub use forgot::Forgot;

pub mod dashboard;
pub use dashboard::Dashboard;

pub mod course_list;
pub mod course_new;
pub use course_list::CourseList;
pub use course_new::CourseNew;

pub mod course_detail;
pub use course_detail::{CourseDetail, CoursePeople, CourseEdit, CourseSchedule};

pub mod accept_invite;
pub mod redeem;
pub mod my_schedule;
pub use accept_invite::AcceptInvite;
pub use redeem::Redeem;
pub use my_schedule::MySchedule;

pub mod live_session;
pub use live_session::LiveSession;

pub mod assignments_list;
pub mod assignments_new;
pub mod assignments_edit;
pub mod assignments_detail;
pub mod assignments_grade;
pub use assignments_list::AssignmentList;
pub use assignments_new::AssignmentNew;
pub use assignments_edit::AssignmentEdit;
pub use assignments_detail::AssignmentDetail;
pub use assignments_grade::AssignmentGrade;

/// Shorthand to read the signed-in user from context (None until /v1/me resolves).
pub fn use_user_context() -> UserContextSignal {
    use_context::<UserContextSignal>()
}

/// Shorthand to read ApiContext from the live signal.
pub fn use_api() -> ApiContext {
    use_context::<Signal<ApiContext>>().read().clone()
}

// All Phase 1.5 routes (Tasks 7-17) are now wired above.
