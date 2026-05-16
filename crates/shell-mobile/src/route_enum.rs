// crates/shell-mobile/src/route_enum.rs
use dioxus::prelude::*;
use dioxus_router::Routable;

// Reuse shell-web's route components for the routes mobile shares.
#[allow(unused_imports)]
use shell_web::routes::{
    AssignmentDetail, AssignmentList, CourseDetail, Dashboard, LiveSession, Login, MySchedule,
};

#[rustfmt::skip]
#[derive(Routable, Clone, PartialEq, Eq)]
pub enum MobileRoute {
    #[route("/login")]
    Login {},
    #[route("/")]
    Dashboard {},
    #[route("/courses/:slug")]
    CourseDetail { slug: String },
    #[route("/courses/:slug/sessions/:session_id")]
    LiveSession { slug: String, session_id: String },
    #[route("/courses/:slug/assignments")]
    AssignmentList { slug: String },
    #[route("/courses/:slug/assignments/:id")]
    AssignmentDetail { slug: String, id: String },
    #[route("/schedule")]
    MySchedule {},
}
