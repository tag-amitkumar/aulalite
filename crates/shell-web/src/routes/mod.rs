// crates/shell-web/src/routes/mod.rs
//! Per-route components. Each file owns one `Routable` variant.

use dioxus::prelude::*;
use features_courses::api::ApiContext;

use crate::contexts::UserContextSignal;

pub mod login;
pub use login::Login;

pub mod forgot;
pub mod signup;
pub use forgot::Forgot;
pub use signup::Signup;

pub mod dashboard;
pub use dashboard::Dashboard;

pub mod onboarding;
pub use onboarding::Onboarding;

pub mod course_list;
pub mod course_new;
pub use course_list::CourseList;
pub use course_new::CourseNew;

pub mod course_detail;
pub use course_detail::{
    CourseAnalytics, CourseAnnouncementsPage, CourseCertificatesPage, CourseDetail,
    CourseDiscussionsPage, CourseEdit, CourseFlashcardsPage, CourseGradebookPage,
    CourseLeaderboardPage, CoursePeople, CourseSchedule, CourseScormPage, CourseSyllabusPage,
};

pub mod certificates;
pub use certificates::{CertificateVerifyPage, MyCertificatesPage};

pub mod accept_invite;
pub mod my_calendar;
pub mod my_schedule;
pub mod redeem;
pub use accept_invite::AcceptInvite;
pub use my_calendar::MyCalendar;
pub use my_schedule::MySchedule;
pub use redeem::Redeem;

pub mod live_session;
pub use live_session::LiveSession;

pub mod assignments_detail;
pub mod assignments_edit;
pub mod assignments_grade;
pub mod assignments_list;
pub mod assignments_new;
pub use assignments_detail::AssignmentDetail;
pub use assignments_edit::AssignmentEdit;
pub use assignments_grade::AssignmentGrade;
pub use assignments_list::AssignmentList;
pub use assignments_new::AssignmentNew;

pub mod lesson_edit;
pub mod lesson_view;
pub mod quizzes;
pub use lesson_edit::LessonEdit;
pub use lesson_view::LessonPage;
pub use quizzes::{QuizEditPage, QuizListPage, QuizTakePage};

pub mod recordings_list;
pub use recordings_list::CourseRecordings;

pub mod admin_home;
pub use admin_home::AdminHome;

pub mod admin_analytics;
pub use admin_analytics::AdminAnalytics;

pub mod admin_billing;
pub use admin_billing::AdminBilling;

pub mod admin_branding;
pub use admin_branding::AdminBranding;

pub mod admin_audit;
pub use admin_audit::AdminAudit;

pub mod admin_tenant;
pub use admin_tenant::AdminTenant;

pub mod admin_files;
pub use admin_files::AdminFiles;

pub mod parent_home;
pub use parent_home::ParentHome;

pub mod platform;
pub use platform::Platform;

pub mod notification_settings;
pub use notification_settings::NotificationSettings;

pub mod search;
pub use search::Search;

pub mod sso_finish;
pub use sso_finish::SsoFinish;

pub mod lti_landing;
pub use lti_landing::LtiLanding;

/// Shorthand to read the signed-in user from context (None until /v1/me resolves).
pub fn use_user_context() -> UserContextSignal {
    use_context::<UserContextSignal>()
}

/// Shorthand to read ApiContext from the live signal.
pub fn use_api() -> ApiContext {
    use_context::<Signal<ApiContext>>().read().clone()
}

#[cfg(debug_assertions)]
pub mod dev_components;
#[cfg(debug_assertions)]
pub use dev_components::DevComponents;

// All Phase 1.5 routes (Tasks 7-17) are now wired above.
